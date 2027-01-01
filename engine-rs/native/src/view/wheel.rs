//! The time wheel: the iOS picker in a small popout over Settings. Hours, minutes and, on a 12-hour clock, AM/PM are
//! drums seen from the front: rows sit 21 degrees apart on a cylinder, squashed and faded as they turn away. The digits
//! are drawn as shapes (`icons.rs`, `glyph-*`) because only those can be squashed.

use std::time::Instant;

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::theme::{LABEL, light, px, scale, surface, tok};

/// Degrees between two rows on the drum, and its radius: together a 29-point row at the front.
const STEP_DEG: f32 = 21.;
const RADIUS: f32 = 82.;
/// The height of a digit at the front.
const GLYPH_H: f32 = 19.;
const GLYPH_W: f32 = GLYPH_H * 14. / 20.;
const W: f32 = 264.;
const H: f32 = 196.;
const BAND_H: f32 = 32.;

/// One drum. `pos` is the row at the front, fractional while it moves; a wrapping drum lets it run on in both
/// directions and reads it modulo `count`.
#[derive(Clone, Debug)]
pub struct Drum {
    pub pos: f32,
    pub count: i32,
    pub wraps: bool,
    velocity: f32,
    target: Option<f32>,
}

impl Drum {
    pub fn new(value: i32, count: i32, wraps: bool) -> Drum {
        Drum {
            pos: value as f32,
            count,
            wraps,
            velocity: 0.,
            target: None,
        }
    }

    pub fn value(&self) -> i32 {
        let row = self.target.unwrap_or(self.pos).round() as i32;
        if self.wraps {
            row.rem_euclid(self.count)
        } else {
            row.clamp(0, self.count - 1)
        }
    }

    fn held(&self, pos: f32) -> f32 {
        if self.wraps {
            pos
        } else {
            pos.clamp(0., (self.count - 1) as f32)
        }
    }

    /// Follows a finger or pointer by `rows`.
    pub fn drag(&mut self, rows: f32) {
        self.velocity = 0.;
        self.target = None;
        self.pos = self.held(self.pos + rows);
    }

    /// Let go while moving at `rows` per second.
    pub fn fling(&mut self, rows_per_s: f32) {
        self.target = None;
        self.velocity = rows_per_s.clamp(-60., 60.);
    }

    /// Turns `n` rows on from where it is heading.
    pub fn step(&mut self, n: i32) {
        self.velocity = 0.;
        let from = self.target.unwrap_or(self.pos).round();
        self.target = Some(self.held(from + n as f32));
    }

    /// Turns to `value` the short way round.
    pub fn go(&mut self, value: i32) {
        let mut by = value - self.value();
        if self.wraps {
            by = (by + self.count / 2).rem_euclid(self.count) - self.count / 2;
        }
        self.step(by);
    }

    /// Moves on by `dt` seconds and says whether it is still moving. It always comes to rest on a row.
    pub fn tick(&mut self, dt: f32, still: bool) -> bool {
        if still {
            // "Reduce animations": straight there.
            let rest = self.target.take().unwrap_or(self.pos).round();
            self.pos = self.held(rest);
            self.velocity = 0.;
            return false;
        }
        if self.velocity.abs() > 1.5 {
            self.pos += self.velocity * dt;
            self.velocity *= (-4. * dt).exp();
            if self.pos != self.held(self.pos) {
                self.pos = self.held(self.pos);
                self.velocity = 0.;
            }
            return true;
        }
        self.velocity = 0.;
        let to = self.held(self.target.unwrap_or(self.pos.round()));
        self.pos += (to - self.pos) * (1. - (-18. * dt).exp());
        if (to - self.pos).abs() < 0.004 {
            self.pos = to;
            self.target = None;
            return false;
        }
        self.target = Some(to);
        true
    }
}

/// Where the row `d` rows from the front is drawn: offset down from the middle, height squash and opacity. None once it
/// has turned out of sight.
pub fn drum_place(d: f32) -> Option<(f32, f32, f32)> {
    let angle = (d * STEP_DEG).to_radians();
    if angle.abs() >= 85f32.to_radians() {
        return None;
    }
    let cos = angle.cos();
    let near = d.abs().min(1.);
    let alpha = (1. - near * 0.62) * cos.powf(1.6);
    Some((RADIUS * angle.sin(), cos, alpha))
}

/// The row under a point `dy` below the middle.
fn row_at(dy: f32) -> f32 {
    (dy / RADIUS).clamp(-0.99, 0.99).asin().to_degrees() / STEP_DEG
}

