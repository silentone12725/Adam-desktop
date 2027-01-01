//! The Windows tray menu: a window of our own at the pointer, drawn like the app's context menus over the compositor blur
//! (the system's menu can only be dark or light). Linux trays draw their menus themselves.

use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div,
};

use super::App;
use crate::theme::{LABEL, MENU_HOVER, R_CONTROL, SEPARATOR, px, surface, tok};
use crate::tray::{TrayState, cmd_of_item, menu_items};

const W: f32 = 224.;
const ROW: f32 = 26.;
const RULE: f32 = 9.;
const PAD: f32 = 5.;

/// The window's size for the menu of `state`, before the interface scale.
pub fn size_of(state: &TrayState) -> (f32, f32) {
    let h = menu_items(state).iter().map(|(_, l)| if l.is_some() { ROW } else { RULE }).sum::<f32>();
    (W, h + 2. * PAD)
}

pub struct TrayMenu {
    app: WeakEntity<App>,
    state: TrayState,
    /// The row under the pointer or picked with the arrows, as an index into the items.
    at: Option<usize>,
    pub focus: FocusHandle,
    was_active: bool,
    _watch: Subscription,
}

impl TrayMenu {
    pub fn new(app: WeakEntity<App>, state: TrayState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // A menu goes as soon as something else is in front.
        let watch = cx.observe_window_activation(window, |m, window, _| {
            if window.is_window_active() {
                m.was_active = true;
            } else if m.was_active {
                window.remove_window();
            }
        });
        Self { app, state, at: None, focus, was_active: false, _watch: watch }
    }

    fn pick(&mut self, id: i32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = cmd_of_item(id) {
            let app = self.app.clone();
            // After this window's own update: the command may open or close windows.
            cx.defer(move |cx| {
                let _ = app.update(cx, |a, cx| a.on_tray(c, cx));
            });
        }
        window.remove_window();
    }

    /// The next row that can be picked, `by` rows on, going round.
    fn step(&mut self, by: isize) {
        let items = menu_items(&self.state);
        let rows: Vec<usize> = (0..items.len()).filter(|&i| items[i].1.is_some()).collect();
        let n = rows.len() as isize;
        let from = match self.at.and_then(|a| rows.iter().position(|&i| i == a)) {
            Some(p) => p as isize + by,
            None if by > 0 => 0,
            None => n - 1,
        };
        self.at = Some(rows[from.rem_euclid(n) as usize]);
    }
}

impl Render for TrayMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<AnyElement> = menu_items(&self.state)
            .into_iter()
            .enumerate()
            .map(|(n, (id, label))| {
                let Some(label) = label else {
                    let rule = div().h(px(1.)).mx(px(8.)).my(px((RULE - 1.) / 2.)).bg(tok(SEPARATOR));
                    return rule.into_any_element();
                };
                div()
                    .id(("tray-menu", n))
                    .debug_selector(move || format!("tray-menu-{id}"))
                    .h(px(ROW))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(R_CONTROL))
                    .cursor_pointer()
                    .hover(|s| s.bg(tok(MENU_HOVER)))
                    .on_hover(cx.listener(move |m, on: &bool, _, cx| {
                        if *on {
                            m.at = None;
                            cx.notify();
                        }
                    }))
                    .when(self.at == Some(n), |d| d.bg(tok(MENU_HOVER)))
                    .child(crate::i18n::tr(label))
                    .on_click(cx.listener(move |m, _, window, cx| m.pick(id, window, cx)))
                    .into_any_element()
            })
            .collect();
        // A thin tint over the compositor's blur.
        let ground = surface(0x2424269a);
        div()
            .size_full()
            .p(px(PAD))
            .flex()
            .flex_col()
            .bg(ground)
            .font_family(super::font())
            .text_size(px(13.))
            .text_color(tok(LABEL))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|m, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => window.remove_window(),
                    "down" | "tab" => m.step(1),
                    "up" => m.step(-1),
                    "enter" | "space" => {
                        if let Some(id) = m.at.map(|a| menu_items(&m.state)[a].0) {
                            m.pick(id, window, cx);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }))
            .children(rows)
    }
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Modifiers};

    #[gpui::test]
    fn the_tray_menu_lists_picks_and_closes(cx: &mut gpui::TestAppContext) {
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        let app = cx.new(|cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
        let state = TrayState { update: crate::tray::TrayUpdate::CountingDown, ..Default::default() };
        // Nine entries and three rules.
        assert_eq!(size_of(&state), (224., 10. * 26. + 3. * 9. + 10.));
        let weak = app.downgrade();
        let s = state.clone();
        let window = cx.add_window(|window, cx| TrayMenu::new(weak, s, window, cx));
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();
        for id in [1, 2, 4, 5, 6, 8, 12, 13, 10, 11] {
            assert!(vcx.debug_bounds(Box::leak(format!("tray-menu-{id}").into_boxed_str())).is_some(), "{id}");
        }
        window
            .update(&mut vcx, |m, _, _| {
                m.step(-1);
                assert_eq!(menu_items(&m.state)[m.at.unwrap()].0, 11, "up from nothing is the last row");
                m.step(1);
                assert_eq!(menu_items(&m.state)[m.at.unwrap()].0, 1, "and round to the first");
            })
            .unwrap();
        let at = vcx.debug_bounds("tray-menu-8").expect("drawn").center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
        assert!(window.update(&mut vcx, |_, _, _| ()).is_err(), "a pick closes the menu");
    }
}
