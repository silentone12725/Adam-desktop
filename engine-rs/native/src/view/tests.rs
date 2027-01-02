//! Interface tests on GPUI's headless test platform: real key presses and clicks go through the window, and the
//! assertions read the app's state and the laid-out bounds of elements. No screen, no network, no engine.

use gpui::{Bounds, TestAppContext, VisualTestContext, point, px, size};

use super::App;
use crate::load::{Loaded, Source};
use std::sync::Arc;

fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut VisualTestContext) {
    cx.add_window_view(|_, cx| App::bare(Source::New, false, "Tester".into(), cx))
}

#[gpui::test]
fn escape_closes_settings(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |app, window, cx| {
        app.settings = Some(0);
        window.focus(&app.focus, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    app.read_with(cx, |app, _| {
        assert!(app.settings.is_none(), "Settings should close on Esc")
    });
}

#[gpui::test]
fn ctrl_comma_opens_settings(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.run_until_parked();
    app.update_in(cx, |app, window, cx| {
        app.focus_shell(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-,");
    app.read_with(cx, |app, _| {
        assert!(app.settings.is_some(), "Ctrl+, should open Settings")
    });
}

#[gpui::test]
fn the_account_popover_opens_and_closes(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |app, _, cx| {
        app.acct_menu = true;
        cx.notify();
    });
    cx.run_until_parked();
    // A click on the page behind the popover (its full-window layer) closes it.
    cx.simulate_click(point(px(300.), px(300.)), Default::default());
    app.read_with(cx, |app, _| assert!(!app.acct_menu));
}

#[gpui::test]
fn the_settings_sheet_fits_a_small_window(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(700.), px(500.)));
    app.update_in(cx, |app, _, cx| {
        app.settings = Some(0);
        cx.notify();
    });
    cx.run_until_parked();
    let window = Bounds::new(point(px(0.), px(0.)), size(px(700.), px(500.)));
    let sheet = cx.debug_bounds("settings-sheet").expect("the sheet is laid out");
    assert!(
        window.contains(&sheet.origin) && window.contains(&sheet.bottom_right()),
        "{sheet:?} leaves {window:?}"
    );
}

/// Live checks against Apple (they need a signed-in profile): what a click on a station or a library album opens must
/// have a first track to play.
#[gpui::test]
fn lyrics_panel_draws_every_moment_of_a_song(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let ttml = r#"<tt><body><div><p begin="8.0" end="12.0" ttm:agent="v1"><span begin="8.0" end="9.0">Hel</span><span begin="9.0" end="10.0">lo</span> <span begin="10.0" end="12.0">world</span> <span ttm:role="x-bg"><span begin="11.0" end="12.0">(yeah)</span></span></p><p begin="13.0" end="15.0" ttm:agent="v2"><span begin="13.0" end="15.0">Hi</span></p></div></body></tt>"#;
    app.update(cx, |app, cx| {
        app.lyrics = crate::load::parse_ttml(ttml);
        app.lyrics_state = 2;
        app.panel = 2;
        app.now = Some(super::Now {
            id: "1".into(),
            name: "n".into(),
            subtitle: String::new(),
            art: None,
            playing: false,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 20_000,
            loading: false,
            error: None,
        });
        cx.notify();
    });
    // Before the first line (the dots), in a word, in the background vocals, in the gap, on the second singer, at the end.
    for ms in [0, 5_000, 9_500, 11_500, 12_600, 14_000, 19_000] {
        app.update(cx, |app, cx| {
            if let Some(n) = app.now.as_mut() {
                n.pos_ms = ms;
            }
            cx.notify();
        });
        cx.run_until_parked();
    }
}

#[gpui::test]
fn scrolled_lyrics_stay_put_until_the_hold_ends(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1200.), px(700.)));
    app.update(cx, |app, cx| {
        app.lyrics = (0..60)
            .map(|i| crate::load::LyricLine { start: i * 1000, end: i * 1000 + 900, ..Default::default() })
            .collect();
        app.lyrics_state = 2;
        app.panel = 2;
        app.now = Some(super::Now {
            id: "1".into(),
            name: "n".into(),
            subtitle: String::new(),
            art: None,
            playing: false,
            pos_ms: 30_000,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 60_000,
            loading: false,
            error: None,
        });
        cx.notify();
    });
    cx.run_until_parked();
    let offset = |cx: &mut gpui::VisualTestContext| app.read_with(cx, |a, _| f32::from(a.lyric_scroll.offset().y));
    let redraw = |cx: &mut gpui::VisualTestContext| {
        app.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    };
    // The wheel over the panel, as a listener would: the list moves and is then left where it is.
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        redraw(cx);
    }
    let followed = offset(cx);
    let at = app.read_with(cx, |a, _| a.lyric_scroll.bounds().center());
    let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(120.)));
    cx.simulate_event(gpui::ScrollEvent { position: at, delta, ..Default::default() });
    cx.run_until_parked();
    let moved = offset(cx);
    assert!(moved > followed, "scrolled back: {followed} to {moved}");
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        redraw(cx);
    }
    assert_eq!(offset(cx), moved, "the listener's place is kept");
    app.update(cx, |a, _| {
        a.lyric_held = None;
        a.lyric_scroll.set_offset(point(px(0.), px(0.)));
    });
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        redraw(cx);
    }
    assert!(offset(cx) < 0., "then the song is followed again");
}

