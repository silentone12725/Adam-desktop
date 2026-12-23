//! Settings → System and Data → Backup, the imported stylesheet, and what the System page reads when it opens.
//!
//! A backup is the app's saved choices, the interface scale and the equalizer. Accounts stay out of it: no scrobbling
//! session or token, and no telemetry consent (restoring on another computer must not opt it in).

use gpui::prelude::*;
use gpui::*;
use serde_json::{Map, Value, json};

use super::App;

fn private(key: &str) -> bool {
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
        for (k, v) in prefs {
            crate::prefs::set(&k, v);
        }
        if let Some(s) = scale {
            crate::theme::save_scale(s);
        }
        crate::theme::set_css(&crate::prefs::get_str("custom_css").unwrap_or_default());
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
}
