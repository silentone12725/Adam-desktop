//! `handlers_identity.go`: the device identity routes. They only change anything while the account is signed out (the manager
//! enforces it), and every change needs the short-lived token that the state route hands out, so a request that was not made
//! by this page's own code cannot switch or delete an identity blind. The API never returns an Android ID or an Apple record,
//! and never logs a label, a passphrase or file content.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bad_apple_drm::bundle::MIN_PASSPHRASE_RUNES;
use bad_apple_drm::identity::{
    IdentityError, IdentityInfo, IdentityStore, MAX_SAVED_IDENTITIES, preset_info, preset_names,
};
use bad_apple_drm::strictzip::MAX_BUNDLE_BYTES;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

const IDENTITY_TOKEN_HEADER: &str = "x-adam-identity-token";
const IDENTITY_TOKEN_TTL: Duration = Duration::from_secs(10 * 60);
/// Base64 of the largest bundle plus a passphrase.
const MAX_IDENTITY_BODY: usize = 400 << 10;

#[derive(Default)]
struct Inner {
    store: Option<Arc<IdentityStore>>,
    base_dir: std::path::PathBuf,
    tok: String,
    prev: String,
    issued: Option<Instant>,
}

/// Reads `ADAM_DEVICE_PROFILE`.
type EnvFn = Arc<dyn Fn() -> String + Send + Sync>;

/// `identityAPI`: the store (created on first use) and the change token.
#[derive(Default)]
pub struct IdentityApi {
    inner: Mutex<Inner>,
    /// Where the device-profile variable comes from; the process environment when `None`.
    env: Option<EnvFn>,
}

impl IdentityApi {
    /// A store that reads the device-profile variable through `env` (tests set it without touching the process).
    pub fn with_env(env: impl Fn() -> String + Send + Sync + 'static) -> IdentityApi {
        IdentityApi {
            env: Some(Arc::new(env)),
            ..Default::default()
        }
    }

    fn store_for(&self, base_dir: &std::path::Path) -> Arc<IdentityStore> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.store.is_none() || g.base_dir != base_dir {
            g.store = Some(Arc::new(match &self.env {
                Some(env) => {
                    let env = env.clone();
                    IdentityStore::with_env(base_dir, move || env())
                }
                None => IdentityStore::new(base_dir),
            }));
            g.base_dir = base_dir.to_owned();
        }
        g.store.clone().expect("just set")
    }

    /// The current token, issuing a new one when the old is past its time. The previous one stays valid for one more period
    /// so a page that fetched just before a rotation still works.
    pub fn token(&self) -> String {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.tok.is_empty() || g.issued.is_none_or(|t| t.elapsed() > IDENTITY_TOKEN_TTL) {
            let mut b = [0u8; 16];
            if getrandom::fill(&mut b).is_err() {
                return String::new();
            }
            g.prev = std::mem::take(&mut g.tok);
            g.tok = b.iter().map(|x| format!("{x:02x}")).collect();
            g.issued = Some(Instant::now());
        }
        g.tok.clone()
    }

    /// Whether `t` is the current token or the one before it.
    pub fn valid(&self, t: &str) -> bool {
        if t.is_empty() || t.len() > 64 {
            return false;
        }
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // A token nobody has renewed is not left valid for ever: both the current and the previous one lapse two periods
        // after the last issue, whether or not anyone has asked for a new one since.
        if g.issued.is_none_or(|t| t.elapsed() > 2 * IDENTITY_TOKEN_TTL) {
            return false;
        }
        let eq = |a: &str, b: &str| {
            a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
        };
        (!g.tok.is_empty() && eq(t, &g.tok)) || (!g.prev.is_empty() && eq(t, &g.prev))
    }

    /// Test seam: moves the issue time back.
    #[cfg(test)]
    pub fn age_by(&self, d: Duration) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.issued = g.issued.and_then(|t| t.checked_sub(d));
    }
}