#[test]
fn the_album_comes_from_the_queued_song() {
    assert_eq!(super::album_name(Some("Alb"), "Ann"), "Alb");
    assert_eq!(super::album_name(None, "Ann — Old"), "Old");
    assert_eq!(super::album_name(Some(""), "Ann"), "");
}

#[test]
#[ignore]
fn stations_and_library_albums_have_a_first_track() {
    use crate::load::load;
    let home = load(&Source::Home, 30).unwrap();
    let items: Vec<_> = home.page.sections.iter().flat_map(|s| s.items.iter()).collect();
    let mut checked = 0;
    for kind in ["stations", "library-albums"] {
        let Some(item) = items.iter().find(|i| i.kind == kind) else {
            continue;
        };
        let target = super::opens(item).unwrap_or_else(|| panic!("{kind} {} opens nothing", item.name));
        let page = load(&target, 1).unwrap();
        let first = page
            .page
            .sections
            .iter()
            .find(|s| s.id == "tracks")
            .and_then(|s| s.items.first());
        let id = first.and_then(super::song_id);
        assert!(id.is_some(), "{kind} {}: no playable first track", item.name);
        checked += 1;
    }
    assert!(checked > 0, "the Home page had neither a station nor a library album");
}

#[test]
fn songs_filter_and_sort() {
    use bad_apple_ampapi::pages::Item;
    let mk = |name: &str, artist: &str, ms: i64| Item {
        name: name.into(),
        subtitle: Some(artist.into()),
        duration_ms: Some(ms),
        ..Default::default()
    };
    let items = vec![mk("Beta", "Zed", 300), mk("alpha", "Yan", 100), mk("Gamma", "Xi", 200)];
    let names = |v: Vec<&Item>| v.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
    use super::figma::songs_view;
    assert_eq!(names(songs_view(&items, "", (0, true))), ["alpha", "Beta", "Gamma"]);
    assert_eq!(names(songs_view(&items, "", (0, false))), ["Gamma", "Beta", "alpha"]);
    assert_eq!(names(songs_view(&items, "", (1, true))), ["Gamma", "alpha", "Beta"]);
    assert_eq!(names(songs_view(&items, "", (5, true))), ["alpha", "Gamma", "Beta"]);
    assert_eq!(names(songs_view(&items, "yan", (0, true))), ["alpha"]);
}

#[gpui::test]
fn every_page_has_a_skeleton(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let sources = [
        Source::Home,
        Source::New,
        Source::Charts,
        Source::Genres,
        Source::Landing,
        Source::Library("songs"),
        Source::Library("albums"),
        Source::Library("artists"),
        Source::Library("music-videos"),
        Source::Library("recent"),
        Source::Album("1".into()),
        Source::Artist("1".into()),
        Source::Playlist("p".into(), "x".into()),
        Source::LibraryHome,
        Source::History,
        Source::MusicVideo("1".into(), "x".into()),
    ];
    for s in sources {
        app.update(cx, |app, cx| {
            app.source = s;
            app.state = super::State::Loading;
            cx.notify();
        });
        cx.run_until_parked();
    }
    // The last one is the video page, which is shaped like the page it stands in for.
    assert!(cx.debug_bounds("sk-mv-card").is_some());
}

#[test]
fn the_playback_clock_never_steps_back_on_a_lagging_reading() {
    let mut n = super::Now {
        id: "1".into(),
        name: String::new(),
        subtitle: String::new(),
        art: None,
        playing: true,
        pos_ms: 10_000,
        seeking: None,
        pos_at: std::time::Instant::now() - std::time::Duration::from_millis(500),
        len_ms: 60_000,
        loading: false,
        error: None,
    };
    let before = n.live_pos();
    n.sync_to(10_250, true); // the engine reads 250 ms behind our clock
    assert!(n.live_pos() >= before, "{} < {before}", n.live_pos());
    n.sync_to(30_000, true); // a seek: adopted at once
    assert!((n.live_pos() - 30_000).abs() < 50);
}

#[test]
fn clock_text_formats_minutes_and_hours() {
    assert_eq!(super::figma::clock_text(31_000), "0:31");
    assert_eq!(super::figma::clock_text(265_900), "4:25");
    assert_eq!(super::figma::clock_text(3_723_000), "1:02:03");
}

