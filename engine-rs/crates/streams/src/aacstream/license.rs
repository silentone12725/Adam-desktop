//! The licence half of `aacstream.go`: the PSSH, the licence request and response, and `AcquireKey` with its cache and
//! its one-request-per-key collapsing.

use std::collections::HashMap;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, LazyLock, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::{LicenceRefused, with_text, wrap};
use bad_apple_http::{Client, HttpClient};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use prost::Message;
use serde_json::{Map, Value};

use super::keycache::{KeyAndIv, KeyLru, MAX_CACHED_KEYS};
use crate::wv::pb;
use crate::wvkey::{AfterRequest, BeforeRequest, LicenseResponse, WvKey};

/// What Apple's licence endpoint answers with (`PlaybackLicense`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaybackLicense {
    pub error_code: i64,
    pub license: String,
    pub renew_after: i64,
    pub status: i64,
}

/// Apple's endpoint for a Widevine licence.
pub const LICENSE_URL: &str = "https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/acquireWebPlaybackLicense";

// ── the licence client ──

static LICENSE_HTTP: LazyLock<RwLock<Arc<dyn HttpClient>>> =
    LazyLock::new(|| RwLock::new(Arc::new(Client::new(Duration::from_secs(60)))));

/// The client licence and key requests go through: `bad-apple-http`'s policy (the user token never follows a redirect to
/// another host and https is never downgraded), with connections reused between tracks.
pub fn license_client() -> Arc<dyn HttpClient> {
    LICENSE_HTTP.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Replaces the licence client (tests, or an embedder with its own transport).
pub fn set_license_client(c: Arc<dyn HttpClient>) {
    *LICENSE_HTTP.write().unwrap_or_else(|e| e.into_inner()) = c;
}

/// `WarmLicensePool`: opens a connection to Apple's licence server so the first `acquire_key` skips the handshake. An
/// unreachable server is ignored.
pub fn warm_license_pool(ctx: &Context) {
    let (ctx, _cancel) = ctx.with_timeout(Duration::from_secs(8));
    if let Ok(mut resp) = license_client().get(&ctx, "https://play.itunes.apple.com/", &[]) {
        let mut sink = Vec::new();
        let _ = resp.body.read_to_end(&mut sink);
        // Any answer will do (the root has no page, so it is a 404): the point is the open connection.
        bad_apple_core::vlog!("[drm] license pool warmed status={}", resp.status);
    }
}

// ── the PSSH ──

/// `getPSSH`: the init data a Widevine CDM wants for a track whose key ID came from the HLS playlist.
pub fn get_pssh(content_id: &str, kid_base64: &str) -> Result<String> {
    // For CBCS the playlist carries a placeholder KID: just a cache key, the real key comes from the licence.
    let mut kid = if kid_base64.is_empty() || kid_base64 == "AAAAAAAAAAAAAAAAAAAAAA" {
        vec![0u8; 16]
    } else {
        decode_kid_base64(kid_base64).map_err(|e| wrap("failed to decode base64 KID", e))?
    };
    // Apple MV playlists encode a 56-byte (or other extended) value in the KID field; the real KID is the first 16 bytes.
    kid.truncate(16);
    if kid.len() != 16 {
        return Err(anyhow!("invalid KID length {}, want 16 bytes", kid.len()));
    }
    let content_id_encoded = STANDARD.encode(content_id.as_bytes());
    let header = pb::WidevineCencHeader {
        key_id: vec![kid],
        algorithm: Some(pb::widevine_cenc_header::Algorithm::Aesctr as i32),
        provider: Some(String::new()),
        content_id: Some(content_id_encoded.into_bytes()),
        policy: Some(String::new()),
        ..Default::default()
    };
    let mut init = b"0123456789abcdef0123456789abcdef".to_vec();
    init.extend(header.encode_to_vec());
    Ok(STANDARD.encode(init))
}

/// `decodeKIDBase64`: the padded and unpadded forms Apple's HLS emits, and the URL-safe alphabets (KIDs are opaque bytes).
pub fn decode_kid_base64(value: &str) -> Result<Vec<u8>> {
    // strings.TrimSpace
    let v = value.trim();
    for e in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(d) = e.decode(v) {
            return Ok(d);
        }
    }
    Err(anyhow!("invalid base64 encoding"))
}

// ── the request and the response ──

/// `licenseParams`: the per-track values the licence request needs, carried in the context because the CDM hook only
/// receives a context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseParams {
    pub pssh: String,
    pub adam_id: String,
    pub uri_prefix: String,
}

