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

pub(super) fn open(cx: &mut TestAppContext) -> (gpui::Entity<App>, &mut VisualTestContext) {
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

pub(super) fn item(kind: &str, n: usize) -> Item {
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

pub(super) fn section(id: &str, kind: SectionKind, title: &str, items: Vec<Item>) -> Section {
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
pub(super) fn page_of(title: &str, head: Option<Item>) -> Page {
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

pub(super) fn ready(app: &mut App, source: Source, page: Page, cx: &mut gpui::Context<App>) {
    app.source = source;
    app.state = State::Ready(Arc::new(Loaded {
        page: page.into(),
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
            cx.simulate_event(gpui::ScrollEvent {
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

pub(super) fn video_info() -> crate::mv::MvInfo {
    crate::mv::MvInfo {
        id: "v1".into(),
        name: "A Video".into(),
        artist: "An Artist".into(),
        genre: "Pop".into(),
        year: "2024".into(),
        isrc: "XX1234567890".into(),
        duration_ms: 200_000,
    }
}

/// A title and artist long enough to wrap push the lines below down instead of drawing over each other.
#[gpui::test]
fn a_long_music_video_title_does_not_overlap_the_artist(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let mut info = video_info();
    info.name = "Kesariya (From \"Brahmastra\") ".repeat(6);
    info.artist = "Pritam, Arijit Singh & Amitabh Bhattacharya, ".repeat(5);
    crate::mv::remember(info);
    app.update_in(cx, |app, _, cx| {
        ready(
            app,
            Source::MusicVideo("v1".into(), "A Video".into()),
            page_of("A Video", Some(item("music-videos", 0))),
            cx,
        );
    });
    cx.run_until_parked();
    let title = cx.debug_bounds("mv-title").expect("the title is drawn");
    let artist = cx.debug_bounds("mv-artist").expect("the artist is drawn");
    assert!(title.size.height > crate::theme::px(34.), "the title wraps: {title:?}");
    assert!(artist.top() >= title.bottom(), "{title:?} {artist:?}");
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
    let card = cx.debug_bounds("mv-card").expect("the page draws the video card");
    assert!(cx.debug_bounds("mv-card-play").is_none(), "no play button until the pointer is on the picture");
    cx.simulate_mouse_move(card.center(), None, gpui::Modifiers::default());
    cx.run_until_parked();
    let disc = cx.debug_bounds("mv-card-play").expect("the card has a play button under the pointer");
    let off = (disc.center().x - card.center().x).abs().max((disc.center().y - card.center().y).abs());
    assert!(off < px(1.5), "the play button sits in the middle of the picture: {disc:?} in {card:?}");
    assert!(cx.debug_bounds("mv-layer").is_none(), "the player is closed");

    // Without a video engine (as in tests) the player closes at once: there is no preview clip to play instead.
    app.update_in(cx, |app, _, cx| app.open_mv(video_info(), cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.mv.is_none(), "no video to play: the player closes"));
    // A player the engine is about to start covers the window.
    app.update_in(cx, |app, _, cx| {
        app.mv = Some(super::mv::tests::waiting(video_info(), 200_000, true));
        cx.notify();
    });
    cx.run_until_parked();
    let layer = cx.debug_bounds("mv-layer").expect("the player covers the window");
    let win = cx.update(|w, _| w.viewport_size());
    assert_eq!((layer.size.width, layer.size.height), (win.width, win.height));

    // Dragging along the scrubber and the volume moves the position and the level.
    app.update_in(cx, |app, _, cx| {
        let (left, w) = (10., 800.);
        let m = app.mv.as_mut().unwrap();
        m.rect = (left, w);
        m.drag = Some(super::mv::Drag::Scrub);
        app.mv_pointer((left + 65. + (w - 135.) / 2.) * crate::theme::scale(), cx);
        let pos = app.mv.as_ref().unwrap().pos();
        assert!((pos - 100_000).abs() < 400, "halfway along the track is half of the video, got {pos}");
        app.mv.as_mut().unwrap().drag = Some(super::mv::Drag::Volume);
        app.mv_pointer((left + 30. + 30.) * crate::theme::scale(), cx);
        assert_eq!(app.volume, 50);
        app.mv_pointer(0., cx);
        assert!(app.muted && app.volume == 0);
        app.mv.as_mut().unwrap().drag = None;
    });
    // A click on the scrubber seeks; it must not also reach the picture, where a click pauses the video.
    app.update_in(cx, |app, _, cx| {
        let m = app.mv.as_mut().unwrap();
        m.full = true;
        m.playing = true;
        cx.notify();
    });
    cx.run_until_parked();
    let scrub = cx.debug_bounds("mv-scrub").expect("the scrubber");
    cx.simulate_click(scrub.center(), Default::default());
    app.read_with(cx, |a, _| assert!(a.mv.as_ref().unwrap().playing, "a click on the scrubber keeps it playing"));
    app.update_in(cx, |app, _, _| app.mv.as_mut().unwrap().full = false);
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

pub(super) fn playing_now(n: usize) -> super::Now {
    super::Now {
        id: format!("songs{n}"),
        name: format!("songs {n}"),
        subtitle: "Artist".into(),
        art: None,
        playing: true,
        pos_ms: 60_000,
        seeking: None,
        pos_at: std::time::Instant::now(),
        len_ms: 200_000,
        loading: false,
        error: None,
    }
}

#[gpui::test]
fn an_albums_shuffle_button_plays_it_shuffled(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    for (button, shuffled) in [("album-play", false), ("album-shuffle", true)] {
        app.update_in(cx, |a, _, cx| {
            let songs: Vec<Item> = (0..5).map(|n| item("songs", n)).collect();
            let mut page = page_of("Album", None);
            page.sections = vec![
                section("head", SectionKind::Hero, "Album", vec![item("albums", 0)]),
                section("tracks", SectionKind::List, "Tracks", songs),
            ];
            a.shuffle = false;
            ready(a, Source::Album("albums0".into()), page, cx);
        });
        cx.run_until_parked();
        let at = cx.debug_bounds(button).expect("the button").center();
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert_eq!(a.shuffle, shuffled, "{button}");
            if shuffled {
                assert_eq!(a.queue.len(), 5, "the album's songs are the queue");
            }
        });
    }
}

#[gpui::test]
fn play_next_and_play_last_put_songs_in_the_right_place(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.queue = (0..3).map(|n| item("songs", n)).collect();
        a.queue_pos = 1;
        a.now = Some(playing_now(1));
        a.enqueue(&item("songs", 8), true, cx);
        a.enqueue(&item("songs", 9), false, cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        let ids: Vec<_> = a.queue.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(ids, ["songs 0", "songs 1", "songs 8", "songs 2", "songs 9"], "Next goes behind the playing song, Last at the end");
        assert!(a.toast.is_some(), "the user is told");
    });
    // Nothing to add: a kind with no page to open.
    app.update_in(cx, |a, _, cx| {
        a.toast = None;
        a.enqueue(&item("links", 1), false, cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.toast.is_some()));
    // With nothing playing the song starts a queue of its own.
    app.update_in(cx, |a, _, cx| {
        a.now = None;
        a.queue.clear();
        a.enqueue(&item("songs", 5), false, cx);
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| {
        assert_eq!(a.queue.len(), 1);
        assert_eq!(a.now.as_ref().map(|n| n.name.as_str()), Some("songs 5"));
    });
}

#[gpui::test]
fn pause_resume_mute_volume_and_toasts_behave(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(0));
        a.toggle_play(cx);
        assert!(!a.now.as_ref().unwrap().playing, "paused");
        a.toggle_play(cx);
        assert!(a.now.as_ref().unwrap().playing, "playing again");
        // A song still opening ignores the button.
        a.now.as_mut().unwrap().loading = true;
        a.toggle_play(cx);
        assert!(a.now.as_ref().unwrap().playing);
        a.now = None;
        a.toggle_play(cx);

        a.volume = 70;
        a.toggle_mute(cx);
        assert!(a.muted);
        a.toggle_mute(cx);
        assert!(!a.muted && a.volume == 70);

        a.show_toast("hello".into(), cx);
        assert_eq!(a.toast.as_deref(), Some("hello"));
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.toast.is_none(), "a toast goes away by itself"));
}

#[gpui::test]
fn a_song_that_ends_repeats_or_moves_on(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.queue = (0..3).map(|n| item("songs", n)).collect();
        a.queue_pos = 0;
        a.now = Some(playing_now(0));
        a.repeat = 2;
        a.on_ended(cx);
        assert_eq!(a.queue_pos, 0, "repeat-one plays it again");
        a.repeat = 0;
        a.on_ended(cx);
        assert_eq!(a.queue_pos, 1, "otherwise the next one");
        // The next song is opening (a seek waits until it plays), then it plays.
        assert!(a.now.as_ref().unwrap().loading);
        a.seek_to(5, cx);
        a.now = Some(playing_now(1));
        a.seek_to(90_000, cx);
        assert_eq!(a.now.as_ref().unwrap().pos_ms, 90_000, "a seek moves the clock at once");
        // Nothing playing: a seek does nothing.
        a.now = None;
        a.seek_to(5, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_desktop_media_keys_drive_the_app(cx: &mut TestAppContext) {
    use crate::mpris::Cmd;
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.queue = (0..4).map(|n| item("songs", n)).collect();
        a.queue_pos = 1;
        a.now = Some(playing_now(1));
        a.on_mpris(Cmd::Pause, cx);
        assert!(!a.now.as_ref().unwrap().playing);
        a.on_mpris(Cmd::Play, cx);
        assert!(a.now.as_ref().unwrap().playing);
        a.on_mpris(Cmd::Next, cx);
        assert_eq!(a.queue_pos, 2);
        a.now = Some(playing_now(2));
        a.now.as_mut().unwrap().pos_ms = 100;
        a.on_mpris(Cmd::Previous, cx);
        assert_eq!(a.queue_pos, 1);
        a.on_mpris(Cmd::SetShuffle(true), cx);
        assert!(a.shuffle);
        a.on_mpris(Cmd::SetLoop("Playlist".into()), cx);
        assert_eq!(a.repeat, 1);
        a.on_mpris(Cmd::SetLoop("Track".into()), cx);
        assert_eq!(a.repeat, 2);
        a.on_mpris(Cmd::SetLoop("None".into()), cx);
        assert_eq!(a.repeat, 0);
        a.on_mpris(Cmd::Stop, cx);
        a.publish_mpris();
        let s = a.mpris_snapshot();
        assert!(s.shuffle);
    });
    cx.run_until_parked();
}

/// The web-player layout (`--classic`) draws every page, the search bar, the sidebar and the player bar too.
#[gpui::test]
fn the_classic_layout_draws_every_page_and_the_player_bar(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.redesign = false;
        cx.notify();
    });
    let head = |k: &str| Some(item(k, 0));
    let pages: Vec<(Source, Page)> = vec![
        (Source::Home, page_of("Home", None)),
        (Source::Landing, page_of("Landing", None)),
        (Source::Genres, page_of("Browse", None)),
        (Source::Library("songs"), page_of("Songs", None)),
        (Source::Library("albums"), page_of("Albums", None)),
        (Source::Album("a".into()), page_of("Album", head("albums"))),
        (Source::Artist("a".into()), page_of("Artist", head("artists"))),
        (Source::Playlist("p".into(), "P".into()), page_of("Playlist", head("playlists"))),
        (Source::Station("ra.1".into(), "S".into()), page_of("Station", head("stations"))),
        (Source::MusicVideo("v".into(), "V".into()), page_of("Video", head("music-videos"))),
        (Source::Search("term".into()), page_of("Search", None)),
        (Source::LibrarySearch("term".into()), page_of("Search", None)),
        (Source::New, page_of("", None)),
        (Source::Radio, Page { kind: "t".into(), title: "Radio".into(), sections: vec![], next_offset: None, total: None }),
    ];
    for width in [1100., 560.] {
        cx.simulate_resize(size(px(width), px(800.)));
        for (src, page) in pages.clone() {
            app.update_in(cx, |app, _, cx| ready(app, src.clone(), page, cx));
            cx.run_until_parked();
            cx.simulate_mouse_move(point(px(400.), px(300.)), None, Default::default());
            cx.simulate_event(gpui::ScrollEvent {
                position: point(px(400.), px(300.)),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-300.))),
                ..Default::default()
            });
            cx.run_until_parked();
        }
    }
    // A loading and a failed page.
    app.update_in(cx, |a, _, cx| {
        a.state = State::Loading;
        cx.notify();
    });
    cx.run_until_parked();
    app.update_in(cx, |a, _, cx| {
        a.state = State::Failed("no".into());
        cx.notify();
    });
    cx.run_until_parked();
    // The search bar with hints and recent searches, the player bar with every panel and menu.
    app.update_in(cx, |a, _, cx| {
        a.hints_open = true;
        a.queue = (0..4).map(|n| item("songs", n)).collect();
        a.now = Some(playing_now(0));
        a.lyrics = vec![crate::load::LyricLine { start: 0, end: 5000, words: vec![vec![crate::load::Syllable { start: 0, end: 5000, text: "hi".into() }]], ..Default::default() }];
        ready(a, Source::Landing, page_of("Landing", None), cx);
    });
    cx.run_until_parked();
    for panel in [1, 2, 0] {
        for vol in [false, true] {
            app.update_in(cx, |a, _, cx| {
                a.panel = panel;
                a.vol_open = vol;
                a.acct_menu = vol;
                a.shuffle = vol;
                a.repeat = if vol { 2 } else { 1 };
                cx.notify();
            });
            cx.run_until_parked();
        }
    }
    for kind in ["songs", "albums", "playlists", "library-songs"] {
        app.update_in(cx, |a, _, cx| {
            a.menu = Some((point(px(500.), px(300.)), item(kind, 3)));
            cx.notify();
        });
        cx.run_until_parked();
    }
    app.update_in(cx, |a, _, cx| {
        a.menu = None;
        a.now.as_mut().unwrap().error = Some("broken".into());
        a.now.as_mut().unwrap().loading = true;
        cx.notify();
    });
    cx.run_until_parked();
}

/// The player bar floats over the page: pausing there must not click the station card that happens to be under it.
#[gpui::test]
fn pausing_on_the_player_bar_does_not_open_what_is_under_it(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    for (w, h) in [(1920., 1080.), (1200., 800.), (900., 640.)] {
        cx.simulate_resize(size(px(w), px(h)));
        for scrolled in [0., 150., 300., 450.] {
            app.update_in(cx, |app, _, cx| {
                let stations = (0..8).map(|n| item("stations", n)).collect::<Vec<_>>();
                let page = Page {
                    kind: "radio".into(),
                    title: "Radio".into(),
                    sections: (0..6)
                        .map(|n| section(&format!("s{n}"), SectionKind::Shelf, "Stations", stations.clone()))
                        .collect(),
                    next_offset: None,
                    total: None,
                };
                ready(app, Source::Radio, page, cx);
                let mut now = playing_now(0);
                now.playing = true;
                now.loading = false;
                app.now = Some(now);
                app.page_scroll.set_offset(point(px(0.), px(-scrolled)));
            });
            cx.run_until_parked();
            let play = cx.debug_bounds("transport-play").expect("the play button");
            cx.simulate_click(play.center(), Default::default());
            cx.run_until_parked();
            app.read_with(cx, |a, _| {
                assert_eq!(a.source, Source::Radio, "{w}x{h} scrolled {scrolled}: a page opened");
                assert!(!a.now.as_ref().expect("still there").playing, "{w}x{h}: it paused");
            });
        }
    }
}

/// A card's play button plays and nothing else: the card must not open on the next click, be it the pause button or
/// another card.
#[gpui::test]
fn a_cards_play_button_does_not_leave_the_card_to_open_later(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    let albums = [("transport-play", None), ("tile-0-0", Some("albums1")), ("tile-0-2", Some("albums2"))];
    for (then, opens) in albums {
        app.update_in(cx, |a, _, cx| {
            a.trail.clear();
            let mut song = item("songs", 0);
            song.play = Some(Default::default());
            let cards = vec![item("albums", 1), song, item("albums", 2)];
            let mut page = page_of("Home", None);
            page.sections = vec![section("s", SectionKind::Shelf, "Recently Played", cards)];
            ready(a, Source::Home, page, cx);
        });
        cx.run_until_parked();
        let card = cx.debug_bounds("tile-0-1").expect("the song's card");
        // The play button sits 10 px in from the bottom left of the square cover.
        let button = point(card.origin.x + px(25.), card.origin.y + card.size.width - px(25.));
        cx.simulate_mouse_move(button, None, Default::default());
        cx.run_until_parked();
        cx.simulate_click(button, Default::default());
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert_eq!(a.now.as_ref().map(|n| n.id.as_str()), Some("songs0"), "the button played the song");
            assert_eq!(a.source, Source::Home, "and opened nothing");
        });
        let next = cx.debug_bounds(then).expect("what is clicked next").center();
        cx.simulate_mouse_move(next, None, Default::default());
        cx.run_until_parked();
        cx.simulate_click(next, Default::default());
        cx.run_until_parked();
        app.read_with(cx, |a, _| match opens {
            None => assert_eq!(a.source, Source::Home, "{then}: a page opened"),
            Some(id) => {
                assert_eq!(a.source, Source::Album(id.into()), "{then}: the album clicked");
                assert_eq!(a.trail, [Source::Home], "{then}: Back goes straight home");
            }
        });
    }
}

