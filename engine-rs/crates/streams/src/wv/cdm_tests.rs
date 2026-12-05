//! The CDM against Go and against the Go tests' own expectations.
//!
//! `testdata/compat/widevine/cdm.jsonl.gz` is written by Go (`compat_test.go`): requests Go built and licences Go's test
//! server built for them. The reverse direction is `testdata/compat/widevine/rust-cdm.json`, written here with
//! `ADAM_WRITE_RUST_CDM=1` and verified by Go's `TestRustCDMOpens`.

use std::io::Read;
use std::sync::OnceLock;

use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::NoPadding};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use cmac::{Cmac, Mac};
use prost::Message;
use rand_core::{OsRng, RngCore};
use rsa::pkcs1::{DecodeRsaPrivateKey, EncodeRsaPublicKey};
use rsa::pss::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use rsa::{Oaep, RsaPrivateKey};
use serde_json::{Value, json};
use sha1::Sha1;

use super::cdm::{Cdm, KEY_TYPE_CONTENT, KEY_TYPE_SIGNING, Key, raw_field_for_test};
use super::identity::generate_identity;
use super::pb;
use super::rsa_ops::{RsaCrateKey, pem_block};

fn device_key(pem: &str) -> RsaPrivateKey {
    RsaPrivateKey::from_pkcs1_der(&pem_block(pem).unwrap()).unwrap()
}

struct Id {
    pem: String,
    cid: Vec<u8>,
    key: RsaPrivateKey,
}

/// One generated device identity shared by the tests (RSA key generation is slow).
fn identity() -> &'static Id {
    static ID: OnceLock<Id> = OnceLock::new();
    ID.get_or_init(|| {
        let g = generate_identity().unwrap();
        let key = device_key(&g.private_key);
        Id {
            pem: g.private_key,
            cid: g.client_id,
            key,
        }
    })
}

/// What a PSSH box carries: a 32-byte box header and a `WidevineCencHeader`.
fn init_data(key_ids: &[&[u8]]) -> Vec<u8> {
    let hdr = pb::WidevineCencHeader {
        key_id: key_ids.iter().map(|k| k.to_vec()).collect(),
        provider: Some("apple".into()),
        ..Default::default()
    };
    let mut v = vec![0u8; 32];
    v.extend(hdr.encode_to_vec());
    v
}

fn new_cdm() -> Cdm {
    let id = identity();
    Cdm::new(&id.pem, &id.cid, &init_data(&[b"0123456789abcdef"])).unwrap()
}

fn verify_request(key: &RsaPrivateKey, request: &[u8]) -> pb::SignedLicenseRequest {
    let req = pb::SignedLicenseRequest::decode(request).unwrap();
    let msg = raw_field_for_test(request, 2);
    let vk = VerifyingKey::<Sha1>::new_with_salt_len(key.to_public_key(), 20);
    let sig = Signature::try_from(req.signature.as_deref().unwrap()).unwrap();
    vk.verify(msg, &sig)
        .expect("the request signature must verify against the device key");
    req
}

// ── the licence server's side ──

pub(crate) struct ContainerIn {
    pub id: &'static str,
    pub key_type: i32,
    pub key: Vec<u8>,
}