#[gpui::test]
fn a_click_on_the_progress_bar_seeks(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update(cx, |app, cx| {
        app.now = Some(super::Now {
            id: "1".into(),
            name: "n".into(),
            subtitle: String::new(),
            art: None,
            playing: false,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 200_000,
            loading: false,
            error: None,
        });
        cx.notify();
    });
    cx.run_until_parked();
    let bar = cx.debug_bounds("transport-seek").expect("the bar is laid out");
    let mid = point(bar.origin.x + bar.size.width / 2., bar.origin.y + bar.size.height / 2.);
    cx.simulate_click(mid, Default::default());
    let pos = app.read_with(cx, |app, _| app.now.as_ref().unwrap().pos_ms);
    assert!((90_000..110_000).contains(&pos), "seeked to {pos} ms, bar {bar:?}");
}

fn playing_now(id: &str, pos_ms: i64, len_ms: i64, playing: bool) -> super::Now {
    super::Now {
        id: id.into(),
        name: "Song".into(),
        subtitle: "Artist — Album".into(),
        art: None,
        playing,
        pos_ms,
        seeking: None,
        pos_at: std::time::Instant::now(),
        len_ms,
        loading: false,
        error: None,
    }
}

#[gpui::test]
fn mpris_snapshot_reports_status_and_metadata(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update(cx, |app, _| {
        assert_eq!(app.mpris_snapshot().status, "Stopped");
        assert!(!app.mpris_snapshot().can_play);
        app.now = Some(playing_now("42", 1_000, 200_000, true));
        let s = app.mpris_snapshot();
        assert_eq!(
            (s.status, s.title.as_str(), s.artist.as_str(), s.album.as_str()),
            ("Playing", "Song", "Artist", "Album")
        );
        assert_eq!(s.length_us, 200_000_000);
        assert!(s.can_seek && s.can_play);
        assert_eq!(s.url.as_deref(), Some("https://music.apple.com/song/42"));
        app.now = Some(playing_now("42", 1_000, 200_000, false));
        assert_eq!(app.mpris_snapshot().status, "Paused");
        // Ran to the end with nothing after it.
        app.now = Some(playing_now("42", 199_900, 200_000, false));
        assert_eq!(app.mpris_snapshot().status, "Stopped");
        app.repeat = 2;
        app.shuffle = true;
        app.muted = true;
        let s = app.mpris_snapshot();
        assert_eq!((s.loop_status, s.shuffle, s.volume), ("Track", true, 0.));
    });
}

#[gpui::test]
fn mpris_commands_follow_the_spec(cx: &mut TestAppContext) {
    use crate::mpris::{Cmd, track_path};
    let (app, cx) = open(cx);
    app.update(cx, |app, cx| {
        app.now = Some(playing_now("42", 50_000, 200_000, false));
        // SetPosition: wrong track and out of range are ignored, a valid one is taken.
        app.on_mpris(Cmd::SetPosition(track_path("7"), 10_000_000), cx);
        assert_eq!(app.now.as_ref().unwrap().pos_ms, 50_000);
        app.on_mpris(Cmd::SetPosition(track_path("42"), 999_000_000), cx);
        assert_eq!(app.now.as_ref().unwrap().pos_ms, 50_000);
        app.on_mpris(Cmd::SetPosition(track_path("42"), -5), cx);
        assert_eq!(app.now.as_ref().unwrap().pos_ms, 50_000);
        app.on_mpris(Cmd::SetPosition(track_path("42"), 120_000_000), cx);
        assert_eq!(app.now.as_ref().unwrap().pos_ms, 120_000);
        // A relative seek before the start clamps to 0.
        app.on_mpris(Cmd::SeekBy(-900_000_000), cx);
        assert_eq!(app.now.as_ref().unwrap().pos_ms, 0);
        // Volume, shuffle and loop.
        app.on_mpris(Cmd::SetVolume(0.25), cx);
        assert_eq!((app.volume, app.muted), (25, false));
        app.on_mpris(Cmd::SetVolume(7.0), cx);
        assert_eq!(app.volume, 100);
        app.on_mpris(Cmd::SetVolume(0.0), cx);
        assert!(app.muted);
        app.on_mpris(Cmd::SetShuffle(true), cx);
        assert!(app.shuffle);
        for (m, n) in [("Playlist", 1), ("Track", 2), ("None", 0), ("junk", 0)] {
            app.on_mpris(Cmd::SetLoop(m.into()), cx);
            assert_eq!(app.repeat, n, "{m}");
        }
        // Commands with nothing playing are harmless.
        app.now = None;
        for c in [Cmd::Play, Cmd::Pause, Cmd::Next, Cmd::Previous, Cmd::SeekBy(5_000_000)] {
            app.on_mpris(c, cx);
        }
        assert!(app.now.is_none());
    });
}

#[test]
fn search_bricks_take_the_web_column_counts() {
    use super::figma::brick_columns;
    assert_eq!(brick_columns(900., false), (2., 10.));
    assert_eq!(brick_columns(1000., false), (3., 20.));
    assert_eq!(brick_columns(1260., false), (4., 20.));
    assert_eq!(brick_columns(1700., false), (5., 20.));
    // A side panel takes one column, never the last.
    assert_eq!(brick_columns(1300., true).0, 3.);
    assert_eq!(brick_columns(500., true).0, 1.);
}

