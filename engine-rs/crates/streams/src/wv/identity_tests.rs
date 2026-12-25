//! `identity_test.go` and `cdm_error_paths_test.go`, with the directories passed in (`Locations`) instead of set through
//! the environment.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use prost::Message;
use rsa::pkcs1::{DecodeRsaPrivateKey, EncodeRsaPublicKey};

use super::identity::*;
use super::pb;
use super::rsa_ops::pem_block;

fn serial() -> std::sync::MutexGuard<'static, ()> {
    TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// One valid RSA key for the whole run (generation is slow).
fn test_key() -> &'static Identity {
    static K: OnceLock<Identity> = OnceLock::new();
    K.get_or_init(|| generate_identity().unwrap())
}

fn loc(dir: &Path, generate: bool) -> Locations {
    Locations {
        adamplay_dir: Some(dir.to_path_buf()),
        config_dir: dir.join("cfg"),
        generate,
    }
}

fn write_id(dir: &Path, key: &str, cid: &[u8]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("device_private_key"), key).unwrap();
    fs::write(dir.join("device_client_id_blob"), cid).unwrap();
}

#[test]
fn the_configured_identity_is_preferred_to_the_built_in_one() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let l = loc(d.path(), false);
    assert!(
        init_constants_in(&l).private_key.len() > 100,
        "an empty directory gives the built-in fallback"
    );
    write_id(d.path(), &test_key().private_key, &[1, 2]);
    let id = init_constants_in(&l);
    assert_eq!(
        (id.private_key.as_str(), id.client_id.len()),
        (test_key().private_key.as_str(), 2)
    );
    assert_eq!(default_identity(), id);
}

#[test]
fn a_generated_identity_is_a_valid_key_and_a_well_formed_client_id() {
    let id = generate_identity().unwrap();
    let der = pem_block(&id.private_key).unwrap();
    assert!(id.private_key.contains("RSA PRIVATE KEY"));
    let key = rsa::PrivateKey::from_pkcs1_der(&der).unwrap();
    assert_eq!(rsa::traits::PublicKeyParts::n(&key).bit_width(), 2048);
    let cid = pb::ClientIdentification::decode(id.client_id.as_slice()).unwrap();
    assert_eq!(
        cid.r#type,
        Some(pb::client_identification::TokenType::DeviceCertificate as i32)
    );
    let cert = cid.token.unwrap().device_certificate.unwrap();
    assert_eq!(
        cert.r#type,
        Some(pb::device_certificate::CertificateType::UserDevice as i32)
    );
    assert_eq!(
        cert.public_key.unwrap(),
        key.to_public_key().to_pkcs1_der().unwrap().as_bytes(),
        "the certificate holds the generated key"
    );
    let names: Vec<&str> = cid.client_info.iter().filter_map(|kv| kv.name.as_deref()).collect();
    for want in [
        "company_name",
        "model_name",
        "architecture_name",
        "device_name",
        "product_name",
        "build_info",
        "widevine_cdm_version",
    ] {
        assert!(names.contains(&want), "ClientInfo missing {want}");
    }
}

#[test]
fn two_generated_identities_differ() {
    assert_ne!(
        generate_identity().unwrap().private_key,
        generate_identity().unwrap().private_key
    );
}

#[test]
fn the_first_run_generates_and_persists_when_asked_and_the_second_loads_it() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let l = loc(d.path(), true);
    let first = init_constants_in(&l);
    let key = fs::read_to_string(d.path().join("device_private_key")).unwrap();
    let cid = fs::read(d.path().join("device_client_id_blob")).unwrap();
    assert!(key.contains("RSA PRIVATE KEY") && cid.len() >= 32);
    assert_eq!(
        (first.private_key.as_str(), first.client_id.as_slice()),
        (key.as_str(), cid.as_slice())
    );
    set_default_identity(Identity::default());
    let second = init_constants_in(&loc(d.path(), false));
    assert_eq!(second, first, "a second call loads what the first wrote");
    assert_eq!(default_identity(), first);
}

#[test]
fn a_legacy_identity_is_migrated_and_nothing_is_generated_unasked() {
    let _g = serial();
    let root = tempfile::tempdir().unwrap();
    let cfg = root.path().join("adam");
    let l = Locations {
        adamplay_dir: None,
        config_dir: cfg.clone(),
        generate: false,
    };
    write_id(
        &root.path().join("musickit-sdk-linux").join("widevine"),
        &test_key().private_key,
        &[9, 9, 9],
    );
    let id = init_constants_in(&l);
    assert_eq!(
        (id.private_key.as_str(), id.client_id.len()),
        (test_key().private_key.as_str(), 3)
    );
    let copied = read_identity(&l.identity_dir()).expect("copied into the identity dir");
    assert_eq!(copied, id);

    // With nothing anywhere, the built-in default is used and nothing is written.
    let empty = Locations {
        adamplay_dir: None,
        config_dir: root.path().join("empty").join("adam"),
        generate: false,
    };
    let id = init_constants_in(&empty);
    assert!(id.private_key != test_key().private_key && id.private_key.len() > 100);
    assert!(
        read_identity(&empty.identity_dir()).is_none(),
        "an identity must not be generated unless enabled"
    );
}

