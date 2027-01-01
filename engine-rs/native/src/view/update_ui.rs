//! Updating, as the app does it: the checks and downloads `update::state` asks for, the schedule, the wait for a quiet
//! moment, and what is drawn (the Settings rows, the banner, the restart question).

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use bad_apple_core::context::Context as Cancel;
use bad_apple_http::{Client, HttpGet, HttpStream};
use gpui::prelude::*;
use gpui::*;
use time::PrimitiveDateTime;

use super::App;
use super::figma::white;
use crate::i18n::tr;
use crate::theme::{LABEL, MENU_GLASS, R_CONTROL, SEPARATOR, accent, px, tok};
use crate::update::feed::{self, Fetch, Release};
use crate::update::install::{self, Kind, Place};
use crate::update::plan::{self, Channel, Idle, Schedule, Stamp};
use crate::update::state::{By, Do, Machine, Ready, Status};

/// The countdown before an unasked restart.
const COUNTDOWN: Duration = Duration::from_secs(30);
/// A scheduled check that could not be made is tried again after this long.
const RETRY_SECS: i64 = 30 * 60;

/// When the mouse or keyboard was last used in one of the app's windows.
static LAST_INPUT: AtomicI64 = AtomicI64::new(0);

fn unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn now_local() -> PrimitiveDateTime {
    let t = bad_apple_localtime::now_local();
    PrimitiveDateTime::new(t.date(), t.time())
}

/// An invisible element that notes every movement and key press in the window it is in.
pub(super) fn input_watch() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |_, _, window, _| {
            fn note() {
                LAST_INPUT.store(unix(), Ordering::Relaxed);
            }
            window.on_mouse_event(|_: &MouseMoveEvent, _, _, _| note());
            window.on_mouse_event(|_: &MouseDownEvent, _, _, _| note());
            window.on_mouse_event(|_: &ScrollEvent, _, _, _| note());
            window.on_key_event(|_: &KeyDownEvent, _, _, _| note());
        },
    )
    .absolute()
    .size(gpui::px(0.))
}

// The saved choices.

pub(super) fn channel() -> Channel {
    crate::prefs::get_str("update_channel")
        .and_then(|c| Channel::from_name(&c))
        .unwrap_or_else(|| Stamp::current().channel)
}

/// The scheduled time, in minutes after midnight.
pub(super) fn update_minutes() -> i64 {
    crate::prefs::get_i64("update_time", 3 * 60).clamp(0, 24 * 60 - 1)
}

pub(super) fn scheduled() -> bool {
    crate::prefs::get_bool("update_schedule", false)
}

pub(super) fn weekly() -> bool {
    crate::prefs::get_str("update_repeat").as_deref() == Some("weekly")
}

/// 0 is Monday; Sunday until chosen.
pub(super) fn weekday() -> u8 {
    crate::prefs::get_i64("update_day", 6).clamp(0, 6) as u8
}

fn schedule() -> Schedule {
    let m = update_minutes();
    Schedule {
        weekly: weekly(),
        day: weekday(),
        hour: (m / 60) as u8,
        minute: (m % 60) as u8,
    }
}

