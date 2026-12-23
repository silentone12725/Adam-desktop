//! Settings → Audio → Equalizer (AutoEQ), after the Electron app's section: the correction in use with its curve, the
//! headphone search with a target curve, and the EqualizerAPO file other players use.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::engine::{EqBand, EqState};
use crate::theme::px;
use crate::theme::*;

/// What is typed, what was found, and what is stored.
#[derive(Default)]
pub(super) struct EqUi {
    pub(super) state: Option<EqState>,
    pub(super) targets: Vec<String>,
    pub(super) target: String,
    pub(super) query: String,
    /// name, source, rig, form
    pub(super) found: Vec<(String, String, String, String)>,
    pub(super) typing: bool,
    busy: bool,
    seq: u64,
    note: String,
    bad: bool,
}

/// The gain of the equalizer at each of `freqs`, in dB: RBJ biquads as the Electron graph draws them (shelves with S = 1).
/// With no band on, it is flat and the preamp is not applied.
pub(super) fn response_db(eq: &EqState, freqs: &[f64]) -> Vec<f64> {
    const SR: f64 = 48_000.;
    let on: Vec<&EqBand> = eq.bands.iter().filter(|b| b.enabled && b.freq > 0. && b.q > 0. && b.freq < SR / 2.).collect();
    if on.is_empty() {
        return vec![0.; freqs.len()];
    }
    let coeffs = |b: &EqBand| -> [f64; 6] {
        let a = 10f64.powf(b.gain / 40.);
        let w = std::f64::consts::TAU * b.freq / SR;
        let (sin, cos) = w.sin_cos();
        if b.kind == "LSC" || b.kind == "HSC" {
            let t = 2. * a.sqrt() * sin / 2. * std::f64::consts::SQRT_2;
            let s = if b.kind == "LSC" { 1. } else { -1. };
            [
                a * ((a + 1.) - s * (a - 1.) * cos + t),
                s * 2. * a * ((a - 1.) - s * (a + 1.) * cos),
                a * ((a + 1.) - s * (a - 1.) * cos - t),
                (a + 1.) + s * (a - 1.) * cos + t,
                -s * 2. * ((a - 1.) + s * (a + 1.) * cos),
                (a + 1.) + s * (a - 1.) * cos - t,
            ]
        } else {
            let al = sin / (2. * b.q);
            [1. + al * a, -2. * cos, 1. - al * a, 1. + al / a, -2. * cos, 1. - al / a]
        }
    };
    let cs: Vec<_> = on.into_iter().map(coeffs).collect();
    freqs
        .iter()
        .map(|f| {
            let w = std::f64::consts::TAU * f / SR;
            let mag = |c0: f64, c1: f64, c2: f64| (c0 + c1 * w.cos() + c2 * (2. * w).cos()).hypot(c1 * w.sin() + c2 * (2. * w).sin());
            eq.preamp + cs.iter().map(|c| 20. * (mag(c[0], c[1], c[2]) / mag(c[3], c[4], c[5])).log10()).sum::<f64>()
        })
        .collect()
}

/// One line about the stored equalizer.
pub(super) fn summary(eq: &EqState) -> String {
    let n = eq.bands.iter().filter(|b| b.enabled).count();
    if n == 0 {
        return crate::i18n::tr("Off");
    }
    let mut s = crate::i18n::tr("{} bands").replacen("{}", &n.to_string(), 1);
    if eq.preamp != 0. {
        s.push_str(&format!(", preamp {:+.1} dB", eq.preamp));
    }
    s
}

