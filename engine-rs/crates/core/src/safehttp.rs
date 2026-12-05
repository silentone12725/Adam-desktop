//! Ports of the helpers in Go's `internal/safehttp` that do not need an HTTP client (the redirect policy
//! lives with the client that uses it).

use crate::gourl;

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