pub(super) const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// `3:00 AM` or `03:00`, as the system tells time.
pub(super) fn clock(minutes: i64, twelve: bool) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    if twelve {
        format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" })
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// `Monday 3:00 AM`.
fn when(t: PrimitiveDateTime) -> String {
    let day = tr(DAYS[usize::from(t.weekday().number_days_from_monday())]);
    let at = clock(
        i64::from(t.hour()) * 60 + i64::from(t.minute()),
        crate::update::clock::twelve_hour(),
    );
    format!("{day} {at}")
}

fn megabytes(b: u64) -> String {
    format!("{:.0} MB", b as f64 / (1u64 << 20) as f64)
}

/// The Status row's words.
/// A failure in the system language. The updater words them in English, some with the system's own reason after a colon.
fn error_text(e: &str) -> String {
    match e.split_once(": ") {
        Some((what, why)) => format!("{}: {why}", tr(what)),
        None => tr(e),
    }
}

pub(super) fn status_text(s: &Status) -> String {
    let with = |key: &str, v: String| tr(key).replacen("{}", &v, 1);
    match s {
        Status::NotChecked => tr("Not checked yet"),
        Status::Checking => tr("Checking for updates…"),
        Status::UpToDate => tr("Adam is up to date"),
        Status::NoRelease => tr("No stable release of this app yet"),
        Status::Available { lower: false } => tr("A new version is available"),
        Status::Available { lower: true } => tr("An older stable version is available"),
        Status::AtSchedule(t) => with("Updates at the next scheduled time, {}", when(*t)),
        Status::Downloading { done, total } => with(
            "Downloading {}",
            format!("{} / {}", megabytes(*done), megabytes(*total)),
        ),
        Status::ReadyLower => tr("Older version downloaded. Restart to update to switch"),
        Status::Ready => tr("Ready. Restart to update"),
        Status::Postponed(t) => with("Postponed until {}", when(*t)),
        Status::InstallsAfter(t) => with("Ready. Installs after {}, when Adam is idle", when(*t)),
        Status::Waiting => tr("Waiting until Adam is idle"),
        Status::Countdown(n) => with("Restarting in {} seconds", n.to_string()),
        Status::Failed(e) => with("Update failed: {}", error_text(e)),
    }
}

struct Web;

impl Fetch for Web {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let headers = [
            ("Accept", "application/octet-stream, application/vnd.github+json"),
            ("User-Agent", "Adam-updater"),
        ];
        let r = Client::new(Duration::from_secs(20))
            .get(&Cancel::background(), url, &headers)
            .map_err(|_| tr("No connection to GitHub"))?;
        if r.status != 200 {
            return Err(tr("GitHub did not answer (HTTP {})").replacen("{}", &r.status.to_string(), 1));
        }
        let mut body = Vec::new();
        r.body
            .take(feed::TEXT_LIMIT as u64)
            .read_to_end(&mut body)
            .map_err(|e| format!("the download stopped: {e}"))?;
        Ok(body)
    }
}

/// The release list. A list on this computer stands in for GitHub in tests of updating; it must still be signed.
fn feed_url() -> String {
    std::env::var("ADAM_UPDATE_FEED")
        .ok()
        .filter(|u| u.starts_with("http://127.0.0.1:"))
        .unwrap_or_else(|| feed::FEED.into())
}

fn downloads_dir() -> PathBuf {
    bad_apple_appdir::cache().join("updates")
}

fn download(release: &Release, kind: &Kind, cancel: &AtomicBool, done: &AtomicU64) -> Result<PathBuf, String> {
    let package = kind
        .package()
        .and_then(|k| release.files.get(k))
        .ok_or_else(|| tr("This release has no package for this kind of install"))?;
    let dir = downloads_dir().join(release.build.to_string());
    let path = dir.join(&package.name);
    if install::matches(&path, package) {
        return Ok(path);
    }
    let mut r = Client::streaming()
        .get_stream(&Cancel::background(), &package.url)
        .map_err(|_| tr("No connection to GitHub"))?;
    if r.status != 200 {
        return Err(tr("GitHub did not answer (HTTP {})").replacen("{}", &r.status.to_string(), 1));
    }
    install::save(&mut r.body, package, &dir, cancel, &mut |n| {
        done.store(n, Ordering::Relaxed)
    })
}

/// What the app keeps of the updater between frames.
pub(crate) struct Updating {
    pub machine: Machine,
    pub kind: Kind,
    /// The current check or download; results of an older one are dropped.
    generation: u64,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicU64>,
    idle: Idle,
    /// When the countdown ends, and the second it began.
    countdown: Option<(Instant, i64)>,
    last_auto: Option<i64>,
    /// The date of the scheduled run being made, and when a failed one is tried again.
    run: Option<time::Date>,
    retry_at: i64,
    /// "Restart to update" with work in progress: asking first.
    pub asking: bool,
    /// The helper is started and the app is closing.
    installing: bool,
    pressed: Option<Receiver<Pressed>>,
    #[cfg_attr(any(test, windows), allow(dead_code))]
    press: Option<Sender<Pressed>>,
}

use crate::update::Pressed;

