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
        a.quality = Some(crate::engine::Quality { lossless: true, rate: 44100, bits: 16, channels: 2, exclusive: true, device: "Card".into(), ..Default::default() });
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

#[gpui::test]
fn home_heroes_the_sign_in_sheet_and_the_menu_draw(cx: &mut TestAppContext) {
    use crate::view::signin::{SignIn, Step};
    let (app, cx) = open(cx);
    let mut page = page_of("Home", None);
    page.sections[0].display = Some("MusicNotesHeroShelf".into());
    page.sections[0].items = (0..3).map(|n| item("albums", n)).collect();
    page.sections[0].items[0].url = Some("https://replay.music.apple.com/x".into());
    let mut feature = section("super", SectionKind::Hero, "Feature", vec![item("albums", 4)]);
    feature.display = Some("MusicSuperHeroShelf".into());
    page.sections.insert(1, feature);
    for width in [1300., 700.] {
        cx.simulate_resize(size(px(width), px(900.)));
        app.update_in(cx, |a, _, cx| ready(a, Source::Home, page.clone(), cx));
        cx.run_until_parked();
        // Shelves page sideways with the arrows.
        for tag in ["shelf-r-1", "shelf-l-1", "shelf-r-2"] {
            if let Some(b) = cx.debug_bounds(tag) {
                cx.simulate_click(b.center(), gpui::Modifiers::none());
                for _ in 0..8 {
                    cx.executor().advance_clock(std::time::Duration::from_millis(100));
                    cx.run_until_parked();
                }
            }
        }
    }
    // The sign-in sheet in each step, with the phone options and an error.
    for (step, phone, error) in [(Step::Form, false, false), (Step::Code, true, false), (Step::Choice, false, true), (Step::Form, false, true)] {
        app.update_in(cx, |a, _, cx| {
            let mut s = SignIn {
                reveals: 1,
                shakes: usize::from(error),
                device: "Pixel (Android 14)".into(),
                remember: phone,
                known_email: if error { "a@b.c".into() } else { String::new() },
                cursor: 2,
                email: "a@b.c".into(),
                password: "pw".into(),
                show_password: phone,
                code: [Some('1'), Some('2'), None, None, None, None],
                field: 1,
                step,
                busy: false,
                busy_label: "",
                message: if error { "Wrong password".into() } else { String::new() },
                error,
                fix_url: error.then(|| "https://iforgot.apple.com".into()),
                challenge_id: None,
                submitted_id: None,
                dismissed: Default::default(),
                buttons: vec!["Try again".into(), "Reset password".into()],
                choice_title: "Check your account".into(),
                wrong_password_dialog: error,
                phone_options: phone,
            };
            s.busy = !error && !phone;
            s.busy_label = "Signing in…";
            a.signin = Some(s);
            cx.notify();
        });
        cx.run_until_parked();
        for tag in ["si-remember", "si-mail", "si-pass", "si-digit-4", "si-cant", "si-sms-cancel", "si-cant", "si-sms", "si-eye", "si-resend", "si-device"] {
            if let Some(b) = cx.debug_bounds(tag) {
                cx.simulate_click(b.center(), gpui::Modifiers::none());
                cx.run_until_parked();
            }
        }
    }
    app.update_in(cx, |a, _, cx| {
        a.signin = None;
        // The context menu, with its playlist submenu, for a song, an album and the bar.
        for (k, sub, bar) in [("songs", true, false), ("albums", false, false), ("playlists", false, true), ("artists", false, false)] {
            a.menu = Some((point(px(300.), px(200.)), item(k, 1)));
            a.menu_sub = sub;
            a.menu_bar = bar;
        }
        cx.notify();
    });
    cx.run_until_parked();
    for (k, sub, bar) in [("songs", true, false), ("albums", false, false), ("stations", false, true), ("artists", false, false), ("music-videos", true, false)] {
        app.update_in(cx, |a, _, cx| {
            a.playlists = vec![("p.1".into(), "Mine".into())];
            a.signed_in = true;
            a.menu = Some((point(px(300.), px(200.)), item(k, 1)));
            a.menu_sub = sub;
            a.menu_bar = bar;
            cx.notify();
        });
        cx.run_until_parked();
        for tag in ["menu-play", "menu-next", "menu-last", "menu-station", "menu-fav", "menu-add"] {
            if let Some(b) = cx.debug_bounds(tag) {
                cx.simulate_mouse_move(b.center(), None, gpui::Modifiers::none());
                cx.run_until_parked();
            }
        }
    }
}

