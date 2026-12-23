//! The app against a local stand-in for Apple's servers and a stand-in engine: pages load, back and forward work,
//! songs start and report their clock, stations refill, favourites and lyrics arrive.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::TestAppContext;

use super::render_tests::{item, open, playing_now};
use super::State;
use crate::engine::fake;
use crate::load::nettest::{self, json};
use crate::load::Source;

fn server(path: &str) -> (u16, Vec<u8>) {
    let song = |id: &str| {
        format!(
            r#"{{"id":"{id}","type":"songs","attributes":{{"name":"S{id}","artistName":"Ann","durationInMillis":1000,"playParams":{{"id":"{id}","kind":"song"}}}}}}"#
        )
    };
    if path.contains("/next-tracks/") {
        return json(&format!(r#"{{"data":[{},{}]}}"#, song("31"), song("32")));
    }
    if path.ends_with("/lyrics") {
        return json(r#"{"data":[{"attributes":{"ttml":"<tt><body><div><p begin=\"0.0\" end=\"2.0\">Hi</p></div></body></tt>"}}]}"#);
    }
    if path.contains("/search/suggestions") {
        return json(include_str!("../../../testdata/pages/suggest.json"));
    }
    if path.contains("/search") {
        return json(include_str!("../../../testdata/pages/search.json"));
    }
    if path.contains("/charts") {
        return json(include_str!("../../../testdata/pages/charts.json"));
    }
    if path.contains("/groupings") {
        return json(include_str!("../../../testdata/pages/browse.json"));
    }
    if path.starts_with("/v1/me/ratings") {
        return json(r#"{"data":[]}"#);
    }
    json(r#"{"data":[]}"#)
}

fn engine(ended: Arc<AtomicBool>) -> fake::Guard {
    fake::install(move |m, p, _| {
        let ok = |t: &str| Some((200, t.to_owned()));
        match (m, p) {
            ("POST", "/api/v1/playback") => ok(r#"{"sessionId":"s1"}"#),
            ("GET", "/api/v1/vlc/time") => {
                if ended.load(Ordering::SeqCst) {
                    ok(r#"{"state":"ended","posMs":1000,"lengthMs":1000}"#)
                } else {
                    ok(r#"{"state":"playing","posMs":500,"lengthMs":1000,"sessionId":"s1"}"#)
                }
            }
            ("GET", "/api/v1/audio/output") => ok(r#"{"active":true,"lossless":true,"negotiated":{"rate":44100,"bits":16,"channels":2}}"#),
            ("POST", _) | ("PUT", _) | ("DELETE", _) => ok("{}"),
            _ => None,
        }
    })
}

#[gpui::test]
fn pages_open_go_back_and_come_from_memory(cx: &mut TestAppContext) {
    let net = nettest::start(true, |_, p| server(p));
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| a.open(Source::Charts, cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(matches!(a.state, State::Ready(_)), "charts loaded"));
    app.update_in(cx, |a, _, cx| a.open(Source::Genres, cx));
    cx.run_until_parked();
    let asked = net.seen.lock().unwrap().len();
    app.update_in(cx, |a, _, cx| a.back(cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert_eq!(a.source, Source::Charts);
        assert!(matches!(a.state, State::Ready(_)));
    });
    assert_eq!(net.seen.lock().unwrap().len(), asked, "a page seen a moment ago is not asked for again");
    // A failing server shows an error page.
    drop(net);
    let _bad = nettest::start(true, |_, _| (500, b"x".to_vec()));
    app.update_in(cx, |a, _, cx| a.open(Source::Landing, cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(matches!(a.state, State::Failed(_))));
}

#[gpui::test]
fn a_song_starts_plays_and_ends(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| server(p));
    let ended = Arc::new(AtomicBool::new(false));
    let _e = engine(ended.clone());
    let (app, cx) = open(cx);
    let songs: Vec<_> = (0..3).map(|n| item("songs", n)).collect();
    app.update_in(cx, |a, _, cx| {
        a.play_item(&songs[0], cx);
        a.queue = songs.clone();
        a.queue_pos = 0;
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        let n = a.now.as_ref().unwrap();
        assert!(n.playing && !n.loading && n.error.is_none(), "the engine accepted the song");
        assert_eq!(a.lyrics.len(), 1, "its lyrics arrived");
    });
    // The poll loop reads the clock and the output quality.
    cx.executor().advance_clock(Duration::from_millis(1200));
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert!(a.quality.is_some());
        assert_eq!(a.now.as_ref().unwrap().len_ms, 1000);
    });
    // The song ends: the queue moves on.
    ended.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
    }
    app.read_with(cx, |a, _| {
        assert!(a.queue_pos >= 1, "the next song");
    });
    app.update_in(cx, |a, _, _| a.play_gen += 1);
}

#[gpui::test]
fn a_song_the_engine_refuses_shows_why(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| server(p));
    let _e = fake::install(|_, _, _| Some((500, "boom".into())));
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| a.play_item(&item("songs", 1), cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.as_ref().unwrap().error.is_some()));
    // An item with nothing to play.
    app.update_in(cx, |a, _, cx| a.play_item(&item("links", 1), cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.as_ref().unwrap().error.is_some()));
}

#[gpui::test]
fn a_station_asks_for_more_songs_when_it_runs_low(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| server(p));
    let _e = engine(Arc::new(AtomicBool::new(false)));
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.station = Some("ra.1".into());
        a.queue = vec![item("songs", 1)];
        a.queue_pos = 0;
        a.now = Some(playing_now(1));
        a.skip(1, cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert!(a.queue.len() >= 2, "the next songs were added");
        assert_eq!(a.queue_pos, 1, "and the station went on to one of them");
        assert!(!a.station_fetching);
    });
}

#[gpui::test]
fn a_favourite_is_undone_when_apple_refuses(cx: &mut TestAppContext) {
    let net = nettest::start(true, |m, p| if m == "PUT" { (500, b"no".to_vec()) } else { server(p) });
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| a.toggle_love("i.1".into(), true, cx));
    app.read_with(cx, |a, _| assert_eq!(a.loved.get("i.1"), Some(&true)), );
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert_eq!(a.loved.get("i.1"), Some(&false), "put back");
        assert!(a.toast.is_some());
    });
    drop(net);
    let _ok = nettest::start(true, |_, p| server(p));
    app.update_in(cx, |a, _, cx| a.toggle_love("i.2".into(), true, cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert_eq!(a.loved.get("i.2"), Some(&true)));
}

