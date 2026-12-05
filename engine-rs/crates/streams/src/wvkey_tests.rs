//! `wvkey/key_test.go`.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_http::{HttpClient, HttpGet, HttpResponse};
use prost::Message;
use rsa::RsaPrivateKey;
use rsa::pkcs1::DecodeRsaPrivateKey;

use crate::wv::identity::{Locations, TEST_SERIAL, default_identity, init_constants_in, set_default_identity};
use crate::wv::pb;
use crate::wv::rsa_ops::pem_block;
use crate::wvkey::{BeforeRequest, LicenseResponse, WvKey};

use crate::wv::cdm_tests::{ContainerIn, server_response};

/// `useGeneratedIdentity`: the default identity becomes a freshly generated one, restored afterwards.
fn use_generated_identity() -> (RsaPrivateKey, impl Drop) {
    struct Restore(crate::wv::identity::Identity);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_default_identity(self.0.clone());
        }
    }
    let prev = Restore(default_identity());
    let dir = tempfile::tempdir().unwrap();
    let id = init_constants_in(&Locations {
        adamplay_dir: Some(dir.path().to_path_buf()),
        config_dir: dir.path().join("cfg"),
        generate: true,
    });
    let key =
        RsaPrivateKey::from_pkcs1_der(&pem_block(&id.private_key).expect("CdmInit selected no identity")).unwrap();
    std::mem::forget(dir); // the files are only read at selection; the directory goes with the process
    (key, prev)
}

fn pssh(key_id: &[u8]) -> String {
    use base64::Engine;
    let hdr = pb::WidevineCencHeader {
        key_id: vec![key_id.to_vec()],
        provider: Some("apple".into()),
        ..Default::default()
    };
    let mut v = vec![0u8; 32];
    v.extend(hdr.encode_to_vec());
    base64::engine::general_purpose::STANDARD.encode(v)
}

fn license_for(device: &RsaPrivateKey, request: &[u8], content: &[u8]) -> Vec<u8> {
    server_response(
        device,
        request,
        &[ContainerIn {
            id: "kid",
            key_type: crate::wv::KEY_TYPE_CONTENT,
            key: content.to_vec(),
        }],
        true,
        |_| {},
    )
}

#[test]
fn a_bad_init_is_an_error() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (_key, _restore) = use_generated_identity();
    let k = WvKey::default();
    let ctx = Context::background();
    assert!(
        k.get_key(&ctx, "http://unused", "%%%not base64", &[]).is_err(),
        "an undecodable PSSH"
    );
    use base64::Engine;
    let tiny = base64::engine::general_purpose::STANDARD.encode(b"tiny");
    assert!(
        k.get_key(&ctx, "http://unused", &tiny, &[]).is_err(),
        "a PSSH that is too short"
    );
}

#[test]
fn the_hooks_are_used_and_the_content_key_comes_back() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (device, _restore) = use_generated_identity();
    let content = b"0123456789ABCDEF".to_vec();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let (s1, s2) = (sent.clone(), sent.clone());
    let device2 = device.clone();
    let c2 = content.clone();
    let before: BeforeRequest = Arc::new(move |_, url, body| {
        assert_eq!(url, "https://license.example/acquire");
        *s1.lock().unwrap() = body.to_vec();
        Ok(LicenseResponse::default())
    });
    let k = WvKey {
        http: None,
        before_request: Some(before),
        after_request: Some(Arc::new(move |_| {
            Ok((
                license_for(&device2, &s2.lock().unwrap(), &c2),
                b"iv-from-server!!".to_vec(),
            ))
        })),
    };
    let r = k
        .get_key(
            &Context::background(),
            "https://license.example/acquire",
            &pssh(b"0123456789abcdef"),
            &[],
        )
        .unwrap();
    assert_eq!(
        (r.key.as_slice(), r.command.as_str(), r.iv.as_slice()),
        (
            &content[..],
            "30313233343536373839414243444546",
            &b"iv-from-server!!"[..]
        )
    );
}

struct LicenseServer {
    device: RsaPrivateKey,
    content: Vec<u8>,
    status: u16,
    garbage: bool,
    posts: Mutex<Vec<(String, usize)>>,
}

impl HttpGet for LicenseServer {
    fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
        Err(anyhow!("a licence server is only posted to"))
    }
}

impl HttpClient for LicenseServer {
    fn post(&self, _: &Context, url: &str, _: &[(&str, &str)], body: &[u8]) -> Result<HttpResponse> {
        self.posts.lock().unwrap().push((url.to_owned(), body.len()));
        let out = if self.garbage {
            b"nope".to_vec()
        } else {
            license_for(&self.device, body, &self.content)
        };
        Ok(HttpResponse {
            status: self.status,
            body: Box::new(Cursor::new(out)),
        })
    }
}

#[test]
fn without_hooks_the_request_is_posted_and_the_zero_iv_is_used() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (device, _restore) = use_generated_identity();
    let server = Arc::new(LicenseServer {
        device,
        content: b"FEDCBA9876543210".to_vec(),
        status: 200,
        garbage: false,
        posts: Mutex::new(Vec::new()),
    });
    let k = WvKey {
        http: Some(server.clone()),
        ..Default::default()
    };
    let r = k
        .get_key(
            &Context::background(),
            "https://license.example/x",
            &pssh(b"0123456789abcdef"),
            &[],
        )
        .unwrap();
    assert_eq!(
        (r.key.as_slice(), r.iv.as_slice()),
        (&b"FEDCBA9876543210"[..], &[0u8; 16][..])
    );
    let posts = server.posts.lock().unwrap();
    assert!(
        posts.len() == 1 && posts[0].0 == "https://license.example/x" && posts[0].1 > 0,
        "{posts:?}"
    );
}

#[test]
fn server_and_hook_failures_propagate() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (device, _restore) = use_generated_identity();
    let ctx = Context::background();
    let p = pssh(b"0123456789abcdef");
    // A licence server that answers garbage.
    let bad = Arc::new(LicenseServer {
        device: device.clone(),
        content: vec![],
        status: 200,
        garbage: true,
        posts: Mutex::new(Vec::new()),
    });
    assert!(
        WvKey {
            http: Some(bad),
            ..Default::default()
        }
        .get_key(&ctx, "https://l", &p, &[])
        .is_err()
    );
    // A request hook that fails.
    let before: BeforeRequest = Arc::new(|_, _, _| Err(anyhow!("network down")));
    assert!(
        WvKey {
            before_request: Some(before),
            ..Default::default()
        }
        .get_key(&ctx, "https://l", &p, &[])
        .is_err()
    );
    // A response hook that fails.
    let ok_before: BeforeRequest = Arc::new(|_, _, _| Ok(LicenseResponse::default()));
    let k = WvKey {
        before_request: Some(ok_before),
        after_request: Some(Arc::new(|_| Err(anyhow!("refused")))),
        ..Default::default()
    };
    assert_eq!(
        k.get_key(&ctx, "https://l", &p, &[]).unwrap_err().to_string(),
        "refused"
    );
}
