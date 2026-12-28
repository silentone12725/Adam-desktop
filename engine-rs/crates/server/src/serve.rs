//! The HTTPS listener: loopback TLS (1.3), HTTP/1.1 and HTTP/2 by ALPN, the per-user check on every accepted connection, and
//! the bridge from `hyper` requests to the synchronous [`App`] pipeline.
//!
//! Limits as in Go: 10 s to read a request head, a 64 KiB header block, no write timeout (streams are long-lived).
//! A client going away cancels the request's context: dropping the response (or its body) cancels it.

use std::convert::Infallible;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskCx, Poll};
use std::time::Duration;

use bad_apple_core::context::{Canceller, Context};
use bytes::Bytes;
use http_body_util::{BodyExt, Limited};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::sync::{mpsc, watch};
use tokio_rustls::TlsAcceptor;

use crate::app::{App, Body as AppBody, Request};
use crate::headguard::HeadGuard;
use crate::peercred;
use crate::tls::LoopbackCert;

/// The largest request body read: the library sync's own limit (handlers apply their own, smaller ones).
const MAX_REQUEST_BODY: usize = 100 << 20;

/// Cancels a request's context when dropped: the connection ended, or the response was fully sent.
struct CancelOnDrop(Option<Canceller>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.cancel();
        }
    }
}

/// The response body: whole, or fed from a blocking reader.
enum RespBody {
    Full(Option<Bytes>),
    Chan {
        rx: mpsc::Receiver<io::Result<Bytes>>,
        _cancel: CancelOnDrop,
        /// Keeps the connection counted as busy for as long as the body is still being sent, so a paused player or a slow
        /// source does not read as an idle connection.
        busy: Option<Busy>,
    },
}

impl Body for RespBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut TaskCx<'_>) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        match &mut *self {
            RespBody::Full(b) => Poll::Ready(b.take().filter(|b| !b.is_empty()).map(|b| Ok(Frame::data(b)))),
            RespBody::Chan { rx, .. } => rx.poll_recv(cx).map(|o| o.map(|r| r.map(Frame::data))),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            RespBody::Full(b) => SizeHint::with_exact(b.as_ref().map_or(0, |b| b.len() as u64)),
            RespBody::Chan { .. } => SizeHint::default(),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, RespBody::Full(None))
    }
}

fn http_date() -> String {
    use time::format_description::well_known::Rfc2822;
    // IMF-fixdate: "Mon, 02 Jan 2006 15:04:05 GMT".
    let now = time::OffsetDateTime::now_utc();
    let s = now.format(&Rfc2822).unwrap_or_default();
    // Rfc2822 gives "+0000"; HTTP wants "GMT".
    s.replace(" +0000", " GMT")
}

