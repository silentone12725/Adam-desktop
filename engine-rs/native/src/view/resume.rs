//! Resume on launch: the playing track and the queue are saved as they change and on exit, and loaded again at the next
//! start, paused where they were left, so the user carries on from there.

use bad_apple_ampapi::pages::Item;
use gpui::Context;
use serde::{Deserialize, Serialize};

use super::session::{List, Session};
use super::{App, Now};

/// The most songs kept in the saved queue (a window around the playing one), so a library-sized queue stays a small file.
const MAX_QUEUE: usize = 300;
/// How many of those lie before the playing song.
const BEFORE: usize = 50;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Saved {
    pub queue: Vec<Item>,
    pub pos: usize,
    pub position_ms: i64,
    pub shuffle: bool,
    pub repeat: u8,
    pub station: Option<String>,
    /// The other lists of the session, and where the queue above sits among them.
    pub lists: Vec<List>,
    pub at: usize,
}

fn file() -> std::path::PathBuf {
    // Tests keep their own file, never the listener's.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("adam-resume-test-{}", std::process::id())).join("resume.json");
    #[cfg(not(test))]
    file_real()
}

#[cfg_attr(test, allow(dead_code))]
fn file_real() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("resume.json")
}

impl Saved {
    /// Cuts a long queue to a window around the playing song, moving `pos` with it.
    pub fn windowed(mut self) -> Saved {
        // The other lists share the same budget, the oldest going first.
        while self.lists.iter().map(|l| l.songs.len()).sum::<usize>() > MAX_QUEUE && self.lists.len() > 1 {
            let drop = if self.at > 0 { 0 } else { self.lists.len() - 1 };
            self.lists.remove(drop);
            self.at = self.at.saturating_sub(1);
        }
        if self.queue.is_empty() {
            self.pos = 0;
            return self;
        }
        self.pos = self.pos.min(self.queue.len() - 1);
        if self.queue.len() > MAX_QUEUE {
            let start = self.pos.saturating_sub(BEFORE).min(self.queue.len() - MAX_QUEUE);
            self.queue = self.queue[start..start + MAX_QUEUE].to_vec();
            self.pos -= start;
        }
        self
    }

    pub fn write_to(&self, path: &std::path::Path) {
        let Ok(text) = serde_json::to_string(self) else { return };
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // Through a temp file, so a crash mid-write cannot leave half a file.
        let tmp = path.with_extension(format!("{:?}.tmp", std::thread::current().id()));
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// The saved state, or None when there is none or it is unreadable or empty.
    pub fn read_from(path: &std::path::Path) -> Option<Saved> {
        let s: Saved = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        (!s.queue.is_empty()).then(|| s.windowed())
    }
}

fn update_file() -> std::path::PathBuf {
    file().with_file_name("update-resume.json")
}

/// The update restart's queue is back.
pub(super) fn update_restored() {
    crate::prefs::remove("update_restore");
    let _ = std::fs::remove_file(update_file());
}

/// `s` without the local files that are gone. When the song it stopped at is one, the next is chosen, at its start.
fn without_missing(mut s: Saved, exists: impl Fn(&std::path::Path) -> bool) -> (Option<Saved>, usize) {
    let there = |i: &Item| crate::local::path_of(&i.id).is_none_or(&exists);
    let missing = s.queue.iter().filter(|i| !there(i)).count();
    if missing == 0 {
        return (Some(s), 0);
    }
    let before = s.queue[..s.pos].iter().filter(|i| there(i)).count();
    let current_gone = !there(&s.queue[s.pos]);
    s.queue.retain(there);
    if s.queue.is_empty() {
        return (None, missing);
    }
    s.pos = before.min(s.queue.len() - 1);
    if current_gone {
        s.position_ms = 0;
    }
    (Some(s), missing)
}

pub fn enabled() -> bool {
    crate::prefs::get_bool("resume", false)
}

/// Forgets the saved session (Resume turned off, Reset all settings).
pub fn forget() {
    let _ = std::fs::remove_file(file());
}

impl App {
    /// What to save now: None when Resume is off or nothing has been played.
    fn resume_snapshot(&self) -> Option<Saved> {
        enabled().then(|| self.snapshot()).flatten()
    }

    fn snapshot(&self) -> Option<Saved> {
        let n = self.now.as_ref()?;
        // The queue entry that is playing must be the one shown, else the saved position would name another song.
        if self.queue.get(self.queue_pos).is_none_or(|i| i.id != n.id) {
            return None;
        }
        Some(
            Saved {
                queue: self.queue.clone(),
                pos: self.queue_pos,
                position_ms: n.live_pos(),
                shuffle: self.shuffle,
                repeat: self.repeat,
                station: self.station.clone(),
                lists: self.session.lists.clone(),
                at: self.session.at,
            }
            .windowed(),
        )
    }