impl Updating {
    pub fn new(kind: Kind) -> Updating {
        let mut machine = Machine::new(Stamp::current(), channel());
        machine.installable = kind != Kind::Manual;
        let (press, pressed) = std::sync::mpsc::channel();
        Updating {
            machine,
            kind,
            generation: 0,
            cancel: Arc::default(),
            done: Arc::default(),
            idle: Idle::default(),
            countdown: None,
            last_auto: None,
            run: None,
            retry_at: 0,
            asking: false,
            installing: false,
            pressed: Some(pressed),
            press: Some(press),
        }
    }

    pub fn countdown_left(&self) -> Option<u64> {
        self.countdown
            .map(|(end, _)| end.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64)
    }

    pub fn status(&self) -> Status {
        let now = now_local();
        let next = (scheduled() && self.machine.installable).then(|| schedule().next(now));
        self.machine.status(next, now, self.countdown_left())
    }

    /// The history kept across restarts.
    fn save(&self) {
        let m = &self.machine;
        let keep = |key: &str, v: Option<String>| match v {
            Some(v) => crate::prefs::set(key, v.into()),
            None => crate::prefs::remove(key),
        };
        keep("update_later", m.later.clone());
        keep("update_announced", m.announced.clone());
        keep("update_failed_build", m.failed_install.clone());
        keep("update_postponed_until", m.postponed.map(plan::write_time));
        keep(
            "update_ready",
            m.ready
                .as_ref()
                .map(|r| serde_json::json!({"release": r.release, "file": r.file, "due": r.due}).to_string()),
        );
    }

    fn load(&mut self) {
        let m = &mut self.machine;
        m.later = crate::prefs::get_str("update_later");
        m.announced = crate::prefs::get_str("update_announced");
        m.failed_install = crate::prefs::get_str("update_failed_build");
        m.postponed = crate::prefs::get_str("update_postponed_until").and_then(|t| plan::read_time(&t));
    }

    /// The download saved by an earlier run, if it is still whole and still wanted.
    fn saved_ready(kind: &Kind, channel: Channel) -> Option<Ready> {
        let v: serde_json::Value = serde_json::from_str(&crate::prefs::get_str("update_ready")?).ok()?;
        let release: Release = serde_json::from_value(v["release"].clone()).ok()?;
        let file = PathBuf::from(v["file"].as_str()?);
        let stamp = release.stamp()?;
        let wanted = stamp != Stamp::current() && (channel == Channel::Nightly || release.channel == Channel::Stable);
        let package = release.files.get(kind.package()?)?;
        (wanted && install::matches(&file, package)).then(|| Ready {
            release,
            file,
            due: v["due"].as_bool() == Some(true),
        })
    }
}

