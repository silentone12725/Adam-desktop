//! `signin_failure.go`: what a failed sign-in means to the UI, and the pause that protects the account from
//! repeated wrong passwords.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// `SetupErrorPrefix`: an installation problem (missing libraries) rather than the account.
pub const SETUP_ERROR_PREFIX: &str = "FairPlay setup: ";

/// `ErrSignInCancelled`: a sign-in ended because no verification code was given (the user cancelled, or the wait ran
/// out). It is not a failure of the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignInCancelled;

impl std::fmt::Display for SignInCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sign-in cancelled")
    }
}

impl std::error::Error for SignInCancelled {}

/// `IsSetupError`.
pub fn is_setup_error(msg: &str) -> bool {
    msg.contains(SETUP_ERROR_PREFIX)
}

/// Why a sign-in did not complete, in terms the UI can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    InvalidCredentials,
    Locked,
    Terms,
    NotStoreAccount,
    BadCode,
    Timeout,
    Setup,
    Unknown,
}

/// The classified outcome of a failed sign-in, published with the DRM snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInFailure {
    pub kind: FailureKind,
    /// Fit to show the user as it is.
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

fn failure(kind: FailureKind, message: &str, url: &str) -> SignInFailure {
    SignInFailure {
        kind,
        message: message.into(),
        url: url.into(),
    }
}

/// `ClassifySignInError`: turns what the backend reported (Apple's own wording where it gave some, the error's text)
/// into a [`SignInFailure`]. Matching is on Apple's text because its numeric error codes are not readable from the
/// library.
pub fn classify_sign_in_error(err: &str) -> SignInFailure {
    let raw = err.strip_prefix("authenticate: ").unwrap_or(err);
    if is_setup_error(err) {
        return failure(
            FailureKind::Setup,
            raw.strip_prefix(SETUP_ERROR_PREFIX).unwrap_or(raw),
            "",
        );
    }
    let t = go_lower(raw);
    let has = |subs: &[&str]| subs.iter().any(|s| t.contains(s));
    // Errors of this computer that read like Apple refusing the account: they must not start the sign-in pause.
    if has(&["too many open files", "database is locked"]) {
        failure(FailureKind::Unknown, raw, "")
    } else if has(&[
        "forgot your password",
        "more than once",
        "too many",
        "locked",
        "disabled",
        "temporarily locked",
        "temporarily disabled",
    ]) {
        failure(
            FailureKind::Locked,
            "Apple has blocked sign-ins for now after several wrong attempts. Wait a while, or reset your password, then try again.",
            "https://iforgot.apple.com",
        )
    } else if has(&["terms", "agree"]) {
        failure(
            FailureKind::Terms,
            "Apple needs you to accept its terms before this account can sign in. Accept them at account.apple.com, then try again.",
            "https://account.apple.com",
        )
    } else if has(&[
        "not yet been used",
        "has not been used",
        "never been used",
        "itunes store",
        "not been set up",
    ]) {
        failure(
            FailureKind::NotStoreAccount,
            "This Apple Account has not been used with Apple Music yet. Open music.apple.com, sign in once to set it up, then try again.",
            "https://music.apple.com",
        )
    } else if has(&["verification code"]) && has(&["incorrect", "invalid", "wrong", "expired", "not valid"]) {
        // A wrong code says nothing about the password: it must not count toward the wrong-password pause.
        failure(
            FailureKind::BadCode,
            "Apple did not accept that verification code. Sign in again to get a new one.",
            "",
        )
    } else if has(&[
        "check the account information",
        "incorrect",
        "invalid",
        "wrong password",
        "verification failed",
    ]) {
        failure(
            FailureKind::InvalidCredentials,
            "Apple did not accept that email and password. Check them and try again.",
            "https://iforgot.apple.com",
        )
    } else if has(&["timed out", "deadline exceeded", "did not answer"]) {
        failure(
            FailureKind::Timeout,
            "Apple did not answer in time. Check your connection and try again.",
            "",
        )
    } else if has(&["mzfinance.badlogin"]) {
        // Apple's message key, not words. It does not say whether the password or the code was refused, so it does
        // not count toward the wrong-password pause.
        failure(
            FailureKind::Unknown,
            "Apple did not accept the sign-in. Check your password and verification code, then try again.",
            "",
        )
    } else {
        failure(FailureKind::Unknown, raw, "")
    }
}

/// `strings.ToLower`: each rune on its own (Rust's `str::to_lowercase` also looks at context for a final sigma).
fn go_lower(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c == '\u{130}' {
                vec!['i', '\u{307}']
            } else {
                c.to_lowercase().collect()
            }
        })
        .collect()
}

// ── Attempt limiter ───────────────────────────────────────────────────────────
//
// Apple counts wrong passwords per account and answers "Forgot Your Password?" after two. The engine therefore stops
// sending sign-ins for a while after repeated rejections, also across restarts (restarting the app and trying again
// is how an account gets locked). The state lives in a file next to the session, which a sign-out leaves alone.

pub const PAUSE_FILE_NAME: &str = "signin-pause";
const MAX_WRONG_ATTEMPTS: u32 = 2;
const PAUSE_AFTER_WRONG: Duration = Duration::from_secs(15 * 60);
const PAUSE_AFTER_LOCKED: Duration = Duration::from_secs(30 * 60);
const WRONG_ATTEMPTS_EXPIRE: Duration = Duration::from_secs(24 * 3600);

/// Go's zero `time.Time`.
fn zero_time() -> OffsetDateTime {
    time::macros::datetime!(0001-01-01 00:00 UTC)
}

#[derive(Serialize, Deserialize, Clone)]
struct PauseState {
    #[serde(default)]
    failures: i64,
    #[serde(default = "zero_time", with = "time::serde::rfc3339")]
    last: OffsetDateTime,
    #[serde(default = "zero_time", with = "time::serde::rfc3339")]
    until: OffsetDateTime,
}

