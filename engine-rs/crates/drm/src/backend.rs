//! `backend.go` and `provider.go`: the interfaces between playback, the manager and the backend.
//!
//! Playback → [`DrmProvider`] → manager → [`DrmBackend`] → the `libdrm_client` backend. `DrmProvider` is the only
//! interface playback code uses; it knows nothing of transports.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use anyhow::Result;
use bad_apple_core::cbcs::Conn;
use bad_apple_core::context::Context;
use serde::Serialize;

use crate::events::DrmEvent;

/// The cached Apple Music account information.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AccountInfo {
    pub storefront_id: String,
    pub dev_token: String,
    pub music_token: String,
}

/// `ErrNotAuthenticated`: returned when no valid DRM session exists and auto-start is not possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAuthenticatedError;

impl std::fmt::Display for NotAuthenticatedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DRM session not authenticated")
    }
}

impl std::error::Error for NotAuthenticatedError {}

/// What playback code uses for DRM operations.
pub trait DrmProvider: Send + Sync {
    /// The HLS URL for an Apple Music adam ID.
    fn get_m3u8(&self, ctx: &Context, adam_id: u64) -> Result<String>;
    /// Cached account information (storefront, tokens).
    fn get_account(&self, ctx: &Context) -> Result<AccountInfo>;
    /// A progressive video download URL and its downloadKey (base64 FairPlay token; empty if not available).
    fn get_progressive_mv_url(&self, ctx: &Context, adam_id: u64) -> Result<(String, String)>;
}

/// The kind of authentication prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthChallengeType {
    /// Apple ID email and password. Reply: `email\0password`.
    Credentials,
    /// A 6-digit 2FA code.
    TwoFactor,
    /// Approval from a trusted device. Reply: "approved" or "denied". Metadata: device, timeout.
    DeviceApproval,
    /// A list of options from a dialog Apple raises during sign-in. Reply: the decimal button index.
    DialogChoice,
}

impl AuthChallengeType {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthChallengeType::Credentials => "credentials",
            AuthChallengeType::TwoFactor => "two_factor",
            AuthChallengeType::DeviceApproval => "device_approval",
            AuthChallengeType::DialogChoice => "dialog_choice",
        }
    }
}

impl Serialize for AuthChallengeType {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// A backend-neutral structured authentication prompt. New Apple challenges are handled by adding types and metadata
/// keys without changing the interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthChallenge {
    /// Numbers each announced challenge, so a client can tell Apple asking again (a wrong code) from the same challenge
    /// repeated in later snapshots.
    #[serde(skip_serializing_if = "is_zero")]
    pub id: u64,
    #[serde(rename = "type")]
    pub kind: AuthChallengeType,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Structured per-type fields, e.g. `{"issuer": "Apple ID"}`.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub metadata: std::collections::BTreeMap<String, String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Called by the backend when it needs authentication input. It blocks until the reply is submitted or the context ends.
pub trait AuthSource: Send + Sync {
    fn challenge(&self, ctx: &Context, req: &AuthChallenge) -> Result<String>;
}

/// Apple ID login information for a single authentication attempt. Held only in memory, never persisted.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Credentials {
    pub email: String,
    pub password: String,
    /// A sign-in nobody is watching (saved details tried at launch): when Apple wants a code or a choice, no prompt is
    /// shown and the sign-in ends as cancelled.
    pub unattended: bool,
}

impl Drop for Credentials {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.email.zeroize();
        self.password.zeroize();
    }
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never print the password
        f.debug_struct("Credentials")
            .field("email", &self.email)
            .field("password", &"<redacted>")
            .field("unattended", &self.unattended)
            .finish()
    }
}

/// What the backend needs to start.
#[derive(Debug, Clone, Default)]
pub struct BackendConfig {
    /// The directory holding `mpl_db/` and the derived token files.
    pub base_dir: String,
    /// The 9-field slash-separated device identifier passed to storeservicescore; the backend default if empty.
    pub device_info: String,
    /// The single-use Apple ID for a fresh login. Set by the manager for one start; never stored, so crash restarts
    /// always reuse the session.
    pub credentials: Credentials,
    /// Reports hi-res lossless as unavailable in the capability snapshot.
    pub disable_hi_res: bool,
}

/// The swappable transport interface; the sole implementation loads `libdrm_client` in-process.
///
/// Authentication is challenge-driven and backend-owned: the backend decides whether credentials are needed and asks the
/// [`AuthSource`] when they are; the manager only supplies them and signals intent by starting the backend.
pub trait DrmBackend: Send + Sync {
    /// Launches the backend. Used for both session reuse and fresh authentication.
    fn start(&self, ctx: &Context, cfg: &BackendConfig) -> Result<()>;
    /// Ensures an authenticated DRM context exists: an intent, not a mechanism. After it returns the backend can decrypt.
    fn authenticate(&self, ctx: &Context) -> Result<()>;
    /// Shuts the backend down (for restart and for logout). Does not clear `mpl_db`.
    fn stop(&self) -> Result<()>;
    /// Whether the backend is operational.
    fn running(&self) -> bool;
    /// Registers who answers challenges. Called before `start`.
    fn set_auth_source(&self, source: Arc<dyn AuthSource>);
    fn get_m3u8(&self, ctx: &Context, adam_id: u64) -> Result<String>;
    fn get_account(&self, ctx: &Context) -> Result<AccountInfo>;
    fn get_progressive_mv_url(&self, ctx: &Context, adam_id: u64) -> Result<(String, String)>;
    fn decrypt_itun_samples(&self, ctx: &Context, adam_id: u64, samples: &[Vec<u8>]) -> Result<Vec<Vec<u8>>>;
    /// Opens one CBCS decryption connection (satisfies `CbcsDialer`).
    fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn Conn>>;
    /// Where the backend finds the account when there are no credential files (the web session). Optional.
    fn set_account_fallback(&self, _f: Arc<dyn Fn() -> AccountInfo + Send + Sync>) {}
    /// Retries FairPlay initialisation with a fresh web token. Optional.
    fn retry_fairplay(&self, _mut_token: &str) {}
    /// Whether CBCS connections are in-process pipes (which lets the decrypt loop skip idle-based reconnects).
    fn in_process(&self) -> bool {
        false
    }
    /// The channel of events. It lives as long as the backend (not closed on `stop`); sends are non-blocking, so events
    /// are dropped if the consumer falls behind. Taken once, by the manager.
    fn events(&self) -> Receiver<DrmEvent>;
}