#[test]
fn the_search_bar_never_overlaps_at_any_width() {
    use super::figma::{NARROW, search_bar_room};
    for signed_in in [true, false] {
        for w in (360..2200).step_by(10) {
            let w = w as f32;
            let side = w >= NARROW;
            let (pill, centred, toggle) = search_bar_room(w, side, signed_in);
            let bar = w - if side { 213. } else { 0. } - 52. - 28.;
            let toggle_w = if signed_in { 200. } else { 120. };
            assert!(pill >= 120. && pill <= 308., "{w}: pill {pill}");
            if centred {
                assert!((bar - pill) / 2. >= 88. + 16., "{w}: arrows touch the centred pill");
                assert!(toggle, "{w}");
            } else {
                // 14 px padding is already out of `bar`; arrows, gaps, pill and toggle fit in a row.
                let need = 88. + 16. + pill + if toggle { 16. + toggle_w } else { 0. };
                assert!(need <= bar.max(88. + 16. + 120.) + 0.5, "{w}: {need} > {bar}");
            }
        }
    }
}

#[gpui::test]
fn the_library_switcher_changes_what_is_searched(cx: &mut TestAppContext) {
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(Source::Landing, true, "Tester".into(), cx));
    app.update(cx, |app, cx| {
        app.query = "kesariya".into();
        cx.notify();
    });
    cx.run_until_parked();
    // "Your Library" searches the library for what is typed.
    let lib = cx
        .debug_bounds("scope-lib")
        .expect("the switcher is drawn when signed in");
    cx.simulate_click(
        point(lib.origin.x + lib.size.width / 2., lib.origin.y + lib.size.height / 2.),
        Default::default(),
    );
    let (scope, source) = app.read_with(cx, |a, _| (a.library_scope, a.source.clone()));
    assert!(scope);
    assert_eq!(source, Source::LibrarySearch("kesariya".into()));
    // "Apple Music" goes back to the catalogue. (The switcher is on the Landing page only while it is the source; open
    // it again, as the web keeps the toggle on the results page.)
    app.update(cx, |app, cx| {
        app.source = Source::Landing;
        cx.notify();
    });
    cx.run_until_parked();
    let cat = cx.debug_bounds("scope-cat").expect("the other half is drawn");
    cx.simulate_click(
        point(cat.origin.x + cat.size.width / 2., cat.origin.y + cat.size.height / 2.),
        Default::default(),
    );
    let (scope, source) = app.read_with(cx, |a, _| (a.library_scope, a.source.clone()));
    assert!(!scope);
    assert_eq!(source, Source::Search("kesariya".into()));
}

#[gpui::test]
fn the_library_switcher_is_hidden_when_signed_out(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, cx| App::bare(Source::Landing, false, "Tester".into(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("scope-lib").is_none());
}

#[gpui::test]
fn the_search_controls_follow_the_results_on_show(cx: &mut TestAppContext) {
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(Source::Landing, true, "Tester".into(), cx));
    app.update(cx, |app, cx| {
        // Reached by a link or back: the box and the switch take the page's term and scope.
        app.open(Source::LibrarySearch("arijit".into()), cx);
        assert_eq!((app.query.as_str(), app.library_scope), ("arijit", true));
        app.open(Source::Search("pop".into()), cx);
        assert_eq!((app.query.as_str(), app.library_scope), ("pop", false));
        // Typing: a space between two words survives the trimmed term.
        app.query = "pop mu".into();
        app.open(Source::Search("pop mu".into()), cx);
        app.query = "pop ".into();
        app.open(Source::Search("pop".into()), cx);
        assert_eq!(app.query, "pop ");
        app.back(cx);
        assert_eq!(app.query, "pop mu");
    });
}

#[test]
#[ignore = "asks Apple"]
fn apple_suggests_for_a_term() {
    let mut h = crate::load::suggest("ranj").expect("suggestions");
    h.art.extend(crate::load::suggest_art(&h.top));
    assert!(!h.terms.is_empty(), "no completions");
    assert!(!h.top.is_empty(), "no best matches");
    eprintln!(
        "ART {:?}",
        h.top
            .iter()
            .map(|i| i.artwork.as_ref().map(|a| a.url.clone()))
            .collect::<Vec<_>>()
    );
    assert!(h.art.len() >= 5, "only {} covers", h.art.len());
    eprintln!("{:?}", h.terms.iter().map(|t| &t.display).collect::<Vec<_>>());
    eprintln!(
        "{:?}",
        h.top
            .iter()
            .map(|t| (&t.kind, &t.name, &t.subtitle))
            .collect::<Vec<_>>()
    );
}

