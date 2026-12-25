//! Vertical scrolling with weight, as on Apple's systems. The page has mass: it follows the fingers (or the wheel) on a
//! damped spring, so it gathers speed and then slows, and after a flick it glides on. The harder the flick, the heavier
//! the page: it goes further and takes longer to stop.
//!
//! GPUI's own scroll listener has already moved the page by the event when ours runs; that jump is taken back.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, Div, ScrollDelta, ScrollEvent, ScrollHandle, Stateful, Window, point, px as raw};

use super::App;

/// The time a glide takes to lose 63 % of its speed, from the lightest flick to the hardest.
const TAU: (f32, f32) = (0.16, 0.32);
/// How stiff the spring between the page and where it is going (1/s): the page is about 0.07 s behind.
const PULL: f32 = 28.;
/// The time over which a wheel's notch is fed to the spring (63 %), so that notches run together.
const FEED: f32 = 0.12;
/// The fastest a glide starts, px/s.
const MAX_SPEED: f32 = 4000.;
/// A lift slower than this stops where it is; a glide that has slowed to the second is over.
const MIN_FLING: f32 = 180.;
const AT_REST: f32 = 12.;
/// A glide goes at most this many times as far as the fingers did, so a small movement stays small.
const REACH: f32 = 2.5;
/// Events this close to the newest one tell how fast the fingers were going.
const WINDOW: Duration = Duration::from_millis(100);
/// This long without an event and the fingers are up (where the system does not say so).
const LIFTED: Duration = Duration::from_millis(50);

/// The speed (px/s) a glide starts at after `samples` of (when, px moved), for a gesture that moved `travel` px.
pub(super) fn fling_speed(samples: &VecDeque<(Instant, f32)>, travel: f32) -> f32 {
    let Some(&(newest, _)) = samples.back() else { return 0. };
    let recent: Vec<_> = samples.iter().filter(|s| newest - s.0 <= WINDOW).collect();
    // One or two events are a nudge, not a flick.
    if recent.len() < 3 {
        return 0.;
    }
    // The first one's movement happened before the span they cover. Events that arrive bunched count as 30 ms apart.
    let span = (newest - recent[0].0).as_secs_f32().max(0.03);
    let speed = recent.iter().skip(1).map(|s| s.1).sum::<f32>() / span;
    let most = MAX_SPEED.min(travel.abs() * REACH / TAU.1);
    if speed.abs() < MIN_FLING { 0. } else { speed.clamp(-most, most) }
}

/// The glide's time for a flick of `speed`: the weight it carries.
pub(super) fn weight(speed: f32) -> f32 {
    TAU.0 + (TAU.1 - TAU.0) * (speed.abs() / MAX_SPEED).min(1.)
}

/// One step of a glide at `speed` over `dt` seconds: how far it went and the speed it has left.
pub(super) fn coast(speed: f32, tau: f32, dt: f32) -> (f32, f32) {
    let keep = (-dt / tau).exp();
    (speed * tau * (1. - keep), speed * keep)
}

/// One step of the page at `at`, moving at `vel`, pulled to `target` by a spring that does not overshoot from rest.
pub(super) fn spring(at: f32, vel: f32, target: f32, dt: f32) -> (f32, f32) {
    let x = at - target;
    let t = (vel + PULL * x) * dt;
    let e = (-PULL * dt).exp();
    (target + (x + t) * e, (vel - PULL * t) * e)
}

/// The part of the wheel's `pending` movement taken up in `dt` seconds, and what is left.
pub(super) fn feed(pending: f32, dt: f32) -> (f32, f32) {
    let step = pending * (1. - (-dt / FEED).exp());
    (step, pending - step)
}

/// Where each section of the page was last drawn: the page it belongs to, its width, its top within the page and its
/// height. A section far from the window is left as a gap of that height instead of being built.
pub(super) type Places = std::rc::Rc<std::cell::RefCell<std::collections::HashMap<usize, (usize, f32, f32, f32)>>>;

