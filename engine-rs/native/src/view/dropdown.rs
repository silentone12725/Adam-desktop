//! The Settings dropdown, styled as the Electron app's: a button naming the choice, and a frosted menu that floats over the
//! sheet (nothing under it moves), the chosen row marked with the accent bar.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use super::keyboard::Layer;
use crate::theme::px;
use crate::theme::*;

#[derive(Default)]
pub(super) struct Dropdown {
    /// Which dropdown is open.
    pub(super) open: Option<&'static str>,
    /// Where each button was last drawn, so the menu can hang under it.
    pub(super) at: Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
}

/// The choices of one dropdown: (value, label).
pub(super) type Choices = Vec<(String, String)>;

impl App {
    /// The look of a dropdown's button, showing the label of `current` (the first choice when it is not listed).
    pub(super) fn drop_button_face(&self, choices: &Choices, current: &str) -> Div {
        let shown = choices.iter().find(|c| c.0 == current).or(choices.first()).map(|c| c.1.clone()).unwrap_or_default();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .pl(px(12.))
            .pr(px(10.))
            .max_w(px(320.))
            .rounded(px(8.))
            .bg(white(0.10))
            .border_1()
            .border_color(white(0.18))
            .text_size(px(12.))
            .child(div().min_w_0().truncate().child(shown))
            .child(div().flex_none().text_size(px(8.)).text_color(white(0.45)).child("▼"))
    }

    /// The button of the dropdown `key`.
    pub(super) fn drop_button(&self, key: &'static str, choices: &Choices, current: &str, cx: &mut Context<Self>) -> AnyElement {
        let at = self.drop.at.clone();
        div()
            .on_children_prepainted(move |b, _, _| {
                if let Some(b) = b.first() {
                    at.borrow_mut().insert(key, *b);
                }
            })
            .child(self.stop(
                key,
                self.drop_button_face(choices, current)
                    .id(key)
                    .debug_selector(move || key.to_string())
                    .hover(|s| s.bg(white(0.15)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.drop.open = (app.drop.open != Some(key)).then_some(key);
                        if key == "dd-device" {
                            app.refresh_audio(cx);
                        }
                        cx.notify();
                    })),
                cx,
            ))
            .into_any_element()
    }

    /// The open menu, drawn above everything.
    pub(super) fn drop_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.drop.open?;
        self.settings?;
        if key == "dd-model" && self.signed_in {
            return None;
        }
        let b = *self.drop.at.borrow().get(key)?;
        let (choices, current) = self.drop_choices(key);
        self.stops.clear(Layer::Menu);
        self.stops.menu_at.set(choices.iter().position(|c| c.0 == current).unwrap_or(0));
        let inside = self.scroller("dropdown");
        let rows = choices.into_iter().enumerate().map(|(n, (value, label))| {
            let on = value == current;
            let row = div()
                .id((key, n))
                .debug_selector(move || format!("{key}-{n}"))
                .flex()
                .items_stretch()
                .flex_none()
                .cursor_pointer()
                .hover(|s| s.bg(white(0.07)))
                .child(div().w(px(3.)).flex_none().when(on, |d| d.bg(rgb(0xfc3c44))))
                .child(
                    div()
                        .flex_1()
                        .pl(px(10.))
                        .pr(px(16.))
                        .py(px(8.))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(label),
                )
                .on_click(cx.listener(move |app, ev: &ClickEvent, window, cx| {
                    app.drop_pick(key, value.clone(), cx);
                    if matches!(ev, ClickEvent::Keyboard(_)) {
                        app.stops.focus(key, window, cx);
                    }
                }));
            self.stop_in(Layer::Menu, format!("{key}-{n}"), row, vec![inside.clone()], cx)
        });
        let menu = div()
            .id("dd-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(b.size.width)
            .max_w(px(340.))
            .max_h(px(260.))
            .overflow_y_scroll()
            .py(px(4.))
            .rounded(px(10.))
            .bg(surface(0x202024b8))
            .backdrop_blur(px(40.))
            .backdrop_saturate(2.0)
            .border_1()
            .border_color(white(0.14))
            .shadow_lg()
            .text_size(px(12.))
            .text_color(tok(LABEL))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move |app, ev: &MouseDownEvent, _, cx| {
                // A press on the button itself is left to the button, which closes the menu.
                let on_button = app.drop.at.borrow().get(key).is_some_and(|b| b.contains(&ev.position));
                if !on_button {
                    app.drop.open = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .children(rows);
        let menu = self.smooth(menu, "dropdown", inside.clone(), cx);
        Some(
            anchored()
                .anchor(Anchor::TopRight)
                .position(point(b.origin.x + b.size.width, b.origin.y + b.size.height + px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(menu)
                .into_any_element(),
        )
    }
}