/// Plays the licence server: wraps a fresh session key for the device key, derives the content-key encryption key from
/// the request the same way the client does, and encrypts each content key (`pad` adds PKCS#7 padding; without it the
/// bytes are encrypted as given, so a test can plant a bad padding byte).
pub(crate) fn server_response(
    device: &RsaPrivateKey,
    request: &[u8],
    keys: &[ContainerIn],
    pad: bool,
    mutate: impl FnOnce(&mut pb::SignedLicense),
) -> Vec<u8> {
    let req_msg = raw_field_for_test(request, 2);
    let mut session_key = [0u8; 16];
    OsRng.fill_bytes(&mut session_key);
    let wrapped = device
        .to_public_key()
        .encrypt(&mut OsRng, Oaep::new::<Sha1>(), &session_key)
        .unwrap();
    let mut ctx = vec![1, b'E', b'N', b'C', b'R', b'Y', b'P', b'T', b'I', b'O', b'N', 0];
    ctx.extend_from_slice(req_msg);
    ctx.extend_from_slice(&[0, 0, 0, 0x80]);
    let mut m = <Cmac<aes::Aes128> as Mac>::new_from_slice(&session_key).unwrap();
    m.update(&ctx);
    let enc_key = m.finalize().into_bytes();
    let mut lic = pb::License::default();
    for k in keys {
        let mut iv = [0u8; 16];
        OsRng.fill_bytes(&mut iv);
        let mut padded = k.key.clone();
        if pad {
            let n = 16 - k.key.len() % 16;
            padded.extend(std::iter::repeat_n(n as u8, n));
        }
        let len = padded.len();
        let enc = cbc::Encryptor::<aes::Aes128>::new(&enc_key, &iv.into())
            .encrypt_padded_mut::<NoPadding>(&mut padded, len)
            .unwrap()
            .to_vec();
        lic.key.push(pb::license::KeyContainer {
            id: Some(k.id.as_bytes().to_vec()),
            iv: Some(iv.to_vec()),
            key: Some(enc),
            r#type: Some(k.key_type),
            ..Default::default()
        });
    }
    let mut signed = pb::SignedLicense {
        msg: Some(lic),
        session_key: Some(wrapped),
        ..Default::default()
    };
    mutate(&mut signed);
    signed.encode_to_vec()
}

fn two_keys() -> Vec<ContainerIn> {
    vec![
        ContainerIn {
            id: "kid-1",
            key_type: KEY_TYPE_CONTENT,
            key: b"0123456789ABCDEF".to_vec(),
        },
        ContainerIn {
            id: "kid-2",
            key_type: KEY_TYPE_SIGNING,
            key: b"short".to_vec(),
        },
    ]
}

// ── against Go ──

fn go_cases() -> Vec<Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/widevine/cdm.jsonl.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn b64(v: &Value) -> Vec<u8> {
    B64.decode(v.as_str().unwrap()).unwrap()
}

#[test]
fn requests_go_built_verify_and_licences_go_built_open() {
    let cases = go_cases();
    assert_eq!(cases.len(), 12);
    for (i, c) in cases.iter().enumerate() {
        let pem = c["key_pem"].as_str().unwrap();
        let key = device_key(pem);
        let request = b64(&c["request"]);
        let req = verify_request(&key, &request);
        let msg = req.msg.unwrap();
        assert!(msg.client_id.is_some() && msg.encrypted_client_id.is_none(), "case {i}");
        let cdm = Cdm::new(pem, &b64(&c["cid"]), &b64(&c["init"])).unwrap();
        let keys = cdm.get_license_keys(&request, &b64(&c["response"])).unwrap();
        let want: Vec<Key> = c["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| Key {
                id: k["id"].as_str().unwrap().as_bytes().to_vec(),
                key_type: k["type"].as_i64().unwrap() as i32,
                value: b64(&k["value"]),
            })
            .collect();
        assert_eq!(keys, want, "case {i}");
    }
}