/// Whether something at `top`, `height` tall, is within a window's height of a window scrolled to `offset`.
pub(super) fn near(top: f32, height: f32, offset: f32, window: f32) -> bool {
    let y = top + offset;
    y + height > -window && y < 2. * window
}

/// The scroll in progress: the one list moving.
pub(super) struct Glide {
    key: &'static str,
    handle: ScrollHandle,
    /// Where the page is and how fast it moves, and where it is going.
    at: f32,
    vel: f32,
    target: f32,
    /// What the wheel has asked for and `target` has yet to take up.
    pending: f32,
    /// The fingers' last movements, until they lift.
    samples: VecDeque<(Instant, f32)>,
    travel: f32,
    /// The glide after a flick, and its weight.
    speed: f32,
    tau: f32,
    lifted: bool,
    last: Instant,
    notches: u32,
}

impl App {
    /// The kept position of the list called `key`.
    pub(super) fn scroller(&self, key: &'static str) -> ScrollHandle {
        self.scrollers.borrow_mut().entry(key).or_default().clone()
    }

    /// Makes the scrolling list `el` move with weight, keeping its place in `handle`.
    pub(super) fn smooth(
        &self,
        el: Stateful<Div>,
        key: &'static str,
        handle: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let h = handle.clone();
        el.track_scroll(&handle).on_scroll(cx.listener(move |app, e: &ScrollEvent, window, cx| {
            if f32::from(h.max_offset().y) <= 0. {
                return;
            }
            let d = e.delta.pixel_delta(window.line_height());
            let (dx, dy) = (f32::from(d.x), f32::from(d.y));
            if dy.abs() > dx.abs() {
                app.wheel(key, &h, e, window, cx);
                // A list inside a page scrolls alone.
                cx.stop_propagation();
            } else if dx != 0. {
                // Sideways is not for this list, but GPUI has moved it anyway (by the sideways amount, when there is no
                // other): put it back.
                let off = h.offset();
                h.set_offset(point(off.x, off.y - raw(if dy != 0. { dy } else { dx })));
            } else if e.touch_phase == gpui::TouchPhase::Ended
                && let Some(g) = app.glide.as_mut().filter(|g| g.key == key)
            {
                g.lifted = true;
            }
        }))
    }

    /// Section `index` of the page: `build`'s element when it is near the window, else a gap of its size.
    pub(super) fn section_or_gap(
        &mut self,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(&mut Self, &mut Context<Self>) -> Div,
    ) -> Div {
        let width = f32::from(window.viewport_size().width);
        let offset = f32::from(self.page_scroll.offset().y);
        let known = self.places.borrow().get(&index).copied().filter(|p| p.0 == self.generation && p.1 == width);
        if let Some((_, _, top, height)) = known
            && !near(top, height, offset, f32::from(window.viewport_size().height))
        {
            return gpui::div().w_full().flex_none().h(raw(height));
        }
        let (places, scroll, generation) = (self.places.clone(), self.page_scroll.clone(), self.generation);
        let measure = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                let top = f32::from(bounds.origin.y) - f32::from(scroll.offset().y);
                places.borrow_mut().insert(index, (generation, width, top, f32::from(bounds.size.height)));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        gpui::div().w_full().flex_none().relative().child(build(self, cx)).child(measure)
    }

    /// A new page starts at its top; kept, the last page's position would open a shorter one at its end.
    pub(super) fn page_to_top(&mut self) {
        self.stop_scroll();
        let x = self.page_scroll.offset().x;
        self.page_scroll.set_offset(point(x, raw(0.)));
    }

    /// Forgets a glide, for a list that is moved by other means.
    pub(super) fn stop_scroll(&mut self) {
        self.glide = None;
    }