pub fn with_license_params(ctx: &Context, p: LicenseParams) -> Context {
    ctx.with_value(p)
}

/// Go's `encoding/json` escapes `<`, `>`, `&` and the two line separators in strings.
fn go_json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// The JSON body of a licence request; keys sorted as Go's `encoding/json` sorts a map's.
pub fn license_request_body(body: &[u8], p: &LicenseParams) -> Vec<u8> {
    let mut m = Map::new();
    m.insert("challenge".into(), Value::String(STANDARD.encode(body)));
    m.insert("key-system".into(), Value::String("com.widevine.alpha".into()));
    m.insert("uri".into(), Value::String(format!("{},{}", p.uri_prefix, p.pssh)));
    m.insert("adamId".into(), Value::String(p.adam_id.clone()));
    m.insert("isLibrary".into(), Value::Bool(false));
    m.insert("user-initiated".into(), Value::Bool(true));
    // serde_json's map is a BTreeMap here (no `preserve_order`), so the keys come out sorted.
    let mut text = serde_json::to_string(&Value::Object(m)).expect("a map of strings serialises");
    if text.contains(['<', '>', '&', '\u{2028}', '\u{2029}']) {
        // Only inside string values: the keys have none of these characters.
        text = go_json_escape(&text);
    }
    text.into_bytes()
}

/// `BeforeRequest`: POSTs the licence request to `url` with the track's parameters from `ctx`.
pub fn before_request(
    http: &dyn HttpClient,
    headers: &[(&str, &str)],
    ctx: &Context,
    url: &str,
    body: &[u8],
) -> Result<LicenseResponse> {
    let Some(p) = ctx.value::<LicenseParams>() else {
        return Err(anyhow!("widevine license request: missing track parameters in context"));
    };
    let json = license_request_body(body, &p);
    let mut all: Vec<(&str, &str)> = headers.to_vec();
    all.push(("Content-Type", "application/json"));
    let mut resp = http
        .post(ctx, url, &all, &json)
        .inspect_err(|e| eprintln!("BeforeRequest error err={e}"))?;
    let mut buf = Vec::new();
    resp.body.read_to_end(&mut buf)?;
    Ok(LicenseResponse {
        status: resp.status,
        body: buf,
    })
}

fn json_field<'a>(obj: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    // encoding/json matches keys case-insensitively.
    obj.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
}

fn int_field(obj: &Map<String, Value>, name: &str) -> Result<i64> {
    match json_field(obj, name) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) if n.is_i64() => Ok(n.as_i64().expect("checked")),
        Some(v) => Err(anyhow!(
            "json: cannot unmarshal {} into Go struct field PlaybackLicense.{name} of type int",
            kind(v)
        )),
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Decodes the licence endpoint's JSON the way `encoding/json` decodes into `PlaybackLicense`.
pub fn parse_playback_license(body: &[u8]) -> Result<PlaybackLicense> {
    let v: Value = serde_json::from_slice(body).map_err(|e| anyhow!("{e}"))?;
    let obj = match v {
        Value::Null => return Ok(PlaybackLicense::default()),
        Value::Object(o) => o,
        other => {
            return Err(anyhow!(
                "json: cannot unmarshal {} into Go value of type aacstream.PlaybackLicense",
                kind(&other)
            ));
        }
    };
    let license = match json_field(&obj, "license") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => {
            return Err(anyhow!(
                "json: cannot unmarshal {} into Go struct field PlaybackLicense.license of type string",
                kind(v)
            ));
        }
    };
    Ok(PlaybackLicense {
        error_code: int_field(&obj, "errorCode")?,
        license,
        renew_after: int_field(&obj, "renew-after")?,
        status: int_field(&obj, "status")?,
    })
}

/// `AfterRequest`: the licence bytes and the IV out of the endpoint's answer. An error answer is
/// [`LicenceRefused`]; Apple Music's CBCS key contexts use a fixed zero IV.
pub fn after_request(resp: &LicenseResponse) -> Result<(Vec<u8>, Vec<u8>)> {
    let data = parse_playback_license(&resp.body).map_err(|e| anyhow!("failed to parse response JSON: {e}"))?;
    if data.error_code != 0 || data.status != 0 {
        // An error response carries no licence, so its body is safe to show and often says why it was refused.
        let mut body = String::from_utf8_lossy(&resp.body).into_owned();
        if body.len() > 400 {
            let mut cut = 400;
            while !body.is_char_boundary(cut) {
                cut -= 1;
            }
            body.truncate(cut);
            body.push('…');
        }
        eprintln!("[aacstream] licence refused (HTTP {}): {body}", resp.status);
        return Err(with_text(
            format!("{LicenceRefused}, code: {}, status: {}", data.error_code, data.status),
            LicenceRefused.into(),
        ));
    }
    let license = STANDARD
        .decode(&data.license)
        .map_err(|e| anyhow!("failed to decode license: {e}"))?;
    Ok((license, vec![0u8; 16]))
}