fn panel_body(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    crate::prefs::set("history", serde_json::Value::Bool(true));
    super::history::clear();
    for n in 0..4 {
        super::history::record(&item("songs", 40 + n));
    }
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1300.), px(900.)));
    app.update_in(cx, |a, _, cx| {
        a.queue = (0..6).map(|n| item("songs", n)).collect();
        a.queue_pos = 1;
        a.now = Some(playing_now(1));
        a.panel = 1;
        ready(a, Source::Landing, page_of("Landing", None), cx);
    });
    cx.run_until_parked();
    crate::prefs::set("history", serde_json::Value::Bool(true));
    app.update_in(cx, |_, _, cx| cx.notify());
    cx.run_until_parked();
    assert!(cx.debug_bounds("history-0").is_none(), "what comes next is shown first");
    assert!(cx.debug_bounds("queue-2").is_some());
    let tab = cx.debug_bounds("queue-tab-history").expect("the History tab");
    cx.simulate_click(tab.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("history-0").is_some(), "the history is listed");
    assert!(cx.debug_bounds("queue-2").is_none());
    for tag in ["history-0", "history-1", "queue-tab-next", "queue-2"] {
        if let Some(b) = cx.debug_bounds(tag) {
            cx.simulate_click(b.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        }
    }
    // Nothing playing: "No upcoming songs".
    app.update_in(cx, |a, _, cx| {
        a.now = None;
        crate::prefs::set("history", serde_json::Value::Bool(false));
        cx.notify();
    });
    cx.run_until_parked();
    crate::prefs::remove("history");
    super::history::clear();
    // Typing in the songs table's filter box.
    let mut page = tracks_page("albums", "Album");
    page.sections[1].items.iter_mut().for_each(|i| i.kind = "songs".into());
    app.update_in(cx, |a, w, cx| {
        a.panel = 0;
        ready(a, Source::Album("a".into()), page, cx);
        window_focus(a, w, cx);
    });
    cx.run_until_parked();
    for k in ["a", "b", "backspace", "escape"] {
        cx.simulate_keystrokes(k);
    }
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted\nsecond".into()));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
}

fn typing_body(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1300.), px(900.)));
    let songs: Vec<_> = (0..30).map(|n| item("library-songs", n)).collect();
    let page = Page {
        kind: "t".into(),
        title: "Songs".into(),
        sections: vec![section("songs", SectionKind::List, "Songs", songs)],
        next_offset: None,
        total: None,
    };
    app.update_in(cx, |a, w, cx| {
        ready(a, Source::Library("songs"), page, cx);
        w.focus(&a.songs_focus, cx);
    });
    cx.run_until_parked();
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted\nsecond".into()));
    for k in ["s", "o", "backspace", "ctrl-v", "escape"] {
        cx.simulate_keystrokes(k);
        cx.run_until_parked();
    }
    // The main search box: typing, a hint's keys, paste and Escape twice.
    app.update_in(cx, |a, w, cx| {
        ready(a, Source::Landing, page_of("Landing", None), cx);
        w.focus(&a.focus, cx);
    });
    cx.run_until_parked();
    for k in ["a", "b", "backspace", "ctrl-v", "down", "up", "escape", "escape", "enter"] {
        cx.simulate_keystrokes(k);
        cx.run_until_parked();
    }
}

#[gpui::test]
fn typing_into_the_songs_filter_and_the_search_box(cx: &mut TestAppContext) {
    typing_body(cx);
}

fn window_focus(a: &mut super::App, w: &mut gpui::Window, cx: &mut gpui::Context<super::App>) {
    w.focus(&a.songs_focus, cx);
}

#[gpui::test]
fn the_side_panel_lists_history_and_the_songs_filter_takes_typing(cx: &mut TestAppContext) {
    panel_body(cx);
}