async fn serve_request(app: Arc<App>, req: hyper::Request<Incoming>) -> Result<hyper::Response<RespBody>, Infallible> {
    let (parts, body) = req.into_parts();
    let (ctx, canceller) = Context::background().with_cancel();
    let guard = CancelOnDrop(Some(canceller));
    let mut headers: Vec<(String, String)> = Vec::new();
    for (k, v) in &parts.headers {
        headers.push((
            k.as_str().to_owned(),
            String::from_utf8_lossy(v.as_bytes()).into_owned(),
        ));
    }
    let host = parts
        .uri
        .authority()
        .map(|a| a.as_str().to_owned())
        .or_else(|| headers.iter().find(|(k, _)| k == "host").map(|(_, v)| v.clone()))
        .unwrap_or_default();
    let mut request = Request {
        method: parts.method.as_str().to_owned(),
        path: parts.uri.path().to_owned(),
        raw_query: parts.uri.query().unwrap_or("").to_owned(),
        host,
        headers,
        body: Vec::new(),
        params: Vec::new(),
        ctx: ctx.clone(),
    };
    // Refused (or a preflight) from the head alone: answered without reading the body.
    let early = app.screen(&request);
    let mut body_failed = false;
    if early.is_none() {
        let collected = tokio::time::timeout(BODY_TIMEOUT, Limited::new(body, MAX_REQUEST_BODY).collect())
            .await
            .unwrap_or_else(|_| Err(Box::new(io::Error::new(io::ErrorKind::TimedOut, "request body timed out")) as _));
        request.body = match collected {
            Ok(c) => c.to_bytes().to_vec(),
            // A body that cannot be read (bad chunk framing, a client that left) reaches the handler as an empty one, so
            // it answers with its own "bad request", as Go's does when its decoder fails.
            Err(e) if e.downcast_ref::<http_body_util::LengthLimitError>().is_none() => {
                body_failed = true;
                Vec::new()
            }
            Err(_) => {
                let mut r = hyper::Response::new(RespBody::Full(Some(Bytes::from_static(b"request body too large\n"))));
                *r.status_mut() = hyper::StatusCode::PAYLOAD_TOO_LARGE;
                return Ok(r);
            }
        };
    }
    let head = parts.method == hyper::Method::HEAD;
    // The handlers block (disk, network, a player): they run on the blocking pool, not on a runtime worker.
    let resp = match early {
        Some(r) => r,
        None => match tokio::task::spawn_blocking(move || app.handle(request)).await {
            Ok(r) => r,
            Err(_) => crate::app::Response::error(500, "internal server error"),
        },
    };

    let mut out = hyper::Response::builder().status(resp.status);
    if body_failed {
        // The unread rest of a broken body leaves the connection unusable, as in Go.
        out = out.header("Connection", "close");
    }
    for (k, v) in &resp.headers {
        out = out.header(k.as_str(), v.as_str());
    }
    out = out.header("Date", http_date());
    let body = match resp.body {
        AppBody::Empty => RespBody::Full(None),
        AppBody::Bytes(b) => RespBody::Full(Some(Bytes::from(b))),
        AppBody::Stream(r) if head => {
            drop(r);
            RespBody::Full(None)
        }
        AppBody::Stream(mut r) => {
            // Each open stream holds a blocking thread for as long as the client keeps it: past this many, a client that
            // opens them and never reads would leave no thread for any other request.
            let Ok(permit) = STREAMS.try_acquire() else {
                drop(r);
                let mut busy =
                    hyper::Response::new(RespBody::Full(Some(Bytes::from_static(b"too many open streams\n"))));
                *busy.status_mut() = hyper::StatusCode::SERVICE_UNAVAILABLE;
                busy.headers_mut()
                    .insert("Retry-After", hyper::header::HeaderValue::from_static("1"));
                return Ok(busy);
            };
            let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(4);
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let mut buf = vec![0u8; 64 << 10];
                loop {
                    match r.read(&mut buf) {
                        Ok(0) => return,
                        Ok(n) => {
                            if tx.blocking_send(Ok(Bytes::copy_from_slice(&buf[..n]))).is_err() {
                                return; // the client is gone
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => {
                            let _ = tx.blocking_send(Err(e));
                            return;
                        }
                    }
                }
            });
            RespBody::Chan {
                rx,
                _cancel: guard,
                busy: None,
            }
        }
    };
    let body = if head && matches!(body, RespBody::Chan { .. }) {
        RespBody::Full(None)
    } else {
        body
    };
    Ok(out
        .body(body)
        .unwrap_or_else(|_| hyper::Response::new(RespBody::Full(None))))
}

/// A running server. Stopping it (or dropping it) ends the accept loop and closes the connections gracefully.
pub struct Server {
    addr: SocketAddr,
    stop: watch::Sender<bool>,
    rt: Option<tokio::runtime::Runtime>,
    done: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl Server {
    /// The address bound (the port is the real one when 0 was asked for).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `Shutdown`: stops accepting, lets requests in flight finish for up to `grace`, then closes what is left.
    pub fn stop(mut self, grace: Duration) {
        let _ = self.stop.send(true);
        if let (Some(rt), Some(done)) = (self.rt.take(), self.done.take()) {
            let _ = rt.block_on(async { tokio::time::timeout(grace, done).await });
            rt.shutdown_timeout(Duration::from_millis(200));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

/// `tls.Config` for the loopback certificate: TLS 1.3 only (every client of this port speaks it), HTTP/2 and HTTP/1.1.
pub fn tls_config(c: &LoopbackCert) -> Result<rustls::ServerConfig, rustls::Error> {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(c.key_der()));
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(c.cert_der().to_vec())],
            key,
        )?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(cfg)
}

/// How long a connection may sit with nothing moving and no request in flight before it is closed (`IdleTimeout`).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Open response streams at once (audio, video, events). Blocking threads number 512 by default and every handler needs one.
const MAX_OPEN_STREAMS: usize = 256;
static STREAMS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_OPEN_STREAMS);