/// `registerIdentityRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    type Route = fn(&Arc<Engine>, &Request) -> Response;
    let routes: [(&str, Route); 6] = [
        ("GET /api/v1/drm/identity", state_route),
        ("POST /api/v1/drm/identity/apply", apply),
        ("POST /api/v1/drm/identity/save", save),
        ("POST /api/v1/drm/identity/delete", delete),
        ("POST /api/v1/drm/identity/export", export),
        ("POST /api/v1/drm/identity/import", import),
    ];
    for (pattern, f) in routes {
        let e = e.clone();
        mux.handle(pattern, Arc::new(move |r| f(&e, &r)));
    }
}

#[derive(Serialize)]
struct State {
    active: IdentityInfo,
    presets: Option<Vec<IdentityInfo>>,
    saved: Vec<IdentityInfo>,
    locked: bool,
    #[serde(rename = "lockReason", skip_serializing_if = "String::is_empty")]
    lock_reason: String,
    #[serde(rename = "maxSaved")]
    max_saved: usize,
    #[serde(rename = "minPassphrase")]
    min_passphrase: usize,
    token: String,
}

/// `identityGate`: the store, or a 503 when this build has no DRM layer.
#[allow(clippy::result_large_err)]
fn gate(e: &Engine) -> Result<Arc<IdentityStore>, Response> {
    match &e.dm {
        None => Err(Response::error(503, "DRM backend not available")),
        Some(dm) => Ok(e.identity.store_for(dm.base_dir())),
    }
}

/// `identityMutation`: the origin-independent part of a change: the token.
#[allow(clippy::result_large_err)]
fn mutation(e: &Engine, r: &Request) -> Result<(), Response> {
    if e.identity.valid(r.header(IDENTITY_TOKEN_HEADER).unwrap_or("")) {
        Ok(())
    } else {
        Err(Response::error(
            403,
            "identity change token missing or expired; reload the settings",
        ))
    }
}

fn state_route(e: &Arc<Engine>, _: &Request) -> Response {
    let store = match gate(e) {
        Ok(s) => s,
        Err(r) => return r,
    };
    state(e, &store)
}

fn state(e: &Engine, store: &IdentityStore) -> Response {
    let presets: Vec<IdentityInfo> = preset_names().iter().filter_map(|n| preset_info(n)).collect();
    let mut st = State {
        active: store.active(),
        presets: if presets.is_empty() { None } else { Some(presets) },
        saved: store.list(),
        locked: false,
        lock_reason: String::new(),
        max_saved: MAX_SAVED_IDENTITIES,
        min_passphrase: MIN_PASSPHRASE_RUNES,
        token: e.identity.token(),
    };
    if e.dm.as_ref().is_some_and(|dm| dm.identity_locked().is_err()) {
        st.locked = true;
        st.lock_reason = "Sign out to change the device identity.".into();
    }
    Response::json(200, &st).header("Cache-Control", "no-store")
}

/// `identityFailure`: maps an error to a status and a message that is safe to show.
fn failure(err: &anyhow::Error) -> Response {
    let known = err.chain().find_map(|c| c.downcast_ref::<IdentityError>());
    let status = match known {
        Some(IdentityError::Locked | IdentityError::Env | IdentityError::Changed) => 409,
        Some(IdentityError::NotFound) => 404,
        Some(IdentityError::Throttled) => 429,
        Some(
            IdentityError::Limit
            | IdentityError::LabelUsed
            | IdentityError::Duplicate
            | IdentityError::Label
            | IdentityError::Passphrase
            | IdentityError::Bundle
            | IdentityError::Invalid,
        ) => 400,
        _ => {
            eprintln!("[identity] change failed"); // no detail: it could name a label or a path
            return Response::error(500, "the identity could not be changed");
        }
    };
    Response::error(status, &known.map_or_else(String::new, |k| k.to_string()))
}

fn fail(err: IdentityError) -> Response {
    failure(&anyhow::Error::new(err))
}