    /// Saves the session on a background thread (the file is small, but the UI thread never waits for a disk).
    pub(super) fn save_resume(&self, cx: &mut Context<Self>) {
        if self.fresh_start {
            return;
        }
        if let Some(s) = self.resume_snapshot() {
            cx.background_executor().spawn(async move { s.write_to(&file()) }).detach();
        }
    }

    /// Saves now, on the calling thread: the app is closing.
    pub(super) fn save_resume_now(&self) {
        if self.fresh_start {
            return;
        }
        if let Some(s) = self.resume_snapshot() {
            s.write_to(&file());
        }
    }

    /// The session an update restart puts back, whether or not "Resume on launch" is on.
    pub(super) fn save_resume_for_update(&self) {
        let _ = std::fs::remove_file(update_file());
        if let Some(s) = self.snapshot() {
            s.write_to(&update_file());
        }
    }

    /// What an update restart saved. It is tried twice; after that the file is set aside and Adam starts as usual.
    fn update_session(&mut self, cx: &mut Context<Self>) -> Option<Saved> {
        let tries = crate::prefs::get_i64("update_restore", 0);
        if tries == 0 {
            return None;
        }
        if tries > 2 {
            crate::prefs::remove("update_restore");
            let _ = std::fs::rename(update_file(), update_file().with_extension("failed"));
            self.show_toast(crate::i18n::tr("The queue could not be restored after the update"), cx);
            return None;
        }
        crate::prefs::set("update_restore", (tries + 1).into());
        let s = Saved::read_from(&update_file())?;
        let (s, missing) = without_missing(s, std::path::Path::exists);
        if missing > 0 {
            self.show_toast(crate::i18n::tr("Some files in the queue are no longer there"), cx);
        }
        s
    }

    /// Drops the saved session and keeps this run from saving it again.
    pub(super) fn forget_resume(&mut self) {
        self.fresh_start = true;
        let _ = std::fs::remove_file(file());
    }

