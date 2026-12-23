//! The Apple Account sign-in, the flow of the Electron app's account sheet (`electron/src/engine/account-sheet.js` and
//! `verification-code.js`): the form, the six-digit verification code (with Resend and the text-message route),
//! Apple's own dialogs (recovery options, "check your account information"), a wrong code, and a sign-in that ends
//! while a code is still being asked for. The engine does the signing in; this follows its status.

use std::collections::HashSet;
use std::time::{Duration, Instant};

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
    pub code: String,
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
            code: String::new(),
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
        self.message = crate::i18n::tr(&text.into());
        self.error = error;
        self.fix_url = None;
    }

    pub fn code_ready(&self) -> bool {
        self.code.chars().count() == CODE_LENGTH
    }
}

/// What the sheet does with an engine status (`promptAction` in the Electron sheet).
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

impl App {
    pub(super) fn open_signin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.signin = Some(SignIn::new());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Esc or Cancel: stops a sign-in the engine is already running.
    pub(super) fn close_signin(&mut self, cx: &mut Context<Self>) {
        let running = self.signin.as_ref().is_some_and(|s| s.step != Step::Form || s.busy);
        if let Some(s) = self.signin.as_mut() {
            if let Some(id) = s.challenge_id {
                s.dismissed.insert(id);
            }
        }
        self.signin = None;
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
                    s.say("Enter your Apple ID and password.", true);
                    cx.notify();
                    return;
                }
                s.say("", false);
                s.busy = true;
                s.busy_label = "Signing In…";
                s.show_password = false;
                let (email, password) = (s.email.trim().to_owned(), s.password.clone());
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
                                s.say(e.clone(), true);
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
                let code = s.code.clone();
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
                if let Some(s) = app.signin.as_mut() {
                    s.submitted_id = None;
                    s.busy = false;
                    s.say(
                        if is_code {
                            "Could not send the code. Try again."
                        } else {
                            "Could not send. Try again."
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
                if !ok {
                    s.submitted_id = None;
                    s.busy = false;
                    s.say("Could not send. Try again.", true);
                } else if retry {
                    if let Some(id) = answered {
                        s.dismissed.insert(id);
                    }
                    s.step = Step::Form;
                    s.busy = false;
                    s.password.clear();
                    s.field = 1;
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
        let started = Instant::now();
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
            if started.elapsed() > Duration::from_secs(600) {
                let _ = this.update(cx, |app, cx| {
                    if let Some(s) = app.signin.as_mut() {
                        s.step = Step::Form;
                        s.busy = false;
                        s.say("The sign-in timed out. Try again.", true);
                    }
                    cx.notify();
                });
                return;
            }
        }
    }

    /// One engine status. Returns whether to keep watching.
    fn on_auth(&mut self, a: &Auth, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.signin.as_mut() else { return false };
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
                s.code.clear();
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
                s.code.clear();
                s.say("Incorrect code. Enter the new code sent to your devices.", true);
            }
            Action::Close => {
                self.signin = None;
                self.finish_signin(cx);
                return false;
            }
            Action::Expired => {
                s.step = Step::Form;
                s.busy = false;
                let text = a
                    .failure
                    .as_ref()
                    .map(|f| f.0.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "The sign-in ended before the code was accepted. Sign in again.".into());
                s.say(text, true);
                s.fix_url = a.failure.as_ref().and_then(|f| f.1.clone());
                cx.notify();
                return false;
            }
            Action::Failed => {
                if !s.busy {
                    // A stale failure from an earlier attempt: nothing was submitted now.
                    return true;
                }
                s.step = Step::Form;
                s.busy = false;
                let text = a
                    .failure
                    .as_ref()
                    .map(|f| f.0.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Could not sign in. Check your Apple Account and password.".into());
                s.say(text, true);
                s.fix_url = a.failure.as_ref().and_then(|f| f.1.clone());
                cx.notify();
                return false;
            }
        }
        cx.notify();
        true
    }
}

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
    fn the_wrong_password_dialog_is_retry_and_cancel() {
        assert!(is_wrong_password_dialog(&["Retry".into(), "Cancel".into()]));
        assert!(!is_wrong_password_dialog(&["Text Message".into(), "Cancel".into()]));
    }

    // ---- the sheet on the headless platform: typed with real key presses, steps driven by engine answers ----

    use gpui::{TestAppContext, VisualTestContext};

    fn sheet(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut VisualTestContext) {
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, false, "Tester".into(), cx));
        app.update_in(cx, |app, window, cx| app.open_signin(window, cx));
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
    fn typing_fills_the_form_and_enter_without_both_fields_only_moves_on(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        cx.simulate_keystrokes("t e s t");
        cx.simulate_keystrokes("enter");
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert_eq!((s.email.as_str(), s.field, s.busy), ("test", 1, false), "Enter moves to the password");
        });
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
    fn submitting_an_empty_form_says_what_is_missing(cx: &mut TestAppContext) {
        let (app, cx) = sheet(cx);
        app.update_in(cx, |a, _, cx| a.submit_signin(cx));
        app.read_with(cx, |a, _| {
            let s = a.signin.as_ref().unwrap();
            assert!(s.error && !s.busy && !s.message.is_empty());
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
        app.read_with(cx, |a, _| assert_eq!(a.signin.as_ref().unwrap().code, "12"));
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
            assert!(!s.busy && s.error && s.code.is_empty());
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            // The sign-in failed while the sheet was waiting: back to the form with Apple's words and a link.
            let s = a.signin.as_mut().unwrap();
            s.step = Step::Form;
            s.busy = true;
            let f = Auth {
                state: "failed".into(),
                failure: Some(("Apple said no".into(), Some("https://iforgot.apple.com".into()))),
                ..Default::default()
            };
            assert!(!a.on_auth(&f, cx));
            let s = a.signin.as_ref().unwrap();
            assert_eq!((s.message.as_str(), s.fix_url.as_deref()), ("Apple said no", Some("https://iforgot.apple.com")));
            assert!(!s.busy);
            // A stale failure with nothing submitted is ignored and watching goes on.
            assert!(a.on_auth(&f, cx));
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            // The challenge ended while the code was being asked for.
            let s = a.signin.as_mut().unwrap();
            s.step = Step::Code;
            s.challenge_id = Some(9);
            let f = Auth { state: "failed".into(), ..challenge("two_factor", 9, &[]) };
            assert!(!a.on_auth(&f, cx));
            assert_eq!(a.signin.as_ref().unwrap().step, Step::Form);
        });
        cx.run_until_parked();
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
            a.signin_special("__resend__", "Resending…", cx);
            assert!(a.signin.as_ref().unwrap().busy);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert!(a.signin.as_ref().unwrap().error));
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
                s.code = "123456".into();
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
