//! `state.go`: the DRM subsystem's state, one independent axis per dimension, and the snapshot every event publishes.
//!
//! Vocabulary, kept apart on purpose: "signed in", "signed out" and "signing in" describe the ACCOUNT (authentication
//! only); "ready" describes a SERVICE that can do its job (the manager, or FairPlay decryption). FairPlay is ready only
//! once the account is signed in AND the library loaded, so a signed-in account does not imply ready.

use serde::Serialize;
use time::OffsetDateTime;

use crate::backend::AuthChallenge;
use crate::signin::SignInFailure;

macro_rules! axis {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
        pub enum $name {
            #[default]
            $($variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

axis!(
    /// The manager's own lifecycle, distinct from the backend's: it may be Ready while the backend is Stopped (lazy start).
    ManagerState { Unknown => "unknown", Disabled => "disabled", Initializing => "initializing", Ready => "ready", ShuttingDown => "shutting_down", Failed => "failed" }
);
axis!(
    /// The health of the backend runtime (the `libdrm_client` library), independent of whether the manager is configured.
    ProcessState { Unknown => "unknown", Stopped => "stopped", Starting => "starting", Running => "running", Failed => "failed" }
);
axis!(
    /// Where the authentication flow is. Challenging means the backend has emitted a challenge and waits for a reply.
    AuthState { Unknown => "unknown", SignedOut => "signed_out", SigningIn => "signing_in", Challenging => "challenging", SignedIn => "signed_in", Failed => "failed" }
);
axis!(FairPlayState { Unknown => "unknown", Initializing => "initializing", Ready => "ready", Failed => "failed" });
axis!(
    /// What the engine knows about session persistence. Valid needs a valid session database AND a recent successful
    /// DRM operation (or a successful GetAccount); files alone are not enough.
    SessionState { Unknown => "unknown", Empty => "empty", Valid => "valid", Expired => "expired" }
);
axis!(
    /// The lease recovery state machine. While Refreshing the backend gates new decryption requests.
    RecoveryState { Unknown => "unknown", Idle => "idle", Scheduled => "scheduled", Refreshing => "refreshing", Failed => "failed" }
);

/// A multi-dimensional snapshot of the DRM subsystem; every axis is an independent state dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct DrmState {
    pub manager: ManagerState,
    pub process: ProcessState,
    pub authentication: AuthState,
    pub fairplay: FairPlayState,
    pub session: SessionState,
    pub recovery: RecoveryState,
}

/// Feature availability, decoupled from process state: the backend may be Running while FairPlay is still Initializing,
/// in which case CBCS is false. ALAC, Atmos and HiRes also need CBCS and the right subscription tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct CapabilityState {
    pub cbcs: bool,
    pub alac: bool,
    pub atmos: bool,
    #[serde(rename = "hiRes")]
    pub hi_res: bool,
}

/// A complete, immutable point-in-time picture of the DRM subsystem. Every event publishes a full snapshot so a client
/// reconnecting to SSE has the whole picture without replaying history. `message` is log text, never parsed for state.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrmSnapshot {
    pub state: DrmState,
    pub capabilities: CapabilityState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge: Option<AuthChallenge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<SignInFailure>,
    #[serde(with = "time::serde::rfc3339")]
    pub timestamp: OffsetDateTime,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl Default for DrmSnapshot {
    fn default() -> DrmSnapshot {
        DrmSnapshot {
            state: DrmState::default(),
            capabilities: CapabilityState::default(),
            challenge: None,
            failure: None,
            // Go's zero time
            timestamp: time::macros::datetime!(0001-01-01 00:00 UTC),
            message: String::new(),
        }
    }
}

/// What a state string written by the wrapper stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StateFileResult {
    pub process: ProcessState,
    pub fairplay: FairPlayState,
    pub auth: AuthState,
    pub recovery: RecoveryState,
}

/// `ParseStateFile`: interprets the content of the `drm-state` file the wrapper writes; zero values when unrecognised.
pub fn parse_state_file(content: &str) -> StateFileResult {
    use AuthState as A;
    use FairPlayState as F;
    use ProcessState as P;
    use RecoveryState as R;
    let r = |process, fairplay, auth, recovery| StateFileResult {
        process,
        fairplay,
        auth,
        recovery,
    };
    match content.trim_matches(char::is_whitespace) {
        "STARTING" => r(P::Starting, F::Unknown, A::Unknown, R::Unknown),
        "LOGIN" => r(P::Starting, F::Unknown, A::SigningIn, R::Unknown),
        "WAITING_2FA" | "WAITING_DIALOG" => r(P::Starting, F::Unknown, A::Challenging, R::Unknown),
        "INITIALIZING_FAIRPLAY" => r(P::Running, F::Initializing, A::SignedIn, R::Unknown),
        "RUNNING" => r(P::Running, F::Ready, A::SignedIn, R::Idle),
        "RECOVERY" => r(P::Running, F::Ready, A::Unknown, R::Refreshing),
        "FAILED" => r(P::Failed, F::Unknown, A::Unknown, R::Unknown),
        "STOPPED" => r(P::Stopped, F::Unknown, A::Unknown, R::Unknown),
        _ => StateFileResult::default(),
    }
}

/// `SnapshotForStateString`: turns a state string written by the wrapper into the snapshot the manager merges.
///
/// The wrapper reports RUNNING as soon as the library is initialised, which is before any sign-in. Logged in is only
/// reported once hybris FairPlay has initialised (`hybris_ready`); until then the string carries no authentication state,
/// and FairPlay is capped at unknown. The challenging and logging-in states belong to the auth coordinator, which
/// announces them (with the challenge) and withdraws them in order; the wrapper's WAITING_* and LOGIN strings arrive on
/// another thread and must not move that state back.
pub fn snapshot_for_state_string(state: &str, hybris_ready: bool, now: OffsetDateTime) -> DrmSnapshot {
    let result = parse_state_file(state);
    let mut fairplay = result.fairplay;
    if !hybris_ready && fairplay == FairPlayState::Ready {
        fairplay = FairPlayState::Unknown;
    }
    let auth = if result.auth == AuthState::SignedIn && hybris_ready {
        AuthState::SignedIn
    } else {
        AuthState::Unknown
    };
    DrmSnapshot {
        state: DrmState {
            process: result.process,
            fairplay,
            authentication: auth,
            recovery: result.recovery,
            ..Default::default()
        },
        timestamp: now,
        message: format!("state change: {state}"),
        ..Default::default()
    }
}
