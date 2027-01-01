//! The keyboard in Settings: Tab and Shift+Tab walk the controls in the order they are drawn, Enter and Space press the
//! one in focus (gpui does that for anything with a click), and in an open dropdown Up and Down move too. A control
//! that takes the keyboard is handed to [`App::stop`] while the sheet is built, which rings it and scrolls it into view.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{BoxShadow, Context, FocusHandle, InteractiveElement, ScrollHandle, SharedString, Window, canvas, point};

use super::App;
use crate::theme::px;

/// What the keyboard is walking: an open dropdown or a question holds it until it closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layer {
    Page,
    Menu,
    Dialog,
}

#[derive(Default)]
pub(super) struct Stops {
    handles: RefCell<HashMap<SharedString, FocusHandle>>,
    /// The controls of each layer, in the order drawn.
    order: [RefCell<Vec<SharedString>>; 3],
    /// The chosen row of the open dropdown, where the keyboard enters it.
    pub(super) menu_at: Cell<usize>,
    /// Where the keyboard was, for when the control it was on is gone.
    last: Cell<usize>,
    reveal: Rc<Cell<bool>>,
}

impl Stops {
    pub(super) fn clear(&self, layer: Layer) {
        self.order[layer as usize].borrow_mut().clear();
    }

    pub(super) fn len(&self, layer: Layer) -> usize {
        self.order[layer as usize].borrow().len()
    }

    /// Drops what was added after `len`: the controls of a row that is shown dimmed.
    pub(super) fn truncate(&self, layer: Layer, len: usize) {
        self.order[layer as usize].borrow_mut().truncate(len);
    }

    /// Gives `key` a handle made elsewhere, for a control that is focused from outside too.
    pub(super) fn adopt(&self, key: &'static str, handle: &FocusHandle) {
        self.handles.borrow_mut().insert(key.into(), handle.clone());
    }

    pub(super) fn focus(&self, key: &str, window: &mut Window, cx: &mut gpui::App) {
        if let Some(h) = self.handles.borrow().get(key) {
            window.focus(h, cx);
        }
    }

    fn position(&self, layer: Layer, window: &Window) -> Option<usize> {
        let handles = self.handles.borrow();
        self.order[layer as usize]
            .borrow()
            .iter()
            .position(|k| handles.get(k).is_some_and(|h| h.is_focused(window)))
    }
}

/// The index after `at` among `len`, around the ends.
fn step(at: usize, len: usize, back: bool) -> usize {
    (at + if back { len - 1 } else { 1 }) % len
}

impl App {
    /// `el`, reachable by the keyboard as a control of the Settings page.
    pub(super) fn stop<E>(&self, key: impl Into<SharedString>, el: E, cx: &Context<Self>) -> E
    where
        E: InteractiveElement + ParentElement + Styled,
    {
        self.stop_in(Layer::Page, key, el, vec![self.settings_scroll.clone()], cx)
    }

