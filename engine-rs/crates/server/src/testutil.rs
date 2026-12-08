//! Test doubles shared by the handler tests.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Mutex, atomic::AtomicBool};

use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::Conn;
use bad_apple_core::context::Context;
use bad_apple_drm::backend::{AccountInfo, AuthSource, BackendConfig, DrmBackend};
use bad_apple_drm::events::DrmEvent;
use bad_apple_drm::manager::{DrmManager, RestartPolicy};
use bad_apple_drm::session::SessionManager;

/// A backend that starts and stops and does nothing else.
pub struct NullBackend {
    running: AtomicBool,
    rx: Mutex<Option<Receiver<DrmEvent>>>,
}

impl NullBackend {
    pub fn new() -> Arc<NullBackend> {
        NullBackend::with_events().0
    }

    /// A backend and the sender of the events it reports (how a test moves the authentication state).
    pub fn with_events() -> (Arc<NullBackend>, std::sync::mpsc::SyncSender<DrmEvent>) {
        let (tx, rx) = sync_channel(4);
        (
            Arc::new(NullBackend {
                running: AtomicBool::new(false),
                rx: Mutex::new(Some(rx)),
            }),
            tx,
        )
    }
}

impl DrmBackend for NullBackend {
    fn start(&self, _: &Context, _: &BackendConfig) -> Result<()> {
        self.running.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn authenticate(&self, _: &Context) -> Result<()> {
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        self.running.store(false, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn running(&self) -> bool {
        self.running.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn set_auth_source(&self, _: Arc<dyn AuthSource>) {}

    fn get_m3u8(&self, _: &Context, _: u64) -> Result<String> {
        Err(anyhow!("null backend"))
    }

    fn get_account(&self, _: &Context) -> Result<AccountInfo> {
        Ok(AccountInfo::default())
    }

    fn get_progressive_mv_url(&self, _: &Context, _: u64) -> Result<(String, String)> {
        Err(anyhow!("null backend"))
    }

    fn decrypt_itun_samples(&self, _: &Context, _: u64, _: &[Vec<u8>]) -> Result<Vec<Vec<u8>>> {
        Err(anyhow!("null backend"))
    }

    fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn Conn>> {
        Err(anyhow!("null backend"))
    }

    fn events(&self) -> Receiver<DrmEvent> {
        self.rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| sync_channel(1).1)
    }
}

/// A DRM manager over a [`NullBackend`] and `dir`, and the sender of the backend's events.
pub fn drm_manager_with_events(dir: &std::path::Path) -> (Arc<DrmManager>, std::sync::mpsc::SyncSender<DrmEvent>) {
    let (backend, tx) = NullBackend::with_events();
    let cfg = BackendConfig {
        base_dir: dir.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let m = DrmManager::new(
        backend,
        Arc::new(SessionManager::new(dir)),
        None,
        cfg,
        RestartPolicy::default(),
    );
    (m, tx)
}

/// A DRM manager over a [`NullBackend`] and `dir`.
pub fn drm_manager(dir: &std::path::Path) -> Arc<DrmManager> {
    let cfg = BackendConfig {
        base_dir: dir.to_string_lossy().into_owned(),
        ..Default::default()
    };
    DrmManager::new(
        NullBackend::new(),
        Arc::new(SessionManager::new(dir)),
        None,
        cfg,
        RestartPolicy::default(),
    )
}

use std::io::{Read, Write};

use bad_apple_core::media::{Metadata, OpenRequest as MediaOpen, Provider, Session as MediaSession, Track};
use bad_apple_core::pipeline::{Codec, Source, Stream, StreamKind};

use crate::app::{App, Body, Request, Response, test_request};
use crate::engine::Engine;

/// A `Write`-style producer for a fake audio source.
pub type Producer = Arc<dyn Fn(&mut dyn Write) -> Result<()> + Send + Sync>;

struct FnSource(Producer);

impl Source for FnSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        ctx.check()?;
        (self.0)(w)
    }
}

/// Opens one audio "song" session whose bytes come from `stream`.
pub struct SongProvider {
    pub stream: Producer,
    pub codec: Codec,
    /// "song" or "mv".
    pub kind: &'static str,
}

impl Provider for SongProvider {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        let src: Arc<dyn Source> = Arc::new(FnSource(self.stream.clone()));
        let codec = self.codec;
        Ok(MediaSession {
            kind: self.kind.into(),
            metadata: Metadata::default(),
            tracks: vec![Track {
                kind: StreamKind::Audio,
                codec,
                codec_string: String::new(),
                sample_rate: 0,
                bit_depth: 0,
                bit_rate: 0,
                channel_count: 0,
                codec_mime_type: String::new(),
                spatial_audio: String::new(),
                open: Arc::new(move |_| {
                    Ok(Stream {
                        kind: StreamKind::Audio,
                        codec,
                        ..Stream::new(src.clone())
                    })
                }),
            }],
            ..Default::default()
        })
    }
}

/// Fails every open with `err`.
pub struct ErrProvider(pub String);

impl Provider for ErrProvider {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        Err(anyhow!("{}", self.0))
    }
}

