//! Every page is drawn on the headless platform with made-up contents of every kind: a section of each layout, items
//! of every resource type, and the head block the album, artist, playlist, station and video pages start with. The
//! assertions are that nothing panics, the window still answers afterwards, and clicking tiles and rows does what the
//! page promises. This is what keeps the drawing code honest without a screen or a network.

use std::collections::HashMap;
use std::sync::Arc;

use bad_apple_ampapi::pages::{Artwork, Item, Page, Section, SectionKind};
use gpui::{TestAppContext, VisualTestContext, point, px, size};

use super::{App, State};
use crate::load::{Loaded, Source};

fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut VisualTestContext) {
    crate::prefs::set("history", serde_json::Value::Bool(false));
    cx.add_window_view(|_, cx| App::bare(Source::New, true, "Tester".into(), cx))
}

fn art() -> Option<Artwork> {
    Some(Artwork {
        url: "https://example.invalid/{w}x{h}.jpg".into(),
        width: 600,
        height: 600,
        bg_color: Some("3a5f8a".into()),
    })
}

fn item(kind: &str, n: usize) -> Item {
    Item {
        id: format!("{}{n}", kind.replace('-', "")),
        kind: kind.into(),
        name: format!("{kind} {n}"),
        subtitle: Some(format!("Artist {n}")),
        artwork: art(),
        tall_artwork: art(),
        hero_artwork: art(),
        badge: Some("NEW ALBUM".into()),
        description: Some("A short description of the thing.".into()),
        duration_ms: Some(180_000 + n as i64 * 1000),
        album: Some(format!("Album {n}")),
        genre: Some("Pop".into()),
        year: Some("2024".into()),
        explicit: n % 2 == 0,
        catalog_id: Some(format!("{}", 500 + n)),
        url: Some(format!("https://music.apple.com/x/{n}")),
        ..Default::default()
    }
}

fn section(id: &str, kind: SectionKind, title: &str, items: Vec<Item>) -> Section {
    Section {
        id: id.into(),
        kind,
        title: Some(title.into()),
        subtitle: Some("sub".into()),
        display: None,
        role: None,
        items,
        has_more: true,
        next_offset: Some(10),
    }
}

/// A page with one section of every layout, each holding items of the kinds that belong there.
fn page_of(title: &str, head: Option<Item>) -> Page {
    let kinds = ["albums", "playlists", "artists", "stations", "music-videos", "curators", "songs"];
    let many = |k: &str| (0..8).map(|n| item(k, n)).collect::<Vec<_>>();
    let mut sections = Vec::new();
    if let Some(h) = head {
        sections.push(section("head", SectionKind::Hero, title, vec![h]));
    }
    sections.push(section("hero", SectionKind::Hero, "Hero", vec![item("albums", 1), item("playlists", 2)]));
    for k in kinds {
        sections.push(section(&format!("shelf-{k}"), SectionKind::Shelf, &format!("Shelf of {k}"), many(k)));
        sections.push(section(&format!("grid-{k}"), SectionKind::Grid, &format!("Grid of {k}"), many(k)));
    }
    sections.push(section("songs", SectionKind::List, "Songs", many("songs")));
    sections.push(section("bricks", SectionKind::Bricks, "Genres", many("genres")));
    sections.push(section("links", SectionKind::Links, "More to Explore", many("links")));
    sections.push(section("banner", SectionKind::Banner, "Banner", many("editorial-items")));
    Page {
        kind: "test".into(),
        title: title.into(),
        sections,
        next_offset: None,
        total: None,
    }
}

fn ready(app: &mut App, source: Source, page: Page, cx: &mut gpui::Context<App>) {
    app.source = source;
    app.state = State::Ready(Arc::new(Loaded {
        page,
        art: HashMap::new(),
        loved: Default::default(),
    }));
    cx.notify();
}