/// The reverse: Rust's requests and Rust-built licences, for Go's `TestRustCDMOpens`.
#[test]
fn rust_requests_and_licences_open_in_go() {
    let mut out = Vec::new();
    for _ in 0..3 {
        let g = generate_identity().unwrap();
        let key = device_key(&g.private_key);
        for j in 0..3 {
            let kids: Vec<&[u8]> = if j == 1 {
                vec![b"0123456789abcdef", b"fedcba9876543210"]
            } else {
                vec![b"0123456789abcdef"]
            };
            let init = init_data(&kids);
            let cdm = Cdm::new(&g.private_key, &g.client_id, &init).unwrap();
            let request = cdm.get_license_request().unwrap();
            verify_request(&key, &request);
            let response = server_response(&key, &request, &two_keys(), true, |_| {});
            let keys = cdm.get_license_keys(&request, &response).unwrap();
            assert_eq!(keys.len(), 2);
            out.push(json!({
                "key_pem": g.private_key, "cid": B64.encode(&g.client_id), "init": B64.encode(&init),
                "request": B64.encode(&request), "response": B64.encode(&response),
                "keys": keys.iter().map(|k| json!({"id": String::from_utf8_lossy(&k.id), "type": k.key_type, "value": B64.encode(&k.value)})).collect::<Vec<_>>(),
            }));
        }
    }
    if std::env::var("ADAM_WRITE_RUST_CDM").is_ok_and(|v| v == "1") {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/widevine/rust-cdm.json");
        std::fs::write(path, serde_json::to_vec(&out).unwrap()).unwrap();
    }
}

// ── the Go tests ──

#[test]
fn new_cdm_rejects_bad_input() {
    let id = identity();
    let good = init_data(&[b"0123456789abcdef"]);
    let pkcs8 = {
        use rsa::pkcs8::EncodePrivateKey;
        id.key.to_pkcs8_der().unwrap()
    };
    let pem_of = |label: &str, der: &[u8]| pem_rfc7468::encode_string(label, pem_rfc7468::LineEnding::LF, der).unwrap();
    let mut corrupt = vec![0u8; 32];
    corrupt.extend([0xFF, 0xFF, 0xFF]);
    let cases: Vec<(&str, String, Vec<u8>, bool)> = vec![
        ("valid PKCS#1", id.pem.clone(), good.clone(), true),
        (
            "valid PKCS#8",
            pem_of("PRIVATE KEY", pkcs8.as_bytes()),
            good.clone(),
            true,
        ),
        ("no PEM", "garbage".into(), good.clone(), false),
        (
            "unparsable key",
            pem_of("PRIVATE KEY", b"not a key"),
            good.clone(),
            false,
        ),
        ("short init data", id.pem.clone(), vec![0; 31], false),
        ("empty init data", id.pem.clone(), vec![], false),
        ("corrupt protobuf", id.pem.clone(), corrupt, false),
    ];
    for (name, key, init, ok) in cases {
        assert_eq!(Cdm::new(&key, &id.cid, &init).is_ok(), ok, "{name}");
    }
}

#[test]
fn the_default_cdm_uses_the_selected_identity() {
    use super::identity::{Identity, TEST_SERIAL, default_identity, new_default_cdm, set_default_identity};
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let id = identity();
    let prev = default_identity();
    set_default_identity(Identity {
        private_key: id.pem.clone(),
        client_id: id.cid.clone(),
    });
    let ok = new_default_cdm(&init_data(&[b"0123456789abcdef"])).is_ok();
    set_default_identity(Identity {
        private_key: String::new(),
        client_id: id.cid.clone(),
    });
    let none = new_default_cdm(&init_data(&[b"0123456789abcdef"])).is_err();
    set_default_identity(prev);
    assert!(ok, "the selected identity makes a CDM");
    assert!(none, "with no identity loaded a CDM must not be created");
}

#[test]
fn session_ids_have_the_expected_shape_and_differ() {
    let (a, b) = (new_cdm(), new_cdm());
    assert_ne!(a.session_id, b.session_id);
    assert_eq!((a.session_id[16], a.session_id[17]), (b'0', b'1'));
    assert!(a.session_id[18..].iter().all(|c| *c == b'0'));
    assert!(
        a.session_id[..16]
            .iter()
            .all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(c))
    );
}