#[gpui::test]
fn a_swipe_moves_a_row_with_the_fingers_and_a_mostly_vertical_one_leaves_it(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let max = 900.;
    app.update(cx, |app, cx| {
        assert!(app.swipe_row("r", -30., -4., max, cx), "a sideways gesture is the row's");
        assert!(app.swipe_row("r", -10., -12., max, cx), "and stays the row's when it drifts");
        assert_eq!(app.rows.get("r").copied(), Some(-40.), "it follows the fingers exactly");
        assert!(!app.swipe_row("q", -3., -30., max, cx), "a vertical gesture scrolls the page");
        assert!(!app.swipe_row("q", -30., -3., max, cx), "even when it drifts sideways later");
        assert_eq!(app.rows.get("q"), None);
        // A swipe that begins with a tremor the other way is still the row's.
        app.swipe_row("s", 0., -0.6, max, cx);
        assert!(app.swipe_row("s", -12., -1., max, cx), "settled by where the fingers go, not their first twitch");
        assert_eq!(app.rows.get("s").copied(), Some(-12.));
    });
}

#[gpui::test]
fn sections_far_from_the_window_are_left_out_until_scrolled_to(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(700.)));
    app.update(cx, |a, cx| ready(a, Source::Home, page_of("Home", None), cx));
    cx.run_until_parked();
    let redraw = |cx: &mut gpui::VisualTestContext| {
        app.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    };
    redraw(cx);
    // The song list is near the end of the page: not built while the top is on screen.
    assert!(cx.debug_bounds("list-row-0").is_none());
    let height = app.read_with(cx, |a, _| a.page_scroll.max_offset().y);
    let mut found = false;
    let mut y = gpui::px(0.);
    while y > -height && !found {
        y -= gpui::px(300.);
        app.update(cx, |a, _| a.page_scroll.set_offset(gpui::point(gpui::px(0.), y)));
        redraw(cx);
        found = cx.debug_bounds("list-row-0").is_some();
    }
    assert!(found, "it is built once scrolled to");
    // And leaving the gaps in place keeps the page as long as it was.
    let now = app.read_with(cx, |a, _| a.page_scroll.max_offset().y);
    assert!((f32::from(now) - f32::from(height)).abs() < 1., "{now:?} against {height:?}");
}

