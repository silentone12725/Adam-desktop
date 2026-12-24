//! The sign-in does what the Electron app's does. `signin_parity.json` is produced by running that app's own code
//! (`electron/test/signin-parity.test.mjs`); each scenario is replayed here and compared step by step. Text the app
//! writes itself is compared only as present (`*`); text from Apple or the engine must be the same.

use std::sync::{Arc, Mutex};

use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use super::{App, Step, keyring};
use crate::engine::{self, fake};

fn fixture() -> Value {
    serde_json::from_str(include_str!("signin_parity.json")).expect("the fixture is JSON")
}

fn own(text: &str) -> String {
    if text.is_empty() || text.contains("SERVER") {
        text.into()
    } else {
        "*".into()
    }
}

/// What the Electron run records after a step, read from the native sheet.
fn observe(app: &App, calls: Vec<Value>) -> Value {
    let saved = crate::prefs::get_str("apple_id_parity_saved").map_or(Value::Null, |email| {
        let kept = crate::prefs::get_bool("apple_id_verified", false);
        json!({ "email": email, "password": if kept { keyring::lookup(&email) } else { None } })
    });
    let mut out = json!({ "calls": calls, "saved": saved, "open": app.signin.is_some() });
    let Some(s) = app.signin.as_ref() else { return out };
    let (view, title) = match s.step {
        Step::Form if s.known_email.is_empty() => ("form", "Sign in with your Apple Account".to_owned()),
        Step::Form => ("form", "Sign-In Required".to_owned()),
        Step::Code => ("code", "Enter Verification Code".to_owned()),
        Step::Choice => ("choice", s.choice_title.clone()),
    };
    let more = match s.step {
        Step::Form => json!({ "email": s.email, "password": s.password, "remember": s.remember, "busy": s.busy }),
        Step::Code => json!({ "code": s.code_text(), "busy": s.busy }),
        Step::Choice => json!({ "buttons": s.buttons }),
    };
    let both = json!({ "view": view, "title": title, "message": own(&s.message), "error": s.error && !s.message.is_empty() });
    for part in [both, more] {
        out.as_object_mut().unwrap().extend(part.as_object().unwrap().clone());
    }
    out
}

struct Engine {
    calls: Vec<Value>,
    sign_in_error: Option<String>,
    reply_ok: bool,
}

fn run_scenario(cx: &mut TestAppContext, name: &str, steps: &[Value]) {
    for key in ["apple_id", "apple_id_verified", "apple_id_parity_saved"] {
        crate::prefs::remove(key);
    }
    let state = Arc::new(Mutex::new(Engine { calls: Vec::new(), sign_in_error: None, reply_ok: true }));
    let at = state.clone();
    let _engine = fake::install(move |_, path, body| {
        let mut e = at.lock().unwrap();
        let text = |k: &str| body.map_or(Value::Null, |b| b[k].clone());
        match path {
            "/api/v1/drm/authenticate" => {
                e.calls.push(json!(["authenticate", text("email"), text("password")]));
                Some(e.sign_in_error.clone().map_or((202, "{}".into()), |why| (400, why)))
            }
            "/api/v1/drm/challenge" => {
                e.calls.push(json!(["challenge", text("reply")]));
                Some((if e.reply_ok { 200 } else { 500 }, "{}".into()))
            }
            "/api/v1/drm/authenticate/cancel" => {
                e.calls.push(json!(["cancel"]));
                Some((200, "{}".into()))
            }
            _ => Some((200, "{}".into())),
        }
    });
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, false, "T".into(), cx));
    let mut held = false;
    for (n, step) in steps.iter().enumerate() {
        let (op, arg) = (step["do"][0].as_str().unwrap(), &step["do"][1]);
        let typed = arg.as_str().unwrap_or("").to_owned();
        match op {
            "saved" => crate::prefs::set("apple_id", typed.into()),
            "open" => app.update_in(cx, |a, window, cx| a.open_signin(window, cx)),
            "email" | "password" => app.update_in(cx, |a, _, _| {
                let s = a.signin.as_mut().unwrap();
                if op == "email" {
                    s.email = typed.clone();
                } else {
                    s.password = typed.clone();
                }
                // Typing clears what the sheet was saying (`signin_key`, pressed below in its own tests).
                s.message.clear();
                s.error = false;
            }),
            "remember" => app.update_in(cx, |a, _, _| {
                let s = a.signin.as_mut().unwrap();
                s.remember = !s.remember;
            }),
            "signInError" => state.lock().unwrap().sign_in_error = Some(typed),
            "replyOk" => state.lock().unwrap().reply_ok = arg.as_bool().unwrap(),
            "submit" => app.update_in(cx, |a, _, cx| a.submit_signin(cx)),
            "enter" => keys(cx, "enter"),
            "type" => {
                for c in typed.chars() {
                    keys(cx, &c.to_string());
                }
            }
            "backspace" => keys(cx, "backspace"),
            "resend" => app.update_in(cx, |a, _, cx| a.signin_special("__resend__", "Resending…", cx)),
            "sms" => app.update_in(cx, |a, _, cx| a.signin_special("__cant_devices__", "Sending SMS…", cx)),
            "choice" => app.update_in(cx, |a, _, cx| a.signin_choice(arg.as_u64().unwrap() as usize, cx)),
            "cancel" => app.update_in(cx, |a, _, cx| a.close_signin(cx)),
            "hold" => held = true,
            "release" => held = false,
            "snapshot" => {
                let auth = engine::parse_auth(&arg.to_string()).unwrap();
                let before = app.read_with(cx, |a, _| a.signin.is_some());
                app.update_in(cx, |a, _, cx| a.drm_event(&auth, cx));
                // Success: the address the sheet saved is noted apart from one the scenario started with.
                if before && app.read_with(cx, |a, _| a.signin.is_none()) {
                    if let Some(email) = crate::prefs::get_str("apple_id") {
                        crate::prefs::set("apple_id_parity_saved", email.into());
                    }
                }
            }
            other => panic!("unknown step {other}"),
        }
        // While a reply is held, its task has not run yet: the status that follows overtakes it.
        if !held {
            cx.run_until_parked();
        }
        let calls = std::mem::take(&mut state.lock().unwrap().calls);
        let seen = app.read_with(cx, |a, _| observe(a, calls));
        if !held && !steps.iter().any(|s| s["do"][0] == "hold") {
            assert_eq!(seen, step["see"], "{name}: step {n} {}", step["do"]);
        } else if n + 1 == steps.len() {
            // Held replies are sent in a different order by the two runtimes: only the end state is compared.
            let (mut seen, mut want) = (seen, step["see"].clone());
            seen["calls"] = json!([]);
            want["calls"] = json!([]);
            assert_eq!(seen, want, "{name}: at the end");
        }
    }
    keyring::clear("me@example.test");
}