#[gpui::test]
fn the_dropdown_picks_with_keys_and_clicks(cx: &mut TestAppContext) {
    use bad_apple_ampapi::pages::{Item, SuggestedTerm};
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(Source::Landing, true, "Tester".into(), cx));
    let song = Item {
        id: "1".into(),
        kind: "artists".into(),
        name: "Ranjit".into(),
        ..Default::default()
    };
    app.update_in(cx, |app, window, cx| {
        app.query = "ran".into();
        app.hints = Some(std::sync::Arc::new(crate::load::Hints {
            terms: vec![
                SuggestedTerm {
                    term: "ranjit bawa".into(),
                    display: "ranjit bawa".into(),
                },
                SuggestedTerm {
                    term: "ranjha".into(),
                    display: "ranjha".into(),
                },
            ],
            top: vec![song],
            art: Default::default(),
        }));
        app.hints_open = true;
        window.focus(&app.focus, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("search-hints").is_some(),
        "the dropdown is drawn under the box"
    );
    cx.simulate_keystrokes("down down");
    assert_eq!(app.read_with(cx, |a, _| a.hint_sel), Some(1));
    cx.simulate_keystrokes("enter");
    let (q, src) = app.read_with(cx, |a, _| (a.query.clone(), a.source.clone()));
    assert_eq!(q, "ranjha");
    assert_eq!(src, Source::Search("ranjha".into()));
    assert!(!app.read_with(cx, |a, _| a.hints_open), "picking closes it");
    // A best match opens its own page.
    app.update(cx, |app, cx| app.pick_hint(2, cx));
    assert_eq!(app.read_with(cx, |a, _| a.source.clone()), Source::Artist("1".into()));
}

/// Every tile on New and Radio opens something, every "see all" resolves, and one tile of each kind loads.
#[test]
#[ignore = "asks Apple"]
fn new_and_radio_elements_open() {
    use crate::{load, view::opens};
    for src in [Source::New, Source::Radio] {
        let page = load::load(&src, 0).expect("page").page;
        let mut seen = std::collections::HashSet::new();
        for s in &page.sections {
            if s.has_more {
                let r = load::load(&Source::Room(s.id.clone(), String::new()), 0)
                    .unwrap_or_else(|e| panic!("see all {:?}: {e}", s.title));
                assert!(!r.page.sections.is_empty(), "empty room {:?}", s.title);
            }
            for i in &s.items {
                let t = opens(i).unwrap_or_else(|| panic!("{:?} {} opens nothing", i.kind, i.name));
                // live stations only show the station itself; everything else is loaded once per kind
                if seen.insert(i.kind.clone()) {
                    let l = load::load(&t, 0).unwrap_or_else(|e| panic!("{} {}: {e}", i.kind, i.name));
                    println!("{:?} {} -> {} sections", i.kind, i.name, l.page.sections.len());
                }
            }
        }
    }
}

#[gpui::test]
fn bar_menu_is_the_song_menu_without_play(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |app, _, cx| {
        app.now = Some(playing_now("1", 1000, 200_000, true));
        cx.notify();
    });
    cx.run_until_parked();
    let d = cx.debug_bounds("bar-dots").expect("the dots are laid out");
    cx.simulate_click(d.center(), Default::default());
    cx.run_until_parked();
    app.read_with(cx, |app, _| {
        assert!(app.menu.is_some() && app.menu_bar, "the dots open the bar menu");
    });
    assert!(cx.debug_bounds("menu-play").is_none(), "no Play in the bar menu");
    let any = ["menu-row-15", "menu-row-16", "menu-row-17", "menu-row-12", "menu-row-1"]
        .into_iter()
        .find_map(|n| cx.debug_bounds(n));
    let r = any.expect("the bar menu is drawn");
    let win = cx.update(|w, _| w.viewport_size());
    println!("row {r:?} window {win:?} dots {d:?}");
    assert!(
        r.origin.y >= px(0.) && r.bottom() <= win.height,
        "the menu is inside the window: {r:?}"
    );
    assert!(
        r.bottom() <= d.origin.y + px(10.),
        "it opens above the bar: {r:?} vs {d:?}"
    );
}

#[gpui::test]
fn menus_stay_inside_the_window(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.run_until_parked();
    let win = cx.update(|w, _| w.viewport_size());
    for y in [100., 900., 1060.] {
        app.update_in(cx, |app, _, cx| {
            let item = bad_apple_ampapi::pages::Item {
                id: "9".into(),
                kind: "songs".into(),
                name: "S".into(),
                ..Default::default()
            };
            app.menu = Some((point(px(400.), px(y)), item));
            app.menu_bar = false;
            app.menu_sub = true;
            cx.notify();
        });
        cx.run_until_parked();
        // Adding to a playlist is not built: it is not offered.
        assert!(cx.debug_bounds("menu-row-12").is_none() && cx.debug_bounds("menu-sub").is_none());
        for sel in ["menu-row-17"] {
            let b = cx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel} drawn at y={y}"));
            assert!(
                b.origin.y >= px(0.) && b.bottom() <= win.height,
                "{sel} off screen at y={y}: {b:?} in {win:?}"
            );
        }
    }
}

