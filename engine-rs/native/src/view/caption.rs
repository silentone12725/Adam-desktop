//! Windows: the window's own title bar is solid, so it is hidden and this see-through strip stands in for it, with
//! the three window buttons. Windows itself handles the clicks, dragging, snapping and resizing through the areas.

use gpui::{Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, WindowControlArea, div, rgb};

use crate::theme::ink;

pub(super) const HEIGHT: f32 = 30.;

/// Laid over the top of the window; `px` here is the system's own, as the buttons do not follow the interface scale.
pub(super) fn strip(window: &Window) -> Div {
    let max = if window.is_maximized() { "\u{E923}" } else { "\u{E922}" };
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea| {
        let close = area == WindowControlArea::Close;
        div()
            .id(id)
            .w(gpui::px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .font_family("Segoe MDL2 Assets")
            .text_size(gpui::px(10.))
            .text_color(ink(0.85))
            .hover(move |s| if close { s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff)) } else { s.bg(ink(0.1)) })
            .window_control_area(area)
            .child(glyph)
    };
    div()
        .debug_selector(|| "caption".into())
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(gpui::px(HEIGHT))
        .flex()
        .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
        .child(button("cap-min", "\u{E921}", WindowControlArea::Min))
        .child(button("cap-max", max, WindowControlArea::Max))
        .child(button("cap-close", "\u{E8BB}", WindowControlArea::Close))
}
