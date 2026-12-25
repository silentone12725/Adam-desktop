//! `corsPreflightHandler`, `isLoopbackHost`, `isAllowedOrigin`, `setCORSHeaders` and `requireToken`: what the API lets
//! through. The API is unauthenticated on a fixed loopback port, so it rejects any request a foreign web page could forge: a
//! non-loopback `Host` (DNS rebinding) or a browser `Origin` outside the allow-list (cross-site "simple" POSTs skip CORS
//! preflight entirely). Media elements and the Electron main process send no `Origin` and pass.
//!
//! The decisions are pure functions of the request's parts, so the HTTP layer only has to feed them.

use bad_apple_core::gourl;

/// The one origin the web player is served from.
pub const APPLE_ORIGIN: &str = "https://music.apple.com";

/// Go's `net.SplitHostPort`, error cases included: the host and port, or `None` where Go returns an error.
fn split_host_port(hostport: &str) -> Option<(&str, &str)> {
    let i = hostport.rfind(':')?;
    let (host, rest) = if let Some(stripped) = hostport.strip_prefix('[') {
        let end = stripped.find(']')?;
        let host = &stripped[..end];
        let after = &stripped[end + 1..];
        if after.is_empty() {
            return None; // missing port
        }
        let port = after.strip_prefix(':')?;
        if port.contains(':') {
            return None; // too many colons
        }
        (host, port)
    } else {
        let host = &hostport[..i];
        if host.contains(':') {
            return None; // too many colons
        }
        (host, &hostport[i + 1..])
    };
    if host.contains(['[', ']']) || rest.contains(['[', ']']) {
        return None;
    }
    Some((host, rest))
}

/// `isLoopbackHost`: the host part of a `Host` header, with the port ignored, is exactly `127.0.0.1`, `localhost` or `::1`.
pub fn is_loopback_host(hostport: &str) -> bool {
    let host = split_host_port(hostport).map_or(hostport, |(h, _)| h);
    let host = host.trim_matches(['[', ']']);
    host == "127.0.0.1" || host == "localhost" || host == "::1"
}

/// Go's `URL.Port()` of a `Host` value.
fn url_port(host: &str) -> &str {
    let Some(colon) = host.rfind(':') else { return "" };
    if host.ends_with(']') {
        return ""; // an IPv6 literal with no port
    }
    let port = &host[colon + 1..];
    if port.bytes().all(|b| b.is_ascii_digit()) {
        port
    } else {
        ""
    }
}

/// `isAllowedOrigin`: origins match exactly by scheme and hostname (a prefix test would also accept
/// `http://localhost.attacker.example`). Apart from music.apple.com only loopback origins on the engine's own port are
/// accepted; `allow_local_origins` (`ADAM_ALLOW_LOCAL_ORIGINS=1`) widens that to any loopback port for local web tooling.
pub fn is_allowed_origin(origin: &str, engine_port: &str, allow_local_origins: bool) -> bool {
    if origin == APPLE_ORIGIN {
        return true;
    }
    let Ok(u) = gourl::parse(origin) else { return false };
    let scheme = u.scheme();
    if (scheme != "http" && scheme != "https") || !u.path().is_empty() {
        return false;
    }
    let host = u.host();
    if !is_loopback_host(&host) {
        return false;
    }
    allow_local_origins || url_port(&host) == engine_port
}