#[gpui::test]
fn another_page_opens_at_its_top_and_a_sideways_swipe_does_not_scroll_down(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(700.)));
    app.update(cx, |a, cx| ready(a, Source::Home, page_of("Home", None), cx));
    cx.run_until_parked();
    let at = gpui::point(gpui::px(600.), gpui::px(200.));
    let offset = |cx: &mut gpui::VisualTestContext| app.read_with(cx, |a, _| f32::from(a.page_scroll.offset().y));
    for _ in 0..6 {
        let delta = gpui::ScrollDelta::Pixels(gpui::point(gpui::px(-90.), gpui::px(0.)));
        cx.simulate_event(gpui::ScrollEvent { position: at, delta, ..Default::default() });
        cx.run_until_parked();
    }
    assert_eq!(offset(cx), 0., "sideways is not down");
    app.update(cx, |a, _| a.page_scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-900.))));
    app.update(cx, |a, cx| a.open(Source::New, cx));
    assert_eq!(offset(cx), 0., "a new page starts at the top");
    app.update(cx, |a, _| a.page_scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-900.))));
    app.update(cx, |a, cx| a.back(cx));
    assert_eq!(offset(cx), 0., "and so does going back");
}

/// The tray's playback entries do what the player bar's buttons do.
#[gpui::test]
fn the_trays_playback_entries_drive_the_player(cx: &mut TestAppContext) {
    use crate::tray::TrayCmd;
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.queue = (0..3).map(|n| item("songs", n)).collect();
        a.queue_pos = 1;
        a.now = Some(playing_now(1));
        a.on_tray(TrayCmd::PlayPause, cx);
        assert!(!a.now.as_ref().unwrap().playing, "pauses");
        a.on_tray(TrayCmd::PlayPause, cx);
        assert!(a.now.as_ref().unwrap().playing, "and plays again");
        a.on_tray(TrayCmd::Next, cx);
        assert_eq!(a.queue_pos, 2, "the next song");
    });
    cx.run_until_parked();
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(2));
        a.on_tray(TrayCmd::Previous, cx);
        assert_eq!(a.queue_pos, 2, "a minute in, Previous starts the song again");
        assert_eq!(a.now.as_ref().unwrap().seeking.map(|s| s.0), Some(0));
        a.now = Some(super::Now { pos_ms: 1_000, ..playing_now(2) });
        a.on_tray(TrayCmd::Previous, cx);
        assert_eq!(a.queue_pos, 1, "at the start of a song, Previous goes back one");
    });
}

