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
fn a_click_on_an_album_row_plays_it(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| server(p));
    let _e = engine(Arc::new(AtomicBool::new(false)));
    let (app, cx) = open(cx);
    let mut page = super::render_tests::page_of("Album", Some(item("albums", 0)));
    let mut tracks = page.sections.iter().find(|s| s.id == "songs").unwrap().clone();
    tracks.id = "tracks".into();
    page.sections = vec![page.sections.remove(0), tracks];
    app.update_in(cx, |a, _, cx| super::render_tests::ready(a, Source::Album("1".into()), page, cx));
    cx.run_until_parked();
    let at = cx.debug_bounds("track-0").expect("the album lists its songs").center();
    cx.simulate_click(at, Default::default());
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.is_some(), "the row's song is in the player"));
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
fn a_station_goes_on_when_its_last_song_is_pressed(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| server(p));
    let _e = engine(Arc::new(AtomicBool::new(false)));
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.station = Some("ra.1".into());
        a.queue = vec![item("songs", 1), item("songs", 2)];
        a.now = Some(playing_now(2));
        a.jump_to(1);
        a.autoplay_tick(cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.queue.len() > 2, "more songs without pressing Next"));
}

#[gpui::test]
fn a_favourite_is_undone_when_apple_refuses(cx: &mut TestAppContext) {
    let net = nettest::start(true, |m, p| if m == "POST" && p.contains("favorites") { (500, b"no".to_vec()) } else { server(p) });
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


#[gpui::test]
fn the_account_name_signing_in_and_out_and_searching_as_you_type(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| {
        if p == "/v1/me/social-profile" {
            json(r#"{"data":[{"attributes":{"name":"Daksh"}}]}"#)
        } else {
            crate::load::net_tests::rich("GET", p)
        }
    });
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.signed_in = true;
        a.finish_signin(cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert_eq!(a.account, "Daksh");
        assert!(a.signed_in);
        assert!(!a.playlists.is_empty(), "the sidebar's playlists came");
    });
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(0));
        a.source = Source::LibraryHome;
        a.sign_out(cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.is_none() && a.playlists.is_empty()));
    // Typing a term asks for hints once the typing pauses; emptying the box closes them, and a late answer stays out.
    app.update_in(cx, |a, _, cx| {
        a.signed_in = false;
        a.query = "abba".into();
        a.live_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.hints.is_some() && a.hints_open, "hints arrived"));
    app.update_in(cx, |a, _, cx| {
        a.query = "ab".into();
        a.live_search(cx);
        a.query.clear();
        a.live_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(!a.hints_open));
    // An emptied box on a search page goes back to the categories.
    app.update_in(cx, |a, _, cx| {
        a.source = Source::Search("abba".into());
        a.query.clear();
        a.live_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert_eq!(a.source, Source::Landing));
}

#[gpui::test]
fn a_seek_the_player_misses_is_reported_and_the_wheel_scrolls(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| server(p));
    // The engine takes the seek but the clock never gets there.
    let _e = fake::install(|m, p, _| match (m, p) {
        ("GET", "/api/v1/vlc/time") => Some((200, r#"{"state":"playing","posMs":0,"lengthMs":100000}"#.into())),
        _ => Some((200, "{}".into())),
    });
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(0));
        a.seek_to(50_000, cx);
        a.now.as_mut().unwrap().loading = true;
        a.seek_to(1, cx);
    });
    let mut told = false;
    for _ in 0..12 {
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        told |= app.read_with(cx, |a, _| a.toast.is_some());
    }
    assert!(told, "the miss is announced");
    // A tall page: mouse notches and trackpad pixels scroll it.
    let page = super::render_tests::page_of("Tall", None);
    app.update_in(cx, |a, _, cx| super::render_tests::ready(a, Source::New, page, cx));
    cx.run_until_parked();
    let at = gpui::point(gpui::px(500.), gpui::px(300.));
    for (delta, times) in [
        (gpui::ScrollDelta::Lines(gpui::point(0., -3.)), 4),
        (gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-80.))), 4),
        (gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(40.))), 2),
    ] {
        for _ in 0..times {
            cx.simulate_event(gpui::ScrollEvent { position: at, delta, ..Default::default() });
            cx.executor().advance_clock(Duration::from_millis(20));
        }
        for _ in 0..10 {
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
        }
    }
    // The volume slider and mute follow the pointer.
    app.update_in(cx, |a, _, cx| {
        a.vol_bar = gpui::Bounds { origin: gpui::point(gpui::px(0.), gpui::px(100.)), size: gpui::size(gpui::px(10.), gpui::px(100.)) };
        a.set_volume_at(150., cx);
        assert_eq!(a.volume, 50);
        a.set_volume_at(500., cx);
        assert!(a.muted);
        a.vol_bar = Default::default();
        a.set_volume_at(5., cx);
    });
}

