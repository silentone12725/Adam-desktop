//! The playback rules around the queue, as the Electron app has them: songs and music videos share one queue, shuffle
//! plays every item once before any repeats, and a track whose stream broke is reloaded where it stopped.

use bad_apple_ampapi::pages::Item;
use gpui::Context;

use super::{App, Now, opens, song_id};
use crate::load::Source;

/// How long the pointer rests on a song before it is opened ahead: sweeping down a list must not open every row.
const HOVER_INTENT: std::time::Duration = std::time::Duration::from_millis(350);

/// Reloads of one track after its stream broke, before moving on.
pub(super) const MAX_RETRIES: u8 = 2;

/// The catalog id and name of `item` when it is a video the player can open.
pub(super) fn video_of(item: &Item) -> Option<(String, String)> {
    if item.kind == crate::local::VIDEO_KIND {
        return Some((item.id.clone(), item.name.clone()));
    }
    if !(item.kind.ends_with("music-videos") || item.kind == "uploaded-videos") {
        return None;
    }
    match opens(item) {
        Some(Source::MusicVideo(id, name)) => Some((id, name)),
        _ => None,
    }
}

/// Whether `item` is something a list in the queue holds: a song or a video.
pub(super) fn queueable(item: &Item) -> bool {
    item.kind.contains("song") || video_of(item).is_some()
}

/// The next item under shuffle: one not played yet (`played`), and once all have been, with repeat-all, a new round.
pub(super) fn shuffle_next(n: usize, pos: usize, played: &mut Vec<usize>, repeat_all: bool, rand: usize) -> Option<usize> {
    let left = |played: &[usize]| (0..n).filter(|i| *i != pos && !played.contains(i)).collect::<Vec<_>>();
    let mut choice = left(played);
    if choice.is_empty() && repeat_all {
        played.clear();
        choice = left(played);
    }
    (!choice.is_empty()).then(|| choice[rand % choice.len()])
}

/// Where to reload a track that stopped, when it did not stop because it was over: its stream broke (`failed`), or
/// nothing of it was heard.
pub(super) fn retry_from(failed: bool, pos_ms: i64, len_ms: i64, tries: u8) -> Option<i64> {
    let nothing_heard = pos_ms < 2000 && len_ms > 5000;
    ((failed || nothing_heard) && tries < MAX_RETRIES).then(|| if nothing_heard { 0 } else { pos_ms })
}

impl App {
    /// Whether anything follows what is playing, in its list or the ones after it.
    pub(super) fn has_next(&self) -> bool {
        let n = self.queue.len();
        if n == 0 {
            return false;
        }
        let in_list = if self.shuffle {
            (0..n).any(|i| i != self.queue_pos && !self.shuffle_trail.contains(&i))
        } else {
            self.queue_pos + 1 < n
        };
        in_list || self.repeat == 1 || self.has_next_list() || self.station_feed().is_some()
    }

    /// Moves to the queue entry `to`, chosen by hand: under shuffle the one left counts as played.
    pub(super) fn jump_to(&mut self, to: usize) {
        if self.shuffle && to != self.queue_pos {
            self.shuffle_trail.push(self.queue_pos);
        }
        self.up_next.retain(|&i| i != to);
        self.queue_pos = to;
    }

    /// The next song asked for with Play Next, taken off that list.
    pub(super) fn take_up_next(&mut self) -> Option<usize> {
        while !self.up_next.is_empty() {
            let i = self.up_next.remove(0);
            if i < self.queue.len() && i != self.queue_pos {
                return Some(i);
            }
        }
        None
    }

    /// Puts `songs` into the queue at `at`; the places remembered for later entries move along with them.
    pub(super) fn insert_songs(&mut self, at: usize, songs: Vec<Item>) {
        let n = songs.len();
        for i in self.shuffle_trail.iter_mut().chain(self.up_next.iter_mut()).filter(|i| **i >= at) {
            *i += n;
        }
        self.queue.splice(at..at, songs);
    }

    /// Plays a song from "Recently played" without leaving the queue: at its place when it is in it, else put in
    /// after the song playing.
    pub(super) fn play_again(&mut self, item: &Item, cx: &mut Context<Self>) {
        if self.now.is_some() && !self.queue.is_empty() {
            let at = match self.queue.iter().position(|q| q.id == item.id) {
                Some(i) => i,
                None => {
                    let at = (self.queue_pos + 1).min(self.queue.len());
                    self.insert_songs(at, vec![item.clone()]);
                    at
                }
            };
            self.jump_to(at);
        }
        self.start_track(item, cx);
    }

