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
        let (_tx, rx) = sync_channel(1);
        Arc::new(NullBackend {
            running: AtomicBool::new(false),
            rx: Mutex::new(Some(rx)),
        })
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