#[test]
fn an_explicit_directory_is_never_second_guessed() {
    let _g = serial();
    let root = tempfile::tempdir().unwrap();
    write_id(&root.path().join("cfg").join("widevine"), &test_key().private_key, &[9]);
    let l = Locations {
        adamplay_dir: Some(root.path().join("mine")),
        config_dir: root.path().join("cfg"),
        generate: false,
    };
    let id = init_constants_in(&l);
    assert_ne!(
        id.private_key,
        test_key().private_key,
        "the legacy identity is ignored when the directory is given"
    );
}

#[test]
fn concurrent_callers_agree_on_the_stored_identity() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let l = loc(d.path(), true);
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let l = l.clone();
            std::thread::spawn(move || init_constants_in(&l))
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let stored = read_identity(d.path()).expect("an identity was stored");
    assert_eq!(
        stored,
        default_identity(),
        "the stored identity matches the one in use: callers did not race"
    );
}

#[test]
fn a_corrupt_identity_falls_through_to_the_next_source() {
    let _g = serial();
    let root = tempfile::tempdir().unwrap();
    let cfg = root.path().join("adam");
    let l = Locations {
        adamplay_dir: None,
        config_dir: cfg.clone(),
        generate: false,
    };
    let live = cfg.join("adamplay");
    write_id(&live, "-----BEGIN RSA PRIVATE KEY-----\nMIIE", &[1, 2, 3]);
    write_id(
        &root.path().join("musickit-sdk-linux").join("widevine"),
        &test_key().private_key,
        &[4, 5],
    );
    let id = init_constants_in(&l);
    assert_eq!(
        (id.private_key.as_str(), id.client_id.len()),
        (test_key().private_key.as_str(), 2)
    );
    assert_eq!(
        read_identity(&live).unwrap().private_key,
        test_key().private_key,
        "the good identity replaces the corrupt one"
    );
}

#[test]
fn valid_key_accepts_only_parseable_rsa_keys() {
    assert!(valid_key(&test_key().private_key));
    for bad in [
        "",
        "KEY",
        "-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----",
    ] {
        assert!(!valid_key(bad), "{bad:?}");
    }
}

#[test]
fn files_are_replaced_atomically_with_the_right_mode_and_no_temp_left() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("k");
    write_file_atomic(&p, b"one").unwrap();
    write_file_atomic(&p, b"two").unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"two");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "no temp files left behind");
    assert!(write_file_atomic(&d.path().join("missing").join("k"), b"").is_err());
}

#[test]
fn a_failed_rename_leaves_no_temp_file() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    fs::create_dir_all(target.join("occupied")).unwrap();
    assert!(
        write_file_atomic(&target, b"data").is_err(),
        "renaming over a non-empty directory must fail"
    );
    for e in fs::read_dir(d.path()).unwrap() {
        assert_eq!(e.unwrap().file_name(), "target", "a leftover file after a failed write");
    }
}

#[test]
fn persisting_reports_each_failing_step() {
    let root = tempfile::tempdir().unwrap();
    let blocker = root.path().join("file");
    fs::write(&blocker, "x").unwrap();
    assert!(
        persist_identity(&blocker.join("sub"), "key", b"cid").is_err(),
        "a directory that cannot be created"
    );

    // The client id is written first: a directory where its file should be stops there, before any key exists.
    let d1 = root.path().join("d1");
    fs::create_dir_all(d1.join("device_client_id_blob").join("keep")).unwrap();
    assert!(persist_identity(&d1, "key", b"cid").is_err());
    assert!(
        !d1.join("device_private_key").exists(),
        "no key when the client id could not be written"
    );

    let d2 = root.path().join("d2");
    fs::create_dir_all(d2.join("device_private_key").join("keep")).unwrap();
    assert!(persist_identity(&d2, "key", b"cid").is_err());
    assert!(
        read_identity(&d2).is_none(),
        "a half-written identity does not count as present"
    );

    let d3 = root.path().join("d3");
    persist_identity(&d3, "key", b"cid").unwrap();
    #[cfg(unix)]
    for f in ["device_private_key", "device_client_id_blob"] {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(d3.join(f)).unwrap().permissions().mode() & 0o777,
            0o600,
            "{f}"
        );
    }
}

#[test]
fn the_embedded_default_is_a_valid_identity() {
    let id = load_embedded();
    assert!(valid_key(&id.private_key));
    let cid = pb::ClientIdentification::decode(id.client_id.as_slice()).unwrap();
    assert!(cid.r#type.is_some());
}
