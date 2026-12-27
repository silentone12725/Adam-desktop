//! The layout across window shapes: a tiling desktop can give the window any size at all.

use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, size};

use super::render_tests::{item, open, page_of, playing_now, ready};
use crate::load::Source;
use crate::theme::px;

/// Ordinary, ultrawide, very wide and short, portrait, phone-like, square and tiny.
const SIZES: [(f32, f32); 12] = [
    (1280., 800.),
    (1920., 1080.),
    (3440., 1440.),
    (2560., 600.),
    (1600., 300.),
    (900., 1070.),
    (700., 1400.),
    (500., 900.),
    (500., 500.),
    (400., 800.),
    (800., 400.),
    (320., 240.),
];

fn resize(cx: &mut VisualTestContext, w: f32, h: f32) {
    cx.simulate_resize(size(px(w), px(h)));
    cx.run_until_parked();
}

fn inside(b: Bounds<Pixels>, w: f32, h: f32) -> bool {
    let e = px(0.5);
    b.left() >= -e && b.top() >= -e && b.right() <= px(w) + e && b.bottom() <= px(h) + e
}

fn apart(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let e = px(0.5);
    a.right() <= b.left() + e || b.right() <= a.left() + e || a.bottom() <= b.top() + e || b.bottom() <= a.top() + e
}

/// Every problem found, so one run shows the whole picture.
fn report(problems: Vec<String>) {
    assert!(problems.is_empty(), "{} layout problems:\n{}", problems.len(), problems.join("\n"));
}

/// The boxes named, which must all be inside the window and clear of one another.
fn check(cx: &mut VisualTestContext, w: f32, h: f32, names: &[&'static str], bad: &mut Vec<String>) {
    let found: Vec<_> = names.iter().filter_map(|&n| cx.debug_bounds(n).map(|b| (n, b))).collect();
    for (i, &(n, b)) in found.iter().enumerate() {
        if !inside(b, w, h) {
            bad.push(format!("{w}x{h}: {n} leaves the window: {b:?}"));
        }
        for &(m, c) in &found[i + 1..] {
            if !apart(b, c) {
                bad.push(format!("{w}x{h}: {n} overlaps {m}"));
            }
        }
    }
}

#[gpui::test]
fn the_video_player_fits_every_window_shape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let info = crate::mv::MvInfo {
        id: "v1".into(),
        name: "Kesariya (From \"Brahmastra\")".into(),
        artist: "Pritam, Arijit Singh & Amitabh Bhattacharya".into(),
        genre: "Bollywood".into(),
        year: "2022".into(),
        isrc: "XX1234567890".into(),
        duration_ms: 3_900_000,
    };
    app.update_in(cx, |a, _, cx| {
        let mut m = super::mv::tests::waiting(info, 3_900_000, false);
        m.menu = true;
        a.mv = Some(m);
        cx.notify();
    });
    let mut bad = Vec::new();
    for (w, h) in SIZES {
        resize(cx, w, h);
        for name in ["mv-layer", "mv-pic"] {
            let b = cx.debug_bounds(name).expect("the player is drawn");
            if b.size != size(px(w), px(h)) {
                bad.push(format!("{w}x{h}: {name} does not fill the window: {b:?}"));
            }
        }
        for name in ["mv-play", "mv-scrub", "mv-close"] {
            if cx.debug_bounds(name).is_none() {
                bad.push(format!("{w}x{h}: {name} is missing"));
            }
        }
        check(
            cx,
            w,
            h,
            &[
                "mv-close",
                "mv-scrub",
                "mv-vol",
                "mv-back",
                "mv-play",
                "mv-fwd",
                "mv-quality",
                "mv-pip",
                "mv-fs",
            ],
            &mut bad,
        );
        check(
            cx,
            w,
            h,
            &["mv-player-title", "mv-player-artist", "mv-close", "mv-scrub"],
            &mut bad,
        );
        check(cx, w, h, &["mv-local-menu", "mv-quality"], &mut bad);
        if let Some(s) = cx.debug_bounds("mv-spinner") {
            let off = (s.center().x - px(w / 2.)).abs().max((s.center().y - px(h / 2.)).abs());
            if off > px(1.5) {
                bad.push(format!("{w}x{h}: the spinner is off centre: {s:?}"));
            }
        }
    }
    report(bad);
}

