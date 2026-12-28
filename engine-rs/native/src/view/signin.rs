//! The Apple Account sign-in, the flow of the earlier Bad Apple app's account sheet: the form, the six-digit verification code (with Resend and the text-message route),
//! Apple's own dialogs (recovery options, "check your account information"), a wrong code, and a sign-in that ends
//! while a code is still being asked for. The engine does the signing in; this follows its status.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{Context, Window};

use super::App;
use crate::engine::{self, Auth, Challenge};

pub const CODE_LENGTH: usize = 6;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Form,
    Code,
    Choice,
}

pub struct SignIn {
    pub email: String,
    pub password: String,
    pub show_password: bool,
    /// One box per digit, and the box being typed in.
    pub code: [Option<char>; CODE_LENGTH],
    pub cursor: usize,
    /// The account signed in before: the sheet opens asking for its password.
    pub known_email: String,
    pub remember: bool,
    /// "Model (Android N)", shown under the form once the engine says.
    pub device: String,
    /// Counts wrong codes (each shakes the boxes) and reveals (each hides again on its own).
    pub shakes: usize,
    pub reveals: usize,
    /// 0 = email, 1 = password.
    pub field: usize,
    pub step: Step,
    /// Waiting on the engine or Apple.
    pub busy: bool,
    pub busy_label: &'static str,
    pub message: String,
    pub error: bool,
    /// Where a failure can be fixed (reset a password, accept terms).
    pub fix_url: Option<String>,
    pub challenge_id: Option<u64>,
    pub submitted_id: Option<u64>,
    pub dismissed: HashSet<u64>,
    /// The buttons of an Apple dialog, and whether it is the "check your account information" one.
    pub buttons: Vec<String>,
    pub choice_title: String,
    pub wrong_password_dialog: bool,
    /// The "Can't get to your devices?" options are showing.
    pub phone_options: bool,
}

impl SignIn {
    pub fn new() -> SignIn {
        SignIn {
            email: String::new(),
            password: String::new(),
            show_password: false,
            code: [None; CODE_LENGTH],
            cursor: 0,
            known_email: String::new(),
            remember: false,
            device: String::new(),
            shakes: 0,
            reveals: 0,
            field: 0,
            step: Step::Form,
            busy: false,
            busy_label: "",
            message: String::new(),
            error: false,
            fix_url: None,
            challenge_id: None,
            submitted_id: None,
            dismissed: HashSet::new(),
            buttons: Vec::new(),
            choice_title: String::new(),
            wrong_password_dialog: false,
            phone_options: false,
        }
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.message = crate::i18n::tr_message(&text.into());
        self.error = error;
        self.fix_url = None;
    }

    /// Back to the sign-in form as if newly shown for `known` (empty: no account).
    fn fresh_form(&mut self, known: String) {
        self.step = Step::Form;
        self.busy = false;
        self.submitted_id = None;
        self.field = usize::from(!known.is_empty());
        self.email.clone_from(&known);
        self.known_email = known;
        self.password.clear();
        self.show_password = false;
        self.remember = false;
    }

    /// The sign-in failed: Apple's words, else the engine's, else `otherwise`.
    fn fail(&mut self, a: &Auth, otherwise: &str, fresh: bool) {
        if fresh {
            self.fresh_form(String::new());
        }
        self.busy = false;
        let text = a
            .failure
            .as_ref()
            .map(|f| f.0.clone())
            .filter(|t| !t.is_empty())
            .or_else(|| Some(a.message.clone()).filter(|t| !t.is_empty()))
            .unwrap_or_else(|| otherwise.into());
        self.say(text, true);
        self.fix_url = a.failure.as_ref().and_then(|f| f.1.clone());
    }

    pub fn code_ready(&self) -> bool {
        self.code.iter().all(Option::is_some)
    }

    pub fn code_text(&self) -> String {
        self.code.iter().flatten().collect()
    }

    pub fn clear_code(&mut self) {
        self.code = [None; CODE_LENGTH];
        self.cursor = 0;
    }

    /// Digits typed or pasted into the current box spread over it and the ones after.
    pub fn spread(&mut self, text: &str) {
        let digits: Vec<char> = text.chars().filter(char::is_ascii_digit).take(CODE_LENGTH).collect();
        for (slot, d) in self.code.iter_mut().skip(self.cursor).zip(&digits) {
            *slot = Some(*d);
        }
        self.cursor = (self.cursor + digits.len()).min(CODE_LENGTH - 1);
    }
}

/// What the sheet does with an engine status (`promptAction` in the earlier sheet).
#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    Code,
    Choice,
    /// Apple asked again after a code was sent: the code was wrong.
    Retry,
    /// The sign-in finished.
    Close,
    Failed,
    /// The sign-in ended while the code was being asked for.
    Expired,
}

pub fn prompt_action(a: &Auth, s: &SignIn) -> Action {
    if a.ready || a.state == "signed_in" {
        return Action::Close;
    }
    let ch = a.challenge.as_ref();
    let id = ch.and_then(|c| c.id);
    let new_challenge =
        id.is_some() && id != s.challenge_id && id != s.submitted_id && !id.is_some_and(|i| s.dismissed.contains(&i));
    if a.state == "failed" && !new_challenge {
        return if s.step == Step::Code {
            Action::Expired
        } else {
            Action::Failed
        };
    }
    if id.is_some_and(|i| s.dismissed.contains(&i)) {
        return Action::None;
    }
    match ch.map(|c| c.kind.as_str()) {
        Some("two_factor") => {
            if s.step != Step::Code {
                Action::Code
            } else if s.submitted_id.is_some() && id != s.submitted_id {
                Action::Retry
            } else if s.submitted_id.is_none() && s.challenge_id.is_some() && id != s.challenge_id {
                Action::Code
            } else {
                Action::None
            }
        }
        Some("dialog_choice") => {
            if s.step != Step::Choice || (s.challenge_id.is_some() && id != s.challenge_id) {
                Action::Choice
            } else {
                Action::None
            }
        }
        _ => Action::None,
    }
}