/// An AAC song provider writing `payload`.
pub fn song(payload: &'static str) -> SongProvider {
    SongProvider {
        stream: Arc::new(move |w| Ok(w.write_all(payload.as_bytes())?)),
        codec: Codec::Aac,
        kind: "song",
    }
}

/// An engine over a playback manager on `provider` and a disk cache in a temp folder, with every route registered.
pub struct Rig {
    pub e: Arc<Engine>,
    pub app: App,
    pub _dir: tempfile::TempDir,
}

pub fn rig(provider: impl Provider + 'static) -> Rig {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut e = Engine::bare(20025);
    e.pm = Some(bad_apple_playback::Manager::new_with_provider(Arc::new(provider)));
    e.disk_cache = Some(bad_apple_diskcache::Cache::new(dir.path().join("cache")).expect("cache"));
    let e = Arc::new(e);
    let mut app = App::new(e.port);
    crate::handlers::register_all(&e, &mut app.mux, None);
    Rig { e, app, _dir: dir }
}

impl Rig {
    pub fn call(&self, method: &str, path: &str, body: &str) -> Response {
        self.call_with(method, path, body, &[])
    }

    pub fn call_with(&self, method: &str, path: &str, body: &str, headers: &[(&str, &str)]) -> Response {
        let (p, q) = path.split_once('?').unwrap_or((path, ""));
        let mut r: Request = test_request(method, p, "127.0.0.1:20025");
        r.raw_query = q.to_owned();
        r.body = body.as_bytes().to_vec();
        for (k, v) in headers {
            r.headers.push(((*k).to_owned(), (*v).to_owned()));
        }
        self.app.handle(r)
    }

    /// Opens a session straight on the manager.
    pub fn open(&self, asset: &str) -> Arc<bad_apple_playback::Session> {
        let pm = self.e.pm.as_ref().expect("pm");
        pm.open(
            &Context::background(),
            &bad_apple_playback::OpenRequest {
                asset_id: asset.into(),
                ..Default::default()
            },
        )
        .expect("open")
    }
}

/// Everything the response body holds, reading a stream to its end.
pub fn body_of(r: Response) -> Vec<u8> {
    match r.body {
        Body::Empty => Vec::new(),
        Body::Bytes(b) => b,
        Body::Stream(mut s) => {
            let mut out = Vec::new();
            let _ = s.read_to_end(&mut out);
            out
        }
    }
}

/// Polls `cond` for up to three seconds.
pub fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

/// Commits a small file into the cache under (`asset`, `qualifier`).
pub fn commit_cache_file(c: &bad_apple_diskcache::Cache, asset: &str, qualifier: &str) {
    let mut pw = c.begin_put(asset, qualifier).expect("put").expect("writer");
    pw.write_all(b"cached").expect("write");
    pw.commit().expect("commit");
}

// ── a client that pins the loopback certificate, as Electron does ──

use std::net::SocketAddr;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Pins one certificate by its DER, as Electron does: the loopback certificate is a CA, which a web verifier refuses as an
/// end entity.
#[derive(Debug)]
pub struct Pin(pub Vec<u8>);

#[allow(deprecated)]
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

pub async fn connect(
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
pub async fn http1(addr: SocketAddr, der: &[u8], raw: &str) -> String {
    let mut s = connect(addr, der, &[b"http/1.1"]).await;
    s.write_all(raw.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}