/// The drums of one time. With a 12-hour clock the hour drum still holds 24 rows, shown 12, 1 … 11 twice, so turning
/// from 11 to 12 changes AM/PM as it does on iOS.
pub struct Wheel {
    pub hour: Drum,
    pub minute: Drum,
    pub half: Option<Drum>,
    pub column: usize,
    typed: String,
    typed_at: Instant,
    seen: Instant,
    /// A drag: the column, the last pointer height, when, its speed, and how far it went in all.
    held: Option<(usize, f32, Instant, f32, f32)>,
    focus: FocusHandle,
}

impl Wheel {
    pub fn new(minutes: i64, twelve: bool, focus: FocusHandle) -> Wheel {
        let (h, m) = ((minutes / 60).clamp(0, 23) as i32, (minutes % 60).max(0) as i32);
        Wheel {
            hour: Drum::new(h, 24, true),
            minute: Drum::new(m, 60, true),
            half: twelve.then(|| Drum::new(i32::from(h >= 12), 2, false)),
            column: 0,
            typed: String::new(),
            typed_at: Instant::now(),
            seen: Instant::now(),
            held: None,
            focus,
        }
    }

    pub fn minutes(&self) -> i64 {
        i64::from(self.hour.value()) * 60 + i64::from(self.minute.value())
    }

    fn columns(&self) -> usize {
        2 + usize::from(self.half.is_some())
    }

    fn drum(&mut self, column: usize) -> Option<&mut Drum> {
        match column {
            0 => Some(&mut self.hour),
            1 => Some(&mut self.minute),
            _ => self.half.as_mut(),
        }
    }

    /// AM/PM chosen on its own drum moves the hour to that half of the day.
    fn half_chosen(&mut self) {
        let Some(half) = &self.half else { return };
        let (want, hour) = (half.value(), self.hour.value());
        if want != i32::from(hour >= 12) {
            // The same label twelve rows away looks the same, so nothing is seen to turn.
            let by = if want == 1 { 12. } else { -12. };
            self.hour.pos += by;
            self.hour.target = self.hour.target.map(|t| t + by);
        }
    }

    /// And the hour drum moves AM/PM.
    fn follow_hour(&mut self) {
        let want = i32::from(self.hour.value() >= 12);
        if let Some(half) = &mut self.half
            && half.value() != want
        {
            half.go(want);
        }
    }

    pub fn moved(&mut self, column: usize) {
        if column == 2 {
            self.half_chosen()
        } else if column == 0 {
            self.follow_hour()
        }
    }

    /// Up and Right of a key press. Returns false for a key the wheel does not use.
    pub fn key(&mut self, key: &str, back: bool) -> bool {
        let column = self.column;
        let columns = self.columns();
        // Digits typed in one column do not carry into the next.
        if matches!(key, "left" | "right" | "tab") {
            self.typed.clear();
        }
        let step = |w: &mut Wheel, n: i32| {
            if let Some(d) = w.drum(column) {
                d.step(n);
            }
            w.moved(column);
        };
        match key {
            "up" => step(self, 1),
            "down" => step(self, -1),
            "pageup" => step(self, 5),
            "pagedown" => step(self, -5),
            "home" | "end" => {
                let twelve = self.half.is_some();
                let half = self.hour.value() / 12 * 12;
                if let Some(d) = self.drum(column) {
                    let last = d.count - 1;
                    let (first, last) = if column == 0 && twelve {
                        (half, half + 11)
                    } else {
                        (0, last)
                    };
                    d.go(if key == "home" { first } else { last });
                }
                self.moved(column);
            }
            "left" => self.column = (column + columns - 1) % columns,
            "right" => self.column = (column + 1) % columns,
            "tab" => self.column = (column + if back { columns - 1 } else { 1 }) % columns,
            "a" | "p" if self.half.is_some() => {
                if let Some(h) = &mut self.half {
                    h.go(i32::from(key == "p"));
                }
                self.half_chosen();
            }
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() && column < 2 => self.type_digit(k),
            _ => return false,
        }
        true
    }

    fn type_digit(&mut self, digit: &str) {
        if self.typed_at.elapsed().as_millis() > 1200 || self.typed.len() >= 2 {
            self.typed.clear();
        }
        self.typed_at = Instant::now();
        self.typed.push_str(digit);
        let n: i32 = self.typed.parse().unwrap_or(0);
        let (column, twelve, pm) = (self.column, self.half.is_some(), self.hour.value() >= 12);
        match column {
            0 if twelve && (1..=12).contains(&n) => self.hour.go(n % 12 + if pm { 12 } else { 0 }),
            0 if !twelve && n < 24 => self.hour.go(n),
            1 if n < 60 => self.minute.go(n),
            _ => {}
        }
        self.moved(column);
    }