/// What the guard decided about one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Refused with `403` and this body (a trailing newline included, as `http.Error` writes it).
    Reject(&'static str),
    /// A CORS preflight: `204` with these headers and no body.
    Preflight(Vec<(&'static str, String)>),
    /// Handed to the route, with these headers added to its response.
    Pass(Vec<(&'static str, String)>),
}

/// The guard's inputs that are not the request's own method and `Host`.
#[derive(Debug, Clone, Copy)]
pub struct GuardEnv<'a> {
    pub engine_port: &'a str,
    pub allow_local_origins: bool,
}

/// `setCORSHeaders`.
pub fn cors_headers(origin: Option<&str>, private_network: Option<&str>, env: GuardEnv) -> Vec<(&'static str, String)> {
    let acao = match origin {
        Some(o) if !o.is_empty() && is_allowed_origin(o, env.engine_port, env.allow_local_origins) => o.to_owned(),
        _ => APPLE_ORIGIN.to_owned(),
    };
    let mut h = vec![
        ("Access-Control-Allow-Origin", acao),
        (
            "Access-Control-Allow-Methods",
            "GET, POST, PUT, DELETE, OPTIONS".to_owned(),
        ),
        (
            "Access-Control-Allow-Headers",
            "Content-Type, Range, Last-Event-ID, Cache-Control, X-Adam-Identity-Token".to_owned(),
        ),
        (
            "Access-Control-Expose-Headers",
            "Content-Type, Content-Length".to_owned(),
        ),
    ];
    if private_network == Some("true") {
        h.push(("Access-Control-Allow-Private-Network", "true".to_owned()));
    }
    // The allowed origin is echoed back, so a cache must not hand one origin's answer to another (RFC 9111 4.1).
    h.push(("Vary", "Origin".to_owned()));
    h
}

/// `corsPreflightHandler`: the outermost check, run before routing (so also for paths no route serves).
pub fn check(method: &str, host: &str, origin: Option<&str>, private_network: Option<&str>, env: GuardEnv) -> Verdict {
    if !is_loopback_host(host) {
        return Verdict::Reject("forbidden host\n");
    }
    let origin = origin.filter(|o| !o.is_empty());
    if let Some(o) = origin
        && !is_allowed_origin(o, env.engine_port, env.allow_local_origins)
    {
        return Verdict::Reject("forbidden origin\n");
    }
    let mut h = cors_headers(origin, private_network, env);
    // Responses carry catalog text (lyrics as XML or VTT, metadata): a browser must never sniff them into an executable type.
    h.push(("X-Content-Type-Options", "nosniff".to_owned()));
    if method == "OPTIONS" {
        Verdict::Preflight(h)
    } else {
        Verdict::Pass(h)
    }
}

/// `requireToken`'s decision: with a token configured every request except CORS preflights must present it as
/// `Authorization: Bearer <token>`, `X-Api-Token` or `?access_token=`. An empty token disables the check.
pub fn token_ok(
    token: &str,
    method: &str,
    x_api_token: Option<&str>,
    authorization: Option<&str>,
    query_token: Option<&str>,
) -> bool {
    if token.is_empty() || method == "OPTIONS" {
        return true;
    }
    let mut got = x_api_token.unwrap_or("");
    if got.is_empty()
        && let Some(b) = authorization.and_then(|h| h.strip_prefix("Bearer "))
    {
        got = b;
    }
    if got.is_empty() {
        got = query_token.unwrap_or("");
    }
    constant_time_eq(got.as_bytes(), token.as_bytes())
}

/// `subtle.ConstantTimeCompare`.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENV: GuardEnv = GuardEnv {
        engine_port: "20025",
        allow_local_origins: false,
    };

    fn status(v: &Verdict) -> u16 {
        match v {
            Verdict::Reject(_) => 403,
            Verdict::Preflight(_) => 204,
            Verdict::Pass(_) => 418, // the test route answers with a teapot
        }
    }

    fn header<'a>(v: &'a Verdict, name: &str) -> Option<&'a str> {
        match v {
            Verdict::Preflight(h) | Verdict::Pass(h) => h.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str()),
            Verdict::Reject(_) => None,
        }
    }

    #[test]
    fn the_cors_guard() {
        for (name, method, host, origin, want) in [
            ("apple page", "POST", "127.0.0.1:20025", "https://music.apple.com", 418),
            ("main process, no origin", "POST", "127.0.0.1:20025", "", 418),
            ("localhost host", "GET", "localhost:20025", "", 418),
            ("ipv6 loopback", "GET", "[::1]:20025", "", 418),
            (
                "own loopback origin",
                "GET",
                "127.0.0.1:20025",
                "http://127.0.0.1:20025",
                418,
            ),
            (
                "other local web app",
                "GET",
                "127.0.0.1:20025",
                "http://localhost:5173",
                403,
            ),
            (
                "preflight allowed",
                "OPTIONS",
                "127.0.0.1:20025",
                "https://music.apple.com",
                204,
            ),
            (
                "cross-site simple POST",
                "POST",
                "127.0.0.1:20025",
                "https://attacker.example",
                403,
            ),
            (
                "localhost prefix spoof",
                "POST",
                "127.0.0.1:20025",
                "http://localhost.attacker.example",
                403,
            ),
            (
                "127 prefix spoof",
                "POST",
                "127.0.0.1:20025",
                "http://127.0.0.1.attacker.example",
                403,
            ),
            (
                "apple lookalike",
                "POST",
                "127.0.0.1:20025",
                "https://music.apple.com.attacker.example",
                403,
            ),
            ("file page (null origin)", "POST", "127.0.0.1:20025", "null", 403),
            ("dns rebinding host", "GET", "rebind.attacker.example:20025", "", 403),
            (
                "foreign preflight",
                "OPTIONS",
                "127.0.0.1:20025",
                "https://attacker.example",
                403,
            ),
        ] {
            let v = check(method, host, Some(origin), None, ENV);
            assert_eq!(status(&v), want, "{name}");
            if want != 403 && !origin.is_empty() {
                assert_eq!(header(&v, "Access-Control-Allow-Origin"), Some(origin), "{name}: ACAO");
            }
        }
    }

    #[test]
    fn rejections_say_why() {
        assert_eq!(
            check("GET", "evil.test", None, None, ENV),
            Verdict::Reject("forbidden host\n")
        );
        assert_eq!(
            check("GET", "127.0.0.1:20025", Some("https://evil.test"), None, ENV),
            Verdict::Reject("forbidden origin\n")
        );
    }

    #[test]
    fn responses_are_nosniff() {
        let v = check("GET", "127.0.0.1:20025", None, None, ENV);
        assert_eq!(header(&v, "X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(
            header(&v, "Access-Control-Allow-Origin"),
            Some("https://music.apple.com"),
            "no origin: the fixed one"
        );
    }

    #[test]
    fn private_network_access_is_echoed() {
        let v = check("OPTIONS", "127.0.0.1:20025", Some(APPLE_ORIGIN), Some("true"), ENV);
        assert_eq!(header(&v, "Access-Control-Allow-Private-Network"), Some("true"));
        let v = check("OPTIONS", "127.0.0.1:20025", Some(APPLE_ORIGIN), None, ENV);
        assert_eq!(header(&v, "Access-Control-Allow-Private-Network"), None);
        assert_eq!(
            header(&v, "Access-Control-Allow-Headers"),
            Some("Content-Type, Range, Last-Event-ID, Cache-Control, X-Adam-Identity-Token")
        );
    }

    #[test]
    fn the_host_rule_is_exact() {
        for (h, want) in [
            ("127.0.0.1", true),
            ("127.0.0.1:1", true),
            ("localhost", true),
            ("localhost:99999", true),
            ("[::1]:20025", true),
            ("::1", true),
            ("LOCALHOST", false),
            ("127.0.0.2", false),
            ("[::2]", false),
            ("127.0.0.1.evil.test", false),
            ("localhost.evil.test:20025", false),
            ("", false),
        ] {
            assert_eq!(is_loopback_host(h), want, "{h:?}");
        }
    }

    #[test]
    fn local_origins_are_an_opt_in() {
        let on = GuardEnv {
            engine_port: "20025",
            allow_local_origins: true,
        };
        assert!(
            is_allowed_origin("http://localhost:5173", "20025", on.allow_local_origins),
            "opt-in must allow any loopback port"
        );
        assert!(
            !is_allowed_origin("http://localhost.attacker.example", "20025", on.allow_local_origins),
            "opt-in must still reject lookalike hosts"
        );
        assert!(!is_allowed_origin("http://localhost:5173", "20025", false));
        assert!(is_allowed_origin("https://127.0.0.1:20025", "20025", false));
        // An origin has no path: a trailing slash or a path is not one.
        assert!(!is_allowed_origin("http://127.0.0.1:20025/path", "20025", false));
        assert!(!is_allowed_origin("ftp://127.0.0.1:20025", "20025", false));
        assert!(!is_allowed_origin("https://music.apple.com:8443", "20025", false));
        assert!(!is_allowed_origin("https://music.apple.com/", "20025", false));
        assert!(!is_allowed_origin("https://MUSIC.APPLE.COM", "20025", false));
    }

    #[test]
    fn the_token_check() {
        for (name, method, x, auth, q, want) in [
            ("no token", "GET", None, None, None, false),
            ("wrong token", "GET", None, Some("Bearer nope"), None, false),
            ("bearer", "GET", None, Some("Bearer s3cret"), None, true),
            ("x-api-token", "GET", Some("s3cret"), None, None, true),
            ("query (for media)", "GET", None, None, Some("s3cret"), true),
            ("preflight", "OPTIONS", None, None, None, true),
            ("basic auth", "GET", None, Some("Basic s3cret"), None, false),
        ] {
            assert_eq!(token_ok("s3cret", method, x, auth, q), want, "{name}");
        }
        assert!(
            token_ok("", "GET", None, None, None),
            "an empty token must disable the check, not lock out"
        );
    }
}
