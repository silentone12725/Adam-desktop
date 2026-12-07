//! Port of engine/internal/{ring,vlog}, core/{pipeline,media,tracer}, utils/mvlabel.
//! Still to come here: utils/config.
//!
//! Concurrency model for the whole engine: the media pipeline is blocking (`std::io::Read`/`Write`
//! on OS threads, like Go's goroutines over `io.Pipe`), cancelled through [`context::Context`].
//! Only the HTTP server layer is async; it hands work to these threads.

pub mod cbcs;
pub mod config;
pub mod context;
pub mod gojson;
pub mod goparse;
pub mod goquote;
pub mod gounicode;
pub mod gourl;
pub mod jsontree;
pub mod media;
pub mod mvlabel;
pub mod pipe;
pub mod pipeline;
pub mod pq;
pub mod ring;
pub mod safehttp;
pub mod tracer;
pub mod vlog;
pub mod yaml_v2;

/// Whether `err`, or anything in its source chain (this includes errors that travelled through a
/// pipe), is an `E`: Go's `errors.Is` for sentinel types.
pub fn is<E: std::error::Error + Send + Sync + 'static>(err: &anyhow::Error) -> bool {
    let first: &(dyn std::error::Error + 'static) = err.as_ref();
    chain_has::<E>(first)
}

/// Walks `first` and its sources. An `io::Error` made with `io::Error::other(e)` hides `e` from `source()` (it reports
/// `e`'s own source), so the error it carries is looked at too.
fn chain_has<E: std::error::Error + 'static>(first: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur = Some(first);
    while let Some(e) = cur {
        if e.is::<E>() {
            return true;
        }
        if let Some(inner) = e.downcast_ref::<std::io::Error>().and_then(|io| io.get_ref()) {
            let inner: &(dyn std::error::Error + 'static) = inner;
            if chain_has::<E>(inner) {
                return true;
            }
        }
        cur = e.source();
    }
    false
}

/// Whether `err` is, or carries, an `io::Error` of one of these kinds (Go's `errors.Is(err, io.ErrClosedPipe)` and
/// the like, where the sentinel is an `io::Error` here).
pub fn has_io_kind(err: &anyhow::Error, kinds: &[std::io::ErrorKind]) -> bool {
    fn walk(first: &(dyn std::error::Error + 'static), kinds: &[std::io::ErrorKind]) -> bool {
        let mut cur = Some(first);
        while let Some(e) = cur {
            if let Some(io) = e.downcast_ref::<std::io::Error>() {
                if kinds.contains(&io.kind()) {
                    return true;
                }
                if let Some(inner) = io.get_ref() {
                    let inner: &(dyn std::error::Error + 'static) = inner;
                    if walk(inner, kinds) {
                        return true;
                    }
                }
            }
            cur = e.source();
        }
        false
    }
    let first: &(dyn std::error::Error + 'static) = err.as_ref();
    walk(first, kinds)
}

/// An error wrapped the way Go's `fmt.Errorf("...: %w", err)` does: it reads `prefix: inner` and [`is`] still finds
/// what the inner error holds. Print it with `{}`, not `{:#}` (the alternate form would repeat the inner text).
#[derive(Debug)]
pub struct Wrapped {
    text: String,
    source: anyhow::Error,
}

impl std::fmt::Display for Wrapped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Wrapped {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let e: &(dyn std::error::Error + Send + Sync + 'static) = self.source.as_ref();
        Some(e)
    }
}

/// An error whose text is `text` and whose cause is `source`, for a sentinel wrapped with detail:
/// `fmt.Errorf("%w: %v", sentinel, detail)` reads `sentinel: detail` and still answers [`is`] for the sentinel.
pub fn with_text(text: String, source: anyhow::Error) -> anyhow::Error {
    Wrapped { text, source }.into()
}

/// `fmt.Errorf("{prefix}: %w", err)`.
pub fn wrap(prefix: impl std::fmt::Display, err: anyhow::Error) -> anyhow::Error {
    Wrapped {
        text: format!("{prefix}: {err}"),
        source: err,
    }
    .into()
}

#[cfg(test)]
mod wrap_tests {
    use super::*;

    #[derive(Debug)]
    struct Sentinel;
    impl std::fmt::Display for Sentinel {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("refused")
        }
    }
    impl std::error::Error for Sentinel {}

    #[test]
    fn wrapping_reads_like_go_and_keeps_the_sentinel_visible() {
        let e = wrap("open", wrap("acquire licence", Sentinel.into()));
        assert_eq!(e.to_string(), "open: acquire licence: refused");
        assert!(is::<Sentinel>(&e));
        assert!(!is::<std::fmt::Error>(&e));
    }
}

/// A request that failed in transport (Go's `*url.Error`, which is a `net.Error`): a timeout, a refused or reset
/// connection, a failed TLS handshake. Look for it with [`is`]. It is not an answer from the server (an HTTP status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetError(pub String);

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NetError {}

/// `io.ErrUnexpectedEOF`: a stream that ended inside a unit that has to be whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnexpectedEof;

impl std::fmt::Display for UnexpectedEof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unexpected EOF")
    }
}

impl std::error::Error for UnexpectedEof {}

/// `aacstream.ErrLicenceRefused` (re-exported by `fairplay`): Apple's licence server answered with an error, refusing to
/// grant the key (a quality tier this client may not play, say), as opposed to a request that failed in transit. Look for
/// it with [`is`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LicenceRefused;

impl std::fmt::Display for LicenceRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("error in license response")
    }
}

impl std::error::Error for LicenceRefused {}
