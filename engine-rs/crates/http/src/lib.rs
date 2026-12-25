//! The blocking HTTP client the engine's playlist and catalog fetches use, a port of the policy Go's
//! `internal/safehttp` and `core/hls`'s `playlistClient` give an `http.Client`: a 15 s overall timeout, at most
//! ten redirects, no https-to-http downgrade, and the user's tokens stay with the host they were meant for.
//!
//! Cancellation: the request runs on a worker thread and the caller waits on the context, so cancelling (or a
//! deadline) returns at once; the worker is left to finish on its own timeout. Reading a body checks the
//! context before every read.

use std::io::Read;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_core::gourl;
use bad_apple_core::safehttp::{Hop, check_redirect, redact_url};

/// A response: its status and a body to read.
pub struct HttpResponse {
    pub status: u16,
    pub body: Box<dyn Read + Send>,
}

/// A response whose body is a long download: its status, the length the server declared (when it did) and a body.
pub struct StreamResponse {
    pub status: u16,
    pub content_length: Option<u64>,
    /// Every response header, names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Box<dyn Read + Send>,
}

/// `r`, a whole-file answer (status 200), as the answer to a request for `start` to `end`: the bytes before `start` are read and
/// dropped, the body stops after `end`, and the status is 206. Any other status is returned as it is.
fn take_range(mut r: StreamResponse, start: u64, end: Option<u64>) -> Result<StreamResponse> {
    if r.status != 200 {
        return Ok(r);
    }
    let remaining = r.content_length.map(|t| t.saturating_sub(start));
    std::io::copy(&mut std::io::Read::take(&mut r.body, start), &mut std::io::sink())?;
    let (body, length): (Box<dyn std::io::Read + Send>, Option<u64>) = match end {
        Some(e) => {
            let len = e.saturating_add(1).saturating_sub(start);
            (
                Box::new(std::io::Read::take(r.body, len)),
                remaining.map(|x| x.min(len)),
            )
        }
        None => (r.body, remaining),
    };
    Ok(StreamResponse {
        status: 206,
        content_length: length,
        headers: r.headers,
        body,
    })
}

/// A client for long downloads (a whole encrypted track): no overall timeout, because the caller watches the body
/// for stalls itself.
pub trait HttpStream: Send + Sync {
    fn get_stream(&self, ctx: &Context, url: &str) -> Result<StreamResponse>;

    /// The bytes of `url` from `start` (to `end`, inclusive, when given). The answer's `status` is 206 when the server sent only
    /// that range; a server that ignores `Range` sends the whole file with 200, which is what this default does too: it reads
    /// and drops the first `start` bytes so the body begins at `start` either way, and says 206.
    fn get_stream_range(&self, ctx: &Context, url: &str, start: u64, end: Option<u64>) -> Result<StreamResponse> {
        let r = self.get_stream(ctx, url)?;
        take_range(r, start, end)
    }
}

/// An HTTP GET client. The playlist functions are written against this so tests can serve fixtures.
pub trait HttpGet: Send + Sync {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse>;

    /// [`HttpGet::get`] that also returns the response headers (names in lower case). A client that does not keep them
    /// returns none.
    fn get_with_headers(
        &self,
        ctx: &Context,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<(HttpResponse, Vec<(String, String)>)> {
        self.get(ctx, url, headers).map(|r| (r, Vec::new()))
    }
}

/// An HTTP client that can also POST a body. The webplayback call is the only POST the engine makes.
pub trait HttpClient: HttpGet {
    fn post(&self, ctx: &Context, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpResponse>;
}

/// What one request gave: status, declared length, headers (names in lower case) and the body.
type Fetched = (u16, Option<u64>, Vec<(String, String)>, Box<dyn Read + Send>);

/// A request's method and body.
#[derive(Clone)]
enum Req {
    Get,
    Post(Vec<u8>),
}

impl Req {
    fn verb(&self) -> &'static str {
        match self {
            Req::Get => "Get",
            Req::Post(_) => "Post",
        }
    }
}

/// The client: an agent with redirects handled here, so the policy is the one above.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
}

