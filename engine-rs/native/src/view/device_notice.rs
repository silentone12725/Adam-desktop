//! Apple's question while music plays ("More than one device is trying to play music."): its own words and buttons over
//! everything, on the same glass sheet as sign-in. The button pressed goes back to Apple's library, which does what
//! Apple attached to it.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{Animation, AnimationExt as _, AnyElement, Context, FontWeight, div, ease_out_quint, relative, rgba};

use super::App;
use super::signin_sheet::push_button;
use super::figma::white;
use crate::theme::{R_SHEET, ink, px, surface};

impl App {
    pub(super) fn answer_notice(&mut self, id: u64, button: usize, cx: &mut Context<Self>) {
        bad_apple_drm::notice::answer(id, button);
        self.notice = None;
        cx.notify();
    }

    /// As a Mac alert: Return presses the coloured button (the last), Esc the first, which is also what Apple's library
    /// takes when nobody answers. Nothing else gets past it.
    pub(super) fn notice_key(&mut self, ev: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let Some((id, count)) = self.notice.as_ref().map(|n| (n.id, n.buttons.len())) else { return };
        match ev.keystroke.key.as_str() {
            "enter" => self.answer_notice(id, count.saturating_sub(1), cx),
            "escape" => self.answer_notice(id, 0, cx),
            _ => {}
        }
        cx.stop_propagation();
    }

    pub(super) fn notice_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.notice.as_ref()?;
        let id = n.id;
        let last = n.buttons.len().saturating_sub(1);
        let buttons = n.buttons.iter().enumerate().map(|(i, label)| {
            let el = div().id(("notice-button", i)).debug_selector(move || format!("notice-button-{i}"));
            push_button(el, label.clone(), i == last, true)
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .on_click(cx.listener(move |app, _, _, cx| app.answer_notice(id, i, cx)))
        });
        let body = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .px(px(20.))
            .pt(px(22.))
            .pb(px(16.))
            .text_center()
            .child(div().w_full().text_size(px(15.)).font_weight(FontWeight::BOLD).child(n.title.clone()))
            .when(!n.message.is_empty(), |d| {
                d.child(div().w_full().text_size(px(12.)).text_color(ink(0.6)).child(n.message.clone()))
            });
        let bar = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(8.))
            .pt(px(12.))
            .px(px(16.))
            .pb(px(14.))
            .border_t_1()
            .border_color(white(0.08))
            .bg(white(0.02))
            .children(buttons);
        let card = div()
            .id("notice-card")
            .debug_selector(|| "notice-card".into())
            .w(px(340.))
            .max_w(relative(0.92))
            .flex()
            .flex_col()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .bg(surface(0x2b2b2d99))
            .backdrop_blur(px(40.))
            .backdrop_saturate(1.8)
            .border_1()
            .border_color(white(0.1))
            .shadow_2xl()
            .text_color(white(0.88))
            .text_size(px(13.))
            .child(body)
            .child(bar);
        let card = if crate::prefs::get_bool("reduce_motion", false) {
            card.into_any_element()
        } else {
            card.with_animation(
                "notice-in",
                Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
                |el, d| el.opacity(d).relative().top(px(-8. * (1. - d))),
            )
            .into_any_element()
        };
        Some(
            div()
                .id("notice-away")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000052))
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(card)
                .into_any_element(),
        )
    }
}