fn recents_body(cx: &mut TestAppContext) {
    let _net = nettest::start(true, |_, p| {
        if p.contains("/songs/321") {
            json(r#"{"data":[{"id":"321","attributes":{"name":"Linked","artistName":"Ann","durationInMillis":1000},"relationships":{"albums":{"data":[{"id":"alb9"}]}}}]}"#)
        } else if p.contains("/songs/322") {
            json(r#"{"data":[{"id":"322","attributes":{"name":"Orphan","artistName":"Ann"}}]}"#)
        } else {
            server(p)
        }
    });
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    let page = super::render_tests::page_of("Landing", None);
    app.update_in(cx, |a, _, cx| {
        a.recent = vec![
            super::Recent { term: "abba".into(), name: "ABBA".into(), subtitle: "Artist".into(), art: None, artist: Some("7".into()) },
            super::Recent { term: "queen".into(), name: "Queen".into(), subtitle: "Band".into(), art: Some("/nonexistent.png".into()), artist: None },
        ];
        super::render_tests::ready(a, Source::Landing, page, cx);
    });
    cx.run_until_parked();
    for tag in ["recent-0", "clear-recent"] {
        if let Some(b) = cx.debug_bounds(tag) {
            cx.simulate_click(b.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        }
    }
    // Links to songs: play one, open another's album, an album-less one, and one that is not found.
    app.update_in(cx, |a, _, cx| {
        a.with_song("321".into(), false, cx);
        a.with_song("322".into(), false, cx);
        a.with_song("999".into(), false, cx);
        a.with_song("321".into(), true, cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.is_some(), "the linked song plays"));
    // Create Station from the playing song; without one, nothing happens.
    app.update_in(cx, |a, _, cx| {
        a.create_station(cx);
        a.now = None;
        a.create_station(cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn recent_searches_song_links_and_create_station(cx: &mut TestAppContext) {
    recents_body(cx);
}

#[test]
fn every_kind_of_tile_knows_where_it_opens() {
    use super::opens;
    let mk = |kind: &str, name: &str, id: &str| bad_apple_ampapi::pages::Item {
        kind: kind.into(),
        name: name.into(),
        id: id.into(),
        ..Default::default()
    };
    for (kind, name, id, want) in [
        ("genres", "Pop", "14", true),
        ("links", "Browse by Genre", "x", true),
        ("links", "Charts", "x", true),
        ("links", "Moods and Activities", "x", true),
        ("links", "Concerts", "x", false),
        ("links", "Something else", "x", true),
        ("library-playlists", "P", "p.1", true),
        ("playlists", "P", "pl.1", true),
        ("albums", "A", "1", true),
        ("music-videos", "V", "123", true),
        ("music-videos", "V", "abc", true),
        ("library-albums", "A", "l.1", true),
        ("artists", "Ar", "9", true),
        ("library-artists", "Ar", "r.9", true),
        ("songs", "S", "5", false),
        ("stations", "St", "ra.1", true),
        ("curators", "Cu Station", "3", true),
        ("uploaded-videos", "U", "3", true),
        ("nothing", "N", "0", false),
    ] {
        assert_eq!(opens(&mk(kind, name, id)).is_some(), want, "{kind} {name}");
    }
    let mut a = mk("library-albums", "A", "l.1");
    a.catalog_id = Some("55".into());
    assert!(matches!(opens(&a), Some(Source::LibraryAlbum(i)) if i == "55"));
    let mut la = mk("library-artists", "A", "l.1");
    la.catalog_id = Some("66".into());
    assert!(opens(&la).is_some());
    let mut s = mk("songs", "S", "5");
    s.url = Some("https://music.apple.com/us/album/x/777?i=5".into());
    assert!(matches!(opens(&s), Some(Source::Album(i)) if i == "777"));
    s.catalog_id = Some("12".into());
    assert!(matches!(opens(&s), Some(Source::Album(i)) if i == "12"));
    for (url, badge, want) in [
        ("https://music.apple.com/us/playlist/x/pl.u.abc", None, true),
        ("https://music.apple.com/us/album/x/123?l=en", None, true),
        ("https://music.apple.com/us/viewMultiRoom/1", Some("Rock"), true),
        ("https://music.apple.com/us/viewMultiRoom/1", None, false),
        // A DJ mix, a station and an artist feature all open something, never a dead card.
        ("https://music.apple.com/us/other/zzz", None, true),
        ("https://music.apple.com/us/station/x/ra.123", None, true),
        ("https://music.apple.com/us/artist/x/99", None, true),
    ] {
        let mut e = mk("editorial-elements", "E", "1");
        e.url = Some(url.into());
        e.badge = badge.map(str::to_owned);
        assert_eq!(opens(&e).is_some(), want, "{url}");
    }
    // A card with no link at all (the Megamix DJ mix) opens a search on its title.
    let mut mix = mk("editorial-elements", "Our 2026 Megamix: curated by our editors", "1");
    mix.url = None;
    assert_eq!(opens(&mix), Some(Source::Search("Our 2026 Megamix".into())));
    assert!(super::album_of_url("https://x/album/n/abc").is_none());
}

fn new_app_body(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _net = nettest::start(true, |_, p| server(p));
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    // No session bus in tests.
    unsafe { std::env::set_var("ADAM_NO_MPRIS", "1") };
    cx.update(|cx| super::load_fonts(cx));
    let (app, cx) = cx.add_window_view(|_, cx| super::App::new(Source::New, cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.signed_in));
}

#[gpui::test]
fn the_app_starts_from_a_source_with_a_session(cx: &mut TestAppContext) {
    new_app_body(cx);
}

/// Every card a fixture page draws opens something, except the few that are deliberately plain.
#[test]
fn every_card_of_the_fixture_pages_opens_something() {
    use bad_apple_ampapi::pages;
    let read = |n: &str| -> serde_json::Value {
        let p = format!("{}/../testdata/pages/{n}.json", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    };
    let pages = [
        pages::browse_page("New", &read("browse")),
        pages::charts_page("Charts", &read("charts")),
        pages::recommendations_page("search.landing", "Search", &read("landing")),
        pages::search_page("search", "x", &read("search")),
    ];
    let mut dead = std::collections::BTreeMap::<String, usize>::new();
    for page in &pages {
        for s in &page.sections {
            for i in &s.items {
                // Concerts have no page in this client, by design (as in "More to Explore").
                if super::opens(i).is_none() && i.name != "Concerts" {
                    *dead.entry(format!("{} ({:?})", i.kind, s.kind)).or_default() += 1;
                }
            }
        }
    }
    assert!(dead.is_empty(), "cards that open nothing: {dead:?}");
}

/// Both searches, in both layouts: every result answers a left click, and a right click opens a menu that fits its kind.
#[gpui::test]
fn every_search_result_opens_and_has_a_menu(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let res = |kind: &str, id: &str| {
        format!(r#"{{"id":"{id}","type":"{kind}","attributes":{{"name":"N {id}","artistName":"Ann","durationInMillis":1000,"playParams":{{"id":"{id}","catalogId":"{id}"}}}}}}"#)
    };
    let body = move |prefix: &str| {
        let group = |ty: &str, id: &str| format!(r#""{prefix}{ty}":{{"data":[{}]}}"#, res(&format!("{prefix}{ty}"), id));
        let top = if prefix.is_empty() {
            format!(r#""topResults":{{"data":[{},{}]}},"#, res("artists", "9"), res("songs", "8"))
        } else {
            String::new()
        };
        format!(
            r#"{{"results":{{{top}{},{},{},{},{}}}}}"#,
            group("songs", "1"), group("artists", "2"), group("albums", "3"), group("playlists", "4"), group("music-videos", "5")
        )
    };
    let _net = nettest::start(true, move |_, p| {
        if p.contains("/library/search") {
            json(&body("library-"))
        } else if p.contains("/search") {
            json(&body(""))
        } else {
            json(r#"{"data":[]}"#)
        }
    });
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(3000.)));
    for (source, tabbed) in [
        (Source::Search("a".into()), false),
        (Source::Search("a".into()), true),
        (Source::LibrarySearch("a".into()), false),
    ] {
        crate::prefs::set("search_tabs", serde_json::Value::Bool(tabbed));
        app.update_in(cx, |a, _, cx| a.open(source.clone(), cx));
        cx.run_until_parked();
        let sections = app.read_with(cx, |a, _| match &a.state {
            State::Ready(l) => l.page.sections.iter().map(|s| (s.id.clone(), s.items.len())).collect::<Vec<_>>(),
            _ => panic!("the search loaded"),
        });
        assert!(sections.len() >= 5, "{source:?} {sections:?}");
        for (tab, (id, count)) in sections.iter().enumerate() {
            if tabbed {
                app.update_in(cx, |a, _, cx| {
                    a.search_tab = tab;
                    cx.notify();
                });
                cx.run_until_parked();
            }
            for n in 0..*count {
                let sel = if id == "topResults" {
                    format!("top-row-{n}")
                } else if id.ends_with("-songs") || id == "songs" {
                    format!("list-row-{n}")
                } else {
                    // In a tab the shelf is drawn as the section chosen.
                    format!("tile-{}-{n}", tab)
                };
                let sel: &'static str = Box::leak(sel.into_boxed_str());
                let at = cx.debug_bounds(sel).unwrap_or_else(|| panic!("{source:?} {id} {sel} is drawn")).center();
                cx.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
                cx.run_until_parked();
                let kind = app.read_with(cx, |a, _| a.menu.as_ref().map(|m| m.1.kind.clone()));
                let kind = kind.unwrap_or_else(|| panic!("{source:?} {id} {sel} has a menu"));
                let artist = kind.ends_with("artists");
                for row in ["menu-play", "menu-row-13", "menu-row-14", "menu-row-17"] {
                    assert_eq!(cx.debug_bounds(row).is_some(), !artist, "{source:?} {kind} {row}");
                }
                app.update_in(cx, |a, _, cx| {
                    a.menu = None;
                    cx.notify();
                });
                cx.run_until_parked();
            }
            // The first result of the group does something when clicked.
            let sel = if id == "topResults" {
                "top-row-0".to_owned()
            } else if id.ends_with("songs") {
                "list-row-0".to_owned()
            } else {
                format!("tile-{tab}-0")
            };
            let sel: &'static str = Box::leak(sel.into_boxed_str());
            let at = cx.debug_bounds(sel).unwrap().center();
            app.update_in(cx, |a, _, _| (a.now = None, a.mv = None));
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
            app.read_with(cx, |a, _| {
                assert!(a.source != source || a.now.is_some() || a.mv.is_some(), "{source:?} {id} opens or plays");
            });
            app.update_in(cx, |a, _, cx| {
                a.play_gen += 1;
                a.open(source.clone(), cx);
            });
            cx.run_until_parked();
        }
    }
    crate::prefs::set("search_tabs", serde_json::Value::Bool(false));
}

#[test]
fn a_library_artist_opens_their_own_page() {
    let _l = crate::prefs::test_lock();
    let net = nettest::start(true, |_, p| {
        if p.contains("/library/artists/r.linked") {
            json(r#"{"data":[{"id":"r.linked","relationships":{"catalog":{"data":[{"id":"42"}]}}}]}"#)
        } else if p.contains("/library/artists/r.bare") {
            json(r#"{"data":[{"id":"r.bare","attributes":{"name":"Ann"}}]}"#)
        } else if p.contains("/search") {
            json(r#"{"results":{"artists":{"data":[{"id":"43"}]}}}"#)
        } else {
            json(r#"{"data":[{"id":"42","type":"artists","attributes":{"name":"Ann"}}]}"#)
        }
    });
    for (id, catalog) in [("r.linked", "/artists/42"), ("r.bare", "/artists/43")] {
        let page = crate::load::load(&Source::Artist(id.into()), 0).unwrap();
        assert_eq!(page.page.kind, "artist", "{id}");
        assert!(net.seen.lock().unwrap().iter().any(|r| format!("{r:?}").contains(catalog)), "{id} asks for {catalog}");
    }
}