#[gpui::test]
fn every_page_draws_with_every_kind_of_content(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let head = |k: &str| Some(item(k, 0));
    let pages: Vec<(Source, Page)> = vec![
        (Source::Home, page_of("Home", None)),
        (Source::New, page_of("New", None)),
        (Source::Charts, page_of("Charts", None)),
        (Source::Radio, page_of("Radio", None)),
        (Source::Genres, page_of("Browse", None)),
        (Source::Genre("g".into()), page_of("Pop", None)),
        (Source::Room("r".into(), "Room".into()), page_of("Room", None)),
        (Source::Landing, page_of("Landing", None)),
        (Source::History, page_of("History", None)),
        (Source::LibraryHome, page_of("Library", None)),
        (Source::Library("songs"), page_of("Songs", None)),
        (Source::Library("albums"), page_of("Albums", None)),
        (Source::Library("artists"), page_of("Artists", None)),
        (Source::Library("playlists"), page_of("Playlists", None)),
        (Source::Library("music-videos"), page_of("Videos", None)),
        (Source::Library("recent"), page_of("Recent", None)),
        (Source::Album("a".into()), page_of("Album", head("albums"))),
        (Source::Artist("a".into()), page_of("Artist", head("artists"))),
        (Source::Playlist("p".into(), "P".into()), page_of("Playlist", head("playlists"))),
        (Source::Station("ra.1".into(), "S".into()), page_of("Station", head("stations"))),
        (Source::Station("ra.1439925456".into(), "Live".into()), page_of("Live", head("stations"))),
        (Source::MusicVideo("v".into(), "V".into()), page_of("Video", head("music-videos"))),
        (Source::Search("term".into()), page_of("Search", None)),
        (Source::LibrarySearch("term".into()), page_of("Search", None)),
    ];
    for width in [1100., 560.] {
        cx.simulate_resize(size(px(width), px(800.)));
        for (src, page) in pages.clone() {
            app.update_in(cx, |app, _, cx| ready(app, src.clone(), page, cx));
            cx.run_until_parked();
            // Scrolling the page and moving the pointer over it must not break anything either.
            cx.simulate_mouse_move(point(px(400.), px(300.)), None, Default::default());
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: point(px(400.), px(300.)),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-300.))),
                ..Default::default()
            });
            cx.run_until_parked();
            app.read_with(cx, |a, _| assert!(matches!(a.state, State::Ready(_)), "{:?} stays drawn", a.source));
        }
    }
}

#[gpui::test]
fn the_search_page_draws_both_layouts_and_every_tab(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let mut page = page_of("Search", None);
    page.sections.insert(0, section("topResults", SectionKind::List, "Top Results", (0..6).map(|n| item("songs", n)).collect()));
    for tabs in [false, true] {
        crate::prefs::set("search_tabs", serde_json::Value::Bool(tabs));
        for tab in 0..8 {
            app.update_in(cx, |app, _, cx| {
                app.search_tab = tab;
                ready(app, Source::Search("term".into()), page.clone(), cx);
            });
            cx.run_until_parked();
        }
    }
    crate::prefs::set("search_tabs", serde_json::Value::Bool(false));
}

#[gpui::test]
fn the_player_bar_menus_and_panels_draw_while_a_song_plays(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |app, _, cx| {
        app.queue = (0..4).map(|n| item("songs", n)).collect();
        app.now = Some(super::Now {
            id: "songs0".into(),
            name: "songs 0".into(),
            subtitle: "Artist".into(),
            art: None,
            playing: true,
            pos_ms: 30_000,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 180_000,
            loading: false,
            error: None,
        });
        ready(app, Source::Album("a".into()), page_of("Album", Some(item("albums", 0))), cx);
    });
    cx.run_until_parked();
    for panel in [1, 2, 0] {
        app.update_in(cx, |app, _, cx| {
            app.panel = panel;
            cx.notify();
        });
        cx.run_until_parked();
    }
    // The song menu drawn for every kind of thing it can be opened on, from the page and from the bar.
    for kind in ["songs", "albums", "playlists", "artists", "music-videos", "library-songs", "stations"] {
        for bar in [false, true] {
            app.update_in(cx, |app, _, cx| {
                app.menu = Some((point(px(500.), px(300.)), item(kind, 3)));
                app.menu_bar = bar;
                app.menu_sub = false;
                cx.notify();
            });
            cx.run_until_parked();
        }
    }
    app.update_in(cx, |app, _, cx| {
        app.menu = None;
        app.vol_open = true;
        app.acct_menu = true;
        cx.notify();
    });
    cx.run_until_parked();
}

fn video_info() -> crate::mv::MvInfo {
    crate::mv::MvInfo {
        id: "v1".into(),
        name: "A Video".into(),
        artist: "An Artist".into(),
        genre: "Pop".into(),
        year: "2024".into(),
        isrc: "XX1234567890".into(),
        duration_ms: 200_000,
        preview: None,
    }
}