fn menu_rows_body(cx: &mut TestAppContext) {
    use crate::engine::fake;
    use crate::load::nettest;
    let _l = crate::prefs::test_lock();
    let _n = nettest::start(true, |_, p| crate::load::net_tests::rich("GET", p));
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1300.), px(1000.)));
    app.update_in(cx, |a, _, cx| {
        a.signed_in = true;
        a.playlists = vec![("p.1".into(), "Mine".into())];
        a.queue = (0..3).map(|n| item("songs", n)).collect();
        ready(a, Source::Landing, page_of("Landing", None), cx);
    });
    for (kind, library) in [("songs", false), ("albums", false), ("library-songs", true), ("stations", false), ("playlists", false), ("artists", false)] {
        for sub in [false, true] {
            app.update_in(cx, |a, _, cx| {
                a.menu = Some((point(px(300.), px(100.)), item(kind, 1)));
                a.menu_sub = sub;
                let _ = library;
                cx.notify();
            });
            cx.run_until_parked();
            for n in 0..24usize {
                let tag: &'static str = Box::leak(format!("menu-row-{n}").into_boxed_str());
                // The menu closes on a click, so it is opened again for each row.
                app.update_in(cx, |a, _, cx| {
                    a.menu = Some((point(px(300.), px(100.)), item(kind, 1)));
                    a.menu_sub = sub;
                    cx.notify();
                });
                cx.run_until_parked();
                if let Some(b) = cx.debug_bounds(tag) {
                    cx.simulate_mouse_move(b.center(), None, gpui::Modifiers::none());
                    cx.run_until_parked();
                    cx.simulate_click(b.center(), gpui::Modifiers::none());
                    cx.run_until_parked();
                }
            }
        }
    }
}

#[gpui::test]
fn every_row_of_the_context_menu_answers_hover_and_click(cx: &mut TestAppContext) {
    menu_rows_body(cx);
}

#[gpui::test]
fn the_cover_opens_now_playing_with_lyrics_translation_and_badge(cx: &mut TestAppContext) {
    let _g = crate::prefs::test_lock();
    for k in ["np_lyrics", "np_translate", "np_pronounce"] {
        crate::prefs::set(k, serde_json::json!(k == "np_lyrics"));
    }
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    let word = |s: i64, e: i64, t: &str| vec![crate::load::Syllable { start: s, end: e, text: t.into() }];
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(0));
        a.quality = Some(crate::engine::Quality { lossless: true, rate: 96000, bits: 24, ..Default::default() });
        a.lyrics_state = 2;
        a.lyrics = vec![crate::load::LyricLine {
            start: 0,
            end: 20_000,
            words: vec![word(0, 20_000, "Line")],
            translation: Some("Translated".into()),
            pronunciation: Some("Said".into()),
            ..Default::default()
        }];
        ready(a, Source::Home, page_of("Home", None), cx);
    });
    cx.run_until_parked();
    let click = |cx: &mut gpui::VisualTestContext, tag: &'static str| {
        let b = cx.debug_bounds(tag).unwrap_or_else(|| panic!("{tag} is not drawn"));
        cx.simulate_click(b.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click(cx, "bar-cover");
    assert!(cx.debug_bounds("now-playing").is_some() && cx.debug_bounds("np-lyrics").is_some());
    click(cx, "np-translate");
    click(cx, "np-show-translation");
    assert!(crate::prefs::get_bool("np_translate", false));
    click(cx, "np-translate");
    click(cx, "np-show-pronunciation");
    assert!(crate::prefs::get_bool("np_pronounce", false));
    click(cx, "np-lyrics-toggle");
    assert!(!crate::prefs::get_bool("np_lyrics", true));
    click(cx, "np-close");
    assert!(!app.read_with(cx, |a, _| a.np.open));
    crate::prefs::set("np_lyrics", serde_json::json!(true));
}