    /// Puts back what the last run left: the queue and the song, paused at its position. Nothing starts playing; the
    /// first press of Play opens the song and seeks to the saved position.
    pub(super) fn restore_resume(&mut self, cx: &mut Context<Self>) {
        let saved = match self.update_session(cx) {
            Some(s) => Some(s),
            None if enabled() && self.signed_in => Saved::read_from(&file()),
            None => None,
        };
        let Some(s) = saved else { return };
        let item = s.queue[s.pos].clone();
        self.queue = s.queue;
        self.queue_pos = s.pos;
        self.shuffle = s.shuffle;
        self.repeat = s.repeat;
        self.station = s.station;
        self.session = Session { at: s.at.min(s.lists.len().saturating_sub(1)), lists: s.lists };
        self.now = Some(Now {
            id: item.id.clone(),
            name: item.name.clone(),
            subtitle: item.subtitle.clone().unwrap_or_default(),
            art: None,
            playing: false,
            pos_ms: s.position_ms,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: item.duration_ms.unwrap_or(0),
            loading: false,
            error: None,
        });
        self.pending_seek = Some((item.id.clone(), s.position_ms));
        // The cover is fetched in the background (it is cached on disk after the first time).
        if let Some(a) = item.artwork.clone() {
            let id = item.id.clone();
            cx.spawn(async move |this, cx| {
                let path = cx
                    .background_executor()
                    .spawn(async move { crate::load::art_file(&a.url) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if let (Some(p), Some(n)) = (path, app.now.as_mut())
                        && n.id == id
                        && n.art.is_none()
                    {
                        n.art = Some(p);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Play pressed on a restored session: opens the song (the seek to the saved position follows when it is loaded).
    /// True when that is what the press did.
    pub(super) fn start_restored(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((id, _)) = self.pending_seek.clone() else { return false };
        let Some(item) = self.queue.get(self.queue_pos).filter(|i| i.id == id).cloned() else {
            self.pending_seek = None;
            return false;
        };
        self.start_track(&item, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(n: usize) -> Item {
        Item {
            id: n.to_string(),
            kind: "songs".into(),
            name: format!("Song {n}"),
            duration_ms: Some(200_000),
            ..Default::default()
        }
    }

    #[test]
    fn a_session_survives_the_file() {
        let dir = std::env::temp_dir().join(format!("adam-resume-{}", std::process::id()));
        let f = dir.join("resume.json");
        let s = Saved {
            queue: (0..5).map(song).collect(),
            pos: 3,
            position_ms: 61_000,
            shuffle: true,
            repeat: 1,
            station: Some("ra.1".into()),
            ..Saved::default()
        };
        s.write_to(&f);
        assert_eq!(Saved::read_from(&f), Some(s));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_or_an_empty_queue_resumes_nothing() {
        let dir = std::env::temp_dir().join(format!("adam-resume-none-{}", std::process::id()));
        assert!(Saved::read_from(&dir.join("missing.json")).is_none());
        Saved::default().write_to(&dir.join("empty.json"));
        assert!(Saved::read_from(&dir.join("empty.json")).is_none());
        std::fs::write(dir.join("bad.json"), "{not json").unwrap();
        assert!(Saved::read_from(&dir.join("bad.json")).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_long_queue_keeps_a_window_around_the_playing_song() {
        let s = Saved {
            queue: (0..1000).map(song).collect(),
            pos: 500,
            ..Default::default()
        }
        .windowed();
        assert_eq!(s.queue.len(), MAX_QUEUE);
        assert_eq!(s.queue[s.pos].id, "500");
        assert_eq!(s.pos, BEFORE);
        // Near either end the window stays inside the queue and still holds the song.
        for at in [0, 3, 997, 999] {
            let s = Saved {
                queue: (0..1000).map(song).collect(),
                pos: at,
                ..Default::default()
            }
            .windowed();
            assert_eq!(s.queue.len(), MAX_QUEUE);
            assert_eq!(s.queue[s.pos].id, at.to_string());
        }
    }

    #[test]
    fn a_position_past_the_end_is_pulled_back() {
        let s = Saved {
            queue: (0..3).map(song).collect(),
            pos: 9,
            ..Default::default()
        }
        .windowed();
        assert_eq!(s.pos, 2);
    }
}

#[cfg(test)]
mod app_tests {
    use super::*;
    use crate::view::render_tests::{item, open, playing_now};
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_session_is_saved_restored_started_and_forgotten(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        forget();
        crate::prefs::set("resume", serde_json::Value::Bool(true));
        let (app, cx) = open(cx);
        // Nothing playing: nothing to save.
        app.read_with(cx, |a, _| assert!(a.resume_snapshot().is_none()));
        app.update_in(cx, |a, _, cx| {
            a.queue = (0..5).map(|n| item("songs", n)).collect();
            a.queue_pos = 2;
            a.shuffle = true;
            a.repeat = 1;
            a.station = Some("ra.1".into());
            a.now = Some(playing_now(2));
            a.save_resume(cx);
            a.save_resume_now();
        });
        cx.run_until_parked();
        assert!(file().is_file(), "the session was written");
        // A song that is not the queue's current one is not saved over it.
        app.update_in(cx, |a, _, _| a.now = Some(playing_now(4)));
        app.read_with(cx, |a, _| assert!(a.resume_snapshot().is_none()));
        // A fresh app restores it, paused where it was left.
        let (fresh, cx2) = (app.clone(), &mut *cx);
        fresh.update_in(cx2, |a, _, cx| {
            a.queue.clear();
            a.now = None;
            a.station = None;
            a.signed_in = true;
            a.restore_resume(cx);
        });
        cx2.run_until_parked();
        fresh.read_with(cx2, |a, _| {
            assert_eq!((a.queue.len(), a.queue_pos, a.repeat, a.shuffle), (5, 2, 1, true));
            assert_eq!(a.station.as_deref(), Some("ra.1"));
            assert!(a.now.as_ref().is_some_and(|n| !n.playing && n.id == "songs2"));
            assert!(a.pending_seek.is_some());
        });
        // Play opens the restored song.
        fresh.update_in(cx2, |a, _, cx| assert!(a.start_restored(cx)));
        fresh.update_in(cx2, |a, _, cx| {
            a.pending_seek = Some(("other".into(), 5));
            assert!(!a.start_restored(cx), "a stale marker is dropped");
            assert!(a.pending_seek.is_none());
        });
        // Off, or signed out, restores nothing; forgetting removes the file.
        crate::prefs::set("resume", serde_json::Value::Bool(false));
        fresh.update_in(cx2, |a, _, cx| {
            a.queue.clear();
            a.restore_resume(cx);
            assert!(a.queue.is_empty());
        });
        forget();
        assert!(!file().exists());
        crate::prefs::remove("resume");
    }
}