/// How long a client has to finish the TLS handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Open connections at once. A browser and the app use a handful; more is a client gone wrong or a flood.
const MAX_CONNECTIONS: usize = 1024;

/// How long a request body may take to arrive in full, a loopback transfer of at most [`MAX_REQUEST_BODY`].
const BODY_TIMEOUT: Duration = Duration::from_secs(60);

/// What a connection has been doing: when bytes last moved either way, and how many requests it is serving.
struct Activity {
    started: std::time::Instant,
    last_ms: std::sync::atomic::AtomicU64,
    inflight: std::sync::atomic::AtomicUsize,
}

/// One request being served on a connection: counted while it lives, so the idle timer leaves the connection alone.
struct Busy(Arc<Activity>);

impl Busy {
    fn new(act: &Arc<Activity>) -> Busy {
        act.inflight.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Busy(act.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.touch();
        self.0.inflight.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Activity {
    fn touch(&self) {
        let ms = self.started.elapsed().as_millis() as u64;
        self.last_ms.store(ms, std::sync::atomic::Ordering::Relaxed);
    }

    fn idle_for(&self) -> Option<Duration> {
        if self.inflight.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return None;
        }
        let last = self.last_ms.load(std::sync::atomic::Ordering::Relaxed);
        Some(self.started.elapsed().saturating_sub(Duration::from_millis(last)))
    }
}

/// The TLS stream of one connection, behind the head guard when it speaks HTTP/1.1.
enum MaybeGuarded<T> {
    Plain(T),
    Guarded(HeadGuard<T>),
}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> tokio::io::AsyncRead for MaybeGuarded<T> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut TaskCx<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            MaybeGuarded::Plain(t) => Pin::new(t).poll_read(cx, buf),
            MaybeGuarded::Guarded(g) => Pin::new(g).poll_read(cx, buf),
        }
    }
}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for MaybeGuarded<T> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut TaskCx<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            MaybeGuarded::Plain(t) => Pin::new(t).poll_write(cx, buf),
            MaybeGuarded::Guarded(g) => Pin::new(g).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskCx<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            MaybeGuarded::Plain(t) => Pin::new(t).poll_flush(cx),
            MaybeGuarded::Guarded(g) => Pin::new(g).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskCx<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            MaybeGuarded::Plain(t) => Pin::new(t).poll_shutdown(cx),
            MaybeGuarded::Guarded(g) => Pin::new(g).poll_shutdown(cx),
        }
    }
}

/// A connection that reports its traffic, so an idle keep-alive connection can be told from a busy one.
struct Watched<T> {
    inner: T,
    act: Arc<Activity>,
}

impl<T: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Watched<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskCx<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(r, Poll::Ready(Ok(()))) {
            self.act.touch();
        }
        r
    }
}

impl<T: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Watched<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut TaskCx<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        if matches!(r, Poll::Ready(Ok(_))) {
            self.act.touch();
        }
        r
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskCx<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskCx<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Resolves when the connection has been idle for `limit`.
async fn idle_expired(act: Arc<Activity>, limit: Duration) {
    let tick = (limit / 4).clamp(Duration::from_millis(20), Duration::from_secs(5));
    loop {
        tokio::time::sleep(tick).await;
        if act.idle_for().is_some_and(|d| d >= limit) {
            return;
        }
    }
}

/// Starts serving `app` on `127.0.0.1:port` (0 picks one). `check_peers` applies the per-user check to every connection.
pub fn start(app: Arc<App>, port: u16, cert: &LoopbackCert, check_peers: bool) -> io::Result<Server> {
    start_with_idle(app, port, cert, check_peers, IDLE_TIMEOUT)
}

/// [`start`] that runs `after_bind` once the port is this process's and before any connection is accepted.
pub fn start_after_bind(
    app: Arc<App>,
    port: u16,
    cert: &LoopbackCert,
    check_peers: bool,
    after_bind: impl FnOnce(),
) -> io::Result<Server> {
    start_inner(app, port, cert, check_peers, IDLE_TIMEOUT, after_bind)
}

/// [`start`] with its own idle timeout (a test makes it short).
pub fn start_with_idle(
    app: Arc<App>,
    port: u16,
    cert: &LoopbackCert,
    check_peers: bool,
    idle: Duration,
) -> io::Result<Server> {
    start_inner(app, port, cert, check_peers, idle, || {})
}