// ── AcquireKey ──

static KEY_CACHE: LazyLock<KeyLru> = LazyLock::new(|| KeyLru::new(MAX_CACHED_KEYS));

/// The process-wide content-key cache. Never written to disk: keys live as long as the engine process.
pub fn key_cache() -> &'static KeyLru {
    &KEY_CACHE
}

/// `cacheKeyFor`.
pub fn cache_key_for(kid_base64: &str, uri_prefix: &str) -> String {
    format!("{kid_base64}\0{uri_prefix}")
}

/// `InvalidateKey`: evicts a cached content key so the next acquisition negotiates again. Call it when a segment
/// decrypts with an error: the cached key may be stale.
pub fn invalidate_key(kid_base64: &str, uri_prefix: &str) {
    key_cache().delete(&cache_key_for(kid_base64, uri_prefix));
}

/// An error shared between a leader and the callers waiting on it.
#[derive(Debug, Clone)]
struct SharedErr(Arc<anyhow::Error>);

impl std::fmt::Display for SharedErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&*self.0, f)
    }
}

impl std::error::Error for SharedErr {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref().as_ref())
    }
}

type FlightResult = std::result::Result<KeyAndIv, SharedErr>;

/// `keyFlight`: one licence request other callers for the same key wait on.
struct Flight {
    done: Mutex<Option<FlightResult>>,
    cv: Condvar,
}

static FLIGHTS: LazyLock<Mutex<HashMap<String, Arc<Flight>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The values `acquire_key` needs besides the key identifiers.
#[derive(Debug, Clone, Copy)]
pub struct KeyRequest<'a> {
    pub adam_id: &'a str,
    pub kid_base64: &'a str,
    pub uri_prefix: &'a str,
    pub token: &'a str,
    pub media_user_token: &'a str,
}

/// `AcquireKey`: the AES key for one Apple Music track, through Apple's Widevine licence endpoint. With `force_refresh`
/// false a cached key is returned at once and simultaneous requests for one key share one licence request; true bypasses
/// the cache, to recover from a stale key after a decryption failure.
pub fn acquire_key(ctx: &Context, r: &KeyRequest<'_>, force_refresh: bool) -> Result<KeyAndIv> {
    let ck = cache_key_for(r.kid_base64, r.uri_prefix);
    if force_refresh {
        return acquire_uncached(ctx, r);
    }
    loop {
        if let Some(v) = key_cache().load(&ck) {
            return Ok(v);
        }
        // One licence request per key: playback, a prefetch and an export opening one track together would otherwise each
        // ask Apple for the same key.
        let (flight, leader) = {
            let mut f = FLIGHTS.lock().unwrap_or_else(|e| e.into_inner());
            match f.get(&ck) {
                Some(existing) => (existing.clone(), false),
                None => {
                    let fl = Arc::new(Flight {
                        done: Mutex::new(None),
                        cv: Condvar::new(),
                    });
                    f.insert(ck.clone(), fl.clone());
                    (fl, true)
                }
            }
        };
        if !leader {
            let mut g = flight.done.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(res) = g.as_ref() {
                    let res = res.clone();
                    drop(g);
                    // The leader's caller went away: that is not our failure, ask again (as the new leader).
                    if let Err(e) = &res
                        && e.0.chain().any(|c| {
                            c.downcast_ref::<bad_apple_core::context::CtxError>()
                                == Some(&bad_apple_core::context::CtxError::Canceled)
                        })
                        && ctx.err().is_none()
                    {
                        break;
                    }
                    return res.map_err(anyhow::Error::new);
                }
                ctx.check()?;
                g = flight
                    .cv
                    .wait_timeout(g, Duration::from_millis(20))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            continue;
        }
        // The flight is released even if the request panics: waiters would otherwise wait on one nobody finishes. A panic
        // becomes an explicit error, never an empty key (the no-zero-key-fallback DRM rule).
        let outcome = catch_unwind(AssertUnwindSafe(|| acquire_uncached(ctx, r))).unwrap_or_else(|p| {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Err(anyhow!("acquireKey: panic: {msg}"))
        });
        let shared: FlightResult = outcome.map_err(|e| SharedErr(Arc::new(e)));
        FLIGHTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&ck);
        *flight.done.lock().unwrap_or_else(|e| e.into_inner()) = Some(shared.clone());
        flight.cv.notify_all();
        return shared.map_err(anyhow::Error::new);
    }
}

