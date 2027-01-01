//! The Audio rows of Settings that change how the sound is made: the headphone correction (AutoEQ), the output device and
//! Direct output, loudness normalisation, and crossfade and gapless playback. The choices are saved in the prefs and handed
//! to the engine (`engine::apply_audio`), which applies the equalizer and the normalisation to the track playing within a
//! moment and the output and the crossfade from the next track.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::dropdown::Choices;

/// What a toggle of the Audio tab is saved as when never touched.
pub(super) fn toggle_default(id: &str) -> Option<bool> {
    Some(match id {
        "eq" => false,
        "soundcheck" => false,
        "direct" | "gapless" | "xf_stations" | "lossless" => true,
        _ => return None,
    })
}

/// The toggles of this module (Lossless is flipped with the others in Settings).
pub(super) fn wired_toggle(id: &str) -> bool {
    id != "lossless" && toggle_default(id).is_some()
}

pub(super) fn wired_value(label: &str) -> bool {
    matches!(label, "Streaming" | "Output device" | "Crossfade" | "Duration" | "Appearance" | "Usage statistics" | "Device model" | "Update channel" | "Repeat" | "Day")
}

/// The crossfade mode: `off`, `auto` (the track's own fade-out, else 6 s), `adaptive` (by how the track ends) or
/// `manual` (the length the user sets). A crossfade switched on before there were modes was a manual one.
pub(super) fn xf_mode() -> String {
    match crate::prefs::get_str("xf_mode") {
        Some(m) if matches!(m.as_str(), "off" | "auto" | "adaptive" | "manual") => m,
        _ if crate::prefs::get_bool("crossfade", false) => "manual".into(),
        _ => "off".into(),
    }
}

/// The manual crossfade's length, in seconds.
pub(super) fn fade_seconds() -> i64 {
    crate::prefs::get_i64("crossfade_s", 6).clamp(1, 12)
}

fn pairs(list: &[(&str, &str)]) -> Choices {
    list.iter().map(|(v, l)| ((*v).to_owned(), crate::i18n::tr(l))).collect()
}

fn step_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .size(crate::theme::px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(crate::theme::px(5.))
        .bg(super::figma::white(0.14))
        .cursor_pointer()
        .child(label)
}

impl App {
    /// The choices of the dropdown `key` and the one in use.
    pub(super) fn drop_choices(&self, key: &str) -> (Choices, String) {
        match key {
            "dd-quality" => {
                let choices = pairs(&[
                    ("high-quality", "High Quality (AAC 256 kbps)"),
                    ("lossless", "Lossless (ALAC up to 24-bit / 48 kHz)"),
                    ("hi-res-lossless", "Hi-Res Lossless (ALAC up to 24-bit / 192 kHz)"),
                ]);
                let current = if crate::prefs::get_bool("lossless", true) {
                    crate::prefs::get_str("streaming_quality").unwrap_or_else(|| "lossless".into())
                } else {
                    "high-quality".into()
                };
                (choices, current)
            }
            "dd-updchannel" => (
                pairs(&[("stable", "Stable"), ("nightly", "Nightly")]),
                super::update_ui::channel().name().into(),
            ),
            "dd-updrepeat" => (
                pairs(&[("daily", "Every day"), ("weekly", "Weekly")]),
                (if super::update_ui::weekly() { "weekly" } else { "daily" }).into(),
            ),
            "dd-updday" => (
                super::update_ui::DAYS.iter().enumerate().map(|(n, d)| (n.to_string(), crate::i18n::tr(d))).collect(),
                super::update_ui::weekday().to_string(),
            ),
            "dd-appearance" => (
                pairs(&[("dark", "Dark"), ("light", "Light"), ("system", "System")]),
                crate::prefs::get_str("appearance").unwrap_or_else(|| "dark".into()),
            ),
            "dd-telemetry" => (
                pairs(&[("off", "Off"), ("basic", "Basic"), ("standard", "Standard")]),
                match crate::telemetry::level() {
                    None => "off",
                    Some(crate::telemetry::Level::Minimal) => "basic",
                    Some(crate::telemetry::Level::Standard) => "standard",
                }
                .into(),
            ),
            "dd-model" => match &self.identity {
                Some(i) => {
                    let name = |p: &str, m: &str| if m.is_empty() { p.to_owned() } else { m.to_owned() };
                    let mut choices: Choices = i.presets.iter().map(|(p, m)| (p.clone(), name(p, m))).collect();
                    if !choices.iter().any(|c| c.0 == i.profile) {
                        choices.insert(0, (i.profile.clone(), name(&i.profile, &i.model)));
                    }
                    (choices, i.profile.clone())
                }
                None => (vec![(String::new(), crate::i18n::tr("Engine not running"))], String::new()),
            },
            "dd-dlquality" => (
                crate::view::downloads::quality_choices(),
                crate::downloads::Settings::load().quality,
            ),
            "dd-crossfade" => (
                pairs(&[("off", "Off"), ("auto", "Automatic (Smart)"), ("adaptive", "Automatic (Adaptive)"), ("manual", "Manual")]),
                xf_mode(),
            ),
            "dd-target" => {
                let mut choices = pairs(&[("", "Target curve: default for the headphone type")]);
                choices.extend(self.eq.targets.iter().map(|t| (t.clone(), t.clone())));
                (choices, self.eq.target.clone())
            }
            _ => {
                let mut choices = pairs(&[("", "System default")]);
                choices.extend(self.audio_devices.iter().cloned());
                // A device that has gone (unplugged headphones) reads as the default.
                let cur = crate::prefs::get_str("output_device").unwrap_or_default();
                let cur = if choices.iter().any(|c| c.0 == cur) { cur } else { String::new() };
                (choices, cur)
            }
        }
    }

