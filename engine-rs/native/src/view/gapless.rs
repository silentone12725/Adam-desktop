//! Gapless playback and crossfade between tracks: the next song is loaded behind the one playing while it is still playing,
//! so the engine's player moves on at the exact end (or, with Crossfade on, mixes into it).
//!
//! The engine only queues a track on the player that is already playing: when that is not possible (the next track plays on
//! another output, a Dolby Atmos render, a live station) nothing is queued and the old path stays: the song ends, then the
//! next one starts.

use super::*;

/// How long before the end the next track is loaded (long enough for the download of a lossless track to get ahead).
const LEAD_MS: i64 = 22_000;

#[derive(Default)]
pub(super) struct Gapless {
    /// The `play_gen` this belongs to; a new track forgets it.
    gen_id: usize,
    inflight: bool,
    /// Queue index and item id of the track the engine holds behind the one playing.
    loaded: Option<(usize, String)>,
    /// The queue index the engine refused, how often, and when last: tried again after 5 s, three times in all, not
    /// every half second.
    refused: Option<(usize, u8, std::time::Instant)>,
}

/// The crossfade the user asked for, in ms, between `cur` and `next` (0: none, play them gaplessly).
pub(super) fn fade_ms(cur: &Item, next: &Item, station: bool) -> u32 {
    let mode = super::audio_settings::xf_mode();
    if mode == "off" {
        return 0;
    }
    // Crossfade autoplay & stations: off, a station's songs run into each other.
    if station && !crate::prefs::get_bool("xf_stations", true) {
        return 0;
    }
    // Keep albums gapless: the tracks of one album are not faded into each other.
    // Only the track that follows on the same album and disc, as on Android (`areSequentialItems`).
    let same_album = !station
        && cur.album.is_some()
        && cur.album == next.album
        && matches!((cur.track, next.track), (Some((d, t)), Some((e, u))) if d == e && u == t + 1);
    if same_album && crate::prefs::get_bool("gapless", true) {
        return 0;
    }
    // The automatic modes start from a length of their own; the track's analysis may give a better one.
    match mode.as_str() {
        "auto" => 6000,
        "adaptive" => 10_000,
        _ => (super::audio_settings::fade_seconds() * 1000) as u32,
    }
}

impl App {
    /// The queue index that follows the song playing, when it is known now (not with shuffle, which picks at random, or
    /// repeat-one).
    fn next_index(&self) -> Option<usize> {
        let n = self.queue.len();
        if self.shuffle || self.repeat == 2 || n == 0 {
            return None;
        }
        let p = self.queue_pos + 1;
        if p < n {
            Some(p)
        } else if self.repeat == 1 && n > 1 {
            Some(0)
        } else {
            None
        }
    }