/// `acquireKeyUncached`: asks the licence server for the key and caches a good answer.
fn acquire_uncached(ctx: &Context, r: &KeyRequest<'_>) -> Result<KeyAndIv> {
    let ck = cache_key_for(r.kid_base64, r.uri_prefix);
    let ctx = with_license_params(
        ctx,
        LicenseParams {
            pssh: r.kid_base64.to_owned(),
            adam_id: r.adam_id.to_owned(),
            uri_prefix: r.uri_prefix.to_owned(),
        },
    );
    let pssh = get_pssh("", r.kid_base64).map_err(|e| wrap("pssh", e))?;
    let auth = format!("Bearer {}", r.token);
    let (token_header, user_token) = (auth, r.media_user_token.to_owned());
    let http = license_client();
    let before: BeforeRequest = Arc::new(move |ctx, url, body| {
        before_request(
            &*http,
            &[
                ("authorization", token_header.as_str()),
                ("x-apple-music-user-token", user_token.as_str()),
            ],
            ctx,
            url,
            body,
        )
    });
    let after: AfterRequest = Arc::new(after_request);
    let k = WvKey {
        http: None,
        before_request: Some(before),
        after_request: Some(after),
    };
    k.cdm_init();
    let res = k.get_key(&ctx, LICENSE_URL, &pssh, &[]);
    let (key, iv, err) = match res {
        Ok(r) => (r.key, r.iv, None),
        Err(e) => (Vec::new(), Vec::new(), Some(e)),
    };
    let result = KeyAndIv { key, iv };
    match err {
        None => {
            if !result.key.is_empty() {
                key_cache().store(&ck, result.clone());
            }
            Ok(result)
        }
        Some(e) => Err(e),
    }
}

// ── segment helpers ──

/// `stableCacheKey`: strips the rotating query parameters (Apple's CDN `accessKey` changes per session) while keeping the
/// byte-range fragment, so a replay hits the cache whatever token the URL carries.
pub fn stable_cache_key(url: &str) -> String {
    if let Some(frag) = url.find("#bytes=") {
        let mut base = &url[..frag];
        if let Some(q) = base.find('?') {
            base = &base[..q];
        }
        return format!("{base}{}", &url[frag..]);
    }
    match url.find('?') {
        Some(q) => url[..q].to_owned(),
        None => url.to_owned(),
    }
}

/// One segment is held in memory at most this large.
pub const MAX_SEGMENT_BYTES: usize = 50 << 20;

/// `errSegmentTooLarge`.
#[derive(Debug)]
pub struct SegmentTooLarge;

impl std::fmt::Display for SegmentTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("segment larger than the 50 MB limit")
    }
}

impl std::error::Error for SegmentTooLarge {}

/// `readSegmentBody`: a whole segment. One byte past the cap is read so a segment that is too big is an error: cutting it
/// off would hand the decryptor, and the segment cache, a truncated segment as if complete.
pub fn read_segment_body(r: &mut dyn Read) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    r.take(MAX_SEGMENT_BYTES as u64 + 1).read_to_end(&mut data)?;
    if data.len() > MAX_SEGMENT_BYTES {
        return Err(SegmentTooLarge.into());
    }
    Ok(data)
}

/// `segmentStatusErr`: a byte-range request must be answered with 206; a 200 carries the whole file, which would
/// otherwise be streamed and cached as the requested segment.
pub fn segment_status_err(status: u16, range_hdr: &str) -> Result<()> {
    match (range_hdr.is_empty(), status) {
        (false, 206) | (true, 200) => Ok(()),
        (false, 200) => Err(anyhow!("HTTP 200 for range {range_hdr} (server ignored Range)")),
        _ => Err(anyhow!("HTTP {status}")),
    }
}

/// `retryBackoff`: sleeps the exponential backoff for `attempt`; false when the context ended first.
pub fn retry_backoff(ctx: &Context, attempt: u32) -> bool {
    ctx.sleep(Duration::from_millis(500u64 << attempt)).is_ok()
}

/// `mvRetry`: whether a failed attempt should be retried (sleeping the backoff first).
pub fn mv_retry(ctx: &Context, attempt: u32, max_retries: u32) -> bool {
    attempt + 1 < max_retries && ctx.err().is_none() && retry_backoff(ctx, attempt)
}