    /// The pointer came onto a song row, or left it: one it rests on is opened ahead of the click.
    pub(super) fn hover_song(&mut self, item: &Item, on: bool, cx: &mut Context<Self>) {
        if !on {
            // Only its own leaving: the next row's arrival may be reported first.
            if self.pointed.as_deref() == Some(item.id.as_str()) {
                self.pointed = None;
            }
            return;
        }
        let playing = self.now.as_ref().is_some_and(|n| n.id == item.id);
        let Some(song) = song_id(item).filter(|_| item.kind.contains("song") && !playing) else { return };
        self.pointed = Some(item.id.clone());
        let id = item.id.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_INTENT).await;
            if !this.update(cx, |app, _| app.pointed.as_deref() == Some(id.as_str())).unwrap_or(false) {
                return;
            }
            cx.background_executor()
                .spawn(async move {
                    // Signed out there is nothing to open; a failure shows when the song is played.
                    if let Some((dev, user)) = crate::load::tokens() {
                        let _ = crate::engine::prepare(&song, &crate::load::storefront(), &dev, &user);
                    }
                })
                .await;
        })
        .detach();
    }

    /// Plays the video `item` as the queue's current entry.
    pub(super) fn start_video(&mut self, item: &Item, cx: &mut Context<Self>) {
        let Some((id, name)) = video_of(item) else { return };
        // The song before goes quiet and its clock is left behind.
        self.play_gen += 1;
        // A video opens at its start: a saved position waiting for it would make every Play open it again.
        self.pending_seek = None;
        self.social_end();
        self.lyrics.clear();
        self.lyric_cur = usize::MAX;
        self.lyrics_state = 2;
        self.quality = None;
        let art = match &self.state {
            super::State::Ready(l) => super::art(l, item, false),
            _ => None,
        };
        self.now = Some(Now {
            id: item.id.clone(),
            name: item.name.clone(),
            subtitle: item.subtitle.clone().unwrap_or_default(),
            art,
            playing: false,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: item.duration_ms.unwrap_or(0),
            loading: false,
            error: None,
        });
        let info = crate::mv::info(&id).unwrap_or_else(|| crate::mv::MvInfo {
            id: id.clone(),
            name,
            artist: item.subtitle.clone().unwrap_or_default(),
            genre: String::new(),
            year: String::new(),
            isrc: String::new(),
            duration_ms: item.duration_ms.unwrap_or(0),
        });
        self.mv = None;
        self.open_mv(info, cx);
        cx.notify();
    }

    /// Whether what is shown as playing is the queue's video, its player closed.
    pub(super) fn closed_video(&self) -> Option<Item> {
        let item = self.queue.get(self.queue_pos)?;
        (self.mv.is_none() && self.now.as_ref().is_some_and(|n| n.id == item.id) && video_of(item).is_some())
            .then(|| item.clone())
    }

    /// The engine said the track is over: reload it if its stream broke, else go on.
    pub(super) fn track_stopped(&mut self, failed: bool, pos_ms: i64, len_ms: i64, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.queue.get(self.queue_pos).filter(|i| self.now.as_ref().is_some_and(|n| n.id == i.id)).cloned()
        else {
            return false;
        };
        let tries = self.retried.as_ref().filter(|(id, _)| *id == item.id).map_or(0, |(_, t)| *t);
        let Some(from) = retry_from(failed, pos_ms, len_ms, tries).filter(|_| song_id(&item).is_some()) else {
            return false;
        };
        self.retried = Some((item.id.clone(), tries + 1));
        if from > 1000 {
            self.pending_seek = Some((item.id.clone(), from));
        }
        self.start_track(&item, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{queueable, retry_from, shuffle_next, video_of};
    use bad_apple_ampapi::pages::Item;
    use gpui::TestAppContext;

    fn item(kind: &str, id: &str) -> Item {
        Item { id: id.into(), kind: kind.into(), catalog_id: Some(id.into()), ..Item::default() }
    }

    #[test]
    fn songs_and_videos_are_both_queued() {
        for kind in ["songs", "library-songs", "music-videos", "library-music-videos", "uploaded-videos"] {
            assert!(queueable(&item(kind, "123")), "{kind}");
        }
        assert!(!queueable(&item("albums", "123")));
        assert_eq!(video_of(&item("uploaded-videos", "9")).map(|v| v.0).as_deref(), Some("u9"));
    }

    #[test]
    fn shuffle_plays_each_once_before_any_again() {
        let (mut pos, mut played, mut seen) = (0, Vec::new(), vec![0]);
        while let Some(next) = shuffle_next(5, pos, &mut played, false, 7) {
            played.push(pos);
            pos = next;
            seen.push(next);
        }
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2, 3, 4]);
        assert!(shuffle_next(5, pos, &mut played, true, 0).is_some(), "repeat-all starts a new round");
    }

    #[test]
    fn a_broken_stream_is_reloaded_twice_and_an_ended_one_is_not() {
        assert_eq!(retry_from(true, 40_000, 200_000, 0), Some(40_000));
        assert_eq!(retry_from(false, 0, 200_000, 1), Some(0), "nothing was heard");
        assert_eq!(retry_from(true, 40_000, 200_000, 2), None);
        assert_eq!(retry_from(false, 199_000, 200_000, 0), None);
    }

    #[gpui::test]
    fn what_is_added_or_picked_by_hand_keeps_shuffles_record(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        let (app, cx) = super::super::render_tests::open(cx);
        app.update(cx, |a, cx| {
            a.open_list((1..=4).map(|n| item("songs", &n.to_string())).collect(), 0, None);
            a.now = Some(crate::view::render_tests::playing_now(0));
            a.shuffle = true;
            a.jump_to(2);
            assert_eq!(a.shuffle_trail, [0]);
            a.jump_to(3);
            // Songs 1 and 3 are played, 4 is playing.
            assert_eq!(a.shuffle_trail, [0, 2]);
            a.queue_pos = 1;
            a.enqueue(&item("songs", "9"), true, cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            let played: Vec<&str> = a.shuffle_trail.iter().map(|&i| a.queue[i].id.as_str()).collect();
            assert_eq!(played, ["1", "3"], "the record still names the songs that were played");
            assert_eq!(a.queue[2].id, "9");
        });
    }

    #[gpui::test]
    fn play_next_comes_before_shuffle_and_a_recent_song_keeps_the_queue(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        let (app, cx) = super::super::render_tests::open(cx);
        app.update(cx, |a, cx| {
            a.open_list((1..=4).map(|n| item("songs", &n.to_string())).collect(), 0, None);
            a.now = Some(crate::view::render_tests::playing_now(0));
            a.shuffle = true;
            a.enqueue(&item("songs", "8"), true, cx);
        });
        cx.run_until_parked();
        app.update(cx, |a, cx| a.enqueue(&item("songs", "9"), true, cx));
        cx.run_until_parked();
        app.update(cx, |a, cx| {
            // The one asked for last plays first, then the one before it.
            let first = a.take_up_next().unwrap();
            assert_eq!(a.queue[first].id, "9");
            a.jump_to(first);
            let second = a.take_up_next().unwrap();
            assert_eq!(a.queue[second].id, "8");
            assert_eq!(a.take_up_next(), None);

            // A song of the queue is gone to; one that is not is put in after the song playing.
            a.play_again(&item("songs", "3"), cx);
            assert_eq!((a.queue[a.queue_pos].id.as_str(), a.queue.len()), ("3", 6));
            let at = a.queue_pos;
            a.now = Some(crate::view::render_tests::playing_now(0));
            a.play_again(&item("songs", "7"), cx);
            assert_eq!((a.queue_pos, a.queue[at + 1].id.as_str()), (at + 1, "7"));
        });
    }

    #[gpui::test]
    fn a_seek_does_not_follow_into_the_next_song(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let seeks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = seeks.clone();
        let _e = crate::engine::fake::install(move |_, p, _| {
            if p == "/api/v1/vlc/seek" {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            // The clock is at the start: the next song's.
            Some((200, r#"{"state":"playing","posMs":100,"lengthMs":200000}"#.into()))
        });
        let (app, cx) = super::super::render_tests::open(cx);
        app.update(cx, |a, cx| {
            a.now = Some(crate::view::render_tests::playing_now(0));
            a.seek_to(199_000, cx);
        });
        cx.run_until_parked();
        // The song ran out and the one held behind it took over, as `gapless_adopt` does.
        app.update(cx, |a, _| a.now.as_mut().unwrap().id = "another".into());
        for _ in 0..3 {
            cx.executor().advance_clock(std::time::Duration::from_secs(2));
            cx.run_until_parked();
        }
        assert_eq!(seeks.load(std::sync::atomic::Ordering::SeqCst), 1, "asked once, for the song it was made on");
    }

    #[gpui::test]
    fn pictures_of_a_page_read_before_do_not_replace_the_one_read_since(cx: &mut TestAppContext) {
        use crate::load::{Loaded, Source};
        use std::sync::Arc;
        let _g = crate::prefs::test_lock();
        let (app, cx) = super::super::render_tests::open(cx);
        let page = |title: &str| {
            Arc::new(Loaded {
                page: Arc::new(bad_apple_ampapi::pages::Page {
                    kind: "x".into(),
                    title: title.into(),
                    sections: Vec::new(),
                    next_offset: None,
                    total: None,
                }),
                art: Default::default(),
                loved: Default::default(),
            })
        };
        app.update(cx, |a, cx| {
            let (old, new) = (page("old"), page("new"));
            a.source = Source::New;
            a.state = super::super::State::Ready(new.clone());
            a.pages = vec![(Source::New, std::time::Instant::now(), new.clone())];
            assert!(!a.take_art(&Source::New, old, cx), "nothing has that page any more");
            assert!(matches!(&a.state, super::super::State::Ready(l) if l.page.title == "new"));
            assert!(a.pages[0].2.page.title == "new");
            assert!(a.take_art(&Source::New, new, cx));
        });
    }

    #[gpui::test]
    fn next_goes_from_a_song_into_a_video_and_back(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = super::super::render_tests::open(cx);
        app.update(cx, |a, cx| {
            a.open_list(vec![item("songs", "1"), item("music-videos", "2"), item("songs", "3")], 0, None);
            a.skip(1, cx);
            assert_eq!(a.queue_pos, 1);
            assert_eq!(a.now.as_ref().map(|n| n.id.as_str()), Some("2"));
            assert!(a.has_next());
            a.skip(1, cx);
            assert_eq!(a.now.as_ref().map(|n| n.id.as_str()), Some("3"));
            assert!(a.mv.is_none(), "the video's player closed for the song");
            a.skip(-1, cx);
            assert_eq!(a.now.as_ref().map(|n| n.id.as_str()), Some("2"));
            // A container that is not itself playable leaves the queue alone until its songs arrive.
            a.play_item(&item("albums", "77"), cx);
            assert_eq!(a.queue.len(), 3);
        });
    }

    #[gpui::test]
    fn a_broken_song_is_reloaded_where_it_was_and_a_rested_on_one_is_opened_ahead(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = crate::load::nettest::start(true, |_, _| (404, Vec::new()));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s = seen.clone();
        let _e = crate::engine::fake::install(move |_, p, _| {
            s.lock().unwrap().push(p.to_owned());
            Some((200, r#"{"sessionId":"s1"}"#.into()))
        });
        let (app, cx) = crate::view::render_tests::open(cx);
        app.update(cx, |a, cx| {
            a.queue = vec![item("songs", "123"), item("songs", "456")];
            a.queue_pos = 0;
            assert!(!a.track_stopped(true, 40_000, 200_000, cx), "nothing is shown as playing");
            let mut now = crate::view::render_tests::playing_now(0);
            now.id = "123".into();
            a.now = Some(now);
            assert!(a.track_stopped(true, 40_000, 200_000, cx));
            assert_eq!(a.pending_seek, Some(("123".into(), 40_000)));
            assert_eq!(a.retried, Some(("123".into(), 1)));
            assert!(a.has_next());
            a.shuffle = true;
            assert!(a.has_next(), "one has not been played yet");
            // Resting on another song opens it ahead of the click; leaving it forgets that.
            a.hover_song(&item("songs", "456"), true, cx);
            assert_eq!(a.pointed.as_deref(), Some("456"));
        });
        cx.executor().advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        app.update(cx, |a, cx| {
            a.hover_song(&item("songs", "789"), false, cx);
            assert_eq!(a.pointed.as_deref(), Some("456"), "another row's leaving changes nothing");
            a.hover_song(&item("songs", "456"), false, cx);
            assert_eq!(a.pointed, None);
        });
        assert!(seen.lock().unwrap().iter().any(|p| p == "/api/v1/playback"), "{:?}", seen.lock().unwrap());
    }
}
