//! Ports of the helpers in Go's `internal/safehttp` that do not need an HTTP client (the redirect policy
//! lives with the client that uses it).

use crate::gourl;

/// The most redirects a request follows.
pub const MAX_REDIRECTS: usize = 10;

/// Headers that carry the user's tokens; they are dropped when a redirect leaves the original host. `net/http`
/// already drops Authorization and Cookie there; the Apple user token travels in its own header and would
/// otherwise follow.
const SENSITIVE_HEADERS: [&str; 5] = [
    "Media-User-Token",
    "Music-User-Token", // the library fetch's own name for the user token (Go's `followRedirect` in core/library)
    "X-Apple-Music-User-Token",
    "Authorization",
    "Cookie",
];

/// What the redirect policy needs to know about a request: its URL's scheme and host (with port).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub scheme: String,
    pub host: String,
}

impl Hop {
    pub fn of(url: &str) -> Option<Hop> {
        let u = gourl::parse(url).ok()?;
        Some(Hop {
            scheme: u.scheme(),
            host: u.host(),
        })
    }
}

/// Go's `CheckRedirect`: at most ten hops, no https to http downgrade, and the user's tokens stay with the host
/// they were meant for. `next` is the request about to be sent, `via` the requests already made (oldest first,
/// never empty); `headers` are the headers the next request would carry, and the sensitive ones are removed
/// from them when the host changed.
pub fn check_redirect(next: &Hop, headers: &mut Vec<(String, String)>, via: &[Hop]) -> Result<(), String> {
    if via.len() >= MAX_REDIRECTS {
        return Err("stopped after 10 redirects".into());
    }
    let first = &via[0];
    if first.scheme == "https" && next.scheme != "https" {
        return Err(format!("refusing a redirect from https to {}", next.scheme));
    }
    if next.host != first.host {
        headers.retain(|(k, _)| !SENSITIVE_HEADERS.iter().any(|s| s.eq_ignore_ascii_case(k)));
    }
    Ok(())
}

/// `raw` without its query, fragment and credentials: enough to tell which resource a message is about, not
/// enough to replay it. A string that does not parse comes back as `<unparsable url>`.
pub fn redact_url(raw: &str) -> String {
    match gourl::parse(raw) {
        Ok(u) => u.without_query_fragment_user().string(),
        Err(_) => "<unparsable url>".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(u: &str) -> Hop {
        Hop::of(u).unwrap()
    }

    /// Go `TestCheckRedirectStripsTokensOnHostChange`.
    #[test]
    fn tokens_are_stripped_when_the_host_changes_and_kept_when_it_does_not() {
        let first = [hop("https://amp.example/x")];
        let mut h = vec![("Media-User-Token".to_string(), "secret".to_string())];
        check_redirect(&hop("https://elsewhere.example/y"), &mut h, &first).unwrap();
        assert!(h.is_empty(), "token followed a cross-host redirect");
        let mut h = vec![("media-user-token".to_string(), "secret".to_string())];
        check_redirect(&hop("https://amp.example/z"), &mut h, &first).unwrap();
        assert_eq!(h.len(), 1, "token dropped on a same-host redirect");
    }

    /// Go `TestCheckRedirectRefusesDowngradeAndLoops`.
    #[test]
    fn a_downgrade_and_a_loop_are_refused() {
        let first = hop("https://a.example/");
        let mut h = Vec::new();
        assert!(
            check_redirect(&hop("http://a.example/"), &mut h, std::slice::from_ref(&first)).is_err(),
            "https to http must be refused"
        );
        let via = vec![first.clone(); MAX_REDIRECTS];
        assert!(
            check_redirect(&first, &mut h, &via).is_err(),
            "redirect loop not stopped"
        );
        assert!(
            check_redirect(&first, &mut h, &via[..MAX_REDIRECTS - 1]).is_ok(),
            "the tenth hop is still allowed"
        );
    }

    /// Go `TestRedactURL`.
    #[test]
    fn redact_url_drops_secrets_and_does_not_echo_an_unparsable_url() {
        assert_eq!(
            redact_url("https://u:p@cdn.example/a/b.m3u8?token=SECRET&x=1#bytes=0-9"),
            "https://cdn.example/a/b.m3u8"
        );
        assert_eq!(redact_url("http://[::1"), "<unparsable url>");
    }
}
