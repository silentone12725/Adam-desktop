//! The Audio rows of Settings that change how the sound is made: the headphone correction (AutoEQ), the output device and
//! Direct output, loudness normalisation, and crossfade and gapless playback. The choices are saved in the prefs and handed
//! to the engine (`engine::apply_audio`), which applies the equalizer and the normalisation to the track playing within a
//! moment and the output and the crossfade from the next track.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::theme::px;
use crate::theme::*;

/// What a toggle of the Audio tab is saved as when never touched.
pub(super) fn toggle_default(id: &str) -> Option<bool> {
    Some(match id {
        "eq" | "soundcheck" | "xf_stations" => false,
        "direct" | "gapless" => true,
        _ => return None,
    })
}

/// The toggles and values of this module.
pub(super) fn wired_toggle(id: &str) -> bool {
    toggle_default(id).is_some()
}

pub(super) fn wired_value(label: &str) -> bool {
    matches!(label, "Headphones" | "Output device" | "Crossfade" | "Duration")
}

/// The headphone search: what is typed, what was found, and whether a search or a download is under way.
#[derive(Default)]
pub(super) struct Picker {
    query: String,
    /// name, source, rig, form
    found: Vec<(String, String, String, String)>,
    busy: bool,
    seq: u64,
}

/// The next value of a list the stepper rows move through (`None` is the first entry).
fn step_in<T: Clone + PartialEq>(list: &[T], cur: Option<&T>, up: bool) -> T {
    let i = cur.and_then(|c| list.iter().position(|v| v == c)).unwrap_or(0);
    let j = if up { (i + 1).min(list.len() - 1) } else { i.saturating_sub(1) };
    list[j].clone()
}

/// The duration the Crossfade rows step through, in seconds.
pub(super) fn fade_seconds() -> i64 {
    crate::prefs::get_i64("crossfade_s", 6).clamp(1, 12)
}

fn step_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .size(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(white(0.14))
        .cursor_pointer()
        .child(label)
}