#[test]
fn the_request_is_signed_and_complete() {
    let id = identity();
    let c = new_cdm();
    let raw = c.get_license_request().unwrap();
    let req = verify_request(&id.key, &raw);
    assert_eq!(
        req.r#type,
        Some(pb::signed_license_request::MessageType::LicenseRequest as i32)
    );
    let msg = req.msg.unwrap();
    assert_eq!(msg.r#type, Some(pb::license_request::RequestType::New as i32));
    assert!(msg.request_time.unwrap() > 0);
    assert_eq!(msg.protocol_version, Some(pb::ProtocolVersion::Current as i32));
    let cenc = msg.content_id.unwrap().cenc_id.unwrap();
    assert_eq!(cenc.request_id.as_deref(), Some(&c.session_id[..]));
    assert_eq!(cenc.pssh.unwrap().key_id, vec![b"0123456789abcdef".to_vec()]);
    assert!(
        msg.client_id.is_some() && msg.encrypted_client_id.is_none(),
        "without privacy mode the client id travels in the clear"
    );
}

#[test]
fn a_corrupt_client_id_is_an_error() {
    let id = identity();
    let c = Cdm::new(&id.pem, &[0xFF, 0xFF, 0xFF], &init_data(&[b"0123456789abcdef"])).unwrap();
    assert!(c.get_license_request().is_err());
    // A well-formed blob without the required Type is refused as well.
    let no_type = pb::ClientIdentification::default().encode_to_vec();
    let c = Cdm::new(&id.pem, &no_type, &init_data(&[b"0123456789abcdef"])).unwrap();
    assert!(
        c.get_license_request().is_err(),
        "a client identification without its Type is no identification"
    );
}

#[test]
fn privacy_mode_encrypts_the_client_id() {
    use aes::cipher::{BlockDecryptMut, KeyIvInit};
    let id = identity();
    let mut c = new_cdm();
    c.privacy_mode = true;
    assert!(
        c.get_license_request().is_err(),
        "privacy mode without a service certificate is an error"
    );
    let service = RsaPrivateKey::new(&mut OsRng, 2048).unwrap();
    c.signed_device_certificate = Some(pb::SignedDeviceCertificate {
        device_certificate: Some(pb::DeviceCertificate {
            r#type: Some(0),
            public_key: Some(service.to_public_key().to_pkcs1_der().unwrap().as_bytes().to_vec()),
            service_id: Some(b"service.example".to_vec()),
            serial_number: Some(vec![1, 2, 3]),
            ..Default::default()
        }),
        ..Default::default()
    });
    let raw = c.get_license_request().unwrap();
    let req = pb::SignedLicenseRequest::decode(raw.as_slice()).unwrap().msg.unwrap();
    let enc = req.encrypted_client_id.unwrap();
    assert!(req.client_id.is_none());
    assert_eq!(enc.service_id.as_deref(), Some("service.example"));
    assert_eq!(enc.encrypted_client_id_iv.as_ref().unwrap().len(), 16);
    let privacy_key = service
        .decrypt(Oaep::new::<Sha1>(), enc.encrypted_privacy_key.as_ref().unwrap())
        .expect("the privacy key must be wrapped for the service certificate");
    let mut plain = enc.encrypted_client_id.unwrap();
    cbc::Decryptor::<aes::Aes128>::new(
        privacy_key.as_slice().into(),
        enc.encrypted_client_id_iv.unwrap().as_slice().into(),
    )
    .decrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut plain)
    .unwrap();
    assert_eq!(
        &plain[..id.cid.len()],
        id.cid.as_slice(),
        "the client id decrypts back to the original"
    );

    c.signed_device_certificate
        .as_mut()
        .unwrap()
        .device_certificate
        .as_mut()
        .unwrap()
        .public_key = Some(b"junk".to_vec());
    assert!(
        c.get_license_request().is_err(),
        "an unparsable service key is an error"
    );
}