/// `0.2.0 · nightly · build 1 · 1a2b3c4d · 2027-01-01`.
pub(super) fn version_text() -> String {
    let s = Stamp::current();
    let [a, b, c] = s.version;
    let parts = [
        format!("{a}.{b}.{c}"),
        tr(if s.channel == Channel::Stable {
            "Stable"
        } else {
            "Nightly"
        }),
        tr("build {}").replacen("{}", &s.build.to_string(), 1),
        env!("ADAM_BUILD_COMMIT").to_owned(),
        env!("ADAM_BUILD_DAY").to_owned(),
    ];
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

impl App {
    fn main_hidden(&self) -> bool {
        self.desk_window_hidden()
    }

    /// The pill that shows the scheduled time and opens the wheel.
    pub(super) fn update_time_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let at = self.drop.at.clone();
        let open = self.wheel.is_some();
        self.stops.adopt("upd-time", &self.upd_time_focus);
        div()
            .on_children_prepainted(move |b, _, _| {
                if let Some(b) = b.first() {
                    at.borrow_mut().insert("upd-time", *b);
                }
            })
            .child(self.stop(
                "upd-time",
                div()
                    .id("upd-time")
                    .debug_selector(|| "upd-time".into())
                    .track_focus(&self.upd_time_focus)
                    .role(gpui::Role::Button)
                    .h(px(28.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(white(0.10))
                    .border_1()
                    .border_color(white(0.18))
                    .text_size(px(13.))
                    .when(open, |d| d.text_color(accent()))
                    .cursor_pointer()
                    .child(clock(update_minutes(), crate::update::clock::twelve_hour()))
                    .on_click(cx.listener(|app, _, window, cx| {
                        cx.stop_propagation();
                        app.open_wheel(window, cx);
                    }))
                    .on_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
                        if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            app.open_wheel(window, cx);
                        }
                    })),
                cx,
            ))
            .into_any_element()
    }

    /// The saved choices were replaced (a backup was read, or everything was reset).
    pub(super) fn update_settings_loaded(&mut self, cx: &mut Context<Self>) {
        if scheduled() {
            self.update_schedule_changed();
        } else {
            self.upd.machine.schedule_off();
            self.upd.countdown = None;
        }
        if channel() != self.upd.machine.channel {
            let work = self.upd.machine.set_channel(channel());
            self.upd.generation += 1;
            self.update_do(work, cx);
        }
    }

    /// Starts the updater: what an install left to say, the saved state, and the clock that drives it.
    pub(super) fn start_updates(&mut self, cx: &mut Context<Self>) {
        let kind = install::detect(&Place::here());
        self.upd = Updating::new(kind);
        self.upd.load();
        // An install was under way when the app last closed.
        if let Some(target) = crate::prefs::get_str("update_installing") {
            crate::prefs::remove("update_installing");
            if target == Stamp::current().key() {
                self.upd.machine.failed_install = None;
                crate::prefs::remove("update_ready");
                crate::prefs::remove("update_failed_build");
                let _ = std::fs::remove_dir_all(downloads_dir());
            } else {
                self.show_toast(tr("The update could not be installed"), cx);
            }
        }
        let kind = self.upd.kind.clone();
        let channel = self.upd.machine.channel;
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async move { Updating::saved_ready(&kind, channel) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.upd.machine.ready.is_none() {
                    app.upd.machine.ready = ready;
                    app.upd.save();
                }
                cx.notify();
            });
            loop {
                if this.update(cx, |app, cx| app.update_tick(cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    fn update_do(&mut self, work: Vec<Do>, cx: &mut Context<Self>) {
        for w in work {
            match w {
                Do::Check => {
                    self.upd.generation += 1;
                    let generation = self.upd.generation;
                    let (channel, feed, package) = (self.upd.machine.channel, feed_url(), self.upd.kind.package());
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                let mut found = feed::check(&Web, &feed, channel, env!("ADAM_BUILD_PUBKEY"));
                                // Only this kind of install's package is of interest.
                                if let (Some(package), Ok(Some(r))) = (package, &mut found) {
                                    r.files.retain(|k, _| k == package);
                                }
                                found
                            })
                            .await;
                        let _ = this.update(cx, |app, cx| app.update_checked(generation, result, cx));
                    })
                    .detach();
                }
                Do::Download(release) => {
                    self.upd.generation += 1;
                    let generation = self.upd.generation;
                    self.upd.cancel = Arc::default();
                    self.upd.done = Arc::default();
                    let (cancel, done, kind) = (self.upd.cancel.clone(), self.upd.done.clone(), self.upd.kind.clone());
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move { download(&release, &kind, &cancel, &done) })
                            .await;
                        let _ = this.update(cx, |app, cx| {
                            if generation != app.upd.generation {
                                return;
                            }
                            let work = app.upd.machine.downloaded(result);
                            app.update_do(work, cx);
                        });
                    })
                    .detach();
                }
                Do::StopDownload => {
                    self.upd.cancel.store(true, Ordering::Relaxed);
                    self.upd.generation += 1;
                }
                Do::Delete(file) => {
                    let _ = std::fs::remove_file(file);
                }
                Do::Announce(release) => {
                    // The banner says it while the window is up.
                    if self.main_hidden() {
                        let title = tr("A new version is available");
                        self.notify_desktop(
                            title,
                            format!(
                                "Adam {} · {}",
                                release.version,
                                tr("build {}").replacen("{}", &release.build.to_string(), 1)
                            ),
                            false,
                        );
                    }
                }
            }
        }
        self.upd.save();
        cx.notify();
    }

    fn update_checked(&mut self, generation: u64, result: Result<Option<Release>, String>, cx: &mut Context<Self>) {
        if generation != self.upd.generation {
            return;
        }
        // A scheduled date counts once its check was answered.
        if let Some(date) = self.upd.run.take() {
            if result.is_ok() {
                crate::prefs::set("update_last_run", plan::write_date(date).into());
            } else {
                self.upd.retry_at = unix() + RETRY_SECS;
            }
        }
        let work = self
            .upd
            .machine
            .checked(result, crate::prefs::get_bool("update_notify", true));
        self.update_do(work, cx);
    }

    pub(super) fn update_check(&mut self, by: By, cx: &mut Context<Self>) {
        let work = self.upd.machine.check(by);
        self.update_do(work, cx);
    }

    /// Nothing is going on that a restart would cut off.
    fn quiet(&self) -> bool {
        let playing = self.now.as_ref().is_some_and(|n| n.playing || n.loading);
        let video = self.mv.as_ref().is_some_and(|m| m.playing);
        !playing && !video && !self.dl.working() && self.signin.is_none() && self.consent.is_none()
    }

    fn update_tick(&mut self, cx: &mut Context<Self>) {
        if self.upd.installing {
            return;
        }
        // The queue an update restart put back has survived a second of running.
        if crate::prefs::get_i64("update_restore", 0) > 0 {
            super::resume::update_restored();
        }
        let now = unix();
        if self.upd.machine.downloading() {
            self.upd.machine.progress(self.upd.done.load(Ordering::Relaxed));
            cx.notify();
        }
        while let Some(Ok(pressed)) = self.upd.pressed.as_ref().map(|r| r.try_recv()) {
            match pressed {
                Pressed::Open => {
                    // Looking at the app is using it: the countdown stops.
                    LAST_INPUT.store(unix(), Ordering::Relaxed);
                    self.show_main(cx);
                }
                Pressed::NotNow => self.update_not_now(cx),
            }
        }
        if crate::prefs::get_bool("update_auto", true) && self.upd.last_auto.is_none_or(|t| now - t >= 86_400) {
            self.upd.last_auto = Some(now);
            self.update_check(By::Auto, cx);
        }
        if scheduled() && self.upd.run.is_none() && now >= self.upd.retry_at {
            let handled = crate::prefs::get_str("update_last_run").and_then(|d| plan::read_date(&d));
            let since = crate::prefs::get_str("update_since").and_then(|t| plan::read_time(&t));
            let since = since.unwrap_or_else(|| {
                let t = now_local();
                crate::prefs::set("update_since", plan::write_time(t).into());
                t
            });
            if let Some(date) = schedule().due(now_local(), handled, since) {
                self.upd.run = Some(date);
                self.update_check(By::Scheduled, cx);
            }
        }
        self.update_idle(now, cx);
    }

    fn update_idle(&mut self, now: i64, cx: &mut Context<Self>) {
        let may = self.upd.machine.may_install(scheduled(), now_local());
        let quiet = may && self.quiet();
        let input = LAST_INPUT.load(Ordering::Relaxed);
        let idle = self.upd.idle.look(now, quiet, input);
        match self.upd.countdown {
            Some((_, began)) if !quiet || input > began => {
                self.upd.countdown = None;
                cx.notify();
            }
            Some((end, _)) if Instant::now() >= end => self.update_install(cx),
            Some(_) => cx.notify(),
            None if idle => {
                self.upd.countdown = Some((Instant::now() + COUNTDOWN, now));
                if self.main_hidden() {
                    let body = status_text(&Status::Countdown(COUNTDOWN.as_secs()));
                    self.notify_desktop("Adam".into(), body, true);
                }
                cx.notify();
            }
            None => {}
        }
    }

    fn notify_desktop(&mut self, title: String, body: String, not_now: bool) {
        #[cfg(test)]
        let _ = (title, body, not_now);
        #[cfg(all(target_os = "linux", not(test)))]
        if let Some(to) = &self.upd.press {
            crate::update::notify::show(title, body, tr("Open"), not_now.then(|| tr("Not now")), to.clone());
        }
        #[cfg(all(windows, not(test)))]
        {
            let _ = not_now; // a balloon has no buttons: the tray menu has "Not now"
            crate::tray::notice(&title, &body);
        }
    }

    pub(super) fn update_not_now(&mut self, cx: &mut Context<Self>) {
        self.upd.countdown = None;
        self.upd.machine.postponed = Some(schedule().next(now_local()));
        self.upd.save();
        cx.notify();
    }

    /// "Update now": download, then offer the restart.
    pub(super) fn update_now(&mut self, cx: &mut Context<Self>) {
        if !self.upd.machine.installable {
            if let Some(r) = self.upd.machine.offer() {
                cx.open_url(&r.notes);
            }
            return;
        }
        self.update_check(By::Now, cx);
    }

    /// "Restart to update": at once, unless downloads or exports would be lost.
    pub(super) fn update_restart(&mut self, cx: &mut Context<Self>) {
        if self.dl.working() {
            self.upd.asking = true;
            cx.notify();
        } else {
            self.update_install(cx);
        }
    }

    fn update_install(&mut self, cx: &mut Context<Self>) {
        self.upd.countdown = None;
        self.upd.asking = false;
        let Some(ready) = self.upd.machine.ready.clone() else {
            return;
        };
        let key = ready.release.stamp().map(|s| s.key()).unwrap_or_default();
        let kind = self.upd.kind.clone();
        let whole = kind
            .package()
            .and_then(|k| ready.release.files.get(k))
            .is_some_and(|p| install::matches(&ready.file, p));
        if !whole {
            let work = self.upd.machine.discard();
            self.update_do(work, cx);
            self.upd.machine.error = Some(tr("The downloaded update was changed or removed"));
            return;
        }
        let hidden = self.main_hidden();
        let Some(mut helper) = install::helper(&kind, &ready.file, std::process::id(), hidden) else {
            return;
        };
        // Remembered before anything is touched: a build whose install fails is not installed again unasked.
        self.upd.machine.failed_install = Some(key.clone());
        self.upd.save();
        crate::prefs::set("update_installing", key.into());
        crate::prefs::set("update_restore", 1.into());
        crate::prefs::set("update_mini", self.mini_up().into());
        self.save_resume_for_update();
        if let Err(e) = helper.spawn() {
            crate::prefs::remove("update_installing");
            crate::prefs::remove("update_restore");
            self.upd.machine.error = Some(format!("the update could not be started: {e}"));
            cx.notify();
            return;
        }
        self.upd.installing = true;
        cx.quit();
    }

    pub(super) fn update_toggled(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if id == "update_schedule" {
            if on {
                self.update_schedule_changed();
            } else {
                self.upd.machine.schedule_off();
                self.upd.run = None;
                self.upd.countdown = None;
            }
            self.upd.save();
        }
        cx.notify();
    }

    /// The schedule was turned on or changed: it counts from its next time.
    pub(super) fn update_schedule_changed(&mut self) {
        crate::prefs::set("update_since", plan::write_time(now_local()).into());
        self.upd.retry_at = 0;
        self.upd.countdown = None;
        self.upd.machine.schedule_changed();
        self.upd.save();
    }

    pub(super) fn set_update_time(&mut self, minutes: i64, cx: &mut Context<Self>) {
        crate::prefs::set("update_time", minutes.into());
        self.update_schedule_changed();
        cx.notify();
    }

    pub(super) fn set_update_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(channel) = Channel::from_name(name) else {
            return;
        };
        crate::prefs::set("update_channel", name.into());
        if channel == self.upd.machine.channel {
            return;
        }
        let work = self.upd.machine.set_channel(channel);
        self.upd.generation += 1;
        self.upd.run = None;
        self.upd.countdown = None;
        self.update_do(work, cx);
        self.update_check(By::Check, cx);
    }

    /// The Status row's buttons: id, label.
    fn update_buttons(&self) -> Vec<(&'static str, &'static str)> {
        let m = &self.upd.machine;
        if m.downloading() {
            return vec![("upd-cancel", "Cancel")];
        }
        if self.upd.countdown.is_some() {
            return vec![("upd-not-now", "Not now"), ("upd-restart", "Restart to update")];
        }
        if m.ready.is_some() {
            return vec![
                ("upd-discard", "Discard download"),
                ("upd-restart", "Restart to update"),
            ];
        }
        match &m.found {
            Some(_) if m.installable => vec![("upd-check", "Check"), ("upd-now", "Update now")],
            Some(_) => vec![("upd-check", "Check"), ("upd-now", "Open release page")],
            None => vec![("upd-check", "Check")],
        }
    }

    fn update_press(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "upd-check" => self.update_check(By::Check, cx),
            "upd-now" => self.update_now(cx),
            "upd-restart" => self.update_restart(cx),
            "upd-not-now" => self.update_not_now(cx),
            "upd-cancel" => {
                let work = self.upd.machine.cancel();
                self.update_do(work, cx);
            }
            "upd-discard" => {
                let work = self.upd.machine.discard();
                self.update_do(work, cx);
            }
            "upd-later" => {
                self.upd.machine.dismiss();
                self.upd.save();
                cx.notify();
            }
            "upd-notes" => {
                if let Some(r) = self.upd.machine.offer() {
                    cx.open_url(&r.notes);
                }
            }
            "upd-keep" => {
                self.upd.asking = false;
                cx.notify();
            }
            "upd-anyway" => self.update_install(cx),
            _ => {}
        }
    }

    fn update_button(&self, id: &'static str, label: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let main = matches!(id, "upd-now" | "upd-restart" | "upd-anyway");
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex_none()
            .h(px(24.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(px(R_CONTROL))
            .text_size(px(13.))
            .map(|d| {
                if main {
                    d.bg(accent()).text_color(rgb(0xffffff))
                } else {
                    d.bg(white(0.14))
                }
            })
            .cursor_pointer()
            .child(tr(label))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.update_press(id, cx)
            }))
    }

    /// The Status row's words and buttons.
    pub(super) fn update_status_row(&self, cx: &mut Context<Self>) -> (Div, AnyElement) {
        let label = div()
            .flex()
            .flex_col()
            .child(div().text_size(px(13.)).child(tr("Status")))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(white(0.5))
                    .child(status_text(&self.upd.status())),
            );
        let buttons: Vec<_> = self
            .update_buttons()
            .into_iter()
            .map(|(id, l)| self.stop(id, self.update_button(id, l, cx), cx))
            .collect();
        (label, div().flex().gap(px(8.)).children(buttons).into_any_element())
    }

    /// The banner, and the question before a restart that would stop downloads.
    pub(super) fn update_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &self.upd.machine;
        let (title, detail, buttons): (String, String, Vec<(&'static str, &'static str)>) = if self.upd.asking {
            (
                tr("Downloads are still running"),
                tr("Restarting stops them; they must be started again."),
                vec![("upd-keep", "Keep working"), ("upd-anyway", "Restart now")],
            )
        } else {
            let release = m.offer()?;
            let counting = self.upd.countdown.is_some();
            // "Later" hides it, but not the notice that Adam is about to restart, or waiting to.
            let waiting = m.may_install(scheduled(), now_local());
            if m.dismissed() && !counting {
                return None;
            }
            let mut buttons = Vec::new();
            if m.downloading() {
                buttons.push(("upd-cancel", "Cancel"));
            } else if counting || waiting {
                buttons.extend([("upd-not-now", "Not now"), ("upd-restart", "Restart to update")]);
            } else if m.ready.is_some() {
                buttons.extend([("upd-later", "Later"), ("upd-restart", "Restart to update")]);
            } else if m.installable {
                buttons.extend([("upd-later", "Later"), ("upd-now", "Update now")]);
            } else {
                buttons.extend([("upd-later", "Later"), ("upd-now", "Open release page")]);
            }
            buttons.insert(0, ("upd-notes", "What’s new"));
            (
                format!(
                    "Adam {} · {}",
                    release.version,
                    tr("build {}").replacen("{}", &release.build.to_string(), 1)
                ),
                status_text(&self.upd.status()),
                buttons,
            )
        };
        let buttons: Vec<_> = buttons
            .into_iter()
            .map(|(id, l)| self.update_button(id, l, cx))
            .collect();
        Some(
            div()
                .absolute()
                .top(px(56.))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .debug_selector(|| "update-banner".into())
                        .occlude()
                        .min_w_0()
                        .max_w(px(640.))
                        .mx(px(16.))
                        .px(px(14.))
                        .py(px(10.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(14.))
                        .bg(tok(MENU_GLASS))
                        .backdrop_blur(px(24.))
                        .backdrop_saturate(1.6)
                        .border_1()
                        .border_color(tok(SEPARATOR))
                        .text_color(tok(LABEL))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_size(px(11.)).text_color(white(0.6)).child(detail)),
                        )
                        .children(buttons),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui::TestAppContext;

    use super::{App, By, Channel, Kind, Ready, Release, Updating, clock, scheduled, update_minutes, weekday, weekly};
    use crate::update::feed::Package;

    fn release(version: &str, build: u64) -> Release {
        let package = Package {
            name: "adam.run".into(),
            size: 100 << 20,
            sha256: "ab".repeat(32),
            url: String::new(),
        };
        Release {
            channel: Channel::Nightly,
            version: version.into(),
            build,
            date: String::new(),
            commit: String::new(),
            files: BTreeMap::from([("run".to_owned(), package)]),
            notes: "https://github.com/x".into(),
        }
    }

    fn clear() {
        let keys: Vec<String> = crate::prefs::all()
            .into_iter()
            .map(|(k, _)| k)
            .filter(|k| k.starts_with("update_"))
            .collect();
        for k in keys {
            crate::prefs::remove(&k);
        }
    }

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut gpui::VisualTestContext) {
        let (app, cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
        (app, cx)
    }

    #[test]
    fn the_clock_reads_as_the_system_writes_it() {
        assert_eq!(clock(0, true), "12:00 AM");
        assert_eq!(clock(20 * 60, true), "8:00 PM");
        assert_eq!(clock(12 * 60 + 5, true), "12:05 PM");
        assert_eq!(clock(3 * 60, false), "03:00");
    }

    #[gpui::test]
    fn the_banner_offers_the_update_and_later_hides_it_for_that_build(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        clear();
        let (app, cx) = open(cx);
        assert!(cx.debug_bounds("update-banner").is_none());
        app.update_in(cx, |a, _, cx| {
            a.upd = Updating::new(Kind::Run("/nowhere".into()));
            a.upd.machine.check(By::Auto);
            a.upd.machine.checked(Ok(Some(release("99.0.0", 9))), true);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("upd-now").is_some());
        let later = cx.debug_bounds("upd-later").expect("Later is drawn");
        cx.simulate_click(later.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("update-banner").is_none());
        assert_eq!(
            crate::prefs::get_str("update_later").as_deref(),
            Some("99.0.0 nightly 9")
        );
        clear();
    }

    #[gpui::test]
    fn the_schedule_rows_save_and_the_wheel_sets_the_time(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        clear();
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.flip_setting("update_schedule", cx);
            a.set_update_time(20 * 60, cx);
            a.drop_pick("dd-updrepeat", "weekly".into(), cx);
            a.drop_pick("dd-updday", "2".into(), cx);
        });
        assert!(scheduled() && weekly());
        assert_eq!((update_minutes(), weekday()), (20 * 60, 2));
        assert!(crate::prefs::get_str("update_since").is_some());
        app.update_in(cx, |a, window, cx| {
            a.settings = Some(0);
            a.open_wheel(window, cx);
        });
        cx.run_until_parked();
        // Esc leaves the time as it was; Enter keeps what the keys chose.
        app.update_in(cx, |a, window, cx| {
            a.wheel.as_mut().unwrap().key("up", false);
            a.close_wheel(false, window, cx);
        });
        assert_eq!(update_minutes(), 20 * 60);
        app.update_in(cx, |a, window, cx| {
            a.open_wheel(window, cx);
            a.wheel.as_mut().unwrap().key("up", false);
            a.close_wheel(true, window, cx);
        });
        assert_eq!(update_minutes(), 21 * 60);
        clear();
    }

    #[gpui::test]
    fn restarting_with_downloads_running_asks_first(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        clear();
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.upd = Updating::new(Kind::Run("/nowhere".into()));
            a.upd.machine.ready = Some(Ready {
                release: release("99.0.0", 9),
                file: "/nowhere/f".into(),
                due: false,
            });
            a.dl.test_fill(1);
            a.update_restart(cx);
        });
        cx.run_until_parked();
        let keep = cx.debug_bounds("upd-keep").expect("the question is drawn");
        cx.simulate_click(keep.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        app.update_in(cx, |a, _, _| {
            assert!(!a.upd.asking && a.upd.machine.ready.is_some() && !a.upd.installing);
        });
        clear();
    }
}