/// Apple's "Check the account information you entered" dialog: exactly Retry and Cancel.
fn is_wrong_password_dialog(buttons: &[String]) -> bool {
    buttons.len() == 2
        && buttons.iter().any(|b| b.eq_ignore_ascii_case("retry"))
        && buttons.iter().any(|b| b.eq_ignore_ascii_case("cancel"))
}

const REVEAL: Duration = Duration::from_secs(8);

/// What the engine or Apple said about a refused request: the response's text, else its status.
fn refusal(error: &str) -> String {
    match error.split_once(": HTTP ") {
        Some((_, rest)) => match rest.split_once(' ') {
            Some((_, body)) if !body.is_empty() => body.to_owned(),
            _ => format!("HTTP {rest}"),
        },
        None => error.to_owned(),
    }
}

/// Whether a status was reported before `sent`, so it says nothing about the attempt made then.
fn older_than(status: &serde_json::Value, sent: time::OffsetDateTime) -> bool {
    status["timestamp"]
        .as_str()
        .and_then(|t| time::OffsetDateTime::parse(t, &time::format_description::well_known::Rfc3339).ok())
        .is_some_and(|at| at < sent - time::Duration::seconds(1))
}

/// Whether the password can be kept: in the desktop keyring, never in a file of our own.
pub fn keyring_available() -> bool {
    keyring::available()
}

/// Drops the remembered account and its password.
pub(super) fn forget_saved() {
    if let Some(email) = crate::prefs::get_str("apple_id") {
        keyring::clear(&email);
    }
    crate::prefs::remove("apple_id");
    crate::prefs::remove("apple_id_verified");
}

/// The desktop keyring (libsecret) through `secret-tool`; the password goes in on stdin, never on a command line.
#[cfg(not(test))]
mod keyring {
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn tool(args: &[&str], email: &str) -> Command {
        let mut c = Command::new("secret-tool");
        c.args(args).args(["application", "adam-native", "account", email]).stderr(Stdio::null());
        c
    }

    pub fn available() -> bool {
        static FOUND: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            cfg!(target_os = "linux")
                && std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("secret-tool").is_file()))
        });
        *FOUND
    }

    pub fn store(email: &str, password: &str) -> bool {
        if !available() {
            return false;
        }
        let Ok(mut child) = tool(&["store", "--label=Adam Apple Account"], email).stdin(Stdio::piped()).spawn() else {
            return false;
        };
        let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(password.as_bytes()).is_ok());
        child.wait().is_ok_and(|s| s.success()) && wrote
    }

    pub fn lookup(email: &str) -> Option<String> {
        let out = tool(&["lookup"], email).output().ok().filter(|o| o.status.success())?;
        String::from_utf8(out.stdout).ok().filter(|p| !p.is_empty())
    }

    pub fn clear(email: &str) {
        if available() {
            let _ = tool(&["clear"], email).status();
        }
    }
}

/// Tests never touch the real keyring.
#[cfg(test)]
mod keyring {
    use std::sync::Mutex;

    static SAVED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

    pub fn available() -> bool {
        true
    }

    pub fn store(email: &str, password: &str) -> bool {
        SAVED.lock().unwrap().push((email.into(), password.into()));
        true
    }

    pub fn lookup(email: &str) -> Option<String> {
        SAVED.lock().unwrap().iter().find(|s| s.0 == email).map(|s| s.1.clone())
    }

    pub fn clear(email: &str) {
        SAVED.lock().unwrap().retain(|s| s.0 != email);
    }
}

/// A session is there or on its way: a fresh sign-in would ask Apple for another code.
fn has_session(v: &serde_json::Value) -> bool {
    let st = &v["state"];
    st["fairplay"] == "ready"
        || st["session"] == "valid"
        || ["signing_in", "challenging", "signed_in"].iter().any(|a| st["authentication"] == *a)
}

#[derive(Debug, PartialEq)]
enum Outcome {
    SignedIn,
    NeedsCode,
    Rejected,
    /// The failure was not about the password, which is kept for another day.
    Kept,
}

/// What a status says about a sign-in nobody started; `None` while it is still going.
fn unattended_outcome(v: &serde_json::Value) -> Option<Outcome> {
    let auth = v["state"]["authentication"].as_str().unwrap_or("");
    let said = v["message"].as_str().unwrap_or("");
    if auth == "signed_in" || v["state"]["fairplay"] == "ready" {
        Some(Outcome::SignedIn)
    } else if auth == "challenging" || (auth == "signed_out" && said.to_ascii_lowercase().contains("cancel")) {
        Some(Outcome::NeedsCode)
    } else if auth == "failed" {
        let kind = v["failure"]["kind"].as_str().unwrap_or("");
        Some(if kind == "setup" || kind == "timeout" || said.contains("FairPlay setup: ") {
            Outcome::Kept
        } else {
            Outcome::Rejected
        })
    } else {
        None
    }
}