    /// Called with each engine reading while a song plays: loads the next song behind it once the end is near.
    pub(super) fn gapless_tick(&mut self, pos_ms: i64, len_ms: i64, cx: &mut Context<Self>) {
        if self.gapless.gen_id != self.play_gen {
            self.gapless = Gapless {
                gen_id: self.play_gen,
                ..Gapless::default()
            };
        }
        if !self.gapless.inflight && self.gapless.loaded.is_some() {
            // Shuffle, repeat or an edit of the queue since: the song held behind this one is no longer the next.
            let still = self.gapless.loaded.as_ref().is_some_and(|(_, id)| {
                self.next_index().is_some_and(|n| self.queue[n].id == *id)
            });
            if !still {
                self.gapless.inflight = true;
                let gen_id = self.play_gen;
                cx.spawn(async move |this, cx| {
                    let removed = cx.background_executor().spawn(async { crate::engine::unqueue() }).await;
                    let _ = this.update(cx, |app, _| {
                        if app.play_gen != gen_id {
                            return;
                        }
                        app.gapless.inflight = false;
                        // Too late to take back: it plays, and is adopted when it does.
                        if removed {
                            app.gapless.loaded = None;
                        }
                    });
                })
                .detach();
            }
            return;
        }
        let g = &self.gapless;
        if g.inflight || g.loaded.is_some() || len_ms <= 0 {
            return;
        }
        let Some(idx) = self.next_index() else { return };
        let Some(cur) = self.queue.get(self.queue_pos).cloned() else { return };
        let item = self.queue[idx].clone();
        let waiting = g.refused.is_some_and(|(i, tries, at)| i == idx && (tries >= 3 || at.elapsed().as_secs() < 5));
        if waiting || !item.kind.contains("song") {
            return;
        }
        let from_station = self.station.is_some() || self.autoplay_added.contains(&item.id);
        let fade = fade_ms(&cur, &item, from_station);
        let lead = LEAD_MS.max(i64::from(fade) + 12_000);
        if len_ms - pos_ms > lead || pos_ms < 1500 {
            return;
        }
        let Some(song) = song_id(&item) else { return };
        let mode = super::audio_settings::xf_mode();
        // The fade belongs to the song that is ending.
        let ending = song_id(&cur);
        self.gapless.inflight = true;
        let gen_id = self.play_gen;
        let item_id = item.id.clone();
        let turn = crate::engine::play_turn();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let (dev, user) = load::tokens().ok_or_else(|| "sign in first".to_owned())?;
                    let analysis = (fade > 0 && mode != "manual")
                        .then(|| ending.and_then(|id| crate::engine::analysis_fade_ms(&id, &load::storefront())))
                        .flatten();
                    let adaptive = fade > 0 && mode == "adaptive" && analysis.is_none();
                    // Without an analysis, Adaptive asks the engine to read the ending; 6 s when it cannot.
                    let fade = analysis.unwrap_or(if adaptive { 6000 } else { fade });
                    crate::engine::preload(&song, &load::storefront(), &dev, &user, fade, adaptive, turn).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |app, _| {
                if app.play_gen != gen_id {
                    return;
                }
                app.gapless.inflight = false;
                match r {
                    Ok(_) => app.gapless.loaded = Some((idx, item_id)),
                    Err(_) => {
                        let tries = app.gapless.refused.filter(|r| r.0 == idx).map_or(0, |r| r.1);
                        app.gapless.refused = Some((idx, tries + 1, std::time::Instant::now()));
                    }
                }
            });
        })
        .detach();
    }

    /// The engine's player went on to the song it held behind the last one: show it as the song playing, without starting
    /// anything.
    pub(super) fn gapless_adopt(&mut self, cx: &mut Context<Self>) {
        let Some((idx, id)) = self.gapless.loaded.take() else { return };
        let at = if self.queue.get(idx).is_some_and(|i| i.id == id) {
            Some(idx)
        } else {
            // The queue was edited meanwhile: find the song where it went.
            self.queue.iter().position(|i| i.id == id)
        };
        let Some(at) = at else { return };
        self.queue_pos = at;
        let item = self.queue[at].clone();
        if crate::prefs::get_bool("history", false) {
            history::record(&item);
        }
        // A new song: the poll loop of the old one goes on, but the lead-in state starts over.
        self.gapless = Gapless {
            gen_id: self.play_gen,
            ..Gapless::default()
        };
        let art = match &self.state {
            State::Ready(l) => art(l, &item, false),
            _ => None,
        };
        self.quality = None;
        self.lyrics.clear();
        self.lyric_cur = usize::MAX;
        self.lyrics_state = 1;
        self.now = Some(Now {
            id: item.id.clone(),
            name: item.name.clone(),
            subtitle: item.subtitle.clone().unwrap_or_default(),
            art,
            playing: true,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: item.duration_ms.unwrap_or(0),
            loading: false,
            error: None,
        });
        cx.notify();
        self.fetch_cover(&item, cx);
        self.fetch_album(&item, cx);
        if let Some(song) = song_id(&item) {
            let gen_id = self.play_gen;
            cx.spawn(async move |this, cx| {
                let lyr = cx.background_executor().spawn(async move { load::lyrics(&song) }).await;
                let _ = this.update(cx, |app, cx| {
                    if app.play_gen == gen_id {
                        app.lyrics = lyr;
                        app.lyrics_state = 2;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fade_ms;
    use bad_apple_ampapi::pages::Item;

    fn song(album: Option<&str>, n: i64) -> Item {
        Item {
            id: "1".into(),
            kind: "songs".into(),
            name: "s".into(),
            album: album.map(str::to_owned),
            track: Some((1, n)),
            ..Item::default()
        }
    }

    #[test]
    fn the_fade_follows_the_settings() {
        let _g = crate::prefs::test_lock();
        for k in ["crossfade", "gapless", "xf_stations", "crossfade_s"] { crate::prefs::set(k, serde_json::Value::Null); }
        let (a, b) = (song(Some("X"), 1), song(Some("X"), 2));
        crate::prefs::remove("xf_mode");
        assert_eq!(fade_ms(&a, &b, false), 0, "crossfade is off by default");
        crate::prefs::set("crossfade", serde_json::json!(true));
        assert_eq!(fade_ms(&a, &b, false), 0, "the tracks of an album stay gapless");
        assert_eq!(fade_ms(&a, &song(Some("X"), 5), false), 6000, "not the next track of the album");
        assert_eq!(fade_ms(&a, &song(Some("Y"), 2), false), 6000, "another album: the default 6 s");
        crate::prefs::set("gapless", serde_json::json!(false));
        assert_eq!(fade_ms(&a, &b, false), 6000, "gapless albums off: faded too");
        crate::prefs::set("xf_stations", serde_json::json!(false));
        assert_eq!(fade_ms(&a, &b, true), 0, "a station is not crossfaded when that is off");
        crate::prefs::set("xf_stations", serde_json::json!(true));
        crate::prefs::set("crossfade_s", serde_json::json!(30));
        assert_eq!(fade_ms(&a, &b, true), 12_000, "the length is kept to 12 s");
        for k in ["crossfade", "gapless", "xf_stations", "crossfade_s"] { crate::prefs::set(k, serde_json::Value::Null); }
    }

    // ---- the lead-in to the next song, on the headless platform ----

    use super::super::App;
    use gpui::TestAppContext;

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut gpui::VisualTestContext) {
        cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, false, "T".into(), cx))
    }

    fn queue(n: usize) -> Vec<Item> {
        (0..n)
            .map(|i| Item { id: format!("{}", 100 + i), kind: "songs".into(), name: format!("s{i}"), catalog_id: Some(format!("{}", 100 + i)), ..Item::default() })
            .collect()
    }

    #[gpui::test]
    fn the_next_song_is_known_unless_shuffle_or_repeat_one_hides_it(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, _| {
            a.queue = queue(3);
            a.queue_pos = 0;
            assert_eq!(a.next_index(), Some(1));
            a.queue_pos = 2;
            assert_eq!(a.next_index(), None, "the last song has none");
            a.repeat = 1;
            assert_eq!(a.next_index(), Some(0), "repeat-all wraps");
            a.repeat = 2;
            assert_eq!(a.next_index(), None, "repeat-one plays the same song again");
            a.repeat = 0;
            a.shuffle = true;
            a.queue_pos = 0;
            assert_eq!(a.next_index(), None, "shuffle picks at random later");
            a.shuffle = false;
            a.queue.clear();
            assert_eq!(a.next_index(), None);
        });
    }

    #[gpui::test]
    fn the_next_song_is_asked_for_only_near_the_end_and_a_refusal_is_remembered(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.queue = queue(3);
            a.queue_pos = 0;
            // Far from the end: nothing is asked.
            a.gapless_tick(10_000, 200_000, cx);
            assert!(!a.gapless.inflight);
            // Just after the start of a short song is inside the lead, but the first 1.5 s are left alone.
            a.gapless_tick(1_000, 20_000, cx);
            assert!(!a.gapless.inflight);
            // Unknown length: nothing.
            a.gapless_tick(10_000, 0, cx);
            assert!(!a.gapless.inflight);
            // Near the end: the engine is asked (there is none in tests, so it says no).
            a.gapless_tick(190_000, 200_000, cx);
            assert!(a.gapless.inflight);
            // Asked once, not on every reading.
            a.gapless_tick(191_000, 200_000, cx);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            assert!(!a.gapless.inflight);
            assert_eq!(a.gapless.refused.map(|r| r.0), Some(1), "the refused song is not tried again at once");
            assert!(a.gapless.loaded.is_none());
            a.gapless_tick(195_000, 200_000, cx);
            assert!(!a.gapless.inflight, "no second try");
            // A new song starts the state over.
            a.play_gen += 1;
            a.gapless_tick(10_000, 200_000, cx);
            assert!(a.gapless.refused.is_none());
        });
    }

    #[gpui::test]
    fn a_video_or_a_station_in_the_queue_is_not_preloaded(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            let mut q = queue(2);
            q[1].kind = "music-videos".into();
            a.queue = q;
            a.queue_pos = 0;
            a.gapless_tick(190_000, 200_000, cx);
            assert!(!a.gapless.inflight);
        });
    }

    fn adopt_body(cx: &mut TestAppContext) {
        use crate::engine::fake;
        use crate::load::nettest::{self, json};
        let _g = crate::prefs::test_lock();
        let _n = nettest::start(true, |_, p| if p.contains("lyrics") { json(r#"{"data":[]}"#) } else { crate::load::net_tests::rich("GET", p) });
        let _e = fake::install(|m, p, _| match (m, p) {
            ("POST", "/api/v1/playback") => Some((200, r#"{"sessionId":"s9"}"#.into())),
            _ => Some((200, "{}".into())),
        });
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.signed_in = true;
            a.queue = queue(4);
            a.queue_pos = 0;
            a.now = Some(super::super::render_tests::playing_now(0));
            // Near the end the engine takes the next song behind this one.
            a.gapless_tick(190_000, 200_000, cx);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| {
            assert!(a.gapless.loaded.is_some(), "the engine holds the next song");
            // The queue changed meanwhile: the song is found where it went.
            let moved = a.queue.remove(1);
            a.queue.push(moved);
            a.gapless_adopt(cx);
            assert_eq!(a.queue_pos, 3);
            assert!(a.now.as_ref().is_some_and(|n| n.playing));
            // Nothing held: nothing happens; a song that is gone from the queue is not adopted.
            a.gapless_adopt(cx);
            a.gapless.loaded = Some((9, "nope".into()));
            a.gapless_adopt(cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_song_the_engine_moved_on_to_is_shown_as_playing(cx: &mut TestAppContext) {
        adopt_body(cx);
    }
}