#[gpui::test]
fn the_video_page_fits_every_window_shape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    crate::mv::remember(crate::mv::MvInfo {
        id: "v1".into(),
        name: "Kesariya (From \"Brahmastra\")".into(),
        artist: "Pritam, Arijit Singh & Amitabh Bhattacharya".into(),
        genre: "Bollywood".into(),
        year: "2022".into(),
        isrc: "XX1234567890".into(),
        duration_ms: 200_000,
    });
    app.update_in(cx, |app, _, cx| {
        let page = page_of("A Video", Some(item("music-videos", 0)));
        ready(app, Source::MusicVideo("v1".into(), "A Video".into()), page, cx);
    });
    let mut bad = Vec::new();
    for (w, h) in SIZES {
        resize(cx, w, h);
        let (Some(card), Some(title), Some(artist)) =
            (cx.debug_bounds("mv-card"), cx.debug_bounds("mv-title"), cx.debug_bounds("mv-artist"))
        else {
            bad.push(format!("{w}x{h}: the head of the page is not drawn"));
            continue;
        };
        for (n, b) in [("card", card), ("title", title), ("artist", artist)] {
            if b.left() < px(0.) || b.right() > px(w + 0.5) {
                bad.push(format!("{w}x{h}: the {n} runs off the side: {b:?}"));
            }
        }
        if !apart(card, title) || !apart(card, artist) || !apart(title, artist) {
            bad.push(format!("{w}x{h}: card, title and artist overlap: {card:?} {title:?} {artist:?}"));
        }
        if title.size.width < px(120.) {
            bad.push(format!("{w}x{h}: the title is squeezed to {:?}", title.size.width));
        }
    }
    report(bad);
}

#[gpui::test]
fn every_page_and_the_player_bar_draw_at_every_window_shape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(1));
        cx.notify();
    });
    let pages = [
        (Source::Home, None),
        (Source::New, None),
        (Source::Radio, None),
        (Source::Library("songs"), None),
        (Source::Library("albums"), None),
        (Source::Album("a".into()), Some("albums")),
        (Source::Artist("a".into()), Some("artists")),
        (Source::Playlist("p".into(), "P".into()), Some("playlists")),
        (Source::Search("term".into()), None),
    ];
    let mut bad = Vec::new();
    for (src, head) in pages {
        app.update_in(cx, |a, _, cx| ready(a, src.clone(), page_of("Page", head.map(|k| item(k, 0))), cx));
        for (w, h) in SIZES {
            resize(cx, w, h);
            let names = [
                "transport-shuffle",
                "transport-prev",
                "transport-next",
                "transport-repeat",
                "bar-dots",
                "bar-station",
            ];
            if (w, h) == SIZES[0] {
                assert!(cx.debug_bounds("transport-prev").is_some(), "the player bar is drawn on {src:?}");
            }
            let mut here = Vec::new();
            check(cx, w, h, &names, &mut here);
            bad.extend(here.into_iter().map(|p| format!("{:?} {p}", src)));
        }
    }
    bad.truncate(40);
    report(bad);
}

#[gpui::test]
fn settings_stay_inside_every_window_shape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.settings = Some(0);
        cx.notify();
    });
    let mut bad = Vec::new();
    for (w, h) in SIZES {
        resize(cx, w, h);
        check(cx, w, h, &["settings-sheet"], &mut bad);
    }
    report(bad);
}

/// Every width from a narrow tile to a 4K screen, at several heights, so no breakpoint hides between the fixed shapes.
fn sweep() -> impl Iterator<Item = (f32, f32)> {
    [240., 300., 450., 720., 1080., 2160.]
        .into_iter()
        .flat_map(|h| (0..).map(|i| 320. + 23. * i as f32).take_while(|&w| w <= 3840.).map(move |w| (w, h)))
}