impl Default for PauseState {
    fn default() -> PauseState {
        PauseState {
            failures: 0,
            last: zero_time(),
            until: zero_time(),
        }
    }
}

/// `SignInPausedError`, returned by authenticate while sign-ins are paused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInPausedError {
    pub until: OffsetDateTime,
}

impl SignInPausedError {
    /// The message, measured from `now` (Go's `time.Until`).
    pub fn message_at(&self, now: OffsetDateTime) -> String {
        // time.Duration.Round(time.Minute): halves round away from zero
        let nanos = (self.until - now).whole_nanoseconds();
        let minute = 60_000_000_000i128;
        let rounded = if nanos >= 0 {
            (nanos + minute / 2) / minute
        } else {
            -((-nanos + minute / 2) / minute)
        };
        let minutes = rounded.max(1);
        format!(
            "Sign-in is paused for {minutes} more minutes to protect your Apple Account from being locked. Reset your password at iforgot.apple.com if you are unsure of it."
        )
    }
}

impl std::fmt::Display for SignInPausedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message_at(OffsetDateTime::now_utc()))
    }
}

impl std::error::Error for SignInPausedError {}

/// The part of Go's `SessionManager` the limiter uses: the DRM base directory.
pub struct PauseFile {
    base_dir: PathBuf,
}

impl PauseFile {
    pub fn new(base_dir: &Path) -> PauseFile {
        PauseFile {
            base_dir: base_dir.to_path_buf(),
        }
    }

    fn path(&self) -> PathBuf {
        self.base_dir.join(PAUSE_FILE_NAME)
    }

    fn read(&self) -> PauseState {
        fs::read(self.path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// `SignInPausedUntil`: when sign-ins resume; `None` means they are not paused.
    pub fn paused_until(&self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        let p = self.read();
        let until = shortened(p.until, p.last, std::env::var("ADAM_SIGNIN_PAUSE_SECS").ok().as_deref());
        (now < until).then_some(until)
    }

    /// `NoteSignInOutcome`: records how a sign-in ended. Only rejections count: a cancelled, timed-out or
    /// broken-install sign-in says nothing about the password.
    pub fn note_outcome(&self, success: bool, f: &SignInFailure, now: OffsetDateTime) {
        if success {
            let _ = fs::remove_file(self.path());
            return;
        }
        if f.kind != FailureKind::InvalidCredentials && f.kind != FailureKind::Locked {
            return;
        }
        // Two sign-ins failing together must both be counted: the read-modify-write is one step.
        static PAUSE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _held = PAUSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = self.read();
        let secs = |d: Duration| time::Duration::seconds(d.as_secs() as i64);
        if now - p.last > secs(WRONG_ATTEMPTS_EXPIRE) || (p.until != zero_time() && now > p.until) {
            p = PauseState::default();
        }
        p.failures += 1;
        p.last = now;
        if f.kind == FailureKind::Locked {
            p.until = now + secs(PAUSE_AFTER_LOCKED);
        } else if p.failures >= i64::from(MAX_WRONG_ATTEMPTS) {
            p.until = now + secs(PAUSE_AFTER_WRONG);
        }
        if let Ok(b) = serde_json::to_vec(&p) {
            let _ = write_private(&self.path(), &b);
        }
    }
}

/// For testing a sign-in: `ADAM_SIGNIN_PAUSE_SECS` ends a pause that many seconds after the last rejection, a pause
/// already saved included. It only ever shortens one. Apple's own count of wrong attempts is not affected.
fn shortened(until: OffsetDateTime, last: OffsetDateTime, secs: Option<&str>) -> OffsetDateTime {
    match secs.and_then(|s| s.parse::<u32>().ok()) {
        Some(n) if until != zero_time() => until.min(last + time::Duration::seconds(n.into())),
        _ => until,
    }
}

/// Writes a private file whole or not at all (a temp file, fsynced, renamed over the old one): a crash mid-write must not
/// leave half a file that reads back as "no failures yet".
pub(crate) fn write_private(path: &Path, b: &[u8]) -> std::io::Result<()> {
    crate::identity::write_private(path, b)
}

/// `setupError`: a sign-in failure about this installation (missing libraries) rather than the account. The app keeps a
/// saved password through such a failure, because retrying with it later can work.
pub fn setup_error(msg: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("{SETUP_ERROR_PREFIX}{msg}")
}

/// `verificationDigits`: keeps only the digits of a typed verification code, so "123 456", "123-456" and a pasted code with
/// a trailing newline all reach Apple as "123456".
pub fn verification_digits(code: &str) -> String {
    code.chars()
        .filter(|c| bad_apple_core::gounicode::is_digit(*c))
        .collect()
}

#[cfg(test)]
mod message_key_tests {
    use super::*;

    #[test]
    fn the_test_override_only_ever_shortens_a_pause() {
        let last = time::macros::datetime!(2026-01-01 00:00 UTC);
        let until = last + time::Duration::minutes(30);
        assert_eq!(shortened(until, last, Some("60")), last + time::Duration::minutes(1));
        for secs in [None, Some("x"), Some("-1"), Some("999999")] {
            assert_eq!(shortened(until, last, secs), until, "{secs:?}");
        }
        assert_eq!(shortened(zero_time(), last, Some("60")), zero_time());
    }

    #[test]
    fn apples_message_key_is_put_into_words_and_not_counted() {
        let f = classify_sign_in_error("authenticate: MZFinance.BadLogin.Configurator_message");
        assert_eq!(f.kind, FailureKind::Unknown);
        assert!(
            f.message.starts_with("Apple did not accept the sign-in."),
            "{}",
            f.message
        );
    }
}
