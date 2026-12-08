//! Ports of the Go `handlers_identity_test.go`: the device identity routes against a DRM manager with a stub backend.

use std::path::PathBuf;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bad_apple_drm::events::DrmEvent;
use bad_apple_drm::state::{AuthState, DrmSnapshot, DrmState};
use base64::Engine as _;
use serde_json::{Value, json};

use crate::app::{App, Response, test_request};
use crate::engine::Engine;
use crate::handlers::identity::IdentityApi;
use crate::testutil::drm_manager_with_events;

const TOKEN_HEADER: &str = "x-adam-identity-token";

struct Rig {
    e: Arc<Engine>,
    app: App,
    base: PathBuf,
    tx: SyncSender<DrmEvent>,
    profile_env: Arc<Mutex<String>>,
    _dir: tempfile::TempDir,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().join("files");
    std::fs::create_dir_all(&base).expect("mkdir");
    let (dm, tx) = drm_manager_with_events(&base);
    let profile_env = Arc::new(Mutex::new(String::new()));
    let mut e = Engine::bare(20025);
    e.dm = Some(dm);
    let pe = profile_env.clone();
    e.identity = IdentityApi::with_env(move || pe.lock().expect("lock").clone());
    let e = Arc::new(e);
    let mut app = App::new(e.port);
    super::identity::register(&e, &mut app.mux);
    Rig {
        e,
        app,
        base,
        tx,
        profile_env,
        _dir: dir,
    }
}

impl Rig {
    fn put(&self, name: &str, content: &str) {
        std::fs::write(self.base.join(name), content).expect("write");
    }

