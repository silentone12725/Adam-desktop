//! `events.go`: what the backend tells the manager.

use crate::state::DrmSnapshot;

/// Wraps a [`DrmSnapshot`]. Every state transition emits a full snapshot rather than a delta, so a client reconnecting
/// to SSE has a complete picture without replaying history.
#[derive(Debug, Clone, PartialEq)]
pub struct DrmEvent {
    pub snapshot: DrmSnapshot,
    /// True when `Stop()` caused the exit, false for a crash. The manager uses it to skip crash handling when a stop is
    /// part of a planned credential relaunch.
    pub intentional: bool,
}

/// A semantic label for state transitions, used internally by the manager and the backends to route them. The SSE layer
/// always sends a full snapshot regardless of type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrmEventType {
    // lifecycle
    Started,
    Stopped,
    Crashed,
    Recovered,
    // authentication
    CredentialRequested,
    TwoFactorRequested,
    Authenticated,
    AuthenticationFailed,
    // lease and FairPlay
    LeaseRefreshing,
    LeaseRecovered,
    LeaseLost,
    // session
    SessionLoaded,
    SessionExpired,
    // log
    LogLine,
}