/// `decodeIdentityBody`: unknown fields and trailing data are refused.
fn decode_body<T: for<'de> Deserialize<'de> + Default>(r: &Request, limit: usize) -> Result<T, Response> {
    let bad = || Response::error(400, "invalid request");
    if r.body.len() > limit {
        return Err(bad());
    }
    serde_json::from_slice::<Option<T>>(&r.body)
        .map(Option::unwrap_or_default)
        .map_err(|_| bad())
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ApplyReq {
    /// "preset" or "saved".
    kind: String,
    value: String,
    #[serde(rename = "saveCurrentAs")]
    save_current_as: String,
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

fn apply(e: &Arc<Engine>, r: &Request) -> Response {
    let store = tri!(gate(e));
    tri!(mutation(e, r));
    let req: ApplyReq = tri!(decode_body(r, 4 << 10));
    match req.kind.as_str() {
        "preset" => {
            if preset_info(&req.value).is_none() {
                return fail(IdentityError::Invalid);
            }
            if store.active().from_env {
                return fail(IdentityError::Env);
            }
        }
        "saved" => {
            if store.get(&req.value).is_none() {
                return fail(IdentityError::NotFound);
            }
        }
        _ => return fail(IdentityError::Invalid),
    }
    let Some(dm) = &e.dm else {
        return Response::error(503, "DRM backend not available");
    };
    if let Err(err) = dm.identity_locked() {
        return fail(err);
    }
    // Save the current identity first when asked; one that is already saved needs nothing.
    if !req.save_current_as.is_empty()
        && store.active().saved_as.is_empty()
        && let Err(err) = store.save(&req.save_current_as)
        && !matches!(err, IdentityError::Duplicate)
    {
        return fail(err);
    }
    let apply_fn = || -> anyhow::Result<()> {
        if req.kind == "saved" {
            store.restore(&req.value).map_err(anyhow::Error::new)
        } else {
            store.set_preset(&req.value).map_err(anyhow::Error::new)
        }
    };
    if let Err(err) = dm.change_identity(&r.ctx, &apply_fn) {
        return failure(&err);
    }
    state(e, &store)
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct SaveReq {
    label: String,
}

fn save(e: &Arc<Engine>, r: &Request) -> Response {
    let store = tri!(gate(e));
    tri!(mutation(e, r));
    let req: SaveReq = tri!(decode_body(r, 2 << 10));
    if let Err(err) = store.save(&req.label) {
        return fail(err);
    }
    state(e, &store)
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct DeleteReq {
    id: String,
}

fn delete(e: &Arc<Engine>, r: &Request) -> Response {
    let store = tri!(gate(e));
    tri!(mutation(e, r));
    let req: DeleteReq = tri!(decode_body(r, 1 << 10));
    if let Err(err) = store.delete(&req.id) {
        return fail(err);
    }
    state(e, &store)
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ExportReq {
    /// "active" or "saved".
    source: String,
    id: String,
    /// Active only: the name stored in the file.
    label: String,
    passphrase: String,
}

fn export(e: &Arc<Engine>, r: &Request) -> Response {
    let store = tri!(gate(e));
    tri!(mutation(e, r));
    let req: ExportReq = tri!(decode_body(r, 4 << 10));
    let data = match req.source.as_str() {
        "active" => store.export_active(&req.label, &req.passphrase),
        "saved" => store.export_saved(&req.id, &req.passphrase),
        _ => Err(IdentityError::Invalid),
    };
    match data {
        Ok(d) => Response::new(200)
            .header("Content-Type", "application/zip")
            .header("Cache-Control", "no-store")
            .body(crate::app::Body::Bytes(d)),
        Err(err) => fail(err),
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ImportReq {
    passphrase: String,
    /// The file, base64.
    data: String,
}

fn import(e: &Arc<Engine>, r: &Request) -> Response {
    let store = tri!(gate(e));
    tri!(mutation(e, r));
    let req: ImportReq = tri!(decode_body(r, MAX_IDENTITY_BODY));
    // base64.StdEncoding.DecodedLen.
    if req.data.len() / 4 * 3 > MAX_BUNDLE_BYTES + 4 {
        return fail(IdentityError::Bundle);
    }
    // Go's decoder skips line breaks.
    let cleaned: Vec<u8> = req.data.bytes().filter(|b| *b != b'\r' && *b != b'\n').collect();
    let Ok(data) = base64::engine::general_purpose::STANDARD.decode(&cleaned) else {
        return fail(IdentityError::Bundle);
    };
    if data.len() > MAX_BUNDLE_BYTES {
        return fail(IdentityError::Bundle);
    }
    if let Err(err) = store.import(&data, &req.passphrase) {
        return fail(err);
    }
    state(e, &store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use crate::testutil::drm_manager;

    struct Rig {
        app: App,
        e: Arc<Engine>,
        _dir: tempfile::TempDir,
    }

    fn rig(drm: bool) -> Rig {
        // Saved identities live beside the data folder, so it must have a folder of its own to sit in.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("files")).expect("mkdir");
        let mut e = Engine::bare(20025);
        if drm {
            e.dm = Some(drm_manager(&dir.path().join("files")));
        }
        let e = Arc::new(e);
        let mut app = App::new(e.port);
        register(&e, &mut app.mux);
        Rig { app, e, _dir: dir }
    }

    fn call(rig: &Rig, method: &str, path: &str, token: Option<&str>, body: &str) -> Response {
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        if let Some(t) = token {
            r.headers.push((IDENTITY_TOKEN_HEADER.into(), t.into()));
        }
        rig.app.handle(r)
    }

    fn token_of(rig: &Rig) -> String {
        let r = call(rig, "GET", "/api/v1/drm/identity", None, "");
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        v["token"].as_str().expect("token").to_owned()
    }

    #[test]
    fn without_a_drm_layer_every_route_is_503_before_the_token_is_looked_at() {
        let r = rig(false);
        for (m, p) in [
            ("GET", "/api/v1/drm/identity"),
            ("POST", "/api/v1/drm/identity/apply"),
            ("POST", "/api/v1/drm/identity/save"),
            ("POST", "/api/v1/drm/identity/delete"),
            ("POST", "/api/v1/drm/identity/export"),
            ("POST", "/api/v1/drm/identity/import"),
        ] {
            assert_eq!(call(&r, m, p, None, "{}").status, 503, "{p}");
        }
    }

    #[test]
    fn the_state_hands_out_a_no_store_token_and_the_limits() {
        let r = rig(true);
        let resp = call(&r, "GET", "/api/v1/drm/identity", None, "");
        assert_eq!((resp.status, resp.get("Cache-Control")), (200, Some("no-store")));
        let v: serde_json::Value = serde_json::from_slice(resp.bytes()).expect("json");
        let tok = v["token"].as_str().expect("token");
        assert_eq!(tok.len(), 32);
        assert!(tok.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(v["maxSaved"], MAX_SAVED_IDENTITIES);
        assert_eq!(v["minPassphrase"], 10);
        assert_eq!(v["saved"], serde_json::json!([]));
        assert_eq!(token_of(&r), tok, "stable until it rotates");
    }

    #[test]
    fn a_change_needs_the_current_or_the_previous_token() {
        let r = rig(true);
        let msg = &b"identity change token missing or expired; reload the settings\n"[..];
        for t in [None, Some(""), Some("nope"), Some(&"a".repeat(65)[..])] {
            let resp = call(&r, "POST", "/api/v1/drm/identity/delete", t, "{}");
            assert_eq!((resp.status, resp.bytes()), (403, msg), "{t:?}");
        }
        // A delete of an id that is not there answers 404 once the token is accepted, and changes nothing.
        let del = |t: &str| {
            call(
                &r,
                "POST",
                "/api/v1/drm/identity/delete",
                Some(t),
                r#"{"id":"0123456789abcdef"}"#,
            )
            .status
        };
        let t1 = token_of(&r);
        assert_eq!(del(&t1), 404);
        // One rotation ago still works, two do not.
        r.e.identity.age_by(IDENTITY_TOKEN_TTL + Duration::from_secs(1));
        let t2 = token_of(&r);
        assert_ne!(t1, t2);
        assert_eq!(del(&t1), 404);
        r.e.identity.age_by(IDENTITY_TOKEN_TTL + Duration::from_secs(1));
        let _t3 = token_of(&r);
        assert_eq!(del(&t1), 403);
        assert_eq!(del(&t2), 404);
    }

    /// Nobody asking for a new token must not leave the old one valid for ever.
    #[test]
    fn a_token_lapses_without_a_renewal() {
        let a = IdentityApi::default();
        let tok = a.token();
        assert!(a.valid(&tok));
        a.age_by(2 * IDENTITY_TOKEN_TTL + Duration::from_secs(1));
        assert!(
            !a.valid(&tok),
            "two periods past its issue, even though no new one was requested"
        );
        assert!(!a.valid(""));
    }

    #[test]
    fn bodies_with_unknown_fields_or_trailing_data_are_refused() {
        let r = rig(true);
        let t = token_of(&r);
        for b in [
            "nope",
            r#"{"label":"a","x":1}"#,
            r#"{"label":"a"} {}"#,
            &format!("{{\"label\":\"{}\"}}", "x".repeat(3000)),
        ] {
            let resp = call(&r, "POST", "/api/v1/drm/identity/save", Some(&t), b);
            assert_eq!((resp.status, resp.bytes()), (400, &b"invalid request\n"[..]), "{b:.30}");
        }
    }

    #[test]
    fn errors_have_the_status_and_exact_text_go_gives() {
        let r = rig(true);
        let t = token_of(&r);
        let post = |p: &str, b: &str| call(&r, "POST", p, Some(&t), b);
        let resp = post(
            "/api/v1/drm/identity/export",
            r#"{"source":"active","label":"Mine","passphrase":"short"}"#,
        );
        assert_eq!(
            (resp.status, resp.bytes()),
            (400, &b"the passphrase must have at least 10 characters\n"[..])
        );
        let resp = post(
            "/api/v1/drm/identity/export",
            r#"{"source":"nope","passphrase":"long enough here"}"#,
        );
        assert_eq!((resp.status, resp.bytes()), (400, &b"invalid device identity\n"[..]));
        let resp = post("/api/v1/drm/identity/delete", r#"{"id":"0123456789abcdef"}"#);
        assert_eq!(resp.status, 404);
        let resp = post("/api/v1/drm/identity/save", r#"{"label":"bad/label"}"#);
        assert_eq!(resp.status, 400);
        assert!(String::from_utf8_lossy(resp.bytes()).starts_with("invalid label: 1 to 40 letters"));
        let resp = post("/api/v1/drm/identity/apply", r#"{"kind":"preset","value":"no-such"}"#);
        assert_eq!((resp.status, resp.bytes()), (400, &b"invalid device identity\n"[..]));
        let resp = post("/api/v1/drm/identity/apply", r#"{"kind":"weird"}"#);
        assert_eq!(resp.status, 400);
        let resp = post(
            "/api/v1/drm/identity/import",
            r#"{"passphrase":"x","data":"not base64!"}"#,
        );
        assert_eq!(
            (resp.status, resp.bytes()),
            (
                400,
                &b"this file is not a valid identity export, or the passphrase is wrong\n"[..]
            )
        );
    }

    #[test]
    fn a_saved_identity_round_trips_through_an_export() {
        let r = rig(true);
        let t = token_of(&r);
        let post = |p: &str, b: &str| call(&r, "POST", p, Some(&t), b);
        // The Android ID is created with the first start; give the store one to copy.
        std::fs::write(r._dir.path().join("files/device-id"), "0123456789abcdef").expect("write");
        std::fs::write(r._dir.path().join("files/device-profile"), "pixel-7").expect("write");
        let resp = post(
            "/api/v1/drm/identity/export",
            r#"{"source":"active","label":"Mine","passphrase":"correct horse battery"}"#,
        );
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
        assert_eq!(resp.get("Content-Type"), Some("application/zip"));
        let data = base64::engine::general_purpose::STANDARD.encode(resp.bytes());
        let resp = post(
            "/api/v1/drm/identity/import",
            &serde_json::json!({"passphrase": "correct horse battery", "data": data}).to_string(),
        );
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
        let v: serde_json::Value = serde_json::from_slice(resp.bytes()).expect("json");
        assert_eq!(v["saved"][0]["label"], "Mine");
    }
}
