//! The redesigned layout in the states that need setting up: album, playlist and artist pages with the sections Apple
//! really sends, the songs table with its sort menu, search hints, the quality tooltip, lyrics and the sign-in sheet.

use bad_apple_ampapi::pages::{Page, SectionKind};
use gpui::{TestAppContext, point, px, size};

use super::render_tests::{item, open, page_of, playing_now, ready, section};
use super::State;
use crate::load::{Hints, Source};

fn tracks_page(head_kind: &str, title: &str) -> Page {
    let mut head = item(head_kind, 0);
    head.description = Some("Notes about this record.".into());
    let songs: Vec<_> = (0..12).map(|n| item("songs", n)).collect();
    Page {
        kind: "t".into(),
        title: title.into(),
        sections: vec![
            section("head", SectionKind::Hero, title, vec![head]),
            section("tracks", SectionKind::List, "Tracks", songs),
            section("more", SectionKind::Shelf, "More", (0..6).map(|n| item("albums", n)).collect()),
        ],
        next_offset: None,
        total: None,
    }
}

fn artist_page() -> Page {
    let mk = |id: &str, kind: &str, n: usize| section(id, SectionKind::Shelf, id, (0..n).map(|k| item(kind, k)).collect());
    Page {
        kind: "t".into(),
        title: "Artist".into(),
        sections: vec![
            section("head", SectionKind::Hero, "Artist", vec![item("artists", 0)]),
            mk("top-songs", "songs", 10),
            mk("latest-release", "albums", 1),
            mk("featured-albums", "albums", 2),
            mk("full-albums", "albums", 12),
            mk("singles", "albums", 8),
            mk("appears-on", "albums", 5),
            mk("similar", "artists", 6),
        ],
        next_offset: None,
        total: None,
    }
}

#[gpui::test]
fn album_playlist_station_and_artist_pages_draw_in_full(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    for width in [1200., 520.] {
        cx.simulate_resize(size(px(width), px(900.)));
        for (src, page) in [
            (Source::Album("a".into()), tracks_page("albums", "Album")),
            (Source::Playlist("pl.x".into(), "P".into()), tracks_page("playlists", "Playlist")),
            (Source::Playlist("p.x".into(), "P".into()), tracks_page("playlists", "Mine")),
            (Source::Station("ra.1".into(), "S".into()), tracks_page("stations", "Station")),
            (Source::Station("ra.1439925456".into(), "Live".into()), tracks_page("stations", "Live")),
            (Source::Artist("a".into()), artist_page()),
        ] {
            for sidebar in [true, false] {
                app.update_in(cx, |a, _, cx| {
                    a.sidebar_open = sidebar;
                    a.now = Some(playing_now(2));
                    a.queue = (0..12).map(|n| item("songs", n)).collect();
                    ready(a, src.clone(), page.clone(), cx);
                });
                cx.run_until_parked();
                cx.simulate_mouse_move(point(px(500.), px(400.)), None, Default::default());
                cx.run_until_parked();
            }
        }
    }
}

#[gpui::test]
fn the_songs_table_sorts_filters_and_menus(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let songs: Vec<_> = (0..30).map(|n| item("library-songs", n)).collect();
    let page = Page {
        kind: "t".into(),
        title: "Songs".into(),
        sections: vec![section("songs", SectionKind::List, "Songs", songs)],
        next_offset: None,
        total: None,
    };
    for sort in [(0, true), (1, false), (2, true), (3, false), (4, true)] {
        for open_menu in [false, true] {
            app.update_in(cx, |a, _, cx| {
                a.songs_sort = sort;
                a.sort_menu = open_menu;
                a.songs_q = if sort.0 % 2 == 0 { String::new() } else { "songs 1".into() };
                ready(a, Source::Library("songs"), page.clone(), cx);
            });
            cx.run_until_parked();
        }
    }
    // The list the queue is made from follows the filter and the sort.
    app.update_in(cx, |a, _, cx| {
        a.songs_q = "library-songs 2".into();
        let it = item("library-songs", 20);
        a.fill_queue(&it);
        cx.notify();
    });
}

#[gpui::test]
fn the_search_box_shows_hints_and_the_player_shows_quality_and_lyrics(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let hints = Hints {
        terms: vec![],
        top: (0..6)
            .map(|n| item(["songs", "albums", "artists", "playlists", "music-videos", "stations"][n], n))
            .collect(),
        art: Default::default(),
    };
    app.update_in(cx, |a, _, cx| {
        a.query = "abb".into();
        a.hints = Some(std::sync::Arc::new(hints));
        a.hints_open = true;
        a.hint_sel = Some(2);
        ready(a, Source::Landing, page_of("Landing", None), cx);
    });
    cx.run_until_parked();
    app.update_in(cx, |a, _, cx| {
        a.hint_sel = None;
        a.hints_open = false;
        a.now = Some(playing_now(0));
        a.quality = Some(crate::engine::Quality { lossless: true, rate: 44100, bits: 16, channels: 2, exclusive: true, device: "Card".into() });
        a.quality_hover = true;
        cx.notify();
    });
    cx.run_until_parked();
    // Lyrics: synced words and syllables, a background line, a second singer and plain text.
    let word = |s: i64, e: i64, t: &str| vec![crate::load::Syllable { start: s, end: e, text: t.into() }];
    app.update_in(cx, |a, _, cx| {
        a.panel = 2;
        a.lyrics_state = 2;
        a.lyrics = vec![
            crate::load::LyricLine { start: 0, end: 20_000, words: vec![word(0, 10_000, "Hello"), word(10_000, 20_000, "world")], ..Default::default() },
            crate::load::LyricLine { start: 20_000, end: 40_000, words: vec![word(20_000, 30_000, "Sung")], bg: vec![word(30_000, 40_000, "(echo)")], right: true, ..Default::default() },
            crate::load::LyricLine { start: 60_000, end: 80_000, words: vec![word(60_000, 80_000, "Later")], ..Default::default() },
        ];
        a.lyric_cur = usize::MAX;
        cx.notify();
    });
    for pos in [5_000, 25_000, 45_000, 70_000] {
        app.update_in(cx, |a, _, cx| {
            a.now.as_mut().unwrap().pos_ms = pos;
            a.now.as_mut().unwrap().pos_at = std::time::Instant::now();
            cx.notify();
        });
        cx.run_until_parked();
    }
    app.update_in(cx, |a, _, cx| {
        a.lyrics = vec![crate::load::LyricLine { start: -1, end: -1, words: vec![word(-1, -1, "Plain line")], ..Default::default() }];
        cx.notify();
    });
    cx.run_until_parked();
    app.update_in(cx, |a, _, cx| {
        a.lyrics.clear();
        a.lyrics_state = 1;
        cx.notify();
    });
    cx.run_until_parked();
    app.update_in(cx, |a, _, cx| {
        a.lyrics_state = 2;
        a.panel = 1;
        a.queue = (0..8).map(|n| item("songs", n)).collect();
        a.queue_pos = 1;
        a.now = Some(playing_now(1));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(matches!(app.read_with(cx, |a, _| matches!(a.state, State::Ready(_))), true));
}