#[gpui::test]
fn settings_rows_work_or_are_disabled(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |app, window, cx| {
        app.settings = Some(2); // Appearance
        window.focus(&app.focus, cx);
        cx.notify();
    });
    cx.run_until_parked();
    // A live row changes the saved choice, and Hide Radio takes Radio out of the sidebar.
    let b = cx
        .debug_bounds("st-toggle-hide_radio")
        .expect("the live row is laid out");
    cx.simulate_click(b.center(), Default::default());
    assert!(crate::prefs::get_bool("hide_radio", false), "Hide Radio did not take");
    let b = cx.debug_bounds("st-toggle-hide_radio").unwrap();
    cx.simulate_click(b.center(), Default::default());
    assert!(
        !crate::prefs::get_bool("hide_radio", true),
        "Hide Radio did not turn off again"
    );
}

#[gpui::test]
fn the_player_reports_a_song_once_and_forgets_it_when_it_stops(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |app, _, _| {
        app.now = Some(playing_now("7", 5_000, 200_000, true));
        app.social_tick();
        assert_eq!(app.social.as_ref().map(|s| s.id.as_str()), Some("7"));
        assert!(!app.social.as_ref().unwrap().scrobbled);
        // Pausing is noted without a new report.
        app.now.as_mut().unwrap().playing = false;
        app.social_tick();
        assert!(!app.social.as_ref().unwrap().playing);
        // Nothing playing: the state is dropped.
        app.now = None;
        app.social_tick();
        assert!(app.social.is_none());
    });
}

#[test]
fn the_lossless_tooltip_names_the_tier_depth_and_rate_like_the_web_app() {
    use crate::engine::Quality;
    let q = |rate, bits| Quality {
        lossless: true,
        rate,
        bits,
        ..Quality::default()
    };
    let t = super::figma::quality_text;
    assert_eq!(t(&q(44_100, 16)), ("Lossless".into(), "44.1 kHz ALAC".into()));
    assert_eq!(t(&q(48_000, 24)), ("Lossless".into(), "24-bit 48 kHz ALAC".into()));
    assert_eq!(t(&q(96_000, 24)), ("Hi-Res Lossless".into(), "24-bit 96 kHz ALAC".into()));
    assert_eq!(t(&q(192_000, 24)), ("Hi-Res Lossless".into(), "24-bit 192 kHz ALAC".into()));
}

#[test]
fn playback_errors_never_show_engine_internals() {
    for e in [
        "engine /api/v1/radio/play: HTTP 502 the stream is down",
        "engine /api/v1/playback: HTTP 500 {\"error\":\"drm: key context failed\"}",
        "the audio device does not support this exact format",
        "sign in first",
    ] {
        let m = super::friendly(e);
        assert!(!m.contains("engine") && !m.contains("/api/") && !m.contains("HTTP") && !m.contains("drm"), "{m}");
    }
}

#[gpui::test]
fn the_downloads_panel_has_a_fixed_height_and_closes_with_escape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    // Empty or crowded, the panel is the same size.
    let mut heights = Vec::new();
    for n in [0, 3, 40] {
        app.update_in(cx, |app, window, cx| {
            app.dl.test_fill(n);
            app.dl.open = true;
            window.focus(&app.shell, cx);
            cx.notify();
        });
        cx.run_until_parked();
        heights.push(cx.debug_bounds("dl-card").expect("the panel is laid out").size.height);
    }
    assert!(heights.windows(2).all(|w| w[0] == w[1]), "{heights:?}");
    // The button sits left of the account circle, and Escape closes the panel.
    let b = cx.debug_bounds("dl-btn").expect("the button is laid out");
    assert!(b.right() < px(1000. - 14. - 32.) + px(1.), "{b:?}");
    cx.simulate_keystrokes("escape");
    app.read_with(cx, |app, _| assert!(!app.dl.open));
}

#[gpui::test]
fn the_download_settings_rows_change_the_saved_choices(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    for k in ["dl-embed-art", "dl-artwork-size", "retry-timeout"] {
        crate::prefs::remove(k);
    }
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1400.), px(1800.)));
    app.update_in(cx, |app, window, cx| {
        app.settings = Some(3);
        window.focus(&app.focus, cx);
        cx.notify();
    });
    cx.run_until_parked();
    // Every Downloads row is built (the sheet scrolls, so it is the handlers that are driven here).
    assert!(cx.debug_bounds("dl-toggle-dl-embed-art").is_some());
    app.update(cx, |app, cx| {
        app.dl_flip("dl-embed-art", cx);
        app.dl_step("dl-retry-after", false, cx);
    });
    assert!(!crate::prefs::get_bool("dl-embed-art", true));
    assert_eq!(crate::downloads::Settings::load().art_size, 1200);
    assert_eq!(crate::downloads::Settings::load().retry_secs, 15);
    app.update(cx, |app, cx| app.dl_flip("dl-embed-art", cx));
    assert!(crate::prefs::get_bool("dl-embed-art", false));
}