    /// A choice made in the dropdown `key`.
    pub(super) fn drop_pick(&mut self, key: &str, value: String, cx: &mut Context<Self>) {
        self.drop.open = None;
        match key {
            "dd-quality" => {
                crate::prefs::set("lossless", (value != "high-quality").into());
                crate::prefs::set("streaming_quality", value.into());
            }
            "dd-crossfade" => crate::prefs::set("xf_mode", value.into()),
            "dd-updchannel" => self.set_update_channel(&value, cx),
            "dd-updrepeat" => {
                crate::prefs::set("update_repeat", value.into());
                self.update_schedule_changed();
            }
            "dd-updday" => {
                crate::prefs::set("update_day", value.parse().unwrap_or(6i64).into());
                self.update_schedule_changed();
            }
            "dd-appearance" => crate::prefs::set("appearance", value.into()),
            "dd-telemetry" => self.set_telemetry_level(value, cx),
            "dd-model" => self.set_model(value, cx),
            "dd-target" => self.eq.target = value,
            "dd-dlquality" => crate::prefs::set("dl-quality", value.into()),
            _ => {
                if value.is_empty() {
                    crate::prefs::remove("output_device");
                } else {
                    crate::prefs::set("output_device", value.into());
                }
                self.apply_audio_later(cx);
            }
        }
        cx.notify();
    }