    fn wheel(&mut self, key: &'static str, handle: &ScrollHandle, e: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let max = f32::from(handle.max_offset().y);
        let jumped = f32::from(e.delta.pixel_delta(window.line_height()).y);
        let off = handle.offset();
        let before = (f32::from(off.y) - jumped).clamp(-max, 0.);
        let glide = match self.glide.take() {
            Some(g) if g.key == key => g,
            _ => Glide {
                key,
                handle: handle.clone(),
                at: before,
                vel: 0.,
                target: before,
                pending: 0.,
                samples: VecDeque::new(),
                travel: 0.,
                speed: 0.,
                tau: TAU.0,
                lifted: false,
                last: now,
                notches: 0,
            },
        };
        let glide = self.glide.insert(glide);
        handle.set_offset(point(off.x, raw(glide.at)));
        let rested = now - glide.last > Duration::from_millis(150);
        // A touch stops the glide where the page is.
        if glide.speed != 0. {
            glide.speed = 0.;
            glide.target = glide.at;
        }
        match e.delta {
            ScrollDelta::Pixels(p) => {
                let dy = f32::from(p.y);
                // Turning round, or starting again, measures afresh.
                if rested || dy * glide.travel < 0. {
                    glide.samples.clear();
                    glide.travel = 0.;
                    glide.target = glide.at;
                }
                glide.pending = 0.;
                glide.target += dy;
                glide.travel += dy;
                glide.samples.push_back((now, dy));
                while glide.samples.front().is_some_and(|s| now - s.0 > WINDOW) {
                    glide.samples.pop_front();
                }
                glide.lifted = e.touch_phase == gpui::TouchPhase::Ended;
            }
            ScrollDelta::Lines(l) => {
                // Notches that follow quickly push a little further each time.
                glide.notches = if rested { 0 } else { (glide.notches + 1).min(6) };
                glide.pending += l.y * 64. * (1. + glide.notches as f32 * 0.15);
                glide.samples.clear();
                glide.travel = 0.;
            }
        }
        glide.target = glide.target.clamp(-max, 0.);
        glide.pending = (glide.target + glide.pending).clamp(-max, 0.) - glide.target;
        glide.last = now;
        cx.notify();
        if !self.gliding {
            self.gliding = true;
            cx.spawn(async move |this, cx| {
                let mut last = Instant::now();
                loop {
                    cx.background_executor().timer(Duration::from_millis(8)).await;
                    let now = Instant::now();
                    let dt = (now - last).as_secs_f32().clamp(0.008, 0.05);
                    last = now;
                    let go = this.update(cx, |app, cx| app.glide_step(now, dt, cx)).unwrap_or(false);
                    if !go {
                        return;
                    }
                }
            })
            .detach();
        }
    }