    /// Moves every drum on to now; true while any is moving.
    fn tick(&mut self, still: bool) -> bool {
        let dt = self.seen.elapsed().as_secs_f32().min(0.05);
        self.seen = Instant::now();
        if self.held.is_some() {
            return false;
        }
        let hour = self.hour.tick(dt, still);
        if hour {
            self.follow_hour();
        }
        let minute = self.minute.tick(dt, still);
        let half = self.half.as_mut().is_some_and(|h| h.tick(dt, still));
        hour || minute || half
    }

    fn press(&mut self, column: usize, y: f32) {
        self.column = column;
        self.typed.clear();
        self.held = Some((column, y, Instant::now(), 0., 0.));
    }

    fn drag_to(&mut self, y: f32) {
        let Some((column, last, at, speed, gone)) = self.held else {
            return;
        };
        let rows = (last - y) / (RADIUS * STEP_DEG.to_radians() * scale());
        if let Some(d) = self.drum(column) {
            d.drag(rows);
        }
        self.moved(column);
        let dt = at.elapsed().as_secs_f32().max(0.008);
        self.held = Some((
            column,
            y,
            Instant::now(),
            speed * 0.4 + rows / dt * 0.6,
            gone + (last - y).abs(),
        ));
    }

    /// Let go: a short press turns the row under it to the front; a moving drag flings.
    fn release(&mut self, from_middle: f32, still: bool) {
        let Some((column, _, at, speed, gone)) = self.held.take() else {
            return;
        };
        self.seen = Instant::now();
        if gone < 4. * scale() {
            let n = row_at(from_middle / scale()).round() as i32;
            if let Some(d) = self.drum(column) {
                d.step(n);
            }
        } else if at.elapsed().as_millis() < 80
            && !still
            && let Some(d) = self.drum(column)
        {
            d.fling(speed);
        }
        self.moved(column);
    }

    /// Scrolled by a mouse wheel (whole lines) or a touchpad (pixels).
    fn scrolled(&mut self, column: usize, delta: ScrollDelta) {
        self.column = column;
        self.seen = Instant::now();
        if let Some(d) = self.drum(column) {
            match delta {
                ScrollDelta::Lines(l) if l.y != 0. => d.step(if l.y > 0. { -1 } else { 1 }),
                ScrollDelta::Pixels(p) => d.drag(-f32::from(p.y) / (RADIUS * STEP_DEG.to_radians() * scale())),
                _ => {}
            }
        }
        self.moved(column);
    }

    fn label(&self, column: usize, row: i32) -> String {
        match column {
            0 if self.half.is_some() => ((row.rem_euclid(12) + 11) % 12 + 1).to_string(),
            0 => format!("{:02}", row.rem_euclid(24)),
            1 => format!("{:02}", row.rem_euclid(60)),
            _ => (if row == 0 { "AM" } else { "PM" }).to_owned(),
        }
    }

    /// The rows of one drum that are in sight: text, offset from the middle, squash, opacity.
    pub fn rows(&self, column: usize) -> Vec<(String, f32, f32, f32)> {
        let drum = match column {
            0 => &self.hour,
            1 => &self.minute,
            _ => match &self.half {
                Some(h) => h,
                None => return Vec::new(),
            },
        };
        let front = drum.pos.round() as i32;
        (front - 5..=front + 5)
            .filter(|r| drum.wraps || (0..drum.count).contains(r))
            .filter_map(|r| {
                let (y, squash, alpha) = drum_place(r as f32 - drum.pos)?;
                Some((self.label(column, r), y, squash, alpha))
            })
            .collect()
    }
}

/// Paints `text` (digits, A, P, M) centred on `at`, squashed to `squash` of its height.
fn paint_text(text: &str, at: Point<Pixels>, squash: f32, color: Hsla, window: &mut Window, cx: &mut gpui::App) {
    let (w, h) = (px(GLYPH_W), px(GLYPH_H));
    let gap = px(1.);
    let n = text.chars().count() as f32;
    let mut x = at.x - (w * n + gap * (n - 1.)) / 2.;
    let factor = window.scale_factor();
    for c in text.chars() {
        let bounds = Bounds::new(point(x, at.y - h / 2.), size(w, h));
        let center = bounds.center();
        let matrix = TransformationMatrix::unit()
            .translate(center.scale(factor))
            .scale(size(1., squash))
            .translate(center.scale(-factor));
        let _ = window.paint_svg(bounds, format!("icons/glyph-{c}.svg").into(), None, matrix, color, cx);
        x += w + gap;
    }
}