#[gpui::test]
fn the_now_playing_scrubber_and_volume_answer_clicks(cx: &mut TestAppContext) {
    let _g = crate::prefs::test_lock();
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    app.update_in(cx, |a, _, cx| {
        a.now = Some(super::Now { len_ms: 200_000, ..playing_now(0) });
        ready(a, Source::Home, page_of("Home", None), cx);
        a.open_now_playing(cx);
    });
    cx.run_until_parked();
    let click_at = |cx: &mut gpui::VisualTestContext, tag: &'static str, frac: f32| {
        let b = cx.debug_bounds(tag).unwrap_or_else(|| panic!("{tag} is not drawn"));
        cx.simulate_click(point(b.origin.x + b.size.width * frac, b.center().y), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click_at(cx, "np-seek", 0.75);
    let asked = app.read_with(cx, |a, _| a.now.as_ref().map(|n| n.pos_ms)).unwrap_or(0);
    assert!((149_000..=151_000).contains(&asked), "sought to {asked}");
    click_at(cx, "np-volume", 0.25);
    assert_eq!(app.read_with(cx, |a, _| (a.volume, a.muted)), (25, false));
    click_at(cx, "np-volume", 0.);
    assert_eq!(app.read_with(cx, |a, _| (a.volume, a.muted)), (0, true));
}

#[test]
fn atmos_is_named_before_lossless_and_aac_has_no_badge() {
    use super::figma::badge_of;
    let q = |lossless, spatial: &str| crate::engine::Quality { lossless, rate: 96000, bits: 24, spatial: spatial.into(), ..Default::default() };
    assert_eq!(badge_of(&q(true, "")).unwrap().1, "Hi-Res Lossless");
    assert_eq!(badge_of(&q(true, "binaural")).unwrap().2, "Spatial Audio · Binaural");
    assert!(badge_of(&q(false, "")).is_none());
}

/// The artist page's controls: the header picture reaches the top of the window, the star and the filter box answer.
#[gpui::test]
fn the_artist_pages_header_and_controls_work(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    app.update_in(cx, |a, _, cx| ready(a, Source::Artist("a".into()), artist_page(), cx));
    cx.run_until_parked();
    let hero = cx.debug_bounds("artist-hero").expect("the header picture");
    assert_eq!(hero.origin.y, px(0.), "no bar above the picture");
    assert_eq!(hero.origin.x, px(0.), "it runs on behind the sidebar");
    assert!(cx.debug_bounds("top-song-9").is_some() && cx.debug_bounds("open-latest-release-0").is_some());

    let at = cx.debug_bounds("artist-star").expect("the star").center();
    cx.simulate_click(at, Default::default());
    // Apple cannot be reached here, so the mark is taken back; that it was asked for shows.
    assert!(app.read_with(cx, |a, _| !a.loved.is_empty()), "the star asks for the artist to be marked");

    let at = cx.debug_bounds("page-search").expect("the filter box").center();
    cx.simulate_click(at, Default::default());
    cx.simulate_keystrokes("z z z");
    cx.run_until_parked();
    assert_eq!(app.read_with(cx, |a, _| (a.artist_q.clone(), a.songs_q.clone())), ("zzz".into(), String::new()));
    assert!(cx.debug_bounds("top-song-0").is_none(), "nothing holds those letters");
}

#[gpui::test]
fn the_search_cursor_blinks_and_an_artist_opened_from_a_search_is_kept(cx: &mut gpui::TestAppContext) {
    let (app, cx) = super::render_tests::open(cx);
    app.update_in(cx, |a, window, cx| {
        window.focus(&a.songs_focus, cx);
        a.caret_drawn.set(true);
        cx.notify();
    });
    cx.run_until_parked();
    let lit = app.update(cx, |a, _| a.caret_on);
    app.update(cx, |a, _| a.caret_drawn.set(true));
    cx.executor().advance_clock(std::time::Duration::from_millis(540));
    cx.run_until_parked();
    assert_ne!(app.update(cx, |a, _| a.caret_on), lit, "the cursor blinks");

    let loaded = |id: &str, name: &str| crate::load::Loaded {
        page: std::sync::Arc::new(bad_apple_ampapi::pages::artist_page(&serde_json::json!({
            "data": [{"id": id, "type": "artists", "attributes": {"name": name}}]
        }))),
        art: Default::default(),
        loved: Default::default(),
    };
    app.update(cx, |a, _| {
        a.recent.clear();
        a.live = false;
        a.source = crate::load::Source::Artist("7".into());
        a.trail = vec![crate::load::Source::Landing];
        a.remember(&loaded("7", "Ann"));
        assert!(a.recent.is_empty(), "only an artist opened from a search");
        a.trail.push(crate::load::Source::Search("an".into()));
        a.remember(&loaded("7", "Ann"));
        a.remember(&loaded("7", "Ann"));
        assert_eq!(a.recent.len(), 1);
        assert_eq!(a.recent[0].artist.as_deref(), Some("7"));
        assert_eq!(a.recent[0].name, "Ann");
    });
}

#[gpui::test]
fn signing_out_is_asked_about_first(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        ready(a, Source::Artist("a".into()), artist_page(), cx);
        a.ask_sign_out(cx);
    });
    cx.run_until_parked();
    let cancel = cx.debug_bounds("signout-cancel").expect("the question").center();
    assert!(cx.debug_bounds("signout-ok").is_some());
    cx.simulate_click(cancel, Default::default());
    assert!(app.read_with(cx, |a, _| !a.confirm_sign_out && a.signed_in), "Cancel keeps the account");
}

