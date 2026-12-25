//! The question asked on first open, and again after an update that changes what is sent: share usage statistics or not.
//! The wording follows the earlier app's; nothing is sent until one of the choices is pressed.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::i18n::tr;
use crate::telemetry::Level;
use crate::theme::px;
use crate::theme::*;

#[derive(Default)]
pub(super) struct Consent {
    /// The exact data both choices would send, once asked for.
    data: Option<String>,
    shown: bool,
}

impl Consent {
    /// `Some` when there is something to ask.
    pub(super) fn needed() -> Option<Consent> {
        crate::telemetry::needs_prompt().then(Consent::default)
    }
}

fn choice(id: &'static str, label: String, caption: String, primary: bool) -> (Stateful<Div>, Div) {
    let button = div()
        .id(id)
        .debug_selector(move || id.into())
        .w_full()
        .py(px(11.))
        .flex()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if primary { rgb(0xffffff) } else { ink(0.92) })
        .bg(if primary { crate::theme::accent() } else { white(0.14) })
        .child(label);
    let caption = div().w_full().text_size(px(11.)).text_color(white(0.6)).child(caption);
    (button, caption)
}

impl App {
    fn answer_consent(&mut self, to: Option<Level>, cx: &mut Context<Self>) {
        self.consent = None;
        cx.background_executor()
            .spawn(async move {
                crate::telemetry::decide(to, &crate::telemetry::Curl);
                crate::telemetry::maybe_ping(&crate::telemetry::Curl);
            })
            .detach();
        cx.notify();
    }

    fn toggle_consent_data(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.consent.as_mut() else { return };
        c.shown = !c.shown;
        cx.notify();
        if !c.shown || c.data.is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let data = cx.background_executor().spawn(async { crate::telemetry::preview() }).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(c) = app.consent.as_mut() {
                    c.data = Some(data);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn consent_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.consent.as_ref()?;
        let (full, full_cap) = choice(
            "tel-full",
            tr("Share full stats"),
            tr("Everything in Minimal, plus a one-way OS-user id, your connection-speed range (such as 25-100 Mbps), your interface language and how Adam was installed."),
            true,
        );
        let (minimal, minimal_cap) = choice(
            "tel-minimal",
            tr("Share minimal stats"),
            tr("App version and channel, system and desktop, CPU, memory, graphics vendor, screen, which settings are on, whether lossless is available, and a one-way device id."),
            false,
        );
        let column = |button: Stateful<Div>, caption: Div| div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(button).child(caption);
        let line = |text: String, alpha: f32| div().w_full().text_size(px(11.5)).text_color(white(alpha)).child(text);
        let card = div()
            .id("tel-card")
            .debug_selector(|| "tel-card".into())
            .w(px(540.))
            .max_w(relative(0.92))
            .max_h(relative(0.9))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(24.))
            .rounded(px(R_SHEET))
            .bg(surface(0x2b2b2de6))
            .backdrop_blur(px(40.))
            .border_1()
            .border_color(white(0.1))
            .shadow_2xl()
            .text_color(white(0.9))
            .child(div().w_full().text_size(px(18.)).font_weight(FontWeight::BOLD).child(tr("Help improve Adam?")))
            .child(line(
                tr("Share statistics once a day so we can count how many devices use Adam and what hardware to optimise for. They are tied to a one-way device id, not to your name or account. Nothing is sent until you choose."),
                0.68,
            ))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(12.))
                    .child(column(full.on_click(cx.listener(|app, _, _, cx| app.answer_consent(Some(Level::Standard), cx))), full_cap))
                    .child(column(minimal.on_click(cx.listener(|app, _, _, cx| app.answer_consent(Some(Level::Minimal), cx))), minimal_cap)),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .gap(px(20.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .id("tel-no")
                            .debug_selector(|| "tel-no".into())
                            .cursor_pointer()
                            .underline()
                            .text_color(white(0.72))
                            .child(tr("No thanks"))
                            .on_click(cx.listener(|app, _, _, cx| app.answer_consent(None, cx))),
                    )
                    .child(
                        div()
                            .id("tel-data")
                            .debug_selector(|| "tel-data".into())
                            .cursor_pointer()
                            .text_color(crate::theme::accent())
                            .child(tr(if c.shown { "Hide the exact data" } else { "Show the exact data" }))
                            .on_click(cx.listener(|app, _, _, cx| app.toggle_consent_data(cx))),
                    ),
            )
            .children(c.data.clone().filter(|_| c.shown).map(|data| {
                div().w_full().flex_none().p(px(10.)).rounded(px(8.)).bg(rgba(0x0000004d)).text_size(px(10.5)).text_color(rgb(0xd0d0d0)).child(data)
            }))
            .child(line(
                tr("Never sent: your Apple account, library, playlists, listening history, file names, IP address (it is not stored), or any raw machine id or user name."),
                0.5,
            ))
            .child(line(
                tr("You can change this any time in Settings. Turning it off also asks the server to delete what it holds for this device."),
                0.42,
            ));
        Some(
            div()
                .id("tel-away")
                .absolute()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000008c))
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(card)
                .into_any_element(),
        )
    }
}