#[gpui::test]
fn a_long_toast_wraps_inside_the_window(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(700.), px(600.)));
    let mut drawn = |text: &str| {
        app.update_in(cx, |a, _, cx| a.show_toast(text.into(), cx));
        cx.run_until_parked();
        cx.debug_bounds("toast").unwrap()
    };
    let short = drawn("Saved");
    let long = drawn(&"Apple did not accept that, and said why at some length. ".repeat(4));
    assert!(long.left() >= px(0.) && long.right() <= px(700.), "inside the window: {long:?}");
    assert!(long.size.height > short.size.height * 1.5, "more than one line: {long:?}");
    for t in [short, long] {
        assert!(t.right() > px(660.) && t.bottom() > px(450.) && t.bottom() < px(540.), "bottom right: {t:?}");
    }
}

#[gpui::test]
fn a_long_songs_list_builds_only_the_rows_near_the_window(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let songs: Vec<Item> = (0..1500).map(|n| item("library-songs", n)).collect();
    app.update_in(cx, |a, _, cx| {
        let mut page = page_of("Songs", None);
        page.sections = vec![section("library.songs", SectionKind::List, "Songs", songs)];
        ready(a, Source::Library("songs"), page, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("song-0").is_some() && cx.debug_bounds("song-200").is_none(), "only the top is built");
    app.update_in(cx, |a, _, cx| {
        a.page_scroll.set_offset(point(px(0.), px(-58. * 700.)));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("song-700").is_some() && cx.debug_bounds("song-0").is_none(), "scrolled rows are built");
}

/// Real two-finger events over a card, as the compositor sends them: the row moves, the page does not.
#[gpui::test]
fn two_fingers_over_a_shelf_scroll_it_sideways(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1000.), px(700.)));
    app.update_in(cx, |a, _, cx| {
        let cards: Vec<Item> = (0..20).map(|n| item("albums", n)).collect();
        let mut page = page_of("Home", None);
        page.sections = vec![section("shelf", SectionKind::Shelf, "Shelf", cards)];
        ready(a, Source::Home, page, cx);
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("tile-0-1").expect("a card").center();
    // A tremor first, then the swipe.
    for (dx, dy) in [(0., -0.5), (-40., -3.), (-40., 2.)] {
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(dx), px(dy))),
            ..Default::default()
        });
    }
    app.read_with(cx, |a, _| {
        assert!(a.rows.get("shelf0").copied().unwrap_or(0.) < -60., "the row moved: {:?}", a.rows);
        assert_eq!(f32::from(a.page_scroll.offset().y), 0., "the page did not");
    });
}