#[test]
fn content_keys_decrypt_and_short_keys_lose_their_padding() {
    let id = identity();
    let c = new_cdm();
    let request = c.get_license_request().unwrap();
    let resp = server_response(&id.key, &request, &two_keys(), true, |_| {});
    let keys = c.get_license_keys(&request, &resp).unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(
        (keys[0].id.as_slice(), keys[0].key_type, keys[0].value.as_slice()),
        (&b"kid-1"[..], KEY_TYPE_CONTENT, &b"0123456789ABCDEF"[..])
    );
    assert_eq!(
        (keys[1].value.as_slice(), keys[1].key_type),
        (&b"short"[..], KEY_TYPE_SIGNING)
    );
}

#[test]
fn hostile_responses_are_errors_not_panics() {
    let id = identity();
    let c = new_cdm();
    let request = c.get_license_request().unwrap();
    let other = RsaPrivateKey::new(&mut OsRng, 2048).unwrap();
    let good = || {
        vec![ContainerIn {
            id: "k",
            key_type: KEY_TYPE_CONTENT,
            key: b"0123456789ABCDEF".to_vec(),
        }]
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not a protobuf", vec![0xFF, 0xFF, 0xFF, 0xFF]),
        (
            "wrong session key",
            server_response(&other, &request, &good(), true, |_| {}),
        ),
        (
            "no licence message",
            server_response(&id.key, &request, &good(), true, |s| s.msg = None),
        ),
        (
            "no key type",
            server_response(&id.key, &request, &good(), true, |s| {
                s.msg.as_mut().unwrap().key[0].r#type = None
            }),
        ),
        (
            "short IV",
            server_response(&id.key, &request, &good(), true, |s| {
                s.msg.as_mut().unwrap().key[0].iv = Some(vec![1, 2, 3])
            }),
        ),
        (
            "empty key",
            server_response(&id.key, &request, &good(), true, |s| {
                s.msg.as_mut().unwrap().key[0].key = None
            }),
        ),
        (
            "key not whole blocks",
            server_response(&id.key, &request, &good(), true, |s| {
                s.msg.as_mut().unwrap().key[0].key = Some(b"seventeen bytes!!".to_vec())
            }),
        ),
        (
            "missing key control fields",
            server_response(&id.key, &request, &good(), true, |s| {
                s.msg.as_mut().unwrap().key[0].key_control = Some(Default::default())
            }),
        ),
    ];
    for (name, resp) in cases {
        assert!(c.get_license_keys(&request, &resp).is_err(), "{name}");
    }
    // A padding byte that claims more than the key holds.
    let mut bad_pad = vec![0xAAu8; 15];
    bad_pad.push(0xFF);
    let resp = server_response(
        &id.key,
        &request,
        &[ContainerIn {
            id: "k",
            key_type: KEY_TYPE_CONTENT,
            key: bad_pad,
        }],
        false,
        |_| {},
    );
    assert!(
        c.get_license_keys(&request, &resp).is_err(),
        "padding longer than the key"
    );
    assert!(
        c.get_license_keys(
            &[0xFF, 0xFF, 0xFF],
            &server_response(&id.key, &request, &good(), true, |_| {})
        )
        .is_err(),
        "an unparsable request"
    );
}

#[test]
fn an_unusable_session_key_is_an_error() {
    let id = identity();
    let c = new_cdm();
    let request = c.get_license_request().unwrap();
    // A session key of 17 bytes wraps fine but is no AES key size.
    let wrapped = id
        .key
        .to_public_key()
        .encrypt(&mut OsRng, Oaep::new::<Sha1>(), &[7u8; 17])
        .unwrap();
    let resp = pb::SignedLicense {
        session_key: Some(wrapped),
        msg: Some(pb::License::default()),
        ..Default::default()
    }
    .encode_to_vec();
    assert!(c.get_license_keys(&request, &resp).is_err());
}

#[test]
fn the_rsa_key_parses_the_two_encodings_go_tries() {
    let id = identity();
    let der = pem_block(&id.pem).unwrap();
    assert!(RsaCrateKey::from_der(&der).is_ok());
    assert!(RsaCrateKey::from_der(b"junk").is_err());
}