fn start_inner(
    app: Arc<App>,
    port: u16,
    cert: &LoopbackCert,
    check_peers: bool,
    idle: Duration,
    after_bind: impl FnOnce(),
) -> io::Result<Server> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    after_bind();
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let acceptor = TlsAcceptor::from(Arc::new(tls_config(cert).map_err(io::Error::other)?));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("adam-http")
        .build()?;
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let check = peercred::platform_checker(check_peers);
    rt.spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
            return;
        };
        let graceful = GracefulShutdown::new();
        let conns = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
        loop {
            let (stream, remote) = tokio::select! {
                r = listener.accept() => match r {
                    Ok(x) => x,
                    Err(_) => {
                        // Out of descriptors, say: retrying at once would spin a core until something is freed.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                },
                _ = stop_rx.changed() => break,
            };
            // Too many open connections: refuse the next one rather than let one client use up every descriptor.
            let Ok(slot) = conns.clone().try_acquire_owned() else {
                eprintln!("WARN refusing connection: too many open connections");
                continue;
            };
            let check = check.clone();
            let (app, acceptor) = (app.clone(), acceptor.clone());
            let mut builder = auto::Builder::new(TokioExecutor::new());
            builder
                .http1()
                // A request refused after earlier ones were read still gets those answered before the connection closes.
                .half_close(true)
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .max_buf_size(64 << 10)
                // Go limits a request head by bytes only; hyper's own default refuses the 101st header line.
                .max_headers(4096);
            let watch = graceful.watcher();
            tokio::spawn(async move {
                let _slot = slot;
                // The per-user check runs here, not in the accept loop, so a client that is about to be refused cannot hold
                // everyone else up while the check reads the connection table.
                if let Some(check) = check {
                    let local = stream.local_addr().ok();
                    let verdict = tokio::task::spawn_blocking(move || match local {
                        Some(l) => check(remote, l),
                        None => Err("not a TCP connection".to_owned()),
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    match verdict {
                        Ok(true) => {}
                        Ok(false) => {
                            eprintln!("WARN refusing connection from another user");
                            return;
                        }
                        Err(e) => {
                            eprintln!("WARN refusing connection: could not identify the client user err={e}");
                            return;
                        }
                    }
                }
                // A client that opens a connection and never speaks TLS must not hold it for ever.
                let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await else {
                    return;
                };
                // An HTTP/1.1 connection reads through Go's request-head rules; HTTP/2 has its own framing.
                let tls = if tls.get_ref().1.alpn_protocol() == Some(b"h2") {
                    MaybeGuarded::Plain(tls)
                } else {
                    MaybeGuarded::Guarded(HeadGuard::new(tls))
                };
                let act = Arc::new(Activity {
                    started: std::time::Instant::now(),
                    last_ms: std::sync::atomic::AtomicU64::new(0),
                    inflight: std::sync::atomic::AtomicUsize::new(0),
                });
                let io = TokioIo::new(Watched {
                    inner: tls,
                    act: act.clone(),
                });
                let a2 = act.clone();
                let svc = service_fn(move |req| {
                    let (app, act) = (app.clone(), a2.clone());
                    async move {
                        let busy = Busy::new(&act);
                        let mut r = serve_request(app, req).await;
                        // A streamed body outlives this call: the count moves into it and ends with the last byte sent.
                        if let Ok(resp) = &mut r
                            && let RespBody::Chan { busy: slot, .. } = resp.body_mut()
                        {
                            *slot = Some(busy);
                        }
                        r
                    }
                });
                let conn = builder.serve_connection_with_upgrades(io, svc).into_owned();
                // A keep-alive connection that has gone quiet is closed, as Go's IdleTimeout does.
                tokio::select! {
                    _ = watch.watch(conn) => {}
                    _ = idle_expired(act, idle) => {}
                }
            });
        }
        drop(listener);
        // Requests in flight get to finish; the caller bounds the wait.
        graceful.shutdown().await;
        let _ = done_tx.send(());
    });
    Ok(Server {
        addr,
        stop: stop_tx,
        rt: Some(rt),
        done: Some(done_rx),
    })
}

#[cfg(test)]
#[allow(deprecated)] // the test verifier names the ring provider's signature algorithms directly
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::app::Response;
    use crate::testutil::{connect, http1};
    use crate::tls::loopback_cert;

    /// `stop` blocks, so it runs off the runtime the test is driven by.
    async fn stop(srv: Server) {
        tokio::task::spawn_blocking(move || srv.stop(Duration::from_secs(2)))
            .await
            .unwrap();
    }

    fn app(seen: Arc<std::sync::Mutex<Option<Context>>>) -> Arc<App> {
        let mut a = App::new(0);
        a.mux.handle(
            "GET /api/v1/status",
            Arc::new(|_| Response::json(200, &serde_json::json!({"status": "ok"}))),
        );
        a.mux.handle(
            "GET /api/v1/stream",
            Arc::new(|_| {
                struct Chunks(u8);
                impl Read for Chunks {
                    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                        if self.0 == 3 {
                            return Ok(0);
                        }
                        self.0 += 1;
                        std::thread::sleep(Duration::from_millis(20));
                        let m = format!("chunk{}\n", self.0);
                        b[..m.len()].copy_from_slice(m.as_bytes());
                        Ok(m.len())
                    }
                }
                Response::new(200)
                    .header("Content-Type", "text/plain")
                    .body(AppBody::Stream(Box::new(Chunks(0))))
            }),
        );
        a.mux.handle(
            "GET /api/v1/stalled",
            Arc::new(|_| {
                // A source that goes quiet for longer than the idle timeout, as a CDN stall or a full player buffer does.
                struct Stall(u8);
                impl Read for Stall {
                    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                        self.0 += 1;
                        match self.0 {
                            1 => {
                                b[..6].copy_from_slice(b"first\n");
                                Ok(6)
                            }
                            2 => {
                                std::thread::sleep(Duration::from_millis(900));
                                b[..7].copy_from_slice(b"second\n");
                                Ok(7)
                            }
                            _ => Ok(0),
                        }
                    }
                }
                Response::new(200).body(AppBody::Stream(Box::new(Stall(0))))
            }),
        );
        a.mux.handle(
            "GET /api/v1/forever",
            Arc::new(move |r| {
                struct Never(Context);
                impl Read for Never {
                    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                        if self.0.err().is_some() {
                            return Ok(0);
                        }
                        std::thread::sleep(Duration::from_millis(10));
                        b[0] = b'.';
                        Ok(1)
                    }
                }
                *seen.lock().unwrap() = Some(r.ctx.clone());
                Response::new(200).body(AppBody::Stream(Box::new(Never(r.ctx.clone()))))
            }),
        );
        Arc::new(a)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_idle_connection_is_closed_and_a_busy_one_is_not() {
        let cert = loopback_cert().unwrap();
        let seen = Arc::new(std::sync::Mutex::new(None));
        let srv = start_with_idle(app(seen), 0, &cert, false, Duration::from_millis(300)).unwrap();
        let addr = srv.addr();
        // An idle keep-alive connection: one request, then silence.
        let mut s = connect(addr, cert.cert_der(), &[b"http/1.1"]).await;
        s.write_all(b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 4096];
        assert!(s.read(&mut buf).await.unwrap() > 0, "the answer");
        let closed = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match s.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
            }
        })
        .await;
        assert!(closed.is_ok(), "an idle connection stayed open past the idle timeout");
        // A stream that keeps writing outlives it.
        let text = http1(
            addr,
            cert.cert_der(),
            "GET /api/v1/stream HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(text.contains("chunk3"), "{text}");
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_response_stalled_past_the_idle_timeout_is_not_cut_off() {
        let cert = loopback_cert().unwrap();
        let srv = start_with_idle(app(Arc::default()), 0, &cert, false, Duration::from_millis(300)).unwrap();
        let text = http1(
            srv.addr(),
            cert.cert_der(),
            "GET /api/v1/stalled HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(text.contains("first") && text.contains("second"), "{text}");
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_request_is_answered_without_waiting_for_its_body() {
        let cert = loopback_cert().unwrap();
        let srv = start(app(Arc::default()), 0, &cert, false).unwrap();
        let mut s = connect(srv.addr(), cert.cert_der(), &[b"http/1.1"]).await;
        // The head promises 50 MB from a forbidden origin and no body ever follows.
        s.write_all(
            b"POST /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.test\r\nContent-Length: 50000000\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = [0u8; 1024];
        let n = tokio::time::timeout(Duration::from_secs(3), s.read(&mut buf))
            .await
            .expect("answered at once")
            .unwrap();
        assert!(
            String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 403"),
            "{:?}",
            &buf[..n]
        );
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_request_no_route_answers_gets_no_100_continue() {
        let cert = loopback_cert().unwrap();
        let srv = start(app(Arc::default()), 0, &cert, false).unwrap();
        let mut s = connect(srv.addr(), cert.cert_der(), &[b"http/1.1"]).await;
        s.write_all(b"POST /nope HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 2048];
        let n = tokio::time::timeout(Duration::from_secs(3), s.read(&mut buf))
            .await
            .expect("answered")
            .unwrap();
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(text.starts_with("HTTP/1.1 404"), "{text}");
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_serves_over_pinned_tls() {
        let cert = loopback_cert().unwrap();
        let srv = start(app(Arc::default()), 0, &cert, true).unwrap();
        let addr = srv.addr();
        let der = cert.cert_der().to_vec();

        let r = http1(
            addr,
            &der,
            &format!(
                "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                addr.port()
            ),
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 200 OK"), "{r}");
        assert!(
            r.contains("content-type: application/json") && r.contains("{\"status\":\"ok\"}"),
            "{r}"
        );
        assert!(
            r.to_lowercase()
                .contains("access-control-allow-origin: https://music.apple.com"),
            "{r}"
        );

        let r = http1(
            addr,
            &der,
            "GET /api/v1/status HTTP/1.1\r\nHost: evil.test\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 403") && r.contains("forbidden host"), "{r}");

        let r = http1(addr, &der, &format!("OPTIONS /anything HTTP/1.1\r\nHost: localhost:{}\r\nOrigin: https://music.apple.com\r\nConnection: close\r\n\r\n", addr.port())).await;
        assert!(r.starts_with("HTTP/1.1 204"), "{r}");

        let r = http1(
            addr,
            &der,
            "GET /nope HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 404") && r.contains("404 page not found"), "{r}");

        // HEAD: the headers of a GET, no body.
        let r = http1(
            addr,
            &der,
            "HEAD /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(
            r.starts_with("HTTP/1.1 200")
                && r.to_lowercase().contains("content-length: 16")
                && !r.contains("{\"status\""),
            "{r}"
        );
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_negotiates_http2_and_http1() {
        let cert = loopback_cert().unwrap();
        let srv = start(app(Arc::default()), 0, &cert, true).unwrap();
        let der = cert.cert_der().to_vec();
        let s = connect(srv.addr(), &der, &[b"h2", b"http/1.1"]).await;
        assert_eq!(s.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        let s = connect(srv.addr(), &der, &[b"http/1.1"]).await;
        assert_eq!(s.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_arrives_chunk_by_chunk() {
        let cert = loopback_cert().unwrap();
        let srv = start(app(Arc::default()), 0, &cert, true).unwrap();
        let r = http1(
            srv.addr(),
            cert.cert_der(),
            "GET /api/v1/stream HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(
            r.contains("chunk1\n") && r.contains("chunk2\n") && r.contains("chunk3\n"),
            "{r}"
        );
        assert!(r.to_lowercase().contains("transfer-encoding: chunked"), "{r}");
        stop(srv).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_going_away_cancels_the_request() {
        let cert = loopback_cert().unwrap();
        let seen: Arc<std::sync::Mutex<Option<Context>>> = Arc::default();
        let srv = start(app(seen.clone()), 0, &cert, true).unwrap();
        let mut s = connect(srv.addr(), cert.cert_der(), &[b"http/1.1"]).await;
        s.write_all(b"GET /api/v1/forever HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await;
        drop(s);
        for _ in 0..200 {
            if seen.lock().unwrap().as_ref().is_some_and(|c| c.err().is_some()) {
                stop(srv).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the request's context was not cancelled when the client left");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_server_stops_accepting() {
        let cert = loopback_cert().unwrap();
        let srv = start(app(Arc::default()), 0, &cert, true).unwrap();
        let addr = srv.addr();
        stop(srv).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let r = tokio::time::timeout(Duration::from_secs(1), tokio::net::TcpStream::connect(addr)).await;
        assert!(
            matches!(r, Ok(Err(_)) | Err(_)),
            "a stopped server accepted a connection"
        );
    }
}
