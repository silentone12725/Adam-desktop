//! Settings → System and Data → Backup, the imported stylesheet, and what the System page reads when it opens.
//!
//! A backup is the app's saved choices, the interface scale and the equalizer. Accounts stay out of it: no scrobbling
//! session or token, and no telemetry consent (restoring on another computer must not opt it in).

use gpui::prelude::*;
use gpui::*;
use serde_json::{Map, Value, json};

use super::App;

fn private(key: &str) -> bool {
    // What the updater remembers is this computer's history, not a choice.
    const HISTORY: [&str; 10] = [
        "update_last_run", "update_later", "update_announced", "update_ready", "update_failed_build",
        "update_postponed_until", "update_installing", "update_restore", "update_mini", "update_since",
    ];
    if HISTORY.contains(&key) {
        return true;
    }
    matches!(key, "lastfm_sk" | "lastfm_user" | "lb_token" | "lb_user" | "eq_setup" | "apple_id" | "apple_id_verified") || key.starts_with("telemetry_")
}

/// The backup file's text.
pub(super) fn backup_text(eq: Option<String>) -> String {
    let prefs: Map<String, Value> = crate::prefs::all().into_iter().filter(|(k, _)| !private(k)).collect();
    let doc = json!({ "app": "adam-native", "version": 1, "scale": crate::theme::scale(), "eq": eq, "prefs": prefs });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// What a backup holds: the choices to set, the scale and the equalizer text.
pub(super) fn read_backup(text: &str) -> Result<(Map<String, Value>, Option<f32>, Option<String>), String> {
    let bad = || crate::i18n::tr("That file is not an Adam settings backup");
    let doc: Value = serde_json::from_str(text).map_err(|_| bad())?;
    if doc["app"] != "adam-native" || doc["version"] != 1 {
        return Err(bad());
    }
    let prefs = doc["prefs"].as_object().ok_or_else(bad)?;
    // Plain values only, and never an account or a consent, whatever the file says.
    let prefs = prefs
        .iter()
        .filter(|(k, v)| !private(k) && (v.is_boolean() || v.is_number() || v.is_string()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok((prefs, doc["scale"].as_f64().map(|v| v as f32), doc["eq"].as_str().map(str::to_owned)))
}

impl App {
    /// Reads what the System and Links pages show (off the UI thread).
    pub(super) fn refresh_system(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let active = cx.background_executor().spawn(async { crate::links::active() }).await;
            let _ = this.update(cx, |app, cx| {
                app.link_active = active;
                cx.notify();
            });
            let identity = cx.background_executor().spawn(async { crate::engine::identity() }).await;
            let _ = this.update(cx, |app, cx| {
                app.identity = identity;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_model(&mut self, profile: String, cx: &mut Context<Self>) {
        let Some(of) = self.identity.clone() else { return };
        if profile.is_empty() || profile == of.profile {
            return;
        }
        if of.locked {
            self.show_toast(crate::i18n::tr("Sign out to change the device model"), cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { crate::engine::identity_apply(&profile, &of).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(e) = r {
                    app.show_toast(e, cx);
                }
                app.refresh_system(cx);
            });
        })
        .detach();
    }

    pub(super) fn export_settings(&mut self, cx: &mut Context<Self>) {
        let dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let picked = cx.prompt_for_new_path(&dir, Some("adam-settings.json"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let r = cx
                .background_executor()
                .spawn(async move { std::fs::write(path, backup_text(crate::engine::eq_export().ok())) })
                .await;
            let _ = this.update(cx, |app, cx| match r {
                Ok(()) => app.show_toast(crate::i18n::tr("Saved"), cx),
                Err(e) => app.show_toast(e.to_string(), cx),
            });
        })
        .detach();
    }

    pub(super) fn import_settings(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first().cloned() else { return };
            let text = cx.background_executor().spawn(async move { std::fs::read_to_string(path) }).await;
            let _ = this.update(cx, |app, cx| match text.map_err(|e| e.to_string()).and_then(|t| read_backup(&t)) {
                Ok((prefs, scale, eq)) => app.restore(prefs, scale, eq, cx),
                Err(e) => app.show_toast(e, cx),
            });
        })
        .detach();
    }

    fn restore(&mut self, prefs: Map<String, Value>, scale: Option<f32>, eq: Option<String>, cx: &mut Context<Self>) {
        let updates = prefs.keys().any(|k| k.starts_with("update_"));
        for (k, v) in prefs {
            crate::prefs::set(&k, v);
        }
        if let Some(s) = scale {
            crate::theme::save_scale(s);
        }
        crate::theme::set_css(&crate::prefs::get_str("custom_css").unwrap_or_default());
        self.apply_window_blur(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    if let Some(eq) = eq {
                        let _ = crate::engine::eq_import(eq.into_bytes());
                    }
                    let _ = crate::links::register(&crate::links::claimed());
                    crate::engine::apply_audio();
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.show_toast(crate::i18n::tr("Settings restored"), cx);
                app.refresh_settings(cx);
            });
        })
        .detach();
        if updates {
            self.update_settings_loaded(cx);
        }
    }

    /// Takes a stylesheet's variables as the theme's.
    pub(super) fn import_css(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first().cloned() else { return };
            let text = cx.background_executor().spawn(async move { std::fs::read_to_string(path) }).await;
            let _ = this.update(cx, |app, cx| match text {
                Ok(t) if t.len() <= 256 << 10 => {
                    let n = crate::theme::set_css(&t);
                    if n == 0 {
                        app.show_toast(crate::i18n::tr("No theme variables found in that file"), cx);
                    } else {
                        crate::prefs::set("custom_css", t.into());
                        app.show_toast(crate::i18n::tr("Applied {} theme variables").replacen("{}", &n.to_string(), 1), cx);
                    }
                }
                Ok(_) => app.show_toast(crate::i18n::tr("That file is too large"), cx),
                Err(e) => app.show_toast(e.to_string(), cx),
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{backup_text, read_backup};

    #[test]
    fn a_backup_round_trips_without_accounts_or_consent() {
        let _g = crate::prefs::test_lock();
        crate::prefs::set("hide_radio", true.into());
        crate::prefs::set("lb_token", "secret".into());
        let text = backup_text(Some("Preamp: -3 dB".into()));
        assert!(!text.contains("secret"));
        let (prefs, scale, eq) = read_backup(&text).unwrap();
        assert_eq!(prefs["hide_radio"], true);
        assert!(scale.is_some() && eq.is_some());
        let forged = r#"{"app":"adam-native","version":1,"prefs":{"telemetry_level":"standard","lb_token":"x","a":[1]}}"#;
        assert!(read_backup(forged).unwrap().0.is_empty());
        assert!(read_backup("{}").is_err());
        crate::prefs::remove("hide_radio");
        crate::prefs::remove("lb_token");
    }

    use super::super::render_tests::open;
    use crate::engine::fake;
    use gpui::{TestAppContext, VisualTestContext};

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..6 {
            cx.executor().advance_clock(std::time::Duration::from_millis(100));
            cx.run_until_parked();
        }
    }

    fn scratch() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("adam-backup-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[gpui::test]
    fn settings_go_to_a_file_and_come_back(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = fake::install(|_, p, _| {
            Some((200, if p == "/api/v1/eq/export" { "Preamp: -2 dB".into() } else { "{}".into() }))
        });
        let dir = scratch();
        let file = dir.join("settings.json");
        let (app, cx) = open(cx);
        crate::prefs::set("hide_radio", true.into());
        app.update(cx, |a, cx| a.export_settings(cx));
        cx.run_until_parked();
        let to = file.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        settle(cx);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Preamp: -2 dB") && text.contains("hide_radio"));
        // Writing over a folder fails and says so.
        app.update(cx, |a, cx| a.export_settings(cx));
        cx.run_until_parked();
        let to = dir.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        settle(cx);
        app.read_with(cx, |a, _| assert!(a.toast.is_some()));
        crate::prefs::set("hide_radio", false.into());
        app.update(cx, |a, cx| a.import_settings(cx));
        cx.run_until_parked();
        cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
        settle(cx);
        assert!(crate::prefs::get_bool("hide_radio", false));
        assert!(fake::SEEN.lock().unwrap().iter().any(|r| r.1 == "/api/v1/eq/import"));
        // A file that is no backup changes nothing.
        std::fs::write(&file, "{}").unwrap();
        crate::prefs::set("hide_radio", false.into());
        app.update(cx, |a, cx| a.import_settings(cx));
        cx.run_until_parked();
        cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
        settle(cx);
        assert!(!crate::prefs::get_bool("hide_radio", true));
        crate::prefs::remove("hide_radio");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn a_stylesheet_is_taken_only_when_it_holds_theme_variables(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        crate::prefs::remove("custom_css");
        let _e = fake::install(|_, _, _| Some((200, "{}".into())));
        let dir = scratch().join("css");
        std::fs::create_dir_all(&dir).unwrap();
        let (app, cx) = open(cx);
        for (name, text, kept) in [
            ("big.css", Some("x".repeat(300 << 10)), false),
            ("none.css", Some("body {}".to_owned()), false),
            ("missing.css", None, false),
            ("good.css", Some(":root { --adam-accent: #123456; }".to_owned()), true),
        ] {
            let path = dir.join(name);
            if let Some(t) = &text {
                std::fs::write(&path, t).unwrap();
            }
            app.update(cx, |a, cx| a.import_css(cx));
            cx.run_until_parked();
            cx.simulate_path_prompt_response(|_| Some(vec![path]));
            settle(cx);
            assert_eq!(crate::prefs::get_str("custom_css").is_some(), kept, "{name}");
        }
        crate::theme::set_css("");
        crate::prefs::remove("custom_css");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn model_a(locked: bool) -> crate::engine::Identity {
        let mut i = crate::engine::Identity::default();
        i.profile = "a".into();
        i.locked = locked;
        i
    }

    #[gpui::test]
    fn the_device_model_changes_only_when_signed_out_and_different(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = fake::install(|m, p, _| match (m, p) {
            ("GET", "/api/v1/drm/identity") => Some((200, r#"{"active":{"profile":"a","model":"A"},"presets":[{"profile":"b","model":"B"}]}"#.into())),
            _ => Some((500, "no".into())),
        });
        let (app, cx) = open(cx);
        let applies = || fake::SEEN.lock().unwrap().iter().filter(|r| r.1.ends_with("/apply")).count();
        app.update(cx, |a, cx| {
            a.set_model("b".into(), cx);
            a.identity = Some(model_a(true));
            a.set_model("a".into(), cx);
            a.set_model(String::new(), cx);
            a.set_model("b".into(), cx);
        });
        settle(cx);
        assert_eq!(applies(), 0);
        app.update(cx, |a, cx| {
            a.identity = Some(model_a(false));
            a.set_model("b".into(), cx);
        });
        settle(cx);
        assert_eq!(applies(), 1);
        app.read_with(cx, |a, _| assert!(a.toast.is_some()));
    }
}