/// The button coming up over a drum whose middle is at `middle`, or anywhere else after a press on one.
fn let_go(
    middle: std::rc::Rc<std::cell::Cell<f32>>,
    cx: &Context<App>,
) -> impl Fn(&MouseUpEvent, &mut Window, &mut gpui::App) + use<> {
    let app = cx.weak_entity();
    move |ev, _, cx| {
        let _ = app.update(cx, |app, cx| {
            if let Some(w) = &mut app.wheel {
                w.release(f32::from(ev.position.y) - middle.get(), crate::prefs::get_bool("reduce_motion", false));
                cx.notify();
            }
        });
    }
}

impl App {
    pub(super) fn open_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.drop.open = None;
        self.wheel = Some(Wheel::new(
            super::update_ui::update_minutes(),
            crate::update::clock::twelve_hour(),
            focus,
        ));
        cx.notify();
    }

    /// Closes the popout, saving the time when `keep`.
    pub(super) fn close_wheel(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.wheel.take() else { return };
        window.focus(&self.focus, cx);
        if keep && w.minutes() != super::update_ui::update_minutes() {
            self.set_update_time(w.minutes(), cx);
        }
        cx.notify();
    }

    pub(super) fn wheel_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.settings.is_none() {
            self.wheel = None;
        }
        let still = crate::prefs::get_bool("reduce_motion", false);
        let w = self.wheel.as_mut()?;
        if w.tick(still) {
            window.request_animation_frame();
        }
        let button = *self.drop.at.borrow().get("upd-time")?;
        let (width, height) = (px(W), px(H));
        let columns = w.columns();
        let column = |n: usize, cx: &mut Context<Self>| {
            let rows = w.rows(n);
            let active = n == w.column;
            let name = [
                crate::i18n::tr("Hour"),
                crate::i18n::tr("Minute"),
                crate::i18n::tr("AM or PM"),
            ][n.min(2)]
            .clone();
            let value = w.label(
                n,
                match n {
                    0 => w.hour.value(),
                    1 => w.minute.value(),
                    _ => w.half.as_ref().map_or(0, Drum::value),
                },
            );
            let middle = std::rc::Rc::new(std::cell::Cell::new(0f32));
            let seen = middle.clone();
            div()
                .id(("wheel-column", n))
                .debug_selector(move || format!("wheel-column-{n}"))
                .role(gpui::Role::SpinButton)
                .aria_label(format!("{name}: {value}"))
                .w(px(if n == 2 { 60. } else { 52. }))
                .h_full()
                .cursor_pointer()
                .child(
                    canvas(
                        move |b, _, _| seen.set(f32::from(b.center().y)),
                        move |b, _, window, cx| {
                            let middle = b.center();
                            for (text, y, squash, alpha) in rows {
                                let mut color: Hsla = tok(LABEL).into();
                                color.a *= alpha * if active || y.abs() > 14. { 1. } else { 0.85 };
                                paint_text(&text, point(middle.x, middle.y + px(y)), squash, color, window, cx);
                            }
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, ev: &MouseDownEvent, _, cx| {
                        if let Some(w) = &mut app.wheel {
                            w.press(n, f32::from(ev.position.y));
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_up(MouseButton::Left, let_go(middle.clone(), cx))
                // Dragged past the popout's edge: the drum is let go there too, or it would rest between two rows.
                .on_mouse_up_out(MouseButton::Left, let_go(middle.clone(), cx))
                .on_scroll(cx.listener(move |app, ev: &ScrollEvent, _, cx| {
                    if let Some(w) = &mut app.wheel {
                        w.scrolled(n, ev.delta);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
        };
        let drums: Vec<_> = (0..columns).map(|n| column(n, cx)).collect();
        let panel = div()
            .id("wheel")
            .debug_selector(|| "wheel".into())
            .occlude()
            .track_focus(&w.focus)
            .relative()
            .w(width)
            .h(height)
            .rounded(px(16.))
            .bg(if light() { rgb(0xffffff) } else { surface(0x202024d8) })
            .backdrop_blur(px(40.))
            .backdrop_saturate(2.0)
            .border_1()
            .border_color(white(0.14))
            .shadow_lg()
            .overflow_hidden()
            // The capsule across the chosen row.
            .child(
                div()
                    .absolute()
                    .left(px(14.))
                    .right(px(14.))
                    .top((height - px(BAND_H)) / 2.)
                    .h(px(BAND_H))
                    .rounded_full()
                    .bg(white(0.09)),
            )
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .justify_center()
                    .gap(px(10.))
                    .children(drums),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|app, ev: &MouseMoveEvent, _, cx| {
                if let Some(w) = &mut app.wheel
                    && w.held.is_some()
                    && ev.pressed_button == Some(MouseButton::Left)
                {
                    w.drag_to(f32::from(ev.position.y));
                    cx.notify();
                }
            }))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|app, _, window, cx| {
                cx.stop_propagation();
                app.close_wheel(true, window, cx);
            }))
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                match ev.keystroke.key.as_str() {
                    "escape" => app.close_wheel(false, window, cx),
                    "enter" => app.close_wheel(true, window, cx),
                    key => {
                        if let Some(w) = &mut app.wheel
                            && w.key(key, ev.keystroke.modifiers.shift)
                        {
                            w.seen = Instant::now();
                            cx.notify();
                        }
                    }
                }
            }));
        // Under the button, or above it where there is no room below.
        let above = button.origin.y + button.size.height + height + px(12.) > window.viewport_size().height;
        let at = if above {
            point(button.origin.x + button.size.width, button.origin.y - px(6.))
        } else {
            point(
                button.origin.x + button.size.width,
                button.origin.y + button.size.height + px(6.),
            )
        };
        Some(
            anchored()
                .anchor(if above { Anchor::BottomRight } else { Anchor::TopRight })
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Drum, Wheel, drum_place, row_at};

    fn settle(d: &mut Drum) {
        for _ in 0..600 {
            if !d.tick(1. / 60., false) {
                return;
            }
        }
        panic!("the drum never stops: {d:?}");
    }

    #[test]
    fn a_drum_wraps_and_always_rests_on_a_row() {
        let mut d = Drum::new(58, 60, true);
        d.step(3);
        assert_eq!(d.value(), 1);
        settle(&mut d);
        assert_eq!(d.pos, 61.);
        d.drag(0.4);
        settle(&mut d);
        assert_eq!(d.pos, 61.);
        d.fling(30.);
        settle(&mut d);
        assert!(d.pos > 64. && d.pos.fract() == 0., "{}", d.pos);
        d.go(0);
        assert_eq!(d.value(), 0);
        // With animations reduced it is there at once.
        d.step(5);
        assert!(!d.tick(0.001, true) && d.value() == 5 && d.pos.fract() == 0.);
    }

    #[test]
    fn a_drum_that_does_not_wrap_stops_at_its_ends() {
        let mut d = Drum::new(0, 2, false);
        d.step(-1);
        assert_eq!(d.value(), 0);
        d.fling(50.);
        settle(&mut d);
        assert_eq!((d.value(), d.pos), (1, 1.));
    }

    #[test]
    fn rows_turn_away_from_the_front() {
        let (y0, s0, a0) = drum_place(0.).unwrap();
        assert_eq!((y0, s0, a0), (0., 1., 1.));
        let (y1, s1, a1) = drum_place(1.).unwrap();
        let (y2, s2, a2) = drum_place(2.).unwrap();
        // The spacing measured from the reference picture.
        assert!((y1 - 29.4).abs() < 0.2 && (y2 - y1) < y1, "{y1} {y2}");
        assert!(s2 < s1 && s1 < 1. && a2 < a1 && a1 < 0.4);
        assert_eq!(drum_place(-1.).unwrap().0, -y1);
        assert!(drum_place(4.5).is_none());
        assert_eq!(row_at(y2).round(), 2.);
    }

    #[gpui::test]
    fn hours_carry_am_pm(cx: &mut gpui::TestAppContext) {
        let focus = cx.update(|cx| cx.focus_handle());
        let mut w = Wheel::new(11 * 60 + 5, true, focus.clone());
        assert_eq!(w.rows(0).iter().find(|r| r.1 == 0.).unwrap().0, "11");
        w.key("up", false);
        assert_eq!(
            (w.minutes(), w.half.as_ref().unwrap().value()),
            (12 * 60 + 5, 1),
            "11 to 12 turns PM"
        );
        w.key("p", false);
        w.key("a", false);
        assert_eq!(w.minutes(), 5, "12 AM is the first hour");
        assert_eq!(w.label(0, w.hour.value()), "12");
        for k in ["9", "right", "4", "5"] {
            w.key(k, false);
        }
        assert_eq!(w.minutes(), 9 * 60 + 45);
        w.key("tab", false);
        assert_eq!(w.column, 2);
        w.key("tab", false);
        assert_eq!(w.column, 0);
        w.key("end", false);
        assert_eq!(w.minutes(), 11 * 60 + 45);
        assert!(!w.key("x", false));
        let mut day = Wheel::new(23 * 60, false, focus);
        assert!(day.half.is_none() && day.rows(2).is_empty());
        day.key("up", false);
        assert_eq!(day.minutes(), 0);
    }

    #[gpui::test]
    fn the_pointer_turns_the_drums_in_the_window(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, point, px};
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        crate::prefs::set("update_schedule", true.into());
        crate::prefs::set("update_time", 180.into());
        let (app, cx) =
            cx.add_window_view(|_, cx| super::super::App::bare(crate::load::Source::New, true, "T".into(), cx));
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        app.update_in(cx, |a, window, cx| {
            a.settings = Some(0);
            cx.notify();
            window.refresh();
        });
        cx.run_until_parked();
        app.update_in(cx, |a, window, cx| a.open_wheel(window, cx));
        cx.run_until_parked();
        let minutes = |cx: &mut gpui::VisualTestContext| {
            app.update_in(cx, |a, _, _| a.wheel.as_ref().expect("open").minutes() % 60)
        };
        let at_rest = |cx: &mut gpui::VisualTestContext| {
            app.update_in(cx, |a, _, _| {
                let w = a.wheel.as_mut().expect("open");
                for _ in 0..4000 {
                    w.tick(false);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    if w.held.is_none() && w.minute.pos.fract() == 0. && w.minute.velocity == 0. {
                        break;
                    }
                }
                (w.held.is_none(), w.minute.pos.fract())
            })
        };
        let column = cx
            .debug_bounds("wheel-column-1")
            .expect("the minutes are drawn")
            .center();
        let page = app.update_in(cx, |a, _, _| a.settings_scroll.offset());
        // One notch of a mouse wheel is one row.
        cx.simulate_event(ScrollEvent {
            position: column,
            delta: ScrollDelta::Lines(point(0., -1.)),
            ..Default::default()
        });
        cx.run_until_parked();
        assert_eq!(minutes(cx), 1);
        // A touchpad moves by pixels.
        cx.simulate_event(ScrollEvent {
            position: column,
            delta: ScrollDelta::Pixels(point(px(0.), px(-90.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(minutes(cx) > 2, "{}", minutes(cx));
        assert_eq!(at_rest(cx), (true, 0.));
        // A click on the row below turns it to the middle.
        let before = minutes(cx);
        cx.simulate_click(point(column.x, column.y + crate::theme::px(29.)), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(minutes(cx), before + 1);
        // Dragged up and let go inside: later minutes.
        let before = minutes(cx);
        let up = |by: f32| point(column.x, column.y - px(by));
        cx.simulate_mouse_down(column, MouseButton::Left, Modifiers::none());
        for by in [20., 45., 70.] {
            cx.simulate_mouse_move(up(by), Some(MouseButton::Left), Modifiers::none());
        }
        cx.simulate_mouse_up(up(70.), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(at_rest(cx), (true, 0.));
        assert!(minutes(cx) > before, "{} after {before}", minutes(cx));
        // Dragged past the edge of the popout and let go there: it still lets go and settles.
        cx.simulate_mouse_down(column, MouseButton::Left, Modifiers::none());
        for by in [40., 110., 190.] {
            cx.simulate_mouse_move(up(by), Some(MouseButton::Left), Modifiers::none());
        }
        cx.simulate_mouse_up(up(190.), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(at_rest(cx), (true, 0.), "let go outside");
        // None of it scrolled the page behind; a press outside saves.
        assert_eq!(app.update_in(cx, |a, _, _| a.settings_scroll.offset()), page);
        let chosen = app.update_in(cx, |a, _, _| a.wheel.as_ref().expect("open").minutes());
        cx.simulate_click(point(px(5.), px(5.)), Modifiers::none());
        cx.run_until_parked();
        assert!(app.update_in(cx, |a, _, _| a.wheel.is_none()));
        assert_eq!(super::super::update_ui::update_minutes(), chosen);
        crate::prefs::remove("update_schedule");
        crate::prefs::remove("update_time");
    }
}