fn song(n: usize) -> bad_apple_ampapi::pages::Item {
    bad_apple_ampapi::pages::Item {
        id: format!("{}", 1000 + n),
        kind: "songs".into(),
        name: format!("Song {n}"),
        ..Default::default()
    }
}

fn click_on(cx: &mut VisualTestContext, sel: &'static str) {
    let b = cx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel} is laid out"));
    cx.simulate_click(b.center(), Default::default());
    cx.run_until_parked();
}

/// The player bar's shuffle, previous, next and repeat buttons, clicked for real.
#[gpui::test]
fn shuffle_repeat_and_skip_buttons_work(cx: &mut TestAppContext) {
    crate::prefs::set("history", serde_json::Value::Bool(false));
    let (app, cx) = open(cx);
    app.update_in(cx, |app, _, cx| {
        app.queue = (0..6).map(song).collect();
        app.queue_pos = 0;
        app.now = Some(super::Now {
            id: "1000".into(),
            name: "Song 0".into(),
            subtitle: String::new(),
            art: None,
            playing: true,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 200_000,
            loading: false,
            error: None,
        });
        cx.notify();
    });
    cx.run_until_parked();

    click_on(cx, "transport-shuffle");
    app.read_with(cx, |a, _| assert!(a.shuffle, "shuffle turns on"));
    let mut seen = vec![0usize];
    for _ in 0..5 {
        click_on(cx, "transport-next");
        app.read_with(cx, |a, _| {
            let last = *seen.last().unwrap();
            assert_ne!(a.queue_pos, last, "shuffle never repeats the song that was playing");
            seen.push(a.queue_pos);
        });
    }
    // All six heard once: with repeat off that is the end.
    let mut heard = seen.clone();
    heard.sort_unstable();
    assert_eq!(heard, [0, 1, 2, 3, 4, 5]);
    click_on(cx, "transport-next");
    app.read_with(cx, |a, _| assert_eq!(a.queue_pos, *seen.last().unwrap()));
    // Previous walks back through the songs just heard.
    app.update_in(cx, |a, _, _| a.now.as_mut().unwrap().pos_ms = 0);
    click_on(cx, "transport-prev");
    app.read_with(cx, |a, _| assert_eq!(a.queue_pos, seen[seen.len() - 2], "Previous goes back to the earlier song"));
    click_on(cx, "transport-shuffle");
    app.read_with(cx, |a, _| assert!(!a.shuffle, "shuffle turns off"));

    for want in [1u8, 2, 0] {
        click_on(cx, "transport-repeat");
        app.read_with(cx, |a, _| assert_eq!(a.repeat, want, "repeat cycles off, all, one"));
    }
    // Repeat-all wraps from the last song to the first; without it the last song is the end.
    app.update_in(cx, |a, _, _| {
        a.queue_pos = 5;
        a.repeat = 1;
    });
    click_on(cx, "transport-next");
    app.read_with(cx, |a, _| assert_eq!(a.queue_pos, 0));
    app.update_in(cx, |a, _, _| {
        a.queue_pos = 5;
        a.repeat = 0;
    });
    click_on(cx, "transport-next");
    app.read_with(cx, |a, _| assert_eq!(a.queue_pos, 5));
}

/// Create Station in the player bar opens and plays the station of the song that is playing.
#[gpui::test]
fn the_create_station_button_starts_a_station(cx: &mut TestAppContext) {
    crate::prefs::set("history", serde_json::Value::Bool(false));
    let (app, cx) = open(cx);
    app.update_in(cx, |app, _, cx| {
        app.queue = vec![song(7)];
        app.now = Some(super::Now {
            id: "1007".into(),
            name: "Song 7".into(),
            subtitle: String::new(),
            art: None,
            playing: true,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 200_000,
            loading: false,
            error: None,
        });
        cx.notify();
    });
    cx.run_until_parked();
    click_on(cx, "bar-station");
    app.read_with(cx, |a, _| {
        assert_eq!(a.source, Source::Station("ra.1007".into(), "Song 7 Station".into()));
    });
}

#[gpui::test]
fn the_library_switcher_stands_as_far_from_downloads_as_the_account_does(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, cx| App::bare(Source::Landing, true, "Tester".into(), cx));
    let mut seen = 0;
    for width in [700., 850., 1000., 1300., 1900.] {
        cx.simulate_resize(gpui::size(px(width), px(800.)));
        cx.run_until_parked();
        let Some(toggle) = cx.debug_bounds("scope-toggle") else { continue };
        let dl = cx.debug_bounds("dl-btn").expect("the button is laid out");
        let account = cx.debug_bounds("acct").expect("the circle is laid out");
        let (before, after) = (dl.left() - toggle.right(), account.left() - dl.right());
        assert!((before - after).abs() <= px(1.), "{width}: {before:?} {after:?}");
        seen += 1;
    }
    assert!(seen > 0);
}