impl App {
    /// The right-hand control of one of this module's value rows.
    pub(super) fn audio_value_control(&self, label: &str, cx: &mut Context<Self>) -> AnyElement {
        let seg = |text: String, minus: Stateful<Div>, plus: Stateful<Div>, w: f32| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(minus)
                .child(div().w(px(w)).flex().justify_center().truncate().child(text))
                .child(plus)
                .into_any_element()
        };
        match label {
            "Crossfade" => {
                let on = crate::prefs::get_bool("crossfade", false);
                seg(
                    crate::i18n::tr(if on { "On" } else { "Off" }),
                    step_button("xf-off", "−").on_click(cx.listener(|app, _, _, cx| app.set_audio_pref("crossfade", false.into(), cx))),
                    step_button("xf-on", "+").on_click(cx.listener(|app, _, _, cx| app.set_audio_pref("crossfade", true.into(), cx))),
                    64.,
                )
            }
            "Duration" => seg(
                crate::i18n::tr("{} s").replacen("{}", &fade_seconds().to_string(), 1),
                step_button("xf-less", "−").on_click(cx.listener(|app, _, _, cx| {
                    app.set_audio_pref("crossfade_s", (fade_seconds() - 1).clamp(1, 12).into(), cx)
                })),
                step_button("xf-more", "+").on_click(cx.listener(|app, _, _, cx| {
                    app.set_audio_pref("crossfade_s", (fade_seconds() + 1).clamp(1, 12).into(), cx)
                })),
                64.,
            ),
            "Output device" => {
                let cur = crate::prefs::get_str("output_device");
                let shown = cur
                    .as_ref()
                    .and_then(|id| self.audio_devices.iter().find(|(d, _)| d == id))
                    .map_or_else(|| crate::i18n::tr("System default"), |(_, n)| n.clone());
                seg(
                    shown,
                    step_button("dev-prev", "−").on_click(cx.listener(|app, _, _, cx| app.step_device(false, cx))),
                    step_button("dev-next", "+").on_click(cx.listener(|app, _, _, cx| app.step_device(true, cx))),
                    190.,
                )
            }
            _ => {
                // Headphones: the name of the model corrected for, and a button to search for another.
                let name = crate::prefs::get_str("eq_model").unwrap_or_else(|| crate::i18n::tr("None"));
                let open = self.hp.is_some();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().max_w(px(200.)).truncate().text_color(white(0.6)).child(name))
                    .child(
                        div()
                            .id("hp-change")
                            .h(px(24.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(R_CONTROL))
                            .bg(white(0.14))
                            .cursor_pointer()
                            .child(crate::i18n::tr(if open { "Close" } else { "Change" }))
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.hp = if app.hp.is_some() { None } else { Some(Picker::default()) };
                                window.focus(&app.focus, cx);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
        }
    }

    /// The Headphones row with the search under it while it is open.
    pub(super) fn headphones_block(&self, row: Div, cx: &mut Context<Self>) -> Div {
        let Some(p) = &self.hp else { return row };
        let field = div()
            .h(px(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(R_CONTROL))
            .bg(white(0.1))
            .text_size(px(13.))
            .child(if p.query.is_empty() {
                div().text_color(white(0.4)).child(crate::i18n::tr("Search headphones…"))
            } else {
                div().child(format!("{}|", p.query))
            });
        let mut list = div().flex().flex_col().gap(px(2.));
        list = list.child(
            div()
                .id("hp-none")
                .h(px(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_size(px(13.))
                .text_color(white(0.7))
                .cursor_pointer()
                .hover(|d| d.bg(white(0.1)))
                .child(crate::i18n::tr("No correction"))
                .on_click(cx.listener(|app, _, _, cx| app.hp_choose(None, cx))),
        );
        if p.busy && p.found.is_empty() {
            list = list.child(div().px(px(10.)).text_size(px(12.)).text_color(white(0.5)).child(crate::i18n::tr("Searching…")));
        } else if p.found.is_empty() && !p.query.is_empty() {
            list = list.child(div().px(px(10.)).text_size(px(12.)).text_color(white(0.5)).child(crate::i18n::tr("No matches")));
        }
        for (i, (name, source, ..)) in p.found.iter().take(8).enumerate() {
            list = list.child(
                div()
                    .id(("hp-hit", i))
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(5.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|d| d.bg(white(0.1)))
                    .child(div().truncate().child(name.clone()))
                    .child(div().text_size(px(11.)).text_color(white(0.45)).child(source.clone()))
                    .on_click(cx.listener(move |app, _, _, cx| app.hp_choose(Some(i), cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(row)
            .child(div().p(px(10.)).flex().flex_col().gap(px(6.)).child(field).child(list))
    }

    /// A key typed while the headphone search is open. True when it was taken.
    pub(super) fn hp_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.hp.as_mut() else { return false };
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" => self.hp = None,
            "backspace" => {
                p.query.pop();
                self.hp_search(cx);
            }
            "enter" => {
                self.hp_search(cx);
            }
            _ if !k.modifiers.control && !k.modifiers.platform && !k.modifiers.alt => {
                let Some(c) = &k.key_char else { return false };
                p.query.push_str(c);
                self.hp_search(cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Looks the typed name up in AutoEQ's list (after a short pause, so typing does not start a search per key).
    fn hp_search(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.hp.as_mut() else { return };
        p.seq += 1;
        let (seq, q) = (p.seq, p.query.trim().to_owned());
        if q.is_empty() {
            p.found.clear();
            p.busy = false;
            return;
        }
        p.busy = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let current = this.update(cx, |app, _| app.hp.as_ref().is_some_and(|p| p.seq == seq)).unwrap_or(false);
            if !current {
                return;
            }
            let hits = cx.background_executor().spawn(async move { crate::engine::eq_models(&q) }).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(p) = app.hp.as_mut().filter(|p| p.seq == seq) {
                    p.found = hits;
                    p.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Makes the found headphone `i` the correction (or removes the correction with `None`).
    fn hp_choose(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        let pick = i.and_then(|i| self.hp.as_ref()?.found.get(i).cloned());
        self.hp = None;
        cx.notify();
        let Some((name, source, rig, form)) = pick else {
            crate::prefs::remove("eq_model");
            crate::prefs::set("eq", false.into());
            cx.background_executor().spawn(async {
                crate::engine::eq_clear();
                crate::engine::apply_audio();
            }).detach();
            return;
        };
        cx.spawn(async move |this, cx| {
            let n = name.clone();
            let r = cx
                .background_executor()
                .spawn(async move { crate::engine::eq_apply(&n, &source, &rig, &form).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |app, cx| match r {
                Ok(()) => {
                    crate::prefs::set("eq_model", name.into());
                    crate::prefs::set("eq", true.into());
                    app.apply_audio_later(cx);
                    cx.notify();
                }
                Err(_) => app.show_toast(crate::i18n::tr("Could not load that headphone"), cx),
            });
        })
        .detach();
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

    fn step_device(&mut self, up: bool, cx: &mut Context<Self>) {
        // None is "System default", then the devices in the order the system lists them.
        let list: Vec<Option<String>> = std::iter::once(None)
            .chain(self.audio_devices.iter().map(|(id, _)| Some(id.clone())))
            .collect();
        let cur = crate::prefs::get_str("output_device");
        let next = step_in(&list, Some(&cur), up);
        match next {
            Some(id) => crate::prefs::set("output_device", id.into()),
            None => crate::prefs::remove("output_device"),
        }
        self.apply_audio_later(cx);
        cx.notify();
    }

    /// Hands the saved audio choices to the engine without waiting for it.
    fn apply_audio_later(&mut self, cx: &mut Context<Self>) {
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
    use super::{Picker, fade_seconds, step_in, toggle_default};

    #[test]
    fn the_stepper_stops_at_both_ends() {
        let l = [None, Some("a".to_owned()), Some("b".to_owned())];
        assert_eq!(step_in(&l, Some(&None), true), Some("a".to_owned()));
        assert_eq!(step_in(&l, Some(&Some("b".to_owned())), true), Some("b".to_owned()));
        assert_eq!(step_in(&l, Some(&Some("a".to_owned())), false), None);
        assert_eq!(step_in(&l, Some(&Some("gone".to_owned())), true), Some("a".to_owned()), "an unknown device counts as the default");
    }

    #[test]
    fn the_rows_have_the_defaults_the_engine_assumes() {
        assert_eq!(toggle_default("direct"), Some(true));
        assert_eq!(toggle_default("gapless"), Some(true));
        assert_eq!(toggle_default("eq"), Some(false));
        assert_eq!(toggle_default("resume"), None);
    }

    // ---- the Audio settings page on the headless platform ----

    use gpui::{KeyDownEvent, Keystroke, TestAppContext};

    use super::super::App;

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut gpui::VisualTestContext) {
        cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx))
    }

    fn key(k: &str) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke { key: k.into(), key_char: (k.chars().count() == 1).then(|| k.to_string()), ..Default::default() },
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[gpui::test]
    fn the_headphone_picker_draws_in_each_state_and_takes_clicks(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = open(cx);
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2400.)));
        let hit = |n: &str| (n.to_owned(), "oratory1990".to_owned(), "GRAS".to_owned(), "over-ear".to_owned());
        let states = [
            Picker { query: "hd".into(), found: vec![hit("HD 650"), hit("HD 600")], ..Default::default() },
            Picker { query: "hd".into(), busy: true, ..Default::default() },
            Picker { query: "zzz".into(), ..Default::default() },
            Picker::default(),
        ];
        for p in states {
            for tab in 0..super::super::settings::TABS.len() {
                app.update_in(cx, |a, window, cx| {
                    a.settings = Some(tab);
                    window.focus(&a.focus, cx);
                    cx.notify();
                });
                cx.run_until_parked();
            }
            let _ = &p;
            app.update_in(cx, |a, _, cx| {
                a.hp = Some(Picker { query: p.query.clone(), found: p.found.clone(), busy: p.busy, seq: 0 });
                cx.notify();
            });
            cx.run_until_parked();
        }
        for tag in ["hp-hit-0", "hp-none", "hp-change"] {
            if let Some(b) = cx.debug_bounds(tag) {
                cx.simulate_click(b.center(), gpui::Modifiers::none());
                cx.run_until_parked();
            }
        }
    }

    #[gpui::test]
    fn typing_a_headphone_name_finds_models_and_choosing_one_applies_it(cx: &mut TestAppContext) {
        use crate::engine::fake;
        let _g = crate::prefs::test_lock();
        let _e = fake::install(|m, p, _| match (m, p.split('?').next().unwrap_or(p)) {
            ("GET", "/api/v1/eq/models") => Some((
                200,
                r#"{"models":[{"name":"HD 650","source":"oratory1990","rig":"GRAS","form":"over-ear"},{"name":"HD 600","source":"crinacle","rig":"GRAS","form":"over-ear"}]}"#.into(),
            )),
            _ => Some((200, "{}".into())),
        });
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.hp = Some(Picker::default());
            for k in ["h", "d", " "] {
                a.hp_key(&key(k), cx);
            }
        });
        for _ in 0..4 {
            cx.executor().advance_clock(std::time::Duration::from_millis(300));
            cx.run_until_parked();
        }
        app.read_with(cx, |a, _| assert_eq!(a.hp.as_ref().unwrap().found.len(), 2));
        // A newer key makes the older lookup stale.
        app.update_in(cx, |a, _, cx| {
            a.hp_key(&key("6"), cx);
            a.hp_key(&key("5"), cx);
        });
        cx.executor().advance_clock(std::time::Duration::from_millis(300));
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| a.hp_choose(Some(1), cx));
        cx.run_until_parked();
        assert_eq!(crate::prefs::get_str("eq_model").as_deref(), Some("HD 600"));
        crate::prefs::remove("eq_model");
        crate::prefs::set("eq", false.into());
    }

    #[gpui::test]
    fn the_headphone_search_takes_typing_and_closes_with_escape(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            assert!(!a.hp_key(&key("a"), cx), "with no search open a key is not taken");
            a.hp = Some(Picker::default());
            assert!(a.hp_key(&key("h"), cx));
            assert!(a.hp_key(&key("d"), cx));
            assert_eq!(a.hp.as_ref().unwrap().query, "hd");
            assert!(a.hp.as_ref().unwrap().busy, "typing starts a lookup");
            assert!(a.hp_key(&key("backspace"), cx));
            assert_eq!(a.hp.as_ref().unwrap().query, "h");
            assert!(a.hp_key(&key("enter"), cx));
            assert!(a.hp_key(&key("backspace"), cx));
            assert!(!a.hp.as_ref().unwrap().busy, "an empty box searches for nothing");
            assert!(a.hp_key(&key("escape"), cx));
            assert!(a.hp.is_none());
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn choosing_a_headphone_or_none_changes_the_saved_correction(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = open(cx);
        crate::prefs::set("eq", true.into());
        crate::prefs::set("eq_model", "Old".into());
        app.update_in(cx, |a, _, cx| {
            a.hp = Some(Picker { found: vec![("HD 650".into(), "oratory1990".into(), "GRAS".into(), "over-ear".into())], ..Default::default() });
            // The engine is not there to load it: the choice is refused and the old one stays.
            a.hp_choose(Some(0), cx);
            assert!(a.hp.is_none());
        });
        cx.run_until_parked();
        assert_eq!(crate::prefs::get_str("eq_model").as_deref(), Some("Old"));
        app.update_in(cx, |a, _, cx| a.hp_choose(None, cx));
        cx.run_until_parked();
        assert!(crate::prefs::get_str("eq_model").is_none() && !crate::prefs::get_bool("eq", true), "No correction clears it");
    }

    #[gpui::test]
    fn the_output_device_steps_through_the_systems_list_and_back_to_default(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = open(cx);
        crate::prefs::remove("output_device");
        app.update_in(cx, |a, _, cx| {
            a.audio_devices = vec![("hw:0".into(), "Card 0".into()), ("hw:1".into(), "Card 1".into())];
            a.step_device(true, cx);
            assert_eq!(crate::prefs::get_str("output_device").as_deref(), Some("hw:0"));
            a.step_device(true, cx);
            a.step_device(true, cx);
            assert_eq!(crate::prefs::get_str("output_device").as_deref(), Some("hw:1"), "stops at the last");
            a.step_device(false, cx);
            a.step_device(false, cx);
            a.step_device(false, cx);
            assert!(crate::prefs::get_str("output_device").is_none(), "back to System default");
        });
    }

    #[gpui::test]
    fn the_audio_toggles_flip_their_saved_choice_and_the_stepper_rows_move_it(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = open(cx);
        crate::prefs::remove("direct");
        crate::prefs::remove("crossfade_s");
        crate::prefs::remove("crossfade");
        app.update_in(cx, |a, _, cx| {
            a.flip_audio("direct", cx);
            assert!(!crate::prefs::get_bool("direct", true), "Direct output starts on, so one flip turns it off");
            a.flip_audio("direct", cx);
            assert!(crate::prefs::get_bool("direct", false));
            a.flip_audio("not-a-toggle", cx);
            assert_eq!(fade_seconds(), 6);
            a.settings = Some(1);
            a.refresh_audio(cx);
            cx.notify();
        });
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2600.)));
        cx.run_until_parked();
        // The Audio page draws its stepper rows (they sit below the fold of the sheet, so they are drawn but not clicked).
        for id in ["xf-on", "xf-off", "xf-less", "xf-more", "dev-prev", "dev-next"] {
            assert!(cx.debug_bounds(id).is_some(), "{id} is laid out");
        }
        // What the rows do, through the same setter their clicks use.
        app.update_in(cx, |a, _, cx| {
            a.set_audio_pref("crossfade", true.into(), cx);
            a.set_audio_pref("crossfade_s", (fade_seconds() + 3).clamp(1, 12).into(), cx);
            assert_eq!(fade_seconds(), 9);
            a.set_audio_pref("crossfade_s", 99.into(), cx);
            assert_eq!(fade_seconds(), 12, "the length is held to 12 s");
        });
        crate::prefs::remove("crossfade_s");
        crate::prefs::remove("crossfade");
        crate::prefs::remove("direct");
        crate::prefs::remove("output_device");
    }
}