    /// As [`App::stop`], in `layer`, inside the scrolling lists `scrolls` (the innermost first).
    pub(super) fn stop_in<E>(
        &self,
        layer: Layer,
        key: impl Into<SharedString>,
        el: E,
        scrolls: Vec<ScrollHandle>,
        cx: &Context<Self>,
    ) -> E
    where
        E: InteractiveElement + ParentElement + Styled,
    {
        let key = key.into();
        let handle = self
            .stops
            .handles
            .borrow_mut()
            .entry(key.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone();
        self.stops.order[layer as usize].borrow_mut().push(key);
        let (watched, reveal) = (handle.clone(), self.stops.reveal.clone());
        // Sits over the control to learn where it was laid out, and brings it into view when the keyboard reaches it.
        let finder = canvas(
            move |mut b, window, _| {
                if !reveal.get() || !watched.is_focused(window) {
                    return;
                }
                reveal.set(false);
                for s in &scrolls {
                    let view = s.bounds();
                    // Not in this list (a tab at the side, the close button).
                    if b.left() < view.left() || b.left() >= view.right() {
                        continue;
                    }
                    let gap = px(8.);
                    let by = if b.top() < view.top() + gap {
                        view.top() + gap - b.top()
                    } else if b.bottom() > view.bottom() - gap {
                        view.bottom() - gap - b.bottom()
                    } else {
                        continue;
                    };
                    let was = s.offset();
                    let y = (was.y + by).max(-s.max_offset().y).min(gpui::px(0.));
                    s.set_offset(point(was.x, y));
                    b.origin.y += y - was.y;
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        el.relative()
            .track_focus(&handle)
            .focus_visible(|s| {
                s.shadow(vec![BoxShadow {
                    color: gpui::rgb(0xfc3c44).into(),
                    offset: point(gpui::px(0.), gpui::px(0.)),
                    blur_radius: gpui::px(0.),
                    spread_radius: px(2.),
                    inset: false,
                }])
            })
            .child(finder)
    }

    fn layer(&self) -> Layer {
        if self.confirm_sign_out {
            Layer::Dialog
        } else if self.drop.open.is_some() {
            Layer::Menu
        } else {
            Layer::Page
        }
    }

    /// Moves the keyboard to the next control, or the one before.
    pub(super) fn tab_settings(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let layer = self.layer();
        let len = self.stops.len(layer);
        if len == 0 {
            return;
        }
        let next = match (self.stops.position(layer, window), layer) {
            (Some(at), _) => step(at, len, back),
            (None, Layer::Menu) => self.stops.menu_at.get().min(len - 1),
            (None, Layer::Dialog) => 0,
            // Nothing in focus yet, or the control it was on went away.
            (None, Layer::Page) => self.stops.last.get().min(len - 1),
        };
        if layer == Layer::Page {
            self.stops.last.set(next);
        }
        let key = self.stops.order[layer as usize].borrow()[next].clone();
        self.stop_scroll();
        self.stops.reveal.set(true);
        self.stops.focus(&key, window, cx);
        cx.notify();
    }

    /// Takes the keys the sheet's controls are walked with; says whether it did.
    pub(super) fn settings_keys(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &ev.keystroke;
        if self.settings.is_none() || self.signin.is_some() || self.wheel.is_some() {
            return false;
        }
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return false;
        }
        match k.key.as_str() {
            "tab" => self.tab_settings(k.modifiers.shift, window, cx),
            // The menu floats beside the sheet, so its keys never reach the sheet's own handler.
            "escape" if self.drop.open.is_some() => {
                if let Some(menu) = self.drop.open.take() {
                    self.stops.focus(menu, window, cx);
                    cx.notify();
                }
            }
            "up" | "down" if self.layer() == Layer::Menu => self.tab_settings(k.key == "up", window, cx),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::App;
    use super::{Layer, step};

    #[test]
    fn steps_wrap_around_both_ends() {
        assert_eq!(step(0, 3, false), 1);
        assert_eq!(step(2, 3, false), 0);
        assert_eq!(step(0, 3, true), 2);
        assert_eq!(step(0, 1, true), 0);
    }

    #[gpui::test]
    fn tab_walks_every_section_and_enter_presses_what_is_in_focus(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        crate::prefs::remove("update_auto");
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
        app.update_in(cx, |a, window, cx| {
            a.settings = Some(0);
            window.focus(&a.focus, cx);
            cx.notify();
        });
        cx.run_until_parked();
        for tab in 0..super::super::settings::TAB_COUNT {
            app.update_in(cx, |a, _, cx| {
                a.settings = Some(tab);
                cx.notify();
            });
            cx.run_until_parked();
            let n = app.update_in(cx, |a, _, _| a.stops.len(Layer::Page));
            assert!(
                n > super::super::settings::TAB_COUNT,
                "tab {tab} has controls besides the sidebar: {n}"
            );
            // Once round and back to where it started.
            app.update_in(cx, |a, window, cx| a.tab_settings(false, window, cx));
            cx.run_until_parked();
            let first = app.update_in(cx, |a, window, _| a.stops.position(Layer::Page, window));
            for _ in 0..n {
                cx.simulate_keystrokes("tab");
            }
            assert_eq!(
                app.update_in(cx, |a, window, _| a.stops.position(Layer::Page, window)),
                first,
                "tab {tab}"
            );
            cx.simulate_keystrokes("shift-tab");
            let back = app.update_in(cx, |a, window, _| a.stops.position(Layer::Page, window));
            assert_eq!(back, first.map(|f| step(f, n, true)), "tab {tab}");
        }
        // Enter on a switch flips it; the keyboard stays on it.
        app.update_in(cx, |a, window, cx| {
            a.settings = Some(0);
            cx.notify();
            window.refresh();
        });
        cx.run_until_parked();
        let was = crate::prefs::get_bool("update_auto", true);
        app.update_in(cx, |a, window, cx| a.stops.focus("st-toggle-update_auto", window, cx));
        cx.run_until_parked();
        let press = |cx: &mut gpui::VisualTestContext, key: &'static str| {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke });
            cx.run_until_parked();
        };
        press(cx, "enter");
        assert_eq!(crate::prefs::get_bool("update_auto", true), !was);
        press(cx, "space");
        assert_eq!(crate::prefs::get_bool("update_auto", true), was);
        // A dropdown opens, is walked with the arrows, and hands the keyboard back to its button.
        app.update_in(cx, |a, window, cx| a.stops.focus("dd-updchannel", window, cx));
        cx.run_until_parked();
        press(cx, "enter");
        assert_eq!(app.update_in(cx, |a, _, _| a.drop.open), Some("dd-updchannel"));
        press(cx, "down");
        let at = app.update_in(cx, |a, window, _| a.stops.position(Layer::Menu, window));
        assert!(at.is_some(), "the keyboard is in the menu");
        press(cx, "escape");
        assert_eq!(app.update_in(cx, |a, _, _| (a.drop.open, a.settings)), (None, Some(0)));
        press(cx, "enter");
        press(cx, "tab");
        press(cx, "enter");
        assert_eq!(app.update_in(cx, |a, _, _| a.drop.open), None, "picking closed it");
        crate::prefs::remove("update_auto");
        crate::prefs::remove("update_channel");
    }
}