fn graph(eq: EqState) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let x = |f: f64| b.origin.x + gpui::px(w * ((f / 20.).ln() / 1000f64.ln()) as f32);
            let y = |db: f64| {
                let y = h / 2. - (db as f32 / 12.) * (h / 2. - 6.);
                b.origin.y + gpui::px(y.clamp(1., h - 1.))
            };
            let line = |window: &mut Window, pts: &[Point<Pixels>], width: f32, color: Hsla| {
                let mut path = PathBuilder::stroke(gpui::px(width));
                path.move_to(pts[0]);
                for p in &pts[1..] {
                    path.line_to(*p);
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            for f in [50., 100., 200., 500., 1000., 2000., 5000., 10000.] {
                line(window, &[point(x(f), b.origin.y), point(x(f), b.origin.y + b.size.height)], 1., white(0.08).into());
            }
            for db in [-6., 0., 6.] {
                line(window, &[point(b.origin.x, y(db)), point(b.origin.x + b.size.width, y(db))], 1., white(0.1).into());
            }
            let freqs: Vec<f64> = (0..200).map(|i| 20. * 1000f64.powf(i as f64 / 199.)).collect();
            let pts: Vec<_> = response_db(&eq, &freqs).iter().zip(&freqs).map(|(db, f)| point(x(*f), y(*db))).collect();
            line(window, &pts, 1.5, rgb(0xfc3c44).into());
        },
    )
    .size_full()
}

fn pill(id: impl Into<ElementId>, text: String) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(14.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(R_CONTROL))
        .bg(white(0.14))
        .hover(|s| s.bg(white(0.2)))
        .cursor_pointer()
        .text_size(px(13.))
        .child(text)
}

fn switch(id: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .w(px(38.))
        .h(px(22.))
        .flex_none()
        .rounded_full()
        .p(px(2.))
        .flex()
        .items_center()
        .bg(if on { rgb(0xfc3c44) } else { white(0.2) })
        .cursor_pointer()
        .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on { 16. } else { 0. })))
}

fn text_row(title: &str, about: &str, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .py(px(8.))
        .border_b_1()
        .border_color(white(0.06))
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(px(13.)).child(crate::i18n::tr(title)))
                .child(div().text_size(px(11.)).text_color(white(0.5)).child(crate::i18n::tr(about))),
        )
        .child(right)
}

