//! `auth.go`: the bridge between the engine's intent API (sign in, submit a code) and the backend's credential callbacks.
//!
//! 1. The manager stores credentials ([`AuthCoordinator::set_credentials`]) before starting the backend.
//! 2. The backend eventually calls [`AuthSource::challenge`].
//! 3. A credentials challenge returns `email\0password` at once; any other announces a snapshot with the challenge to SSE
//!    and blocks until [`AuthCoordinator::submit_reply`] or the context ends.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Result, anyhow};
use bad_apple_core::context::{Canceller, Context};

use crate::backend::{AuthChallenge, AuthChallengeType, AuthSource, Credentials};
use crate::signin::SignInCancelled;
use crate::state::{AuthState, DrmSnapshot, DrmState};

type Emitter = Arc<dyn Fn(DrmSnapshot) + Send + Sync>;

#[derive(Default)]
struct Inner {
    stored: Credentials,
    /// Present only while a challenge awaits a reply.
    pending: Option<(u64, SyncSender<String>)>,
    /// Numbers each announced challenge.
    seq: u64,
    /// Ends the challenge waiting in `pending`.
    cancel_pending: Option<Arc<Canceller>>,
    /// Further verification-code challenges fail at once until the next `set_credentials`.
    aborted: bool,
    /// The current sign-in runs without anyone to answer a challenge.
    unattended: bool,
}

pub struct AuthCoordinator {
    inner: Mutex<Inner>,
    emitter: Option<Emitter>,
}

impl AuthCoordinator {
    /// `emitter` broadcasts challenge snapshots to SSE clients.
    pub fn new(emitter: Option<Emitter>) -> AuthCoordinator {
        AuthCoordinator {
            inner: Mutex::default(),
            emitter,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, snap: DrmSnapshot) {
        if let Some(e) = &self.emitter {
            e(snap);
        }
    }

    /// Stores credentials for the next authentication attempt.
    pub fn set_credentials(&self, creds: Credentials) {
        let mut g = self.lock();
        g.unattended = creds.unattended;
        g.stored = creds;
        g.aborted = false;
    }

    /// Forgets the stored credentials once a sign-in attempt is over, so a later request for credentials cannot
    /// silently resubmit an old password.
    pub fn clear_credentials(&self) {
        let mut g = self.lock();
        g.stored = Credentials::default();
        g.unattended = false;
    }

    /// Ends a sign-in in progress: forgets the credentials, ends a pending verification-code challenge (the backend gets
    /// no code and that attempt fails) and refuses further code challenges until `set_credentials`.
    pub fn abort(&self) {
        let cancel = {
            let mut g = self.lock();
            g.stored = Credentials::default();
            g.aborted = true;
            g.cancel_pending.clone()
        };
        if let Some(c) = cancel {
            c.cancel();
        }
    }

    /// Delivers a challenge reply from the browser. Errors if no challenge is pending.
    pub fn submit_reply(&self, reply: &str) -> Result<()> {
        let mut g = self.lock();
        let Some((_, tx)) = g.pending.take() else {
            return Err(anyhow!("no authentication challenge pending"));
        };
        // A challenge accepts exactly one reply.
        tx.try_send(reply.to_string())
            .map_err(|_| anyhow!("authentication challenge already answered"))
    }

    #[cfg(test)]
    pub(crate) fn stored_for_test(&self) -> Credentials {
        self.lock().stored.clone()
    }

    /// Whether the backend is waiting for user input.
    pub fn pending(&self) -> bool {
        self.lock().pending.is_some()
    }

    fn challenging(&self, req: Option<AuthChallenge>) -> DrmSnapshot {
        DrmSnapshot {
            state: DrmState {
                authentication: AuthState::Challenging,
                ..Default::default()
            },
            challenge: req,
            ..Default::default()
        }
    }

    fn signing_in(&self) -> DrmSnapshot {
        DrmSnapshot {
            state: DrmState {
                authentication: AuthState::SigningIn,
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

impl AuthSource for AuthCoordinator {
    fn challenge(&self, ctx: &Context, req: &AuthChallenge) -> Result<String> {
        let mut req = req.clone();
        if req.kind == AuthChallengeType::Credentials {
            let (email, pass, aborted) = {
                let g = self.lock();
                (g.stored.email.clone(), g.stored.password.clone(), g.aborted)
            };
            if !email.is_empty() {
                return Ok(format!("{email}\0{pass}"));
            }
            if aborted {
                // A sign-out or shutdown ended the sign-in: do not raise a sign-in form for it.
                return Ok("\0".into());
            }
            // No credentials stored: announce it so the frontend shows the sign-in form, then return empty to let the
            // library's own auth error path fire.
            self.emit(self.challenging(Some(req)));
            return Ok("\0".into());
        }

        ctx.check().map_err(|e| anyhow!("{e}"))?;
        // Each challenge gets its own reply channel, registered before it is announced, so a reply sent right after the
        // announcement is accepted and a stale or duplicate one is rejected.
        let (tx, rx): (SyncSender<String>, Receiver<String>) = sync_channel(1);
        let (ctx, cancel) = ctx.with_cancel();
        let cancel = Arc::new(cancel);
        let my_seq = {
            let mut g = self.lock();
            if g.aborted || g.unattended {
                // Aborted by a logout, or an unattended sign-in Apple wants input for: nobody is announced a challenge, the
                // backend gets no code and that attempt ends as cancelled (not as a failed attempt).
                return Err(SignInCancelled.into());
            }
            if g.pending.is_some() {
                return Err(anyhow!("authentication challenge already pending"));
            }
            g.seq += 1;
            req.id = g.seq;
            let n = g.seq;
            g.pending = Some((n, tx));
            g.cancel_pending = Some(cancel.clone());
            n
        };
        let cleanup = |me: &AuthCoordinator| {
            let mut g = me.lock();
            // only if the pending one is still this challenge's
            if g.pending.as_ref().is_some_and(|(n, _)| *n == my_seq) {
                g.pending = None;
                g.cancel_pending = None;
            }
            cancel.cancel();
        };

        self.emit(self.challenging(Some(req)));

        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(reply) => {
                    // Answered: drop the challenge from the snapshot while Apple checks the reply, so a reloaded page does
                    // not ask for the same code again.
                    self.emit(self.signing_in());
                    cleanup(self);
                    return Ok(reply);
                }
                Err(_) => {
                    if let Some(e) = ctx.err() {
                        // Withdraw the challenge so the sign-in form does not keep asking for a code nobody can submit
                        // any more. After an abort the logout path owns the state.
                        let aborted = self.lock().aborted;
                        if !aborted {
                            self.emit(self.signing_in());
                        }
                        cleanup(self);
                        return Err(anyhow!("{e}"));
                    }
                }
            }
        }
    }
}