impl App {
    pub(super) fn open_signin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_signin(cx);
        window.focus(&self.focus, cx);
    }

    fn new_signin(&mut self, cx: &mut Context<Self>) {
        let mut s = SignIn::new();
        s.dismissed = self.signin_dismissed.clone();
        s.known_email = crate::prefs::get_str("apple_id").unwrap_or_default();
        if !s.known_email.is_empty() {
            s.email = s.known_email.clone();
            s.field = 1;
        }
        self.signin = Some(s);
        self.signin_pending = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let id = cx.background_executor().spawn(async { engine::identity() }).await;
            let _ = this.update(cx, |app, cx| {
                if let (Some(s), Some(id)) = (app.signin.as_mut(), id)
                    && !id.model.is_empty()
                {
                    s.device = format!("{} (Android {})", id.model, id.release);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The eye: shows the password, which hides itself again after a while.
    pub(super) fn signin_reveal(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.signin.as_mut() else { return };
        s.show_password = !s.show_password;
        s.reveals += 1;
        let at = s.reveals;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REVEAL).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(s) = app.signin.as_mut()
                    && s.reveals == at
                {
                    s.show_password = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "Change…" beside the device: the sheet closes and Settings opens where the model is chosen.
    pub(super) fn signin_change_device(&mut self, cx: &mut Context<Self>) {
        self.signin = None;
        self.signin_gen += 1;
        self.settings = super::settings::TABS.iter().position(|t| t.0 == "System and Data");
        self.refresh_settings(cx);
        cx.notify();
    }

    /// Apple accepted the sign-in: the email is kept to pre-fill the form, the password only when asked.
    fn keep_signin(&mut self) {
        let Some((email, password, remember)) = self.signin_pending.take() else { return };
        if email.chars().count() > 256 {
            return;
        }
        forget_saved();
        crate::prefs::set("apple_id", email.clone().into());
        if remember && password.chars().count() <= 256 && keyring::store(&email, &password) {
            crate::prefs::set("apple_id_verified", true.into());
        }
    }

    /// At launch: signs in again with the remembered password when the engine has no session.
    pub(super) fn sign_in_again(&mut self, cx: &mut Context<Self>) {
        if !crate::prefs::get_bool("apple_id_verified", false) {
            return;
        }
        if crate::prefs::get_str("apple_id").is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            // A moment for the engine to restore a session of its own.
            cx.background_executor().timer(Duration::from_millis(3500)).await;
            // Read again: the account may have been signed out or changed while this waited.
            if !crate::prefs::get_bool("apple_id_verified", false) {
                return;
            }
            let Some(email) = crate::prefs::get_str("apple_id") else { return };
            // A locked keyring asks for its password first: waited for off the UI thread.
            let account = email.clone();
            let Some(password) = cx.background_executor().spawn(async move { keyring::lookup(&account) }).await else { return };
            let Some(before) = cx.background_executor().spawn(async { engine::drm_status() }).await else { return };
            if has_session(&before) {
                return;
            }
            let account = email.clone();
            let sent_at = time::OffsetDateTime::now_utc();
            let sent = cx
                .background_executor()
                .spawn(async move { engine::sign_in_unattended(&account, &password).map_err(|e| e.to_string()) })
                .await;
            if let Err(e) = sent {
                if e.contains("HTTP 400") {
                    forget_saved();
                }
                return;
            }
            for _ in 0..240 {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let Some(now) = cx.background_executor().spawn(async { engine::drm_status() }).await else { continue };
                // What was reported before the engine took this attempt says nothing about it.
                if older_than(&now, sent_at) {
                    continue;
                }
                match unattended_outcome(&now) {
                    None => continue,
                    Some(Outcome::SignedIn) => {
                        let _ = this.update(cx, |app, cx| app.finish_signin(cx));
                    }
                    Some(Outcome::NeedsCode) => {
                        // It would ask again at every launch: the password goes, the email stays for the form.
                        keyring::clear(&email);
                        crate::prefs::remove("apple_id_verified");
                    }
                    Some(Outcome::Rejected) => forget_saved(),
                    Some(Outcome::Kept) => {}
                }
                return;
            }
        })
        .detach();
    }

    pub(super) fn signin_key(&mut self, ev: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let command = k.modifiers.control || k.modifiers.platform;
        let pasted = (command && k.key == "v").then(|| cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default());
        let Some(s) = self.signin.as_mut() else { return };
        if k.key == "escape" {
            return self.close_signin(cx);
        }
        if s.busy {
            return;
        }
        let typed = k.key_char.as_ref().and_then(|c| c.chars().next()).filter(|c| !command && !c.is_control());
        match s.step {
            Step::Choice => {}
            Step::Code => {
                match k.key.as_str() {
                    "enter" => return self.submit_signin(cx),
                    "backspace" => {
                        if s.code[s.cursor].is_none() && s.cursor > 0 {
                            s.cursor -= 1;
                        }
                        s.code[s.cursor] = None;
                    }
                    "left" => s.cursor = s.cursor.saturating_sub(1),
                    "right" => s.cursor = (s.cursor + 1).min(CODE_LENGTH - 1),
                    _ => {
                        let text = pasted.or_else(|| typed.filter(char::is_ascii_digit).map(String::from));
                        let Some(text) = text else { return };
                        s.spread(&text);
                        // The sixth digit sends the code.
                        if s.code_ready() {
                            cx.notify();
                            return self.submit_signin(cx);
                        }
                    }
                }
            }
            Step::Form => {
                let ready = !s.email.trim().is_empty() && !s.password.is_empty();
                match k.key.as_str() {
                    "enter" if ready => return self.submit_signin(cx),
                    "enter" => return,
                    "tab" => s.field = 1 - s.field.min(1),
                    key => {
                        let field = if s.field == 0 { &mut s.email } else { &mut s.password };
                        if key == "backspace" {
                            field.pop();
                        } else if let Some(t) = pasted {
                            field.push_str(t.lines().next().unwrap_or("").trim());
                        } else if let Some(c) = typed {
                            field.push(c);
                        } else {
                            return;
                        }
                        s.message.clear();
                        s.error = false;
                        s.fix_url = None;
                    }
                }
            }
        }
        cx.notify();
    }

    /// Esc or Cancel: stops a sign-in the engine is already running.
    pub(super) fn close_signin(&mut self, cx: &mut Context<Self>) {
        let running = self.signin.as_ref().is_some_and(|s| s.step != Step::Form || s.busy);
        if let Some(s) = self.signin.as_ref()
            && s.step != Step::Form
            && let Some(id) = s.challenge_id
        {
            self.signin_dismissed.insert(id);
        }
        self.signin = None;
        self.signin_pending = None;
        self.signin_gen += 1;
        if running {
            cx.background_executor()
                .spawn(async { engine::cancel_sign_in() })
                .detach();
        }
        cx.notify();
    }

    /// Enter, or the primary button.
    pub(super) fn submit_signin(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.signin.as_mut() else { return };
        if s.busy {
            return;
        }
        match s.step {
            Step::Form => {
                if s.email.trim().is_empty() || s.password.is_empty() {
                    return;
                }
                s.say("", false);
                s.busy = true;
                s.busy_label = "Signing In…";
                s.show_password = false;
                let (email, password) = (s.email.trim().to_owned(), s.password.clone());
                self.signin_pending = Some((email.clone(), password.clone(), s.remember));
                self.signin_gen += 1;
                let gen_id = self.signin_gen;
                cx.spawn(async move |this, cx| {
                    let sent = cx
                        .background_executor()
                        .spawn(async move { engine::sign_in(&email, &password).map_err(|e| e.to_string()) })
                        .await;
                    let go = this
                        .update(cx, |app, cx| {
                            if app.signin_gen != gen_id {
                                return false;
                            }
                            if let (Err(e), Some(s)) = (&sent, app.signin.as_mut()) {
                                s.busy = false;
                                s.say(refusal(e), true);
                                cx.notify();
                            }
                            sent.is_ok()
                        })
                        .unwrap_or(false);
                    if go {
                        App::watch_signin(this, gen_id, cx).await;
                    }
                })
                .detach();
            }
            Step::Code => {
                if !s.code_ready() {
                    return;
                }
                let code = s.code_text();
                s.say("", false);
                s.busy = true;
                s.busy_label = "Verifying…";
                // Marked answered before the request: Apple's re-ask can arrive before the POST returns.
                s.submitted_id = s.challenge_id;
                cx.notify();
                self.send_reply(code, true, cx);
            }
            Step::Choice => {}
        }
        cx.notify();
    }

    /// Sends a reply to the engine: a code, `__resend__`, `__cant_devices__` or a dialog button's index.
    fn send_reply(&mut self, reply: String, is_code: bool, cx: &mut Context<Self>) {
        let gen_id = self.signin_gen;
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move { engine::answer(&reply).is_ok() })
                .await;
            if ok {
                return;
            }
            let _ = this.update(cx, |app, cx| {
                if app.signin_gen != gen_id {
                    return;
                }
                if let Some(s) = app.signin.as_mut()
                    && s.step == Step::Code
                {
                    s.submitted_id = None;
                    s.busy = false;
                    s.say(
                        if is_code {
                            "Couldn’t send your code. Please try again."
                        } else {
                            "Couldn’t send that. Please try again."
                        },
                        true,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Resend code" and the text-message route.
    pub(super) fn signin_special(&mut self, reply: &'static str, label: &'static str, cx: &mut Context<Self>) {
        let Some(s) = self.signin.as_mut() else { return };
        if s.busy {
            return;
        }
        s.say("", false);
        s.busy = true;
        s.busy_label = label;
        s.phone_options = false;
        cx.notify();
        self.send_reply(reply.to_owned(), false, cx);
    }

    /// A button of an Apple dialog. Retry on the "check your account information" dialog ends the attempt and asks
    /// for the password again, because retrying with the one already sent would count as another wrong attempt.
    pub(super) fn signin_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(s) = self.signin.as_mut() else { return };
        if s.busy {
            return;
        }
        let label = s.buttons.get(index).cloned().unwrap_or_default();
        let wrong = s.wrong_password_dialog;
        let retry = wrong && label.eq_ignore_ascii_case("retry");
        let answered = s.challenge_id;
        let reply = if retry {
            s.buttons
                .iter()
                .position(|b| b.eq_ignore_ascii_case("cancel"))
                .unwrap_or(index)
        } else {
            index
        };
        s.busy = true;
        s.busy_label = "Sending…";
        s.submitted_id = s.challenge_id;
        let gen_id = self.signin_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move { engine::answer(&reply.to_string()).is_ok() })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.signin_gen != gen_id {
                    return;
                }
                let Some(s) = app.signin.as_mut() else { return };
                // The sheet has moved on: the engine's answer to this button no longer matters.
                if s.step != Step::Choice || s.challenge_id != answered {
                    return;
                }
                if !ok {
                    s.submitted_id = None;
                    s.busy = false;
                    s.say("Couldn’t send that. Please try again.", true);
                } else if retry {
                    if let Some(id) = answered {
                        s.dismissed.insert(id);
                        app.signin_dismissed.insert(id);
                    }
                    s.fresh_form(crate::prefs::get_str("apple_id").unwrap_or_default());
                    s.say("Check your Apple Account and password, then try again.", true);
                } else if wrong {
                    app.close_signin(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Follows the engine's sign-in until it succeeds, fails or the sheet closes.
    pub(super) async fn watch_signin(this: gpui::WeakEntity<Self>, gen_id: usize, cx: &mut gpui::AsyncApp) {
        loop {
            cx.background_executor().timer(Duration::from_millis(1000)).await;
            let auth = cx.background_executor().spawn(async { engine::auth() }).await;
            let keep = this
                .update(cx, |app, cx| {
                    if app.signin_gen != gen_id || app.signin.is_none() {
                        return false;
                    }
                    let Some(a) = auth else { return true };
                    app.on_auth(&a, cx)
                })
                .unwrap_or(false);
            if !keep {
                return;
            }
        }
    }

    /// What the Engine Account row goes by, as in Electron: signed in there means lossless can play now, not merely
    /// that a session is saved.
    pub(super) fn lossless_ready(&self) -> bool {
        engine::parse_auth(&self.drm_seen).is_some_and(|a| a.ready)
    }

    /// Follows the engine's sign-in for as long as the app runs, so a question Apple raises on its own is shown.
    pub(super) fn watch_drm(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let status = cx.background_executor().spawn(async { engine::drm_status() }).await;
                if let Some(mut v) = status {
                    // The session's age is new on every answer: left in, every look would be a change and a redraw.
                    if let Some(o) = v.as_object_mut() {
                        o.remove("sessionAgeMs");
                    }
                    let text = v.to_string();
                    let alive = this.update(cx, |app, cx| {
                        if app.drm_seen != text {
                            app.drm_seen.clone_from(&text);
                            cx.notify();
                            if let Some(a) = engine::parse_auth(&text) {
                                app.drm_event(&a, cx);
                            }
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(4)).await;
            }
        })
        .detach();
    }

    /// A change in the DRM state: it drives the open sheet, or opens it for a question Apple is asking.
    pub(super) fn drm_event(&mut self, a: &Auth, cx: &mut Context<Self>) {
        let kind = a.challenge.as_ref().map_or("", |c| c.kind.as_str());
        let credentials = kind == "credentials";
        if credentials && !self.asked_credentials {
            self.settings = Some(0);
            self.refresh_settings(cx);
            cx.notify();
        }
        self.asked_credentials = credentials;
        if self.signin.is_none() {
            let asked = a.challenge.as_ref().and_then(|c| c.id);
            let question = (kind == "two_factor" || kind == "dialog_choice")
                && !a.ready
                && a.state != "signed_in"
                && !asked.is_some_and(|id| self.signin_dismissed.contains(&id));
            if !question {
                return;
            }
            self.new_signin(cx);
            self.signin_focus = true;
        }
        self.on_auth(a, cx);
    }

    /// One engine status. Returns whether to keep watching.
    fn on_auth(&mut self, a: &Auth, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.signin.as_mut() else { return false };
        // The outcome of an answered wrong-password dialog can arrive before the reply's own answer.
        if s.step == Step::Choice && s.busy && s.wrong_password_dialog && s.submitted_id.is_some() && a.state == "failed" {
            return true;
        }
        let action = prompt_action(a, s);
        if let Some(c) = a
            .challenge
            .as_ref()
            .filter(|c| c.kind == "two_factor" || c.kind == "dialog_choice")
        {
            s.challenge_id = c.id;
        }
        match action {
            Action::None => {}
            Action::Code => {
                s.step = Step::Code;
                s.busy = false;
                s.submitted_id = None;
                s.clear_code();
                s.phone_options = false;
                s.password.clear();
                s.say("", false);
            }
            Action::Choice => {
                let c: &Challenge = a.challenge.as_ref().expect("a dialog has a challenge");
                s.step = Step::Choice;
                s.busy = false;
                s.buttons = c.buttons.clone();
                s.choice_title = if c.title.is_empty() {
                    "Recovery Options".into()
                } else {
                    c.title.clone()
                };
                s.wrong_password_dialog = is_wrong_password_dialog(&c.buttons);
                s.say("", false);
            }
            Action::Retry => {
                s.submitted_id = None;
                s.busy = false;
                s.clear_code();
                s.shakes += 1;
                s.say("That code wasn’t right. Enter the new one sent to your devices.", true);
            }
            Action::Close => {
                self.signin = None;
                self.keep_signin();
                self.finish_signin(cx);
                return false;
            }
            Action::Expired => {
                s.fail(a, "Sign-in ended before your code was accepted. Please sign in again.", true);
            }
            Action::Failed => {
                // A stale failure from an earlier attempt: nothing was submitted now.
                if !s.busy {
                    return true;
                }
                let fresh = s.step != Step::Form;
                s.fail(a, "Couldn’t sign in. Check your Apple Account and password.", fresh);
            }
        }
        cx.notify();
        true
    }

}

#[cfg(test)]
#[path = "signin_parity_tests.rs"]
mod parity_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(state: &str, kind: Option<&str>, id: u64) -> Auth {
        Auth {
            state: state.into(),
            challenge: kind.map(|k| Challenge {
                id: Some(id),
                kind: k.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_code_is_asked_for_then_a_new_challenge_after_a_submit_is_a_wrong_code() {
        let mut s = SignIn::new();
        assert_eq!(
            prompt_action(&auth("challenging", Some("two_factor"), 1), &s),
            Action::Code
        );
        s.step = Step::Code;
        s.challenge_id = Some(1);
        assert_eq!(
            prompt_action(&auth("challenging", Some("two_factor"), 1), &s),
            Action::None
        );
        s.submitted_id = Some(1);
        assert_eq!(
            prompt_action(&auth("challenging", Some("two_factor"), 2), &s),
            Action::Retry
        );
    }

    #[test]
    fn a_failure_while_the_code_is_open_expires_it() {
        let mut s = SignIn::new();
        s.step = Step::Code;
        s.challenge_id = Some(1);
        assert_eq!(
            prompt_action(&auth("failed", Some("two_factor"), 1), &s),
            Action::Expired
        );
        s.step = Step::Form;
        assert_eq!(prompt_action(&auth("failed", None, 0), &s), Action::Failed);
    }

    #[test]
    fn a_dismissed_challenge_is_not_reopened() {
        let mut s = SignIn::new();
        s.dismissed.insert(7);
        assert_eq!(
            prompt_action(&auth("challenging", Some("two_factor"), 7), &s),
            Action::None
        );
    }

    #[test]
    fn ready_closes_and_dialogs_open() {
        let s = SignIn::new();
        let mut a = auth("challenging", Some("dialog_choice"), 3);
        assert_eq!(prompt_action(&a, &s), Action::Choice);
        a.ready = true;
        assert_eq!(prompt_action(&a, &s), Action::Close);
    }

    #[test]
    fn digits_spread_from_the_box_being_typed_in() {
        let mut s = SignIn::new();
        s.cursor = 4;
        s.spread("9x8 7");
        assert_eq!((s.code_text(), s.cursor, s.code_ready()), ("98".to_owned(), 5, false));
        s.cursor = 0;
        s.spread("123456789");
        assert_eq!((s.code_text(), s.code_ready()), ("123456".to_owned(), true));
    }

    #[test]
    fn an_unattended_sign_in_keeps_or_drops_the_password_by_how_it_ends() {
        let v = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let of = |text: &str| unattended_outcome(&v(text));
        assert_eq!(of(r#"{"state":{"authentication":"signing_in"}}"#), None);
        assert_eq!(of(r#"{"state":{"authentication":"signed_in"}}"#), Some(Outcome::SignedIn));
        assert_eq!(of(r#"{"state":{"authentication":"challenging"}}"#), Some(Outcome::NeedsCode));
        assert_eq!(of(r#"{"state":{"authentication":"signed_out"},"message":"Cancelled"}"#), Some(Outcome::NeedsCode));
        assert_eq!(of(r#"{"state":{"authentication":"failed"}}"#), Some(Outcome::Rejected));
        assert_eq!(of(r#"{"state":{"authentication":"failed"},"failure":{"kind":"timeout"}}"#), Some(Outcome::Kept));
        assert!(has_session(&v(r#"{"state":{"session":"valid"}}"#)));
        assert!(!has_session(&v(r#"{"state":{"authentication":"signed_out"}}"#)));
    }

    #[test]
    fn the_wrong_password_dialog_is_retry_and_cancel() {
        assert!(is_wrong_password_dialog(&["Retry".into(), "Cancel".into()]));
        assert!(!is_wrong_password_dialog(&["Text Message".into(), "Cancel".into()]));
    }

    // ---- the sheet on the headless platform: typed with real key presses, steps driven by engine answers ----

    use gpui::{TestAppContext, VisualTestContext};

    fn sheet(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut VisualTestContext) {
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, false, "Tester".into(), cx));
        app.update_in(cx, |app, window, cx| {
            app.open_signin(window, cx);
            // Prefs are shared by every test in the process: an address another one signed in with is not ours.
            let s = app.signin.as_mut().unwrap();
            (s.email, s.known_email, s.field) = (String::new(), String::new(), 0);
        });
        cx.run_until_parked();
        (app, cx)
    }

    fn challenge(kind: &str, id: u64, buttons: &[&str]) -> Auth {
        Auth {
            state: "challenging".into(),
            challenge: Some(Challenge {
                id: Some(id),
                kind: kind.into(),
                title: String::new(),
                description: String::new(),
                buttons: buttons.iter().map(|b| b.to_string()).collect(),
            }),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn typing_fills_the_form_and_enter_without_both_fields_does_nothing(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        cx.simulate_keystrokes("t e s t");
        cx.simulate_keystrokes("enter");
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert_eq!((s.email.as_str(), s.field, s.busy), ("test", 0, false), "Enter waits for a filled form");
        });
        cx.simulate_keystrokes("tab");
        cx.simulate_keystrokes("p w");
        cx.simulate_keystrokes("backspace");
        cx.simulate_keystrokes("tab");
        cx.simulate_keystrokes("x");
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert_eq!((s.password.as_str(), s.email.as_str(), s.field), ("p", "testx", 0), "Tab goes back to the email");
        });
    }

    #[gpui::test]
    fn a_long_message_wraps_inside_the_sheet(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        let mut drawn = |message: &str| {
            app.update_in(cx, |a, _, cx| {
                let s = a.signin.as_mut().unwrap();
                (s.message, s.error) = (message.into(), true);
                cx.notify();
            });
            cx.run_until_parked();
            (cx.debug_bounds("si-msg").unwrap(), cx.debug_bounds("si-cancel").unwrap())
        };
        let (short, _) = drawn("No.");
        let (long, cancel) = drawn(
            "Sign-in is paused for 30 more minutes to protect your Apple Account from being locked. Reset your \
             password at iforgot.apple.com if you are unsure of it.",
        );
        assert!(long.size.width <= short.size.width, "no wider than the sheet: {long:?}");
        assert!(long.size.height > short.size.height * 2., "several lines: {long:?}");
        assert!(long.bottom() < cancel.top(), "above the buttons");
    }

    #[gpui::test]
    fn submitting_an_empty_form_does_nothing(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| a.submit_signin(cx));
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert!(!s.error && !s.busy && s.message.is_empty());
        });
        cx.run_until_parked();
    }

    /// With no engine (tests never reach one) a submitted sign-in comes back as a message in the form, not a hang.
    #[gpui::test]
    fn a_sign_in_the_engine_refuses_shows_its_error_and_stops_busy(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| {
            let s = a.signin.as_mut().unwrap();
            s.email = "someone@example.test".into();
            s.password = "not-a-real-password".into();
            a.submit_signin(cx);
            assert!(a.signin.as_ref().unwrap().busy, "the sheet shows it is working");
            // A second press while busy does nothing.
            a.submit_signin(cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert!(!s.busy && s.error && !s.message.is_empty(), "the failure is shown: {:?}", s.message);
            assert_eq!(s.step, Step::Form);
        });
    }

    #[gpui::test]
    fn a_code_step_takes_digits_only_and_submits_at_six(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| {
            let keep = a.on_auth(&challenge("two_factor", 1, &[]), cx);
            assert!(keep);
            assert_eq!(a.signin.as_ref().unwrap().step, Step::Code);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("1 x 2 3");
        cx.simulate_keystrokes("backspace");
        app.read_with(cx, |a, _| assert_eq!(a.signin.as_ref().unwrap().code_text(), "12"));
        cx.simulate_keystrokes("3 4 5 6");
        // The sixth digit sends the code; the engine is not there, so the sheet reports it and unlocks.
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert!(!s.busy && s.error, "a code that could not be sent is reported");
        });
    }

    #[gpui::test]
    fn the_engines_answers_move_the_sheet_between_its_steps(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| {
            // A dialog with buttons.
            assert!(a.on_auth(&challenge("dialog_choice", 5, &["Text Message", "Cancel"]), cx));
            let s = a.signin.as_ref().unwrap();
            assert_eq!(s.step, Step::Choice);
            assert_eq!(s.buttons, ["Text Message", "Cancel"]);
            assert!(!s.wrong_password_dialog);
            assert_eq!(s.choice_title, "Recovery Options");
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            // Apple's "check your account information" dialog.
            a.signin.as_mut().unwrap().dismissed.clear();
            assert!(a.on_auth(&challenge("dialog_choice", 6, &["Retry", "Cancel"]), cx));
            assert!(a.signin.as_ref().unwrap().wrong_password_dialog);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            // A new code challenge after one was submitted means the code was wrong.
            let s = a.signin.as_mut().unwrap();
            s.step = Step::Code;
            s.challenge_id = Some(1);
            s.submitted_id = Some(1);
            s.busy = true;
            assert!(a.on_auth(&challenge("two_factor", 2, &[]), cx));
            let s = a.signin.as_ref().unwrap();
            assert!(!s.busy && s.error && s.code_text().is_empty() && s.shakes == 1);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            // The sign-in failed while the sheet was waiting: the form stays, with Apple's words and a link.
            let s = a.signin.as_mut().unwrap();
            s.step = Step::Form;
            s.busy = true;
            let f = Auth {
                state: "failed".into(),
                failure: Some(("Apple said no".into(), Some("https://iforgot.apple.com".into()))),
                ..Default::default()
            };
            assert!(a.on_auth(&f, cx));
            let s = a.signin.as_ref().unwrap();
            assert_eq!((s.message.as_str(), s.fix_url.as_deref()), ("Apple said no", Some("https://iforgot.apple.com")));
            assert!(!s.busy);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            // The challenge ended while the code was being asked for.
            let s = a.signin.as_mut().unwrap();
            s.step = Step::Code;
            s.challenge_id = Some(9);
            let f = Auth { state: "failed".into(), ..challenge("two_factor", 9, &[]) };
            assert!(a.on_auth(&f, cx), "the sheet goes on listening");
            assert_eq!(a.signin.as_ref().unwrap().step, Step::Form);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_request_for_credentials_opens_settings_once(cx: &mut TestAppContext) {
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, false, "T".into(), cx));
        app.update_in(cx, |a, _, cx| {
            a.drm_event(&challenge("credentials", 1, &[]), cx);
            assert_eq!(a.settings, Some(0));
            a.settings = None;
            a.drm_event(&challenge("credentials", 1, &[]), cx);
            assert_eq!(a.settings, None, "closing it is respected");
        });
    }

    #[gpui::test]
    fn the_engine_is_watched_and_its_question_opens_the_sheet(cx: &mut TestAppContext) {
        let _e = crate::engine::fake::install(|_, _, _| {
            Some((200, r#"{"state":{"authentication":"challenging"},"challenge":{"id":3,"type":"two_factor"}}"#.into()))
        });
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, false, "T".into(), cx));
        app.update(cx, |a, cx| a.watch_drm(cx));
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert_eq!(a.signin.as_ref().map(|s| s.step), Some(Step::Code)));
    }

    #[test]
    fn a_refusal_is_the_engines_words_or_its_status() {
        assert_eq!(refusal("engine /api/v1/drm/authenticate: HTTP 503 no DRM here"), "no DRM here");
        assert_eq!(refusal("engine /api/v1/drm/authenticate: HTTP 503"), "HTTP 503");
        assert_eq!(refusal("no engine"), "no engine");
    }

    #[gpui::test]
    fn escape_closes_the_sheet_and_dismisses_its_challenge(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| {
            a.on_auth(&challenge("two_factor", 4, &[]), cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        app.read_with(cx, |a, _| assert!(a.signin.is_none()));
    }

    #[gpui::test]
    fn a_dialog_button_the_engine_cannot_take_is_reported(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| {
            a.on_auth(&challenge("dialog_choice", 5, &["Retry", "Cancel"]), cx);
            a.signin_choice(0, cx);
            assert!(a.signin.as_ref().unwrap().busy);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            let s = a.signin.as_ref().unwrap();
            assert!(!s.busy && s.error, "the send failed, so the buttons come back");
            a.on_auth(&challenge("two_factor", 6, &[]), cx);
            a.signin_special("__resend__", "Resending…", cx);
            assert!(a.signin.as_ref().unwrap().busy);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert!(a.signin.as_ref().unwrap().error));
    }

    /// At launch the remembered password is used only when the engine has no session, and what Apple says decides
    /// whether it is kept.
    #[gpui::test]
    fn a_remembered_sign_in_is_tried_once_the_engine_has_no_session(cx: &mut gpui::TestAppContext) {
        use std::sync::{Arc, Mutex};
        let _g = crate::prefs::test_lock();
        let status = Arc::new(Mutex::new(String::new()));
        let sent = Arc::new(Mutex::new(0));
        let (s2, n2) = (status.clone(), sent.clone());
        let _e = crate::engine::fake::install(move |_, path, _| {
            if path.ends_with("/drm/authenticate") {
                *n2.lock().unwrap() += 1;
                return Some((200, "{}".into()));
            }
            Some((200, s2.lock().unwrap().clone()))
        });
        let (app, cx) = cx.add_window_view(|_, cx| super::super::App::bare(crate::load::Source::New, true, "T".into(), cx));
        let run = |cx: &mut gpui::VisualTestContext, first: &str, then: &str| {
            crate::prefs::set("apple_id", "a@b.c".into());
            crate::prefs::set("apple_id_verified", true.into());
            super::keyring::store("a@b.c", "pw");
            *status.lock().unwrap() = first.into();
            app.update(cx, |a, cx| a.sign_in_again(cx));
            cx.executor().advance_clock(std::time::Duration::from_secs(4));
            cx.run_until_parked();
            *status.lock().unwrap() = then.into();
            for _ in 0..3 {
                cx.executor().advance_clock(std::time::Duration::from_secs(3));
                cx.run_until_parked();
            }
        };
        let out = r#"{"state":{"authentication":"signed_out"},"timestamp":"1"}"#;
        run(cx, r#"{"state":{"session":"valid"}}"#, out);
        assert_eq!(*sent.lock().unwrap(), 0, "a session is there already");
        run(cx, out, r#"{"state":{"authentication":"failed"},"timestamp":"2"}"#);
        assert_eq!(*sent.lock().unwrap(), 1);
        assert_eq!(crate::prefs::get_str("apple_id"), None, "a refused password is forgotten");
        run(cx, out, r#"{"state":{"authentication":"failed"},"failure":{"kind":"timeout"},"timestamp":"3"}"#);
        assert_eq!(crate::prefs::get_str("apple_id").as_deref(), Some("a@b.c"), "kept for another day");
        run(cx, out, r#"{"state":{"authentication":"challenging"},"timestamp":"4"}"#);
        assert!(!crate::prefs::get_bool("apple_id_verified", false), "a code is wanted: no more silent tries");
        super::forget_saved();
    }

    #[gpui::test]
    fn the_account_row_goes_by_whether_lossless_is_ready(cx: &mut gpui::TestAppContext) {
        let _l = crate::prefs::test_lock();
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
        for (status, ready) in [
            ("", false),
            (r#"{"state":{"authentication":"signed_in","session":"valid","fairplay":"starting"}}"#, false),
            (r#"{"state":{"fairplay":"ready"}}"#, true),
            (r#"{"capabilities":{"cbcs":true}}"#, true),
        ] {
            app.update(cx, |a, _| a.drm_seen = status.into());
            app.read_with(cx, |a, _| assert_eq!(a.lossless_ready(), ready, "{status}"));
        }
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    use crate::engine::fake;
    use crate::load::nettest::{self, json};
    use crate::view::render_tests::open;
    use gpui::TestAppContext;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static STAGE: AtomicUsize = AtomicUsize::new(0);

    fn status(stage: usize) -> String {
        let (state, chal) = match stage {
            0 => ("signing_in", ""),
            1 => ("challenging", r#","challenge":{"id":1,"type":"two_factor","title":"","description":"","metadata":{}}"#),
            2 => ("challenging", r#","challenge":{"id":2,"type":"two_factor","title":"","description":"","metadata":{}}"#),
            3 => ("challenging", r#","challenge":{"id":3,"type":"dialog_choice","title":"Check","description":"","metadata":{"buttons":"Retry\nCancel"}}"#),
            4 => ("failed", r#","failure":{"message":"Nope","url":"https://iforgot.apple.com"}"#),
            _ => ("signed_in", ""),
        };
        let fairplay = if stage >= 5 { "ready" } else { "starting" };
        format!(r#"{{"state":{{"authentication":"{state}","fairplay":"{fairplay}"}}{chal}}}"#)
    }

    fn flow_body(cx: &mut TestAppContext) {
        let _net = nettest::start(true, |_, p| crate::load::net_tests::rich("GET", p));
        let e = fake::install(|m, p, _| match (m, p) {
            ("GET", "/api/v1/drm/status") => Some((200, status(STAGE.load(Ordering::SeqCst)))),
            _ => Some((200, "{}".into())),
        });
        let (app, cx) = open(cx);
        STAGE.store(0, Ordering::SeqCst);
        let tick = |cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(1100));
            cx.run_until_parked();
        };
        app.update_in(cx, |a, _, cx| {
            a.signin = Some(SignIn::new());
            // Nothing typed: it asks for both.
            a.submit_signin(cx);
            if let Some(s) = a.signin.as_mut() {
                s.email = "me@example.com".into();
                s.password = "pw".into();
            }
            a.submit_signin(cx);
            a.submit_signin(cx);
        });
        cx.run_until_parked();
        // Apple asks for a code.
        STAGE.store(1, Ordering::SeqCst);
        tick(cx);
        app.read_with(cx, |a, _| assert!(a.signin.as_ref().is_none_or(|s| matches!(s.step, Step::Code))));
        app.update_in(cx, |a, _, cx| {
            a.submit_signin(cx);
            if let Some(s) = a.signin.as_mut() {
                s.spread("123456");
            }
            a.submit_signin(cx);
        });
        cx.run_until_parked();
        // A new challenge after the submit: the code was wrong.
        STAGE.store(2, Ordering::SeqCst);
        tick(cx);
        app.update_in(cx, |a, _, cx| {
            a.signin_special("__resend__", "Resending…", cx);
        });
        cx.run_until_parked();
        // A dialog with Retry: ends the attempt and asks again.
        STAGE.store(3, Ordering::SeqCst);
        tick(cx);
        app.update_in(cx, |a, _, cx| {
            if let Some(s) = a.signin.as_mut() {
                s.busy = false;
            }
            a.signin_choice(0, cx);
        });
        cx.run_until_parked();
        // A failure after a submit shows its reason.
        STAGE.store(4, Ordering::SeqCst);
        app.update_in(cx, |a, _, cx| {
            let mut s = SignIn::new();
            s.email = "me@example.com".into();
            s.password = "pw".into();
            a.signin = Some(s);
            a.submit_signin(cx);
        });
        tick(cx);
        // Success closes the sheet and loads the account.
        STAGE.store(5, Ordering::SeqCst);
        app.update_in(cx, |a, _, cx| {
            if let Some(s) = a.signin.as_mut() {
                s.busy = false;
            }
            a.submit_signin(cx);
        });
        tick(cx);
        tick(cx);
        app.update_in(cx, |a, _, cx| {
            a.close_signin(cx);
            // A dialog button when none is open, and a reply with the engine gone.
            a.signin_choice(0, cx);
        });
        drop(e);
        let _none = fake::none();
        app.update_in(cx, |a, _, cx| {
            a.signin = Some(SignIn::new());
            a.signin_special("__resend__", "Resending…", cx);
        });
        cx.run_until_parked();
        let _ = json("{}");
    }

    #[gpui::test]
    fn a_sign_in_runs_from_the_form_to_a_code_a_dialog_a_failure_and_success(cx: &mut TestAppContext) {
        flow_body(cx);
    }
}
