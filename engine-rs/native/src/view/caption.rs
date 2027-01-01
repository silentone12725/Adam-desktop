//! The window has no title bar and no window buttons, as in the Electron app. An invisible strip along the top moves
//! and snaps it instead.
//!
//! Nothing is reserved for it: the page starts at the very top. The strip is thin, so it stays clear of the buttons in
//! the bar, and the bar's empty space drags the window too (`band`). On Windows the strip's right end counts as the
//! maximise button, so Windows 11 offers its snap layouts there; on Linux thin borders resize the window.

#[cfg(windows)]
use gpui::WindowControlArea;
use gpui::{Div, InteractiveElement, MouseButton, MouseDownEvent, ParentElement, Styled, Window, div};

/// `px` here and below is the system's own: none of this follows the interface scale.
const HEIGHT: f32 = 10.;

/// The drags begun, for the tests: the test platform has no window to move.
#[cfg(test)]
thread_local!(pub(super) static DRAGS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });

/// The edge's height at the interface scale: never more than what is under it has moved down by.
fn height() -> gpui::Pixels {
    gpui::px(HEIGHT * crate::theme::scale().min(1.))
}

/// A press on the window's own ground: Windows or the compositor then moves the window, and snaps it at the edges.
fn press(ev: &MouseDownEvent, window: &mut Window) {
    #[cfg(test)]
    DRAGS.set(DRAGS.get() + 1);
    // The test platform has no window to move.
    if cfg!(test) {
        return;
    }
    let double = ev.click_count == 2;
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
        use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetCursorPos, HTCAPTION, PostMessageW, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
        };
        let Ok(RawWindowHandle::Win32(h)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else { return };
        let msg = if double { WM_NCLBUTTONDBLCLK } else { WM_NCLBUTTONDOWN };
        // SAFETY: plain calls for a window of this thread. Posted, so the move starts after this event is over.
        unsafe {
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            let _ = ReleaseCapture();
            let spot = ((at.y as u16 as u32) << 16 | at.x as u16 as u32) as isize;
            let _ = PostMessageW(
                Some(HWND(h.hwnd.get() as *mut _)),
                msg,
                WPARAM(HTCAPTION as usize),
                LPARAM(spot),
            );
        }
    }
    #[cfg(not(windows))]
    if double {
        window.zoom_window();
    } else {
        window.start_window_move();
    }
}

/// Laid under the bar's controls, filling it: they block the pointer, so only empty space drags.
pub(super) fn band() -> Div {
    div()
        .debug_selector(|| "drag-band".into())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .block_mouse_except_scroll()
        .on_mouse_down(MouseButton::Left, |ev, window, _| press(ev, window))
}

/// Laid over the top of the window.
#[cfg(windows)]
pub(super) fn strip() -> Div {
    div()
        .debug_selector(|| "caption".into())
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(height())
        .flex()
        .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
        .child(div().w(gpui::px(46.)).h_full().occlude().window_control_area(WindowControlArea::Max))
}

/// Laid over the whole window: the strip at the top, then the borders.
#[cfg(not(windows))]
pub(super) fn strip() -> Div {
    use gpui::{CursorStyle, ResizeEdge};
    const EDGE: f32 = 5.;
    const CORNER: f32 = 12.;
    let drag = div()
        .debug_selector(|| "caption".into())
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(height())
        .block_mouse_except_scroll()
        .on_mouse_down(MouseButton::Left, |ev, window, _| press(ev, window));
    let border = |edge: ResizeEdge| {
        let b = div().absolute().block_mouse_except_scroll().on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            if !cfg!(test) {
                window.start_window_resize(edge);
            }
        });
        let (e, c) = (gpui::px(EDGE), gpui::px(CORNER));
        let b = match edge {
            ResizeEdge::Top => b.top_0().left(c).right(c).h(e),
            ResizeEdge::Bottom => b.bottom_0().left(c).right(c).h(e),
            ResizeEdge::Left => b.left_0().top(c).bottom(c).w(e),
            ResizeEdge::Right => b.right_0().top(c).bottom(c).w(e),
            ResizeEdge::TopLeft => b.top_0().left_0().size(c),
            ResizeEdge::TopRight => b.top_0().right_0().size(c),
            ResizeEdge::BottomLeft => b.bottom_0().left_0().size(c),
            ResizeEdge::BottomRight => b.bottom_0().right_0().size(c),
        };
        b.cursor(match edge {
            ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
            ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
            ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
            ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        })
    };
    // A layer with no hitbox of its own: only the strip and the borders take the pointer.
    div().absolute().top_0().left_0().size_full().child(drag).children(
        [
            ResizeEdge::Top,
            ResizeEdge::Bottom,
            ResizeEdge::Left,
            ResizeEdge::Right,
            ResizeEdge::TopLeft,
            ResizeEdge::TopRight,
            ResizeEdge::BottomLeft,
            ResizeEdge::BottomRight,
        ]
        .map(border),
    )
}