    /// The right-hand control of one of this module's value rows.
    pub(super) fn audio_value_control(&self, label: &str, cx: &mut Context<Self>) -> AnyElement {
        let key = match label {
            "Streaming" => "dd-quality",
            "Crossfade" => "dd-crossfade",
            "Output device" => "dd-device",
            "Appearance" => "dd-appearance",
            "Update channel" => "dd-updchannel",
            "Repeat" => "dd-updrepeat",
            "Day" => "dd-updday",
            "Usage statistics" => "dd-telemetry",
            "Device model" => "dd-model",
            _ => {
                let px = crate::theme::px;
                return div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.stop("xf-less", step_button("xf-less", "−").on_click(cx.listener(|app, _, _, cx| {
                        app.set_audio_pref("crossfade_s", (fade_seconds() - 1).clamp(1, 12).into(), cx)
                    })), cx))
                    .child(div().w(px(64.)).flex().justify_center().child(crate::i18n::tr("{} s").replacen("{}", &fade_seconds().to_string(), 1)))
                    .child(self.stop("xf-more", step_button("xf-more", "+").on_click(cx.listener(|app, _, _, cx| {
                        app.set_audio_pref("crossfade_s", (fade_seconds() + 1).clamp(1, 12).into(), cx)
                    })), cx))
                    .into_any_element();
            }
        };
        let (choices, current) = self.drop_choices(key);
        // The signed-in session belongs to the device it was made on: the model is fixed until sign-out.
        if key == "dd-model" && self.signed_in {
            return gpui::div()
                .debug_selector(|| "dd-model-locked".into())
                .opacity(0.4)
                .child(self.drop_button_face(&choices, &current))
                .into_any_element();
        }
        self.drop_button(key, &choices, &current, cx)
    }

    /// Reads the output devices the platform offers (off the UI thread), for the Output device row.
    pub(super) fn refresh_audio(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let devs = cx.background_executor().spawn(async { crate::engine::output_devices() }).await;
            let _ = this.update(cx, |app, cx| {
                app.audio_devices = devs;
                cx.notify();
            });
        })
        .detach();
    }

    /// Hands the saved audio choices to the engine without waiting for it.
    pub(super) fn apply_audio_later(&mut self, cx: &mut Context<Self>) {
        cx.background_executor().spawn(async { crate::engine::apply_audio() }).detach();
    }

    fn set_audio_pref(&mut self, key: &str, v: serde_json::Value, cx: &mut Context<Self>) {
        crate::prefs::set(key, v);
        self.apply_audio_later(cx);
        cx.notify();
    }

    /// Flips one of this module's toggles.
    pub(super) fn flip_audio(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(default) = toggle_default(id) else { return };
        let now = !crate::prefs::get_bool(id, default);
        self.set_audio_pref(id, now.into(), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{toggle_default, xf_mode};
    use super::super::App;
    use gpui::TestAppContext;

    #[test]
    fn the_rows_have_the_defaults_the_engine_assumes() {
        assert_eq!(toggle_default("direct"), Some(true));
        assert_eq!(toggle_default("gapless"), Some(true));
        assert_eq!(toggle_default("eq"), Some(false));
        assert_eq!(toggle_default("resume"), None);
    }

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut gpui::VisualTestContext) {
        cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx))
    }

    #[gpui::test]
    fn every_dropdown_opens_over_the_sheet_and_saves_what_is_picked(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = open(cx);
        for k in ["output_device", "xf_mode", "crossfade", "lossless", "streaming_quality"] {
            crate::prefs::remove(k);
        }
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
        app.update_in(cx, |a, _, cx| {
            a.audio_devices = vec![("pipewire:NODE=\"buds\"".into(), "Buds".into())];
            a.settings = Some(1);
            cx.notify();
        });
        cx.run_until_parked();
        for key in ["dd-quality", "dd-crossfade", "dd-device"] {
            app.update_in(cx, |a, _, cx| {
                let (choices, _) = a.drop_choices(key);
                assert!(choices.len() >= 2, "{key}");
                a.drop_pick(key, choices[1].0.clone(), cx);
                assert!(a.drop.open.is_none());
                assert_eq!(a.drop_choices(key).1, choices[1].0, "{key}");
            });
        }
        assert_eq!(xf_mode(), "auto");
        assert_eq!(crate::prefs::get_str("output_device").as_deref(), Some("pipewire:NODE=\"buds\""));
        for k in ["output_device", "xf_mode", "lossless", "streaming_quality"] {
            crate::prefs::remove(k);
        }
    }

    #[test]
    fn a_crossfade_from_before_the_modes_is_a_manual_one() {
        let _g = crate::prefs::test_lock();
        crate::prefs::remove("xf_mode");
        crate::prefs::set("crossfade", true.into());
        assert_eq!(xf_mode(), "manual");
        crate::prefs::remove("crossfade");
        assert_eq!(xf_mode(), "off");
    }

    #[gpui::test]
    fn the_steppers_change_the_crossfade_and_the_other_lists_say_what_is_set(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        let (app, cx) = open(cx);
        crate::prefs::set("xf_mode", "manual".into());
        crate::prefs::set("crossfade_s", 6.into());
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(1400.)));
        app.update_in(cx, |a, _, cx| {
            a.settings = Some(1);
            cx.notify();
        });
        cx.run_until_parked();
        // The row sits below the fold of the sheet: scroll it into view before clicking.
        for _ in 0..2 {
            let y = cx.debug_bounds("xf-less").expect("the stepper is drawn").center().y;
            app.update_in(cx, |a, _, cx| {
                let now = a.settings_scroll.offset();
                a.settings_scroll.set_offset(gpui::point(now.x, now.y - (y - gpui::px(500.))));
                cx.notify();
            });
            cx.run_until_parked();
        }
        for (id, want) in [("xf-less", 5), ("xf-more", 6), ("xf-more", 7)] {
            let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is not drawn"));
            cx.simulate_click(at.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(crate::prefs::get_i64("crossfade_s", 0), want, "{id} at {at:?}");
        }
        app.update_in(cx, |a, _, cx| {
            assert_eq!(a.drop_choices("dd-model").0.len(), 1, "no engine, one entry that says so");
            assert_eq!(a.drop_choices("dd-telemetry").0.len(), 3);
            assert!(a.drop_choices("dd-target").0.len() >= 1);
            assert!(a.drop_choices("dd-appearance").0.len() == 3);
            a.drop_pick("dd-appearance", "light".into(), cx);
            a.drop_pick("dd-dlquality", "aac".into(), cx);
            a.drop_pick("dd-target", "Flat".into(), cx);
            assert_eq!(a.eq.target, "Flat");
            a.drop_pick("dd-device", String::new(), cx);
            a.flip_audio("gapless", cx);
            a.flip_audio("not-a-toggle", cx);
        });
        assert_eq!(crate::prefs::get_str("appearance").as_deref(), Some("light"));
        assert_eq!(crate::prefs::get_bool("gapless", true), false);
        assert_eq!(crate::prefs::get_str("output_device"), None);
        for k in ["xf_mode", "crossfade_s", "appearance", "gapless", "dl-quality"] {
            crate::prefs::remove(k);
        }
    }
}