#[gpui::test]
fn the_video_page_and_player_fit_at_every_width(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let info = crate::mv::MvInfo {
        id: "v1".into(),
        name: "Supercalifragilisticexpialidocious_without_a_single_space_to_wrap_at".into(),
        artist: "Pritam, Arijit Singh & Amitabh Bhattacharya".into(),
        genre: "Bollywood".into(),
        year: "2022".into(),
        isrc: "XX1234567890".into(),
        duration_ms: 36_000_000,
    };
    crate::mv::remember(info.clone());
    app.update_in(cx, |app, _, cx| {
        let page = page_of("A Video", Some(item("music-videos", 0)));
        ready(app, Source::MusicVideo("v1".into(), "A Video".into()), page, cx);
    });
    let mut bad = Vec::new();
    for (w, h) in sweep() {
        resize(cx, w, h);
        for name in ["mv-card", "mv-title", "mv-artist"] {
            match cx.debug_bounds(name) {
                Some(b) if b.left() >= px(0.) && b.right() <= px(w + 0.5) && b.size.width >= px(120.) => {}
                b => bad.push(format!("page {w}x{h}: {name} {b:?}")),
            }
        }
    }
    app.update_in(cx, |a, _, cx| {
        let mut m = super::mv::tests::waiting(info, 36_000_000, false);
        m.menu = true;
        a.mv = Some(m);
        cx.notify();
    });
    for (w, h) in sweep() {
        resize(cx, w, h);
        check(
            cx,
            w,
            h,
            &[
                "mv-close",
                "mv-scrub",
                "mv-vol",
                "mv-back",
                "mv-play",
                "mv-fwd",
                "mv-quality",
                "mv-pip",
                "mv-fs",
            ],
            &mut bad,
        );
        check(
            cx,
            w,
            h,
            &["mv-player-title", "mv-player-artist", "mv-close", "mv-scrub"],
            &mut bad,
        );
        check(cx, w, h, &["mv-local-menu", "mv-quality"], &mut bad);
    }
    bad.truncate(40);
    report(bad);
}

#[gpui::test]
fn the_side_panel_menus_and_classic_layout_fit_every_window_shape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.now = Some(playing_now(1));
        a.queue = (0..6).map(|n| item("songs", n)).collect();
        ready(a, Source::Home, page_of("Home", None), cx);
    });
    let mut bad = Vec::new();
    let transport = ["transport-shuffle", "transport-prev", "transport-next", "transport-repeat"];
    // (side panel, context menu open, the newer layout)
    for (panel, menu, redesign) in [(1, false, true), (2, false, true), (0, true, true), (0, false, false), (1, false, false)] {
        app.update_in(cx, |a, _, cx| {
            a.panel = panel;
            a.redesign = redesign;
            a.menu = menu.then(|| (gpui::point(px(300.), px(200.)), item("songs", 1)));
            cx.notify();
        });
        for (w, h) in SIZES {
            resize(cx, w, h);
            let mut here = Vec::new();
            check(cx, w, h, &transport, &mut here);
            check(cx, w, h, &["panel-body"], &mut here);
            check(cx, w, h, &["menu-play"], &mut here);
            if (w, h) == SIZES[0] && redesign {
                for (want, name) in [(panel != 0, "panel-body"), (menu, "menu-play")] {
                    assert!(!want || cx.debug_bounds(name).is_some(), "{name} is drawn (new layout {redesign})");
                }
            }
            bad.extend(here.into_iter().map(|p| format!("panel {panel} menu {menu} new {redesign}: {p}")));
        }
    }
    bad.truncate(40);
    report(bad);
}

#[gpui::test]
fn the_downloads_card_fits_every_window_shape(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    app.update_in(cx, |a, _, cx| {
        a.dl.open = true;
        ready(a, Source::Home, page_of("Home", None), cx);
    });
    let mut bad = Vec::new();
    for (w, h) in SIZES {
        resize(cx, w, h);
        assert!(cx.debug_bounds("dl-card").is_some(), "the card is drawn at {w}x{h}");
        check(cx, w, h, &["dl-card"], &mut bad);
    }
    report(bad);
}

/// Widths on both sides of every one the layout changes at: the sidebar (900), the brick columns (1000, 1260, 1580),
/// the table columns (452, 592, 712, 832, and 665, 805, 1045 beside the sidebar) and the shelf columns (836, 1136,
/// 1049, 1349), each also with the 320 the side panel takes; and the narrowest and widest.
fn edge_widths() -> Vec<f32> {
    let edges = [452., 520., 592., 665., 712., 805., 832., 836., 900., 1000., 1045., 1049., 1136., 1260., 1349., 1580.];
    let mut w: Vec<f32> = edges.iter().flat_map(|&e| [e, e + 320.]).flat_map(|e| [e - 1., e, e + 1.]).collect();
    w.extend([320., 3840.]);
    w.sort_by(f32::total_cmp);
    w.dedup();
    w
}