fn keys(cx: &mut VisualTestContext, key: &str) {
    cx.run_until_parked();
    cx.simulate_keystrokes(key);
}

#[gpui::test]
fn the_sheet_matches_the_electron_apps(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    // A successful sign-in loads the account: keep those requests to ourselves.
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    for scenario in fixture()["sheet"].as_array().unwrap() {
        run_scenario(cx, scenario["name"].as_str().unwrap(), scenario["steps"].as_array().unwrap());
    }
    super::forget_saved();
    crate::prefs::remove("apple_id_parity_saved");
}

#[gpui::test]
fn signing_in_again_at_launch_matches_the_electron_apps(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    // A successful sign-in loads the account: keep those requests to ourselves.
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
    for case in fixture()["auto"].as_array().unwrap() {
        crate::prefs::set("apple_id", "a@b.test".into());
        crate::prefs::set("apple_id_verified", true.into());
        keyring::store("a@b.test", "pw");
        // (status reads after the request, requests sent)
        let state = Arc::new(Mutex::new((0usize, 0usize)));
        let (at, c) = (state.clone(), case.clone());
        let _engine = fake::install(move |method, _, _| {
            let mut s = at.lock().unwrap();
            if method == "POST" {
                s.1 += 1;
                return Some((c["post"].as_u64().unwrap_or(202) as u16, "{}".into()));
            }
            if s.1 == 0 {
                return (!c["before"].is_null()).then(|| (200, c["before"].to_string()));
            }
            let then = c["then"].as_array().filter(|t| !t.is_empty())?;
            let answer = then[s.0.min(then.len() - 1)].to_string();
            s.0 += 1;
            Some((200, answer))
        });
        app.update(cx, |a, cx| a.sign_in_again(cx));
        for _ in 0..8 {
            cx.executor().advance_clock(std::time::Duration::from_secs(4));
            cx.run_until_parked();
        }
        let got = json!({
            "sent": state.lock().unwrap().1,
            "emailKept": crate::prefs::get_str("apple_id").is_some(),
            "passwordKept": crate::prefs::get_bool("apple_id_verified", false) && keyring::lookup("a@b.test").is_some(),
        });
        assert_eq!(got, case["want"], "{}", case["name"]);
        // Let a case that never ends run out before the next one starts.
        cx.executor().advance_clock(std::time::Duration::from_secs(600));
        for _ in 0..250 {
            cx.executor().advance_clock(std::time::Duration::from_secs(2));
            cx.run_until_parked();
        }
        super::forget_saved();
    }
}

#[gpui::test]
fn signing_out_matches_the_electron_apps(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    // A successful sign-in loads the account: keep those requests to ourselves.
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    let dir = std::path::PathBuf::from(engine::drm_base_dir());
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
    for case in fixture()["signOut"].as_array().unwrap() {
        let _ = std::fs::remove_dir_all(&dir);
        crate::prefs::set("apple_id", "a@b.test".into());
        let asked = Arc::new(Mutex::new(Value::Null));
        let (at, ok) = (asked.clone(), case["engineOk"].as_bool().unwrap());
        let _engine = fake::install(move |method, path, _| {
            if method == "POST" && (path.ends_with("/logout") || path.ends_with("/forget-device")) {
                *at.lock().unwrap() = path.into();
                return Some((if ok { 200 } else { 500 }, "{}".into()));
            }
            Some((200, "{}".into()))
        });
        let forget = case["scope"] == "device";
        engine::clear_restart_request();
        app.update(cx, |a, cx| a.leave_account(forget, cx));
        cx.run_until_parked();
        let backstop = std::fs::read_dir(&dir).ok().and_then(|d| {
            let file = d.flatten().find(|f| {
                let name = f.file_name().to_string_lossy().into_owned();
                name.strip_prefix("logout-pending.backstop-")
                    .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            })?;
            std::fs::read_to_string(file.path()).ok()
        });
        let got = json!({ "asked": *asked.lock().unwrap(), "backstop": backstop, "ok": crate::prefs::get_str("apple_id").is_none() });
        assert_eq!(got, case["want"], "{case}");
        cx.executor().advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        // Electron reloads its engine to complete a recorded sign-out; here that is a restart of the app.
        assert_eq!(engine::restart_requested(), !got["backstop"].is_null(), "{case}");
    }
    engine::clear_restart_request();
    let _ = std::fs::remove_dir_all(&dir);
}