impl Client {
    /// A client whose requests end after `timeout` in total (Go's `http.Client.Timeout`).
    pub fn new(timeout: Duration) -> Client {
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .timeout_connect(Some(Duration::from_secs(10)))
            // Kept open for the pages and pictures asked for side by side; ureq keeps three per host by itself.
            .max_idle_connections(32)
            .max_idle_connections_per_host(16)
            .build();
        Client {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    /// The download client of `core/fairplay` (`cbcsHTTPClient`): no overall timeout, 30 s to connect, IPv4 only (Apple's
    /// CDN publishes AAAA records that can resolve and still be unreachable). Compression is off: ureq is built
    /// without it. A body read that never ends is bounded at an hour so a stalled connection cannot hold a thread
    /// forever.
    pub fn streaming() -> Client {
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(None)
            .timeout_recv_body(Some(Duration::from_secs(3600)))
            .timeout_connect(Some(Duration::from_secs(30)))
            .ip_family(ureq::config::IpFamily::Ipv4Only)
            .build();
        Client {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    /// The music-video segment client (`mvHTTPClient`): IPv4 only, 10 s to connect, 15 s to the response headers, no
    /// overall timeout (a 14 MB segment at 2 Mbps takes about a minute; body reads end with the caller's context).
    /// A body read that never ends is bounded at an hour.
    pub fn mv() -> Client {
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(None)
            .timeout_recv_response(Some(Duration::from_secs(15)))
            .timeout_recv_body(Some(Duration::from_secs(3600)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .ip_family(ureq::config::IpFamily::Ipv4Only)
            .build();
        Client {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    /// The playlist client: 15 s overall, so a stalled CDN connection fails fast instead of hanging a session
    /// open past its caller's own deadline.
    pub fn playlist() -> Client {
        Client::new(Duration::from_secs(15))
    }
}

struct Ctxed<R> {
    ctx: Context,
    inner: R,
}

impl<R: Read> Read for Ctxed<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(e) = self.ctx.err() {
            return Err(std::io::Error::other(e));
        }
        self.inner.read(buf)
    }
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

impl Client {
    /// Follows redirects by Go's rules; runs on the worker thread.
    fn fetch(&self, mut req: Req, url: &str, headers: &[(String, String)]) -> Result<Fetched> {
        let mut via: Vec<Hop> = Vec::new();
        let mut current = url.to_string();
        let mut headers = headers.to_vec();
        loop {
            let hop = Hop::of(&current).ok_or_else(|| {
                anyhow::Error::new(bad_apple_core::NetError(format!(
                    "parse {:?}: invalid URL",
                    redact_url(&current)
                )))
            })?;
            if !via.is_empty() {
                check_redirect(&hop, &mut headers, &via).map_err(|e| {
                    anyhow::Error::new(bad_apple_core::NetError(format!(
                        "{} {:?}: {e}",
                        req.verb(),
                        redact_url(&current)
                    )))
                })?;
            }
            via.push(hop);
            let resp = match &req {
                Req::Get => {
                    let mut r = self.agent.get(&current);
                    for (k, v) in &headers {
                        r = r.header(k, v);
                    }
                    r.call()
                }
                Req::Post(body) => {
                    let mut r = self.agent.post(&current);
                    for (k, v) in &headers {
                        r = r.header(k, v);
                    }
                    r.send(&body[..])
                }
            }
            .map_err(|e| {
                anyhow::Error::new(bad_apple_core::NetError(format!(
                    "{} {:?}: {e}",
                    req.verb(),
                    redact_url(&current)
                )))
            })?;
            let status = resp.status().as_u16();
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            if is_redirect(status)
                && let Some(loc) = location
            {
                let base = gourl::parse(&current).map_err(|e| anyhow!("{e}"))?;
                current = base
                    .parse(&loc)
                    .map_err(|e| anyhow!("bad redirect location: {e}"))?
                    .string();
                // 301, 302 and 303 turn a POST into a GET without its body, and the headers that describe the body go
                if matches!(status, 301..=303) && matches!(req, Req::Post(_)) {
                    req = Req::Get;
                    headers.retain(|(k, _)| {
                        ![
                            "Content-Encoding",
                            "Content-Language",
                            "Content-Location",
                            "Content-Type",
                            "Content-Length",
                        ]
                        .iter()
                        .any(|h| h.eq_ignore_ascii_case(k))
                    });
                }
                continue;
            }
            let content_length = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            let response_headers = resp
                .headers()
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().to_string(),
                        String::from_utf8_lossy(v.as_bytes()).into_owned(),
                    )
                })
                .collect();
            return Ok((
                status,
                content_length,
                response_headers,
                Box::new(resp.into_body().into_reader()),
            ));
        }
    }
}

impl Client {
    /// Runs the request on a worker thread and waits for it or for the context, whichever ends first.
    fn run(&self, ctx: &Context, req: Req, url: &str, headers: &[(&str, &str)]) -> Result<StreamResponse> {
        let verb = req.verb();
        ctx.check().map_err(|e| anyhow!("{verb} {:?}: {e}", redact_url(url)))?;
        let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let (tx, rx) = mpsc::channel();
        let (client, url_owned) = (self.clone(), url.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(client.fetch(req, &url_owned, &headers));
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(r) => {
                    let (status, content_length, headers, body) = r?;
                    return Ok(StreamResponse {
                        status,
                        content_length,
                        headers,
                        body: Box::new(Ctxed {
                            ctx: ctx.clone(),
                            inner: body,
                        }),
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(e) = ctx.err() {
                        bail!("{verb} {:?}: {e}", redact_url(url));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("{verb} {:?}: request thread ended", redact_url(url))
                }
            }
        }
    }
}

impl HttpGet for Client {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        self.run(ctx, Req::Get, url, headers).map(|r| HttpResponse {
            status: r.status,
            body: r.body,
        })
    }

    fn get_with_headers(
        &self,
        ctx: &Context,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<(HttpResponse, Vec<(String, String)>)> {
        self.run(ctx, Req::Get, url, headers).map(|r| {
            (
                HttpResponse {
                    status: r.status,
                    body: r.body,
                },
                r.headers,
            )
        })
    }
}

impl HttpStream for Client {
    fn get_stream(&self, ctx: &Context, url: &str) -> Result<StreamResponse> {
        self.run(ctx, Req::Get, url, &[])
    }

    fn get_stream_range(&self, ctx: &Context, url: &str, start: u64, end: Option<u64>) -> Result<StreamResponse> {
        let range = match end {
            Some(e) => format!("bytes={start}-{e}"),
            None => format!("bytes={start}-"),
        };
        let r = self.run(ctx, Req::Get, url, &[("Range", range.as_str())])?;
        if r.status != 200 {
            return Ok(r);
        }
        // The server ignored the range and is sending the whole file: drop what comes before `start`.
        take_range(r, start, end)
    }
}

impl HttpClient for Client {
    fn post(&self, ctx: &Context, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpResponse> {
        self.run(ctx, Req::Post(body.to_vec()), url, headers)
            .map(|r| HttpResponse {
                status: r.status,
                body: r.body,
            })
    }
}

#[cfg(test)]
mod tests;