#[gpui::test]
fn the_statistics_question_covers_the_window_until_answered(cx: &mut TestAppContext) {
    let _g = crate::prefs::test_lock();
    let (app, cx) = open(cx);
    app.update(cx, |a, cx| {
        a.consent = Some(Default::default());
        cx.notify();
    });
    cx.run_until_parked();
    let card = cx.debug_bounds("tel-card").expect("the question is on screen");
    for id in ["tel-full", "tel-minimal", "tel-no", "tel-data"] {
        let b = cx.debug_bounds(id).expect(id);
        assert!(card.contains(&b.center()), "{id} is inside the card");
    }
    let no = cx.debug_bounds("tel-no").unwrap().center();
    cx.simulate_click(no, gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(app.read_with(cx, |a, _| a.consent.is_none()));
    assert!(!crate::telemetry::enabled());
}

#[gpui::test]
fn the_local_page_shows_the_tree_and_opens_and_closes_its_folders(cx: &mut TestAppContext) {
    // Its own folders, so the real ones are never looked in.
    let _prefs = crate::prefs::test_lock();
    let dir = std::env::temp_dir().join(format!("adam-local-ui-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("one")).unwrap();
    std::fs::create_dir_all(dir.join("two")).unwrap();
    crate::prefs::set("local_folders", serde_json::json!([]));
    // Added once however often it is chosen; what is not a folder is not added.
    crate::local::add_folders(vec![dir.join("one"), dir.join("two"), dir.join("one"), dir.join("gone")]);
    assert_eq!(crate::local::folders(), [dir.join("one"), dir.join("two")]);
    let (app, cx) = open(cx);
    let section = |id: &str, depth: &str, files: usize| Section {
        id: id.into(),
        kind: SectionKind::List,
        title: Some(id.into()),
        subtitle: Some(depth.into()),
        display: None,
        role: None,
        items: (0..files).map(|n| item(crate::local::KIND, n)).collect(),
        has_more: false,
        next_offset: None,
    };
    app.update(cx, |app, cx| {
        app.source = Source::Local;
        app.state = State::Ready(std::sync::Arc::new(Loaded {
            page: std::sync::Arc::new(Page {
                kind: "local".into(),
                title: "Local Files".into(),
                sections: vec![
                    section(dir.join("one").to_str().unwrap(), "0", 1),
                    section(dir.join("one/a").to_str().unwrap(), "1", 2),
                ],
                next_offset: None,
                total: None,
            }),
            art: Default::default(),
            loved: Default::default(),
        }));
        cx.notify();
    });
    cx.run_until_parked();
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}")).center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    // Tree and table: the chosen folder's one file and the two of the folder inside it, which is listed.
    assert!(cx.debug_bounds("local-add").is_some());
    assert!(cx.debug_bounds("local-row-1").is_some());
    assert!(cx.debug_bounds("local-file-2").is_some());
    assert!(cx.debug_bounds("local-file-3").is_none());
    click(cx, "local-row-1");
    assert!(cx.debug_bounds("local-file-1").is_some());
    assert!(cx.debug_bounds("local-file-2").is_none());
    // A heading sorts by its column; again turns it round.
    click(cx, "local-sort-1");
    assert_eq!(app.read_with(cx, |app, _| app.songs_sort), (1, true));
    click(cx, "local-sort-1");
    assert_eq!(app.read_with(cx, |app, _| app.songs_sort), (1, false));
    // The choice is kept for the next run.
    assert_eq!(super::figma::saved_songs_sort(), (1, false));
    click(cx, "local-fold-0");
    assert!(cx.debug_bounds("local-row-1").is_none());
    click(cx, "local-fold-0");

    // The eye at the top blurs everything; the one on a folder, that folder.
    click(cx, "local-blur-all");
    assert!(crate::local::blur_all());
    click(cx, "local-blur-all");
    assert!(!crate::local::blur_all());
    let row = cx.debug_bounds("local-row-0").unwrap().center();
    cx.simulate_mouse_move(row, None, gpui::Modifiers::none());
    cx.run_until_parked();
    click(cx, "local-blur-0");
    assert!(crate::local::in_blurred_folder(&dir.join("one/a")));
    click(cx, "local-blur-0");
    assert!(!crate::local::in_blurred_folder(&dir.join("one/a")));

    // Cards: from the top into a folder, into the one inside it, and back.
    click(cx, "local-view-cards");
    assert_eq!(crate::prefs::get_str("local_view").as_deref(), Some("cards"));
    app.update(cx, |app, cx| {
        app.local_at = None;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("local-add").is_some());
    // The cards widen until a full row of them takes the page's whole width.
    let room = app.read_with(cx, |app, _| {
        let side = super::figma::side_shown(app.sidebar_open, app.sidebar_pinned, app.view_w);
        app.view_w - if side { 213. } else { 0. } - 72.
    });
    let wide = f32::from(cx.debug_bounds("local-card-0").unwrap().size.width) / super::scale();
    let per_row = ((room + 20.) / (wide + 20.)).round();
    let used = per_row * wide + (per_row - 1.) * 20.;
    assert!(wide >= 200. && used <= room + 0.5 && room - used < per_row, "{wide} wide, {used} of {room} used");
    click(cx, "local-card-0");
    assert!(cx.debug_bounds("local-card-1").is_some(), "the folder inside and the file");
    click(cx, "local-card-0");
    assert!(cx.debug_bounds("local-crumb-2").is_some());
    click(cx, "local-crumb-0");
    assert!(cx.debug_bounds("local-crumb-1").is_none());

    // The cross takes its folder off the list and leaves the folder itself alone.
    click(cx, "local-remove-0");
    assert_eq!(crate::local::folders(), [dir.join("two")]);
    assert!(dir.join("one").is_dir());
    crate::prefs::remove("local_folders");
    crate::prefs::remove("local_view");
    crate::prefs::remove("local_blur");
    crate::prefs::remove("local_blur_folders");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn dragging_the_divider_sets_the_folder_trees_width(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    let dir = std::env::temp_dir().join(format!("adam-local-divider-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.mp3"), b"x").unwrap();
    crate::prefs::set("local_folders", serde_json::json!([dir]));
    crate::prefs::set("local_view", serde_json::json!("table"));
    let (app, cx) = open(cx);
    app.update(cx, |app, cx| {
        app.source = Source::Local;
        app.state = State::Ready(Arc::new(crate::local::page()));
        cx.notify();
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("local-divider").expect("the divider is drawn").center();
    let to = gpui::point(at.x + px(60.), at.y + px(200.));
    cx.simulate_mouse_down(at, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_move(gpui::point(at.x + px(10.), at.y), gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    let moved = cx.debug_bounds("local-divider").unwrap().center().x - at.x;
    assert!((f32::from(moved) - 60.).abs() <= 2., "moved {moved:?}");
    assert!(crate::prefs::get_f64("local_tree_width").is_some_and(|w| w > 220.), "the width is kept");
    for k in ["local_tree_width", "local_folders", "local_view"] {
        crate::prefs::remove(k);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_hidden_folder_is_neither_listed_nor_searched() {
    let _prefs = crate::prefs::test_lock();
    let dir = std::env::temp_dir().join(format!("adam-local-hidden-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("one/secret/deeper")).unwrap();
    for f in ["one/alpha.mp3", "one/secret/beta.mp3", "one/secret/deeper/gamma.mp3"] {
        std::fs::write(dir.join(f), b"x").unwrap();
    }
    crate::prefs::set("local_folders", serde_json::json!([dir.join("one")]));
    let names = || -> Vec<String> {
        crate::local::page().page.sections.iter().flat_map(|s| &s.items).map(|i| i.name.clone()).collect()
    };
    crate::local::set_folder_hidden(&dir.join("one/secret"), true);
    assert_eq!(names(), ["alpha.mp3"]);
    crate::local::set_folder_hidden(&dir.join("one/secret"), false);
    assert_eq!(names(), ["alpha.mp3", "beta.mp3", "gamma.mp3"]);
    crate::local::set_folder_hidden(&dir.join("one"), true);
    assert!(names().is_empty());
    crate::prefs::remove("local_hidden_folders");
    crate::prefs::remove("local_folders");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_local_page_searches_every_folder_from_cards_and_table(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    let dir = std::env::temp_dir().join(format!("adam-local-search-ui-{}", std::process::id()));
    for f in ["one/inner", "two"] {
        std::fs::create_dir_all(dir.join(f)).unwrap();
    }
    for f in ["one/alpha.mp3", "one/inner/beta.mp3", "two/clip.mp4", "two/gamma.flac"] {
        std::fs::write(dir.join(f), b"x").unwrap();
    }
    crate::prefs::set("local_folders", serde_json::json!([dir.join("one"), dir.join("two")]));
    let (app, cx) = open(cx);
    app.update_in(cx, |app, window, cx| {
        app.source = Source::Local;
        app.state = State::Ready(Arc::new(crate::local::page()));
        app.songs_q.clear();
        window.focus(&app.songs_focus, cx);
        cx.notify();
    });
    cx.run_until_parked();
    let found = |cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| {
            app.local_page.as_ref().map_or_else(Vec::new, |(_, l)| {
                l.page.sections[0]
                    .items
                    .iter()
                    .map(|i| i.name.clone())
                    .collect::<Vec<_>>()
            })
        })
    };
    for view in ["table", "cards"] {
        crate::prefs::set("local_view", serde_json::json!(view));
        app.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        // By file name, in a folder other than the one shown; ".mp" finds across all of them.
        cx.simulate_keystrokes(". m p");
        cx.run_until_parked();
        assert_eq!(found(cx), ["alpha.mp3", "beta.mp3", "clip.mp4"], "{view}");
        assert!(cx.debug_bounds("local-file-2").is_some() && cx.debug_bounds("local-card-0").is_none());
        // A heading sorts the results; again turns them round.
        let head = cx.debug_bounds("local-sort-0").unwrap().center();
        cx.simulate_click(head, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(found(cx), ["clip.mp4", "beta.mp3", "alpha.mp3"], "{view}");
        app.update_in(cx, |app, window, cx| {
            app.songs_sort = (0, true);
            window.focus(&app.songs_focus, cx);
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("local-card-0").is_some(),
            view == "cards",
            "back to the folders"
        );
        assert_eq!(cx.debug_bounds("local-row-0").is_some(), view == "table");
    }
    // By a tag in the index, shown under its title.
    let tagged = dir.join("two/gamma.flac").to_str().unwrap().to_owned();
    app.update(cx, |app, cx| {
        let entry = crate::local::Entry {
            title: Some("Night Song".into()),
            genre: Some("Jazz".into()),
            ..Default::default()
        };
        app.local_index.insert(tagged, entry);
        // As if its tags had not been read for a thumbnail.
        app.local_tags.clear();
        app.local_page = None;
        cx.notify();
    });
    cx.simulate_keystrokes("j a z z");
    cx.run_until_parked();
    assert!(cx.debug_bounds("local-file-0").is_some() && cx.debug_bounds("local-file-1").is_none());
    cx.simulate_keystrokes("q");
    cx.run_until_parked();
    assert!(cx.debug_bounds("local-no-matches").is_some());
    crate::prefs::remove("local_folders");
    crate::prefs::remove("local_view");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_local_files_search_box_stays_clear_of_the_top_right_buttons(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    let (app, cx) = open(cx);
    app.update(cx, |app, cx| {
        app.source = Source::Local;
        app.state = State::Ready(Arc::new(crate::local::page()));
        cx.notify();
    });
    for width in [760., 900., 906., 1100., 1500.] {
        cx.simulate_resize(gpui::size(px(width), px(520.)));
        cx.run_until_parked();
        let search = cx.debug_bounds("page-search").expect("the search box is drawn");
        // Downloads starts 86 px in from the right edge.
        assert!(f32::from(search.right()) <= width - 86. - 6., "at {width}: {search:?}");
        assert!(f32::from(search.size.width) >= 80., "at {width}: {search:?}");
    }
}

#[gpui::test]
fn the_volume_and_mute_are_there_in_the_next_session(cx: &mut TestAppContext) {
    let _prefs = crate::prefs::test_lock();
    super::KEEP_VOLUME.set(true);
    let (app, cx) = open(cx);
    app.update(cx, |app, cx| {
        app.volume = 35;
        app.toggle_mute(cx);
    });
    assert_eq!(crate::prefs::get_i64("volume", 100), 35);
    assert!(crate::prefs::get_bool("muted", false));
    let (again, cx) = open(cx);
    again.read_with(cx, |app, _| assert_eq!((app.volume, app.muted), (35, true)));
    again.update(cx, |app, cx| app.toggle_mute(cx));
    assert!(!crate::prefs::get_bool("muted", true));
    crate::prefs::remove("volume");
    crate::prefs::remove("muted");
}