    fn set_auth(&self, a: AuthState) {
        self.tx
            .send(DrmEvent {
                snapshot: DrmSnapshot {
                    state: DrmState {
                        authentication: a,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                intentional: false,
            })
            .expect("send");
        let dm = self.e.dm.as_ref().expect("dm");
        let deadline = Instant::now() + Duration::from_secs(2);
        while dm.status().state.authentication != a {
            assert!(Instant::now() < deadline, "the state did not change");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn call(&self, method: &str, path: &str, token: &str, body: &[u8]) -> Response {
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.body = body.to_vec();
        if !token.is_empty() {
            r.headers.push((TOKEN_HEADER.into(), token.into()));
        }
        self.app.handle(r)
    }

    fn post(&self, route: &str, token: &str, body: &Value) -> Response {
        self.call(
            "POST",
            &format!("/api/v1/drm/identity/{route}"),
            token,
            body.to_string().as_bytes(),
        )
    }

    fn state(&self) -> (Value, String) {
        let r = self.call("GET", "/api/v1/drm/identity", "", b"");
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(r.bytes()));
        let raw = String::from_utf8_lossy(r.bytes()).into_owned();
        (serde_json::from_str(&raw).expect("json"), raw)
    }
}

fn json_of(r: &Response) -> Value {
    serde_json::from_slice(r.bytes()).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(r.bytes())))
}

#[test]
fn the_state_route_hides_secrets_and_issues_a_token() {
    let r = rig();
    r.put("device-id", "0123456789abcdef\n");
    r.put("adi.pb", "SECRET-RECORD");
    let (st, raw) = r.state();
    assert!(!st["token"].as_str().unwrap_or("").is_empty());
    assert_eq!(st["locked"], false);
    assert_eq!(
        (st["maxSaved"].clone(), st["minPassphrase"].clone()),
        (json!(10), json!(10))
    );
    assert!(st["presets"].as_array().map_or(0, Vec::len) >= 6);
    assert_eq!(st["presets"][0]["profile"], "samsung-s9");
    assert_eq!(
        (st["active"]["registered"].clone(), st["active"]["profile"].clone()),
        (json!(true), json!("samsung-s9"))
    );
    assert!(st["saved"].is_array());
    for secret in ["0123456789abcdef", "SECRET-RECORD", "adi.pb"] {
        assert!(!raw.contains(secret), "the state response leaks {secret:?}: {raw}");
    }
    let resp = r.call("GET", "/api/v1/drm/identity", "", b"");
    assert_eq!(
        resp.get("Cache-Control"),
        Some("no-store"),
        "the state carries a token and must not be cached"
    );
}

#[test]
fn changes_need_the_token() {
    let r = rig();
    let (st, _) = r.state();
    let body = json!({"kind": "preset", "value": "pixel-8"});
    let huge = "a".repeat(500);
    for (name, tok) in [
        ("none", ""),
        ("wrong", "deadbeefdeadbeefdeadbeefdeadbeef"),
        ("huge", huge.as_str()),
    ] {
        for route in ["apply", "save", "delete", "export", "import"] {
            assert_eq!(r.post(route, tok, &body).status, 403, "{name} token on {route}");
        }
    }
    let ok = r.post("apply", st["token"].as_str().expect("token"), &body);
    assert_eq!(ok.status, 200, "{}", String::from_utf8_lossy(ok.bytes()));
}

#[test]
fn applying_a_preset_wipes_the_old_identity() {
    let r = rig();
    r.put("device-id", "aaaaaaaaaaaaaaaa\n");
    r.put("adi.pb", "x");
    r.put("MUSIC_TOKEN", "x");
    let (st, _) = r.state();
    let resp = r.post(
        "apply",
        st["token"].as_str().expect("token"),
        &json!({"kind": "preset", "value": "oneplus-11"}),
    );
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
    let after = json_of(&resp);
    assert_eq!(after["active"]["profile"], "oneplus-11");
    assert!(after["active"].get("registered").is_none(), "{after}");
    for n in ["adi.pb", "device-id", "MUSIC_TOKEN"] {
        assert!(!r.base.join(n).exists(), "{n} survived");
    }
}

#[test]
fn applying_is_refused_while_signed_in() {
    let r = rig();
    r.put("device-id", "aaaaaaaaaaaaaaaa\n");
    r.set_auth(AuthState::SignedIn);
    let (st, _) = r.state();
    assert_eq!(st["locked"], true);
    assert!(st["lockReason"].as_str().unwrap_or("").contains("Sign out"));
    let tok = st["token"].as_str().expect("token");
    let resp = r.post("apply", tok, &json!({"kind": "preset", "value": "pixel-8"}));
    assert_eq!(resp.status, 409, "{}", String::from_utf8_lossy(resp.bytes()));
    assert!(
        r.base.join("device-id").exists(),
        "a refused apply must not touch the identity"
    );
    // Saving is allowed while signed in (the copy is checked for consistency).
    let resp = r.post("save", tok, &json!({"label": "While signed in"}));
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
    r.set_auth(AuthState::SignedOut);
    let (st, _) = r.state();
    assert_eq!(st["locked"], false, "signing out must unlock it");
}

#[test]
fn applying_validates_the_target() {
    let r = rig();
    let (st, _) = r.state();
    let tok = st["token"].as_str().expect("token").to_owned();
    let bad: Vec<Vec<u8>> = vec![
        json!({"kind": "preset", "value": "Google Pixel 9"})
            .to_string()
            .into_bytes(),
        json!({"kind": "preset", "value": "../x"}).to_string().into_bytes(),
        json!({"kind": "preset", "value": ""}).to_string().into_bytes(),
        json!({"kind": "other", "value": "pixel-8"}).to_string().into_bytes(),
        json!({"kind": "saved", "value": "0000000000000000"})
            .to_string()
            .into_bytes(),
        json!({"kind": "saved", "value": "../../etc"}).to_string().into_bytes(),
        json!({"kind": "preset", "value": "pixel-8", "extra": 1})
            .to_string()
            .into_bytes(),
        br#"{"kind":"preset","value":"pixel-8"} {}"#.to_vec(),
        b"not json".to_vec(),
    ];
    for (i, b) in bad.iter().enumerate() {
        let resp = r.call("POST", "/api/v1/drm/identity/apply", &tok, b);
        assert!(
            (400..500).contains(&resp.status),
            "case {i}: {} {}",
            resp.status,
            String::from_utf8_lossy(resp.bytes())
        );
    }
    *r.profile_env.lock().expect("lock") = "pixel-8".into();
    let resp = r.post("apply", &tok, &json!({"kind": "preset", "value": "xiaomi-13"}));
    assert_eq!(resp.status, 409, "with the environment variable set");
}

#[test]
fn save_apply_and_restore_flow() {
    let r = rig();
    r.put("device-id", "aaaaaaaaaaaaaaaa\n");
    r.put("adi.pb", "records");
    r.put("device-profile", "pixel-8\n");
    let (st, _) = r.state();
    let tok = st["token"].as_str().expect("token").to_owned();
    // Switching away with "save current as" keeps the old identity.
    let resp = r.post(
        "apply",
        &tok,
        &json!({"kind": "preset", "value": "xiaomi-13", "saveCurrentAs": "Old Pixel"}),
    );
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
    let after = json_of(&resp);
    assert_eq!(after["saved"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        (after["saved"][0]["label"].clone(), after["active"]["profile"].clone()),
        (json!("Old Pixel"), json!("xiaomi-13"))
    );
    // And it can be restored with its records.
    let id = after["saved"][0]["id"].as_str().expect("id").to_owned();
    let resp = r.post("apply", &tok, &json!({"kind": "saved", "value": id}));
    assert_eq!(resp.status, 200, "restore: {}", String::from_utf8_lossy(resp.bytes()));
    let after = json_of(&resp);
    assert_eq!(after["active"]["profile"], "pixel-8");
    assert_eq!(after["active"]["registered"], true);
    assert_eq!(after["active"]["savedAs"], id.as_str());
    assert_eq!(std::fs::read_to_string(r.base.join("adi.pb")).expect("read"), "records");
    // Deleting needs a valid id and removes only that identity.
    assert_eq!(r.post("delete", &tok, &json!({"id": "../x"})).status, 404);
    let resp = r.post("delete", &tok, &json!({"id": id}));
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
    assert_eq!(json_of(&resp)["saved"], json!([]));
}

#[test]
fn saving_rejects_bad_labels() {
    let r = rig();
    r.put("device-id", "aaaaaaaaaaaaaaaa\n");
    let (st, _) = r.state();
    let tok = st["token"].as_str().expect("token");
    for label in ["", "<script>", "a\u{202e}b", &"a".repeat(41), "x/y"] {
        assert_eq!(
            r.post("save", tok, &json!({"label": label})).status,
            400,
            "label {label:?}"
        );
    }
}

#[test]
fn export_and_import_over_http() {
    let r = rig();
    r.put("device-id", "aaaaaaaaaaaaaaaa\n");
    r.put("adi.pb", "records");
    let (st, _) = r.state();
    let tok = st["token"].as_str().expect("token").to_owned();
    let pass = "a long enough passphrase";
    let resp = r.post(
        "export",
        &tok,
        &json!({"source": "active", "label": "Mine", "passphrase": pass}),
    );
    assert_eq!((resp.status, resp.get("Content-Type")), (200, Some("application/zip")));
    assert!(resp.bytes().starts_with(b"PK"));
    let data = resp.bytes().to_vec();
    assert_eq!(
        r.post(
            "export",
            &tok,
            &json!({"source": "active", "label": "Mine", "passphrase": "short"})
        )
        .status,
        400,
        "a short passphrase"
    );
    let b64 = |d: &[u8]| base64::engine::general_purpose::STANDARD.encode(d);
    let imp = |rig: &Rig, tok: &str, pass: &str, d: &[u8]| {
        rig.post("import", tok, &json!({"passphrase": pass, "data": b64(d)}))
    };
    let resp = imp(&r, &tok, "wrong passphrase!!", &data);
    assert_eq!(resp.status, 400);
    assert!(String::from_utf8_lossy(resp.bytes()).contains("not a valid identity export"));
    let mut junk = b"junk".to_vec();
    junk.extend_from_slice(&data);
    assert_eq!(imp(&r, &tok, pass, &junk).status, 400, "junk in front");
    assert_eq!(
        r.post("import", &tok, &json!({"passphrase": pass, "data": "!!!not base64"}))
            .status,
        400,
        "bad base64"
    );
    let oversize = vec![b'a'; bad_apple_drm::strictzip::MAX_BUNDLE_BYTES + 10];
    assert_eq!(imp(&r, &tok, pass, &oversize).status, 400, "oversize");

    // A clean import works and does not write the active identity.
    let r2 = rig();
    let (st2, _) = r2.state();
    let tok2 = st2["token"].as_str().expect("token").to_owned();
    let resp = imp(&r2, &tok2, pass, &data);
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
    let after = json_of(&resp);
    assert_eq!(after["saved"].as_array().map(Vec::len), Some(1));
    assert_eq!(after["saved"][0]["label"], "Mine");
    assert!(
        !r2.base.join("device-id").exists(),
        "an import must not write the active identity"
    );
    for _ in 0..5 {
        imp(&r2, &tok2, "wrong passphrase!!", &data);
    }
    assert_eq!(
        imp(&r2, &tok2, pass, &data).status,
        429,
        "repeated failures must be throttled"
    );
}

#[test]
fn identity_routes_answer_503_without_drm() {
    let e = Arc::new(Engine::bare(20025));
    let mut app = App::new(e.port);
    super::identity::register(&e, &mut app.mux);
    for (m, p) in [("GET", "/api/v1/drm/identity"), ("POST", "/api/v1/drm/identity/apply")] {
        let mut r = test_request(m, p, "127.0.0.1:20025");
        r.body = b"{}".to_vec();
        assert_eq!(app.handle(r).status, 503, "{m} {p}");
    }
}

#[test]
fn the_token_rotates_but_the_last_one_still_works() {
    let a = IdentityApi::default();
    let first = a.token();
    assert!(
        !first.is_empty() && a.valid(&first) && !a.valid("") && !a.valid("x"),
        "token basics"
    );
    a.age_by(Duration::from_secs(20 * 60));
    let second = a.token();
    assert!(
        second != first && a.valid(&second) && a.valid(&first),
        "the previous one still works for one more period"
    );
    a.age_by(Duration::from_secs(20 * 60));
    a.token();
    assert!(!a.valid(&first), "a token two rotations old must be refused");
}

#[cfg(unix)]
#[test]
fn failures_never_echo_internal_detail() {
    let r = rig();
    let (st, _) = r.state();
    // Make the identities folder unusable so save fails inside the store with a filesystem error.
    let root = r.base.parent().expect("parent").join("identities");
    std::fs::write(&root, "a file where a folder should be").expect("write");
    r.put("device-id", "aaaaaaaaaaaaaaaa\n");
    let resp = r.post("save", st["token"].as_str().expect("token"), &json!({"label": "X"}));
    let body = String::from_utf8_lossy(resp.bytes()).into_owned();
    assert_eq!(resp.status, 500, "{body}");
    assert!(
        !body.contains(&*root.to_string_lossy()) && !body.contains("/tmp"),
        "an internal failure must not reveal paths: {body}"
    );
}

/// The page calls these routes with fetch from music.apple.com, so the preflight must allow the token header or the browser
/// blocks every change before it is sent.
#[test]
fn the_preflight_allows_the_identity_token_header() {
    let e = Arc::new(Engine::bare(20025));
    let mut app = App::new(e.port);
    super::identity::register(&e, &mut app.mux);
    let mut r = test_request("OPTIONS", "/api/v1/drm/identity/apply", "127.0.0.1:20025");
    r.headers.push(("origin".into(), "https://music.apple.com".into()));
    r.headers.push(("access-control-request-method".into(), "POST".into()));
    r.headers.push((
        "access-control-request-headers".into(),
        "content-type, x-adam-identity-token".into(),
    ));
    let resp = app.handle(r);
    assert_eq!(resp.status, 204);
    assert!(
        resp.get("Access-Control-Allow-Headers")
            .unwrap_or("")
            .to_lowercase()
            .contains(TOKEN_HEADER)
    );
}
