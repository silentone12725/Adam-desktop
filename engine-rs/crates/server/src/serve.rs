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
use crate::peercred;
use crate::tls::LoopbackCert;

/// The largest request body read (handlers apply their own, smaller limits).
const MAX_REQUEST_BODY: usize = 64 << 20;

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
    let body = match Limited::new(body, MAX_REQUEST_BODY).collect().await {
        Ok(c) => c.to_bytes().to_vec(),
        Err(_) => {
            let mut r = hyper::Response::new(RespBody::Full(Some(Bytes::from_static(b"request body too large\n"))));
            *r.status_mut() = hyper::StatusCode::PAYLOAD_TOO_LARGE;
            return Ok(r);
        }
    };
    let request = Request {
        method: parts.method.as_str().to_owned(),
        path: parts.uri.path().to_owned(),
        raw_query: parts.uri.query().unwrap_or("").to_owned(),
        host,
        headers,
        body,
        params: Vec::new(),
        ctx: ctx.clone(),
    };
    let head = parts.method == hyper::Method::HEAD;
    // The handlers block (disk, network, a player): they run on the blocking pool, not on a runtime worker.
    let resp = match tokio::task::spawn_blocking(move || app.handle(request)).await {
        Ok(r) => r,
        Err(_) => crate::app::Response::error(500, "internal server error"),
    };

    let mut out = hyper::Response::builder().status(resp.status);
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
            let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(4);
            tokio::task::spawn_blocking(move || {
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
            RespBody::Chan { rx, _cancel: guard }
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
    let mut cfg = rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(c.cert_der().to_vec())],
            key,
        )?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(cfg)
}

/// Starts serving `app` on `127.0.0.1:port` (0 picks one). `check_peers` applies the per-user check to every connection.
pub fn start(app: Arc<App>, port: u16, cert: &LoopbackCert, check_peers: bool) -> io::Result<Server> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let acceptor = TlsAcceptor::from(Arc::new(tls_config(cert).map_err(io::Error::other)?));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("adam-http")
        .build()?;
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let paths = peercred::proc_net_paths();
    let euid = peercred::effective_uid();
    let check = check_peers && paths[0].exists();
    rt.spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
            return;
        };
        let graceful = GracefulShutdown::new();
        loop {
            let (stream, remote) = tokio::select! {
                r = listener.accept() => match r {
                    Ok(x) => x,
                    Err(_) => continue,
                },
                _ = stop_rx.changed() => break,
            };
            if check {
                let paths = paths.clone();
                let local = stream.local_addr().ok();
                let uid = tokio::task::spawn_blocking(move || match local {
                    Some(l) => peercred::peer_uid_for(remote, l, &paths),
                    None => Err("not a TCP connection".to_owned()),
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
                match uid {
                    Ok(u) if u == euid || u == 0 => {}
                    Ok(u) => {
                        eprintln!("WARN refusing connection from another user uid={u}");
                        continue;
                    }
                    Err(e) => {
                        eprintln!("WARN refusing connection: could not identify the client user err={e}");
                        continue;
                    }
                }
            }
            let (app, acceptor) = (app.clone(), acceptor.clone());
            let mut builder = auto::Builder::new(TokioExecutor::new());
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .max_buf_size(64 << 10);
            let watch = graceful.watcher();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else { return };
                let io = TokioIo::new(tls);
                let svc = service_fn(move |req| serve_request(app.clone(), req));
                let conn = builder.serve_connection_with_upgrades(io, svc).into_owned();
                let _ = watch.watch(conn).await;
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
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::app::Response;
    use crate::tls::loopback_cert;

    /// Pins one certificate by its DER, as Electron does: the loopback certificate is a CA, which a web verifier refuses as an
    /// end entity.
    #[derive(Debug)]
    struct Pin(Vec<u8>);

    impl ServerCertVerifier for Pin {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            if end_entity.as_ref() == self.0.as_slice() {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::General("not the pinned certificate".into()))
            }
        }

        fn verify_tls12_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature_with_raw_key(
                m,
                &rustls::pki_types::SubjectPublicKeyInfoDer::from(c.as_ref().to_vec()),
                d,
                &rustls::crypto::ring::default_provider().signature_verification_algorithms,
            )
            .map_err(|_| rustls::Error::General("tls12 unsupported".into()))
        }

        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                m,
                c,
                d,
                &rustls::crypto::ring::default_provider().signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    /// `stop` blocks, so it runs off the runtime the test is driven by.
    async fn stop(srv: Server) {
        tokio::task::spawn_blocking(move || srv.stop(Duration::from_secs(2)))
            .await
            .unwrap();
    }

    async fn connect(
        addr: SocketAddr,
        der: &[u8],
        alpn: &[&[u8]],
    ) -> tokio_rustls::client::TlsStream<tokio::net::TcpStream> {
        let mut cfg = rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(der.to_vec())))
            .with_no_client_auth();
        cfg.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tokio_rustls::TlsConnector::from(Arc::new(cfg))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .expect("the handshake with the pinned certificate")
    }

    /// One HTTP/1.1 request, read to the close.
    async fn http1(addr: SocketAddr, der: &[u8], raw: &str) -> String {
        let mut s = connect(addr, der, &[b"http/1.1"]).await;
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
        String::from_utf8_lossy(&out).into_owned()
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
