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

/// An HTTP GET client. The playlist functions are written against this so tests can serve fixtures.
pub trait HttpGet: Send + Sync {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse>;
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
    fn fetch(&self, url: &str, headers: &[(String, String)]) -> Result<(u16, Box<dyn Read + Send>)> {
        let mut via: Vec<Hop> = Vec::new();
        let mut current = url.to_string();
        loop {
            let hop = Hop::of(&current).ok_or_else(|| anyhow!("parse {:?}: invalid URL", redact_url(&current)))?;
            let mut hdrs = headers.to_vec();
            if !via.is_empty() {
                check_redirect(&hop, &mut hdrs, &via).map_err(|e| anyhow!("Get {:?}: {e}", redact_url(&current)))?;
            }
            via.push(hop);
            let mut req = self.agent.get(&current);
            for (k, v) in &hdrs {
                req = req.header(k, v);
            }
            let resp = req.call().map_err(|e| anyhow!("Get {:?}: {e}", redact_url(&current)))?;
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
                continue;
            }
            return Ok((status, Box::new(resp.into_body().into_reader())));
        }
    }
}

impl HttpGet for Client {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        ctx.check().map_err(|e| anyhow!("Get {:?}: {e}", redact_url(url)))?;
        let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let (tx, rx) = mpsc::channel();
        let (client, url_owned) = (self.clone(), url.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(client.fetch(&url_owned, &headers));
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(r) => {
                    let (status, body) = r?;
                    return Ok(HttpResponse {
                        status,
                        body: Box::new(Ctxed {
                            ctx: ctx.clone(),
                            inner: body,
                        }),
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(e) = ctx.err() {
                        bail!("Get {:?}: {e}", redact_url(url));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Get {:?}: request thread ended", redact_url(url)),
            }
        }
    }
}

#[cfg(test)]
mod tests;