impl App {
    /// Reads the stored equalizer and the target curves (off the UI thread).
    pub(super) fn refresh_eq(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let state = cx.background_executor().spawn(async { crate::engine::eq_state() }).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(s) = &state {
                    // What the bar's EQ button goes by.
                    crate::prefs::set("eq_setup", s.bands.iter().any(|b| b.enabled).into());
                }
                app.eq.state = state;
                cx.notify();
            });
            let targets = cx.background_executor().spawn(async { crate::engine::eq_targets() }).await;
            let _ = this.update(cx, |app, cx| {
                app.eq.targets = targets;
                cx.notify();
            });
        })
        .detach();
    }

    /// The whole Equalizer card.
    pub(super) fn eq_block(&self, cx: &mut Context<Self>) -> Div {
        let on = crate::prefs::get_bool("eq", false);
        let (status, curve) = match &self.eq.state {
            Some(s) => (summary(s), s.clone()),
            None => (crate::i18n::tr("Unavailable"), EqState::default()),
        };
        let current = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().text_size(px(13.)).text_color(white(0.7)).child(status))
            .child(switch("eq-on", on).on_click(cx.listener(move |app, _, _, cx| app.set_eq_on(!on, cx))))
            .child(pill("eq-reset", crate::i18n::tr("Reset")).on_click(cx.listener(|app, _, _, cx| app.eq_reset(cx))));
        let button = crate::prefs::get_bool("showEqButton", false);
        let quick = switch("eq-quick", button).on_click(cx.listener(move |_, _, _, cx| {
            crate::prefs::set("showEqButton", (!button).into());
            cx.notify();
        }));
        let model = crate::prefs::get_str("eq_model").unwrap_or_default();
        let field = div()
            .id("eq-search")
            .debug_selector(|| "eq-search".into())
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(R_CONTROL))
            .bg(white(0.08))
            .border_1()
            .border_color(if self.eq.typing { rgb(0xfc3c44).into() } else { Hsla::from(white(0.18)) })
            .cursor_text()
            .text_size(px(13.))
            .child(match (self.eq.query.is_empty(), self.eq.typing) {
                (true, false) => div().text_color(white(0.4)).child(crate::i18n::tr("Find your headphones (for example “HD 650”)")),
                (_, typing) => div().child(format!("{}{}", self.eq.query, if typing { "|" } else { "" })),
            })
            .on_click(cx.listener(|app, _, window, cx| {
                app.eq.typing = true;
                window.focus(&app.focus, cx);
                cx.notify();
            }));
        let targets = self.drop_button("dd-target", &self.drop_choices("dd-target").0, &self.eq.target, cx);
        let results = div()
            .id("eq-results")
            .flex()
            .flex_col()
            .max_h(px(200.))
            .overflow_y_scroll()
            .children(self.eq.found.iter().enumerate().map(|(i, (name, source, rig, form))| {
                let sub = [source, rig, form].iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>().join(" · ");
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(white(0.06))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).truncate().child(name.clone()))
                            .child(div().text_size(px(11.)).text_color(white(0.4)).child(sub)),
                    )
                    .child(
                        pill(("eq-apply", i), crate::i18n::tr("Apply"))
                            .debug_selector(move || format!("eq-apply-{i}"))
                            .bg(rgb(0xfc3c44))
                            .on_click(cx.listener(move |app, _, _, cx| app.eq_choose(i, cx))),
                    )
            }));
        let files = div()
            .flex()
            .gap(px(8.))
            .child(pill("eq-import", crate::i18n::tr("Import…")).on_click(cx.listener(|app, _, _, cx| app.eq_import(cx))))
            .child(pill("eq-export", crate::i18n::tr("Export")).on_click(cx.listener(|app, _, _, cx| app.eq_export(cx))));
        div()
            .flex()
            .flex_col()
            .px(px(14.))
            .py(px(4.))
            .child(text_row("Current equalizer", "One correction for every sound: lossless, AAC and Atmos", current))
            .child(text_row("Show EQ button", "A quick on/off button next to the back and forward arrows, shown while an EQ is set up", quick))
            .child(div().mt(px(10.)).h(px(130.)).rounded(px(8.)).bg(rgba(0x00000040)).overflow_hidden().child(graph(curve)))
            .when(!model.is_empty(), |d| {
                d.child(div().pt(px(4.)).text_size(px(11.)).text_color(white(0.45)).child(model))
            })
            .child(div().pt(px(10.)).child(field))
            .child(div().pt(px(8.)).flex().child(targets))
            .child(div().pt(px(6.)).child(results))
            .child(
                div()
                    .min_h(px(16.))
                    .text_size(px(11.))
                    .text_color(if self.eq.bad { rgb(0xff6b6b) } else { rgb(0x8e8e93) })
                    .child(self.eq.note.clone()),
            )
            .child(text_row("EqualizerAPO file", "The same text format EasyEffects, Equalizer APO and AutoEq itself use", files))
    }

    fn eq_note(&mut self, text: String, bad: bool, cx: &mut Context<Self>) {
        self.eq.note = text;
        self.eq.bad = bad;
        cx.notify();
    }

    pub(super) fn set_eq_on(&mut self, on: bool, cx: &mut Context<Self>) {
        crate::prefs::set("eq", on.into());
        if on && self.eq.state.as_ref().is_some_and(|s| !s.bands.iter().any(|b| b.enabled)) {
            self.eq_note(crate::i18n::tr("There is no equalizer to turn on yet: pick your headphones below"), true, cx);
        }
        self.apply_audio_later(cx);
        cx.notify();
    }

    /// Runs an engine call that changes the equalizer, then reads it back and says how it went.
    fn eq_change(&mut self, done: String, work: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |app, cx| {
                match r {
                    Ok(()) => app.eq_note(done, false, cx),
                    Err(e) => app.eq_note(e, true, cx),
                }
                app.apply_audio_later(cx);
                app.refresh_eq(cx);
            });
        })
        .detach();
    }

    fn eq_reset(&mut self, cx: &mut Context<Self>) {
        crate::prefs::remove("eq_model");
        crate::prefs::set("eq", false.into());
        self.eq_change(
            crate::i18n::tr("Equalizer turned off"),
            || {
                crate::engine::eq_clear();
                Ok(())
            },
            cx,
        );
    }

    /// Makes the found headphone `i` the correction, with the chosen target curve.
    pub(super) fn eq_choose(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some((name, source, rig, form)) = self.eq.found.get(i).cloned() else { return };
        self.eq_note(crate::i18n::tr("Applying…"), false, cx);
        let target = self.eq.target.clone();
        crate::prefs::set("eq_model", name.clone().into());
        crate::prefs::set("eq", true.into());
        let done = crate::i18n::tr("Applied the correction for {}").replacen("{}", &name, 1);
        self.eq_change(done, move || crate::engine::eq_apply(&name, &source, &rig, &form, &target).map_err(|e| e.to_string()), cx);
    }

    fn eq_import(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first().cloned() else { return };
            let _ = this.update(cx, |app, cx| {
                crate::prefs::remove("eq_model");
                crate::prefs::set("eq", true.into());
                app.eq_change(
                    crate::i18n::tr("Imported"),
                    move || {
                        let text = std::fs::read(&path).map_err(|e| e.to_string())?;
                        crate::engine::eq_import(text).map_err(|e| e.to_string())
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    fn eq_export(&mut self, cx: &mut Context<Self>) {
        let dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let picked = cx.prompt_for_new_path(&dir, Some("adam-eq.txt"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let r = cx
                .background_executor()
                .spawn(async move {
                    let text = crate::engine::eq_export().map_err(|e| e.to_string())?;
                    std::fs::write(path, text).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| match r {
                Ok(()) => app.eq_note(crate::i18n::tr("Saved"), false, cx),
                Err(e) => app.eq_note(e, true, cx),
            });
        })
        .detach();
    }

    /// A key typed while the headphone search has the keyboard. True when it was taken.
    pub(super) fn eq_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.eq.typing {
            return false;
        }
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" => self.eq.typing = false,
            "backspace" => {
                self.eq.query.pop();
                self.eq_search(cx);
            }
            "enter" => self.eq_search(cx),
            _ if !k.modifiers.control && !k.modifiers.platform && !k.modifiers.alt => {
                let Some(c) = &k.key_char else { return false };
                self.eq.query.push_str(c);
                self.eq_search(cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Looks the typed name up in AutoEQ's list, after a short pause so typing does not start a search per key.
    fn eq_search(&mut self, cx: &mut Context<Self>) {
        self.eq.seq += 1;
        let (seq, q) = (self.eq.seq, self.eq.query.trim().to_owned());
        if q.chars().count() < 2 {
            self.eq.found.clear();
            self.eq_note(String::new(), false, cx);
            return;
        }
        self.eq.busy = true;
        self.eq_note(crate::i18n::tr("Searching…"), false, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            if !this.update(cx, |app, _| app.eq.seq == seq).unwrap_or(false) {
                return;
            }
            let hits = cx.background_executor().spawn(async move { crate::engine::eq_models(&q) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.eq.seq == seq {
                    app.eq.busy = false;
                    let none = hits.is_empty();
                    app.eq.found = hits;
                    app.eq_note(if none { crate::i18n::tr("No headphones found") } else { String::new() }, false, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::response_db;
    use crate::engine::{EqBand, EqState};

    fn band(kind: &str, freq: f64, gain: f64) -> EqBand {
        EqBand { kind: kind.into(), freq, gain, q: 0.7, enabled: true }
    }

    #[test]
    fn the_curve_peaks_and_shelves_where_the_bands_say() {
        let eq = |b| EqState { preamp: 0., bands: vec![b] };
        let at = |e: &EqState, f: f64| response_db(e, &[f])[0];
        assert!((at(&eq(band("PK", 1000., 6.)), 1000.) - 6.).abs() < 0.01);
        let low = eq(band("LSC", 200., 6.));
        assert!((at(&low, 20.) - 6.).abs() < 0.1 && at(&low, 10_000.).abs() < 0.1);
        let high = eq(band("HSC", 4000., -6.));
        assert!((at(&high, 20_000.) + 6.).abs() < 0.3 && at(&high, 50.).abs() < 0.1);
        assert_eq!(response_db(&EqState { preamp: -5., bands: vec![] }, &[100.]), [0.]);
    }
}