/// The window is dragged by the bar's empty ground only: a press on a control stays the control's.
#[gpui::test]
fn bar_controls_lie_over_the_drag_areas(cx: &mut TestAppContext) {
    use super::caption::DRAGS;
    use super::App;
    use gpui::{Modifiers, MouseButton};
    let _g = crate::prefs::test_lock();
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = cx.add_window_view(|_, cx| App::bare(Source::New, true, "T".into(), cx));
    let mut seen = std::collections::BTreeSet::new();
    let screens: [fn(&mut App); 4] = [
        |a| a.source = Source::New,
        |a| a.source = Source::Library("songs".into()),
        |a| a.source = Source::Local,
        |a| a.source = Source::Search(String::new()),
    ];
    for (n, screen) in screens.iter().enumerate() {
        for width in [1280., 760.] {
            cx.simulate_resize(size(px(width), px(800.)));
            app.update_in(cx, |a, window, cx| {
                screen(a);
                cx.notify();
                window.refresh();
            });
            cx.run_until_parked();
            for id in [
                "fig-toggle", "fig-mini", "fig-back", "fsg-back", "fs-back", "songs-sort", "page-search", "local-open",
                "local-blur-all", "scope-toggle", "dl-btn", "acct",
            ] {
                let Some(b) = cx.debug_bounds(id) else { continue };
                // The top edge of the window ends above every control.
                let edge = cx.debug_bounds("caption").expect("drawn").bottom();
                assert!(b.top() >= edge, "{id} starts at {:?}, under the window's edge {edge:?}", b.top());
                let before = DRAGS.get();
                for at in [b.center(), point(b.left() + px(3.), b.center().y), point(b.center().x, b.top() + px(2.))] {
                    // Let go elsewhere: a finished click would change what is on the screen.
                    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
                    cx.simulate_mouse_up(point(px(600.), px(500.)), MouseButton::Left, Modifiers::none());
                }
                assert_eq!(DRAGS.get(), before, "a press on {id} (screen {n}, {width}) drags the window");
                seen.insert(id);
                app.update_in(cx, |a, window, cx| {
                    screen(a);
                    a.dl.open = false;
                    a.acct_menu = false;
                    a.settings = None;
                    cx.notify();
                    window.refresh();
                });
                cx.run_until_parked();
            }
        }
    }
    assert!(seen.len() >= 8, "{seen:?}");
    // Now Playing and the video player cover the bar; their own buttons stay clear of the edge too.
    let clear = |cx: &mut gpui::VisualTestContext, id: &'static str| {
        let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is drawn"));
        let edge = cx.debug_bounds("caption").expect("the window can still be moved").bottom();
        assert!(b.top() >= edge, "{id} starts at {:?}, under the window's edge {edge:?}", b.top());
        let before = DRAGS.get();
        cx.simulate_mouse_down(point(b.center().x, b.top() + px(1.)), MouseButton::Left, Modifiers::none());
        assert_eq!(DRAGS.get(), before, "a press on {id} drags the window");
        cx.simulate_mouse_up(b.center(), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    };
    let base = crate::theme::scale();
    for scale in [1., 0.6] {
        crate::theme::set_scale(scale);
        cx.simulate_resize(size(px(1280.), px(800.)));
        app.update_in(cx, |a, window, cx| {
            a.now = Some(playing_now(1));
            a.np.open = true;
            cx.notify();
            window.refresh();
        });
        cx.run_until_parked();
        clear(cx, "np-close");
        app.read_with(cx, |a, _| assert!(!a.np.open, "its button closed Now Playing"));
        app.update_in(cx, |a, window, cx| {
            a.mv = Some(super::mv::tests::waiting(super::render_tests::video_info(), 200_000, true));
            cx.notify();
            window.refresh();
        });
        cx.run_until_parked();
        clear(cx, "mv-close");
        app.read_with(cx, |a, _| assert!(a.mv.is_none(), "its button closed the video"));
    }
    crate::theme::set_scale(base);
    // The bar's empty ground does drag: just under the window's edge, at its middle.
    app.update_in(cx, |a, window, cx| {
        a.source = Source::New;
        cx.notify();
        window.refresh();
    });
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.run_until_parked();
    let before = DRAGS.get();
    let band = cx.debug_bounds("drag-band").expect("drawn");
    cx.simulate_mouse_down(band.center(), MouseButton::Left, Modifiers::none());
    assert_eq!(DRAGS.get(), before + 1, "{band:?}");
}