#[gpui::test]
fn pages_run_up_behind_their_bar(cx: &mut TestAppContext) {
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(Source::Landing, true, "Tester".into(), cx));
    cx.run_until_parked();
    let page = cx.debug_bounds("fig-page").expect("the page is laid out");
    assert_eq!(page.top(), px(0.), "no strip above the page");
    // So does every other page: none has a band for its bar.
    app.update(cx, |app, cx| {
        app.source = Source::Home;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("fig-page").expect("the page is laid out").top(), px(0.));
}

#[gpui::test]
fn the_window_ground_lets_the_blur_through(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, cx| App::bare(Source::Home, true, "Tester".into(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("ground").is_some(), "the ground is laid out");
    for solid in [crate::theme::GROUND, crate::theme::RAISED, crate::theme::MENU_GLASS] {
        assert!(solid & 0xff < 0xc0, "{solid:08x} is see-through");
    }
}

#[test]
fn the_ground_is_solid_with_window_blur_off() {
    let _prefs = crate::prefs::test_lock();
    // Another test may have left a choice behind.
    crate::prefs::remove("window_blur");
    // The dark ground is a near-solid black that still lets a little of the blur through.
    assert!(crate::theme::ground().a < 0.9, "on unless turned off");
    crate::prefs::set("window_blur", false.into());
    assert_eq!(crate::theme::ground().a, 1.);
    crate::prefs::remove("window_blur");
}

#[gpui::test]
fn the_speaker_opens_then_mutes_and_a_click_elsewhere_closes(cx: &mut TestAppContext) {
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(Source::Home, true, "Tester".into(), cx));
    cx.run_until_parked();
    let speaker = cx.debug_bounds("bar-volume").expect("the speaker").center();
    let click = |cx: &mut gpui::VisualTestContext, at| {
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
    };
    let state = |cx: &mut gpui::VisualTestContext| app.read_with(cx, |a, _| (a.vol_open, a.muted));
    click(cx, speaker);
    assert_eq!(state(cx), (true, false), "the first click only opens");
    click(cx, speaker);
    assert_eq!(state(cx), (true, true), "the second mutes");
    click(cx, speaker);
    assert_eq!(state(cx), (true, false), "the third unmutes");
    click(cx, speaker);
    click(cx, gpui::point(gpui::px(5.), gpui::px(5.)));
    assert_eq!(state(cx), (false, true), "outside closes it and leaves the sound as it was");
    assert!(cx.debug_bounds("bar-volume-popover").is_none());
}

#[gpui::test]
fn pictures_arriving_after_a_page_is_left_still_reach_its_kept_copy(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, _| {
        let empty = || Arc::new(Loaded { page: Arc::new(bad_apple_ampapi::pages::stack_page("home", "Home", Vec::new())), art: Default::default(), loved: Default::default() });
        let first = empty();
        a.keep(&Source::Home, &first);
        // A later batch is of the same page: it shares the list and brings more pictures.
        let mut more = (*first).clone();
        more.art.insert("u".into(), "f".into());
        let more = Arc::new(more);
        a.rekeep(&Source::Home, &more);
        a.rekeep(&Source::New, &more);
        assert_eq!(a.pages.len(), 1, "a page that is not kept is not added");
        assert!(a.pages[0].2.art.contains_key("u"));
    });
}

#[gpui::test]
fn apples_question_is_put_up_with_its_buttons_and_a_press_takes_it_down(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let asking = std::thread::spawn(|| {
        bad_apple_drm::notice::ask(
            "More than one device is trying to play music.\nPlaying here stops the other one.\nCancel\nPlay Here",
            std::time::Duration::from_secs(30),
        )
    });
    while bad_apple_drm::notice::pending().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The app finds it by itself, whatever page is up.
    cx.executor().advance_clock(std::time::Duration::from_millis(600));
    cx.run_until_parked();
    assert!(cx.debug_bounds("notice-button-0").is_some());
    let second = cx.debug_bounds("notice-button-1").expect("both buttons");
    cx.simulate_click(second.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(app.update(cx, |a, _| a.notice.is_none()));
    assert_eq!(asking.join().unwrap(), Some(1), "Apple's library gets the button pressed");
}

#[gpui::test]
fn apples_question_takes_return_and_escape_as_a_mac_alert_does(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, window, cx| {
        window.focus(&a.shell, cx);
        cx.notify();
    });
    for (key, pressed) in [("enter", 1), ("escape", 0)] {
        app.update(cx, |a, cx| {
            a.notice = Some(bad_apple_drm::notice::Notice {
                id: 0,
                title: "Title".into(),
                message: String::new(),
                buttons: vec!["Cancel".into(), "Play Here".into()],
            });
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(key);
        assert!(app.update(cx, |a, _| a.notice.is_none()), "{key} presses button {pressed}");
    }
}