/// Every state crossed with every size above. Widths and heights are decided separately by the layout, so each is
/// crossed with the states on its own. Slow (minutes): `cargo test -- --ignored every_combination`.
#[gpui::test]
#[ignore = "exhaustive: run by name"]
fn every_combination_of_state_and_window_size(cx: &mut TestAppContext) {
    let (app, cx) = open(cx);
    let mut sizes: Vec<(f32, f32)> = edge_widths().into_iter().map(|w| (w, 800.)).collect();
    // heights around the menus (290, 378) and the downloads card (500), and the extremes
    for h in [240., 289., 291., 379., 499., 501., 1080., 2160.] {
        sizes.extend([(320., h), (1400., h)]);
    }
    let pages = [
        (Source::Home, None),
        (Source::New, None),
        (Source::Radio, None),
        (Source::Library("songs"), None),
        (Source::Library("albums"), None),
        (Source::Album("a".into()), Some("albums")),
        (Source::Artist("a".into()), Some("artists")),
        (Source::Playlist("p".into(), "P".into()), Some("playlists")),
        (Source::MusicVideo("v".into(), "V".into()), Some("music-videos")),
        (Source::Search("term".into()), None),
    ];
    let overlays = ["none", "menu", "downloads", "settings", "account", "sort"];
    let mut bad = std::collections::BTreeSet::new();
    let mut frames = 0u64;
    for (src, head) in pages {
        app.update_in(cx, |a, _, cx| ready(a, src.clone(), page_of("Page", head.map(|k| item(k, 0))), cx));
        for redesign in [true, false] {
            for panel in [0, 1, 2] {
                // closed, open (hides itself when narrow), pinned open
                for (side, pinned) in [(false, false), (true, false), (true, true)] {
                    for overlay in overlays {
                        for playing in [false, true] {
                            app.update_in(cx, |a, _, cx| {
                                a.redesign = redesign;
                                a.panel = panel;
                                a.sidebar_open = side;
                                a.sidebar_pinned = pinned;
                                a.menu = (overlay == "menu")
                                    .then(|| (gpui::point(px(300.), px(200.)), item("songs", 1)));
                                a.dl.open = overlay == "downloads";
                                a.settings = (overlay == "settings").then_some(0);
                                a.acct_menu = overlay == "account";
                                a.sort_menu = overlay == "sort";
                                a.now = playing.then(|| playing_now(1));
                                cx.notify();
                            });
                            for &(w, h) in &sizes {
                                resize(cx, w, h);
                                frames += 1;
                                let mut here = Vec::new();
                                check(
                                    cx,
                                    w,
                                    h,
                                    &["transport-shuffle", "transport-prev", "transport-next", "transport-repeat"],
                                    &mut here,
                                );
                                for name in ["dl-card", "settings-sheet", "menu-play"] {
                                    check(cx, w, h, &[name], &mut here);
                                }
                                for p in here {
                                    bad.insert(format!("{p} (new {redesign}, panel {panel}, {overlay})"));
                                }
                            }
                        }
                    }
                }
            }
        }
        eprintln!("{src:?}: {frames} frames, {} problems so far", bad.len());
    }
    report(bad.into_iter().take(60).collect());
}

#[gpui::test]
fn the_video_pages_placeholder_follows_the_wide_and_compact_layouts(cx: &mut TestAppContext) {
    let (app, cx) = super::render_tests::open(cx);
    app.update(cx, |app, cx| {
        app.source = crate::load::Source::MusicVideo("1".into(), "x".into());
        app.state = super::State::Loading;
        cx.notify();
    });
    for (w, wide) in [(1400., true), (600., false), (1400., true)] {
        cx.simulate_resize(size(px(w), px(800.)));
        cx.run_until_parked();
        let card = cx.debug_bounds("sk-mv-card").expect("card");
        let text = cx.debug_bounds("sk-mv-text").expect("text");
        assert_eq!(text.origin.x >= card.right(), wide, "{w}: beside");
        assert_eq!(text.origin.y >= card.bottom(), !wide, "{w}: under");
        assert!(f32::from(card.right()) <= w, "{w}: the picture fits");
    }
}