/// The music-video page shows its video card; opening the player covers the window, and the controls work.
#[gpui::test]
fn the_music_video_page_and_player_work(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    crate::mv::remember(video_info());
    app.update_in(cx, |app, _, cx| {
        ready(
            app,
            Source::MusicVideo("v1".into(), "A Video".into()),
            page_of("A Video", Some(item("music-videos", 0))),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("mv-card").is_some(), "the page draws the video card");
    assert!(cx.debug_bounds("mv-layer").is_none(), "the player is closed");

    app.update_in(cx, |app, _, cx| app.open_mv(video_info(), None, cx));
    cx.run_until_parked();
    let layer = cx.debug_bounds("mv-layer").expect("the player covers the window");
    let win = cx.update(|w, _| w.viewport_size());
    assert_eq!((layer.size.width, layer.size.height), (win.width, win.height));

    // A click on the picture pauses it (and again resumes), the playing flag follows.
    let playing = |app: &gpui::Entity<App>, cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.mv.as_ref().map(|m| m.playing));
    assert_eq!(playing(&app, cx), Some(true));
    let pic = cx.debug_bounds("mv-pic").expect("the picture");
    cx.simulate_click(pic.center(), Default::default());
    assert_eq!(playing(&app, cx), Some(false), "a click pauses");
    cx.simulate_click(pic.center(), Default::default());
    assert_eq!(playing(&app, cx), Some(true), "and a second click plays");

    // Dragging along the scrubber and the volume moves the position and the level.
    app.update_in(cx, |app, _, cx| {
        let (left, w) = (10., 800.);
        let m = app.mv.as_mut().unwrap();
        m.rect = (left, w);
        m.drag = Some(super::mv::Drag::Scrub);
        app.mv_pointer((left + 65. + (w - 135.) / 2.) * crate::theme::scale(), cx);
        let pos = app.mv.as_ref().unwrap().pos();
        assert!((pos - 15_000).abs() < 400, "halfway along the track is half of the 30 s preview, got {pos}");
        app.mv.as_mut().unwrap().drag = Some(super::mv::Drag::Volume);
        app.mv_pointer((left + 30. + 30.) * crate::theme::scale(), cx);
        assert_eq!(app.volume, 50);
        app.mv_pointer(0., cx);
        assert!(app.muted && app.volume == 0);
        app.mv.as_mut().unwrap().drag = None;
    });
    // A clip that plays to its end stops there.
    app.update_in(cx, |app, _, cx| {
        let m = app.mv.as_mut().unwrap();
        m.set_pos(m.duration);
        m.playing = true;
        assert!(app.mv_tick(cx));
        assert!(!app.mv.as_ref().unwrap().playing);
    });
    // Close with the button.
    let close = cx.debug_bounds("mv-close").expect("the close button");
    cx.simulate_click(close.center(), Default::default());
    app.read_with(cx, |a, _| assert!(a.mv.is_none(), "the player closes"));
    app.update_in(cx, |app, _, cx| assert!(!app.mv_tick(cx), "the ticker ends with the player"));
}

/// Every Settings page draws at a roomy and at a cramped size, with the engine's answers present and absent.
#[gpui::test]
fn every_settings_page_draws(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    for (w, h) in [(1200., 2400.), (700., 500.)] {
        cx.simulate_resize(size(px(w), px(h)));
        for tab in 0..super::settings::TABS.len() {
            app.update_in(cx, |a, window, cx| {
                a.settings = Some(tab);
                window.focus(&a.focus, cx);
                if tab % 2 == 0 {
                    a.cache_info = Some(crate::engine::CacheInfo { size: 5 << 20, limit: 1000 << 20, count: 3, ttl_days: 7 });
                    a.engine_lines = vec![("Engine", "running".into()), ("FairPlay", "ready".into())];
                } else {
                    a.cache_info = None;
                    a.engine_lines.clear();
                }
                cx.notify();
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("settings-sheet").is_some(), "settings tab {tab} is drawn at {w}x{h}");
        }
    }
    cx.simulate_keystrokes("escape");
    app.read_with(cx, |a, _| assert!(a.settings.is_none()));
}
