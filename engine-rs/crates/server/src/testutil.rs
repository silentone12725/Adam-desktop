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