    /// Moves the gliding list on by `dt`; false once it is at rest.
    fn glide_step(&mut self, now: Instant, dt: f32, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.glide.as_mut() else {
            self.gliding = false;
            return false;
        };
        let off = g.handle.offset();
        let max = f32::from(g.handle.max_offset().y);
        // The fingers are up: a flick sends the page on.
        if !g.samples.is_empty() && (g.lifted || now.saturating_duration_since(g.last) >= LIFTED) {
            g.speed = fling_speed(&g.samples, g.travel);
            g.tau = weight(g.speed);
            g.samples.clear();
        }
        if g.speed != 0. {
            let (d, left) = coast(g.speed, g.tau, dt);
            g.speed = if left.abs() > AT_REST { left } else { 0. };
            g.target += d;
            if g.target < -max || g.target > 0. {
                g.speed = 0.;
            }
            g.target = g.target.clamp(-max, 0.);
        }
        let (step, left) = feed(g.pending, dt);
        g.pending = left;
        g.target += step;
        let was = g.at;
        let (at, vel) = spring(g.at, g.vel, g.target, dt);
        g.at = at.clamp(-max, 0.);
        // At an end there is nowhere left to go.
        g.vel = if g.at == at { vel } else { 0. };
        let done = g.speed == 0.
            && g.samples.is_empty()
            && g.pending.abs() < 0.5
            && (g.target - g.at).abs() < 0.5
            && g.vel.abs() < 8.;
        if done {
            g.at = g.target;
        }
        g.handle.set_offset(point(off.x, raw(g.at)));
        if g.at != was {
            cx.notify();
        }
        if done {
            self.glide = None;
            self.gliding = false;
        }
        !done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flick(events: usize, each_ms: u64, dy: f32) -> VecDeque<(Instant, f32)> {
        let t = Instant::now();
        (0..events).map(|i| (t + Duration::from_millis(i as u64 * each_ms), dy)).collect()
    }

    #[test]
    fn a_small_movement_does_not_fly_down_the_page() {
        // Two events, however close, are no flick.
        assert_eq!(fling_speed(&flick(2, 1, 30.), 60.), 0.);
        // A slow drag stops where it is.
        assert_eq!(fling_speed(&flick(5, 20, 2.), 10.), 0.);
        // Events that arrive all at once go no further than a few times what the fingers did.
        let v = fling_speed(&flick(4, 0, 10.), 40.);
        assert!(v * TAU.1 <= 40. * REACH + 0.1, "{v}");
    }

    #[test]
    fn a_flick_glides_and_slows_smoothly_to_rest() {
        let v = fling_speed(&flick(8, 8, 25.), 200.);
        assert!(v > 1000. && v <= MAX_SPEED, "{v}");
        assert_eq!(fling_speed(&flick(8, 8, -25.), -200.), -v);
        // A harder flick is heavier: it takes longer to stop.
        assert!(weight(3500.) > weight(1500.) && weight(1500.) > weight(300.));
        let tau = weight(v);
        let (mut speed, mut far, mut last) = (v, 0., f32::MAX);
        while speed.abs() > AT_REST {
            let (d, left) = coast(speed, tau, 1. / 60.);
            assert!(d < last, "always slowing");
            (last, speed, far) = (d, left, far + d);
        }
        assert!((far - v * tau).abs() < 8., "{far}");
    }

    #[test]
    fn the_page_gathers_speed_then_slows_without_overshooting() {
        let (mut at, mut vel, mut steps) = (0., 0., Vec::new());
        for _ in 0..90 {
            let before = at;
            (at, vel) = spring(at, vel, 300., 1. / 120.);
            assert!(at <= 300.01, "{at}");
            steps.push(at - before);
        }
        let peak = steps.iter().copied().fold(0., f32::max);
        let top = steps.iter().position(|s| *s == peak).expect("peak");
        assert!(top > 0, "it starts slower than its fastest");
        assert!(steps[..=top].windows(2).all(|w| w[1] >= w[0] - 0.01), "speeding up");
        assert!(steps[top..].windows(2).all(|w| w[1] <= w[0] + 0.01), "then slowing");
        assert!((at - 300.).abs() < 1., "{at}");
    }

    #[test]
    fn only_what_is_near_the_window_is_built() {
        // A 800 px window: on it, just above and just below count; two windows down does not.
        assert!(near(100., 200., 0., 800.));
        assert!(near(1500., 200., 0., 800.));
        assert!(!near(1700., 200., 0., 800.));
        assert!(near(1700., 200., -600., 800.));
        assert!(!near(0., 200., -1100., 800.));
    }

    #[test]
    fn a_wheels_notches_run_together() {
        // A notch of 64 px every 80 ms: once under way the page never comes close to stopping between them.
        let (mut at, mut vel, mut target, mut pending) = (0., 0., 0., 0.);
        let mut speeds = Vec::new();
        for frame in 0..240 {
            if frame % 10 == 0 {
                pending += 64.;
            }
            let (step, left) = feed(pending, 0.008);
            (pending, target) = (left, target + step);
            (at, vel) = spring(at, vel, target, 0.008);
            if frame >= 160 {
                speeds.push(vel);
            }
        }
        let (slow, fast) = speeds.iter().fold((f32::MAX, 0_f32), |m, v| (m.0.min(*v), m.1.max(*v)));
        assert!(slow > fast * 0.75, "{slow} to {fast} px/s");
    }
}
