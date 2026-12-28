//! The tray commands, a second launch's messages, the mini player and links, driven through channels on the headless
//! platform (no tray service and no socket are involved).

use std::sync::mpsc::channel;

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::Value;

use super::*;

fn open(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    crate::prefs::set("history", Value::Bool(false));
    cx.add_window_view(|_, cx| App::bare(Source::New, true, "Tester".into(), cx))
}

fn playing() -> Now {
    let mut n = crate::view::render_tests::playing_now(1);
    n.subtitle = "Band \u{2014} Album".into();
    n
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.executor().advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn tray_commands_and_second_launch_messages_act_on_the_app(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    let (tray_tx, tray_rx) = channel();
    let (msg_tx, msg_rx) = channel();
    app.update_in(cx, |a, w, cx| {
        a.desk.tray_rx = Some(tray_rx);
        a.desk.inst_rx = Some(msg_rx);
        a.desk.window = Some(w.window_handle());
        a.now = Some(playing());
        cx.notify();
    });
    for c in [TrayCmd::PlayPause, TrayCmd::Next, TrayCmd::Previous] {
        tray_tx.send(c).unwrap();
    }
    msg_tx.send(Msg::Show).unwrap();
    msg_tx
        .send(Msg::Link("https://example.invalid/nothing".into()))
        .unwrap();
    app.update(cx, |a, cx| a.desk_tick(cx));
    app.read_with(cx, |a, _| {
        assert_eq!(a.toast.as_deref(), Some("That link is not one Adam can open"));
        assert!(
            a.desk.window.is_some(),
            "a second launch leaves a shown window where it is"
        );
    });
    // Toggle hides a shown window, remembering where it was, and shows a hidden one.
    let before = cx.update(|_, cx| cx.windows().len());
    tray_tx.send(TrayCmd::Toggle).unwrap();
    app.update(cx, |a, cx| a.desk_tick(cx));
    app.read_with(cx, |a, _| assert!(a.desk.window.is_none() && a.desk.bounds.is_some()));
    cx.cx.run_until_parked();
    assert_eq!(cx.cx.update(|cx| cx.windows().len()), before - 1);
    cx.cx
        .update(|cx| app.update(cx, |a, cx| a.on_tray(TrayCmd::Toggle, cx)));
    cx.cx.run_until_parked();
    assert_eq!(cx.cx.update(|cx| cx.windows().len()), before);
    cx.cx.update(|cx| {
        app.update(cx, |a, cx| {
            assert!(a.desk.window.is_some());
            a.on_tray(TrayCmd::Quit, cx);
        })
    });
}

#[gpui::test]
fn the_mini_player_mirrors_the_song_and_its_buttons_bring_the_window_back(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    crate::prefs::remove("miniart");
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    let art = std::env::temp_dir().join(format!("adam-desk-tint-{}.png", std::process::id()));
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
        .save(&art)
        .unwrap();
    app.update_in(cx, |a, w, cx| {
        a.desk.window = Some(w.window_handle());
        let idle = a.mini_state();
        assert!(idle.idle && idle.title.is_empty());
        let mut n = playing();
        n.art = Some(art.clone());
        a.now = Some(n);
        a.loved.insert("songs1".into(), true);
        let s = a.mini_state();
        assert_eq!(
            (s.title.as_str(), s.artist.as_str(), s.loved),
            ("songs 1", "Band", Some(true))
        );
        let tint = s.tint.expect("a red cover gives a tint");
        assert!(tint >> 16 > (tint >> 8 & 0xff), "{tint:06x} is reddish");
        assert_eq!(a.mini_state().tint, Some(tint), "kept for the same cover");
        a.toggle_mini(w, cx);
        cx.notify();
    });
    cx.cx.run_until_parked();
    let mini = app.read_with(cx, |a, _| a.desk.mini.expect("the mini player is open"));
    app.read_with(cx, |a, _| assert!(a.desk.window.is_none() && a.desk.hid_for_mini));
    // A change of the player reaches the mini window.
    cx.cx.update(|cx| {
        app.update(cx, |a, cx| {
            a.volume = 33;
            a.sync_mini(cx);
            a.sync_mini(cx);
            a.enter_mini(cx);
        })
    });
    assert_eq!(cx.cx.update(|cx| mini.read(cx).unwrap().s.volume), 33);
    cx.cx.update(|cx| app.update(cx, |a, cx| a.leave_mini(cx)));
    cx.cx.run_until_parked();
    cx.cx.update(|cx| {
        app.update(cx, |a, _| {
            assert!(a.desk.mini.is_none() && !a.desk.hid_for_mini && a.desk.window.is_some())
        })
    });
    // A mini window closed behind the app's back is forgotten and the main window returns.
    cx.cx.update(|cx| {
        let main = app.read(cx).desk.window.expect("the main window");
        main.update(cx, |_, window, cx| app.update(cx, |a, cx| a.toggle_mini(window, cx))).unwrap();
    });
    cx.cx.run_until_parked();
    let mini = cx.cx.update(|cx| app.read(cx).desk.mini.expect("open again"));
    cx.cx
        .update(|cx| mini.update(cx, |_, window, _| window.remove_window()).unwrap());
    cx.cx.update(|cx| {
        app.update(cx, |a, cx| {
            a.volume = 12;
            a.sync_mini(cx);
            assert!(a.desk.mini.is_none());
        })
    });
    cx.cx.run_until_parked();
    cx.cx.update(|cx| assert!(app.read(cx).desk.window.is_some()));
    let _ = std::fs::remove_file(art);
}

#[gpui::test]
fn a_favourite_the_page_loaded_shows_on_the_mini_player(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let (app, cx) = open(cx);
    app.update(cx, |a, _| {
        a.state = crate::view::State::Ready(std::sync::Arc::new(crate::load::Loaded {
            page: std::sync::Arc::new(crate::view::render_tests::page_of("Home", None)),
            art: Default::default(),
            loved: ["songs1".to_owned()].into_iter().collect(),
        }));
        a.now = Some(playing());
        assert_eq!(a.mini_state().loved, Some(true));
        a.loved.insert("songs1".into(), false);
        assert_eq!(a.mini_state().loved, Some(false), "what was chosen here wins");
    });
}

#[gpui::test]
fn links_open_pages_start_them_or_say_why_not(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _net = crate::load::nettest::start(true, |_, p| {
        if p.contains("/songs/111") {
            crate::load::nettest::json(
                r#"{"data":[{"id":"111","attributes":{"name":"One","artistName":"A","durationInMillis":1000},
                    "relationships":{"albums":{"data":[{"id":"999"}]}}}]}"#,
            )
        } else if p.contains("/songs/222") {
            crate::load::nettest::json(r#"{"data":[{"id":"222","attributes":{"name":"Two"}}]}"#)
        } else {
            (404, Vec::new())
        }
    });
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    app.update(cx, |a, cx| a.open_link("adam://open/a/123", cx));
    app.read_with(cx, |a, _| assert_eq!(a.source, Source::Album("123".into())));
    for link in ["adam://play/a/456", "adam://play/p/pl.abc", "adam://play/r/ra.1"] {
        app.update(cx, |a, cx| a.open_link(link, cx));
        settle(cx);
    }
    app.read_with(cx, |a, _| {
        assert!(matches!(a.source, Source::Station(..)), "{:?}", a.source)
    });
    app.update(cx, |a, cx| a.open_link("itms://nothing", cx));
    app.update(cx, |a, cx| a.with_song("111".into(), false, cx));
    settle(cx);
    std::thread::sleep(std::time::Duration::from_millis(100));
    settle(cx);
    app.read_with(cx, |a, _| assert_eq!(a.source, Source::Album("999".into())));
    app.update(cx, |a, cx| a.with_song("222".into(), false, cx));
    settle(cx);
    app.read_with(cx, |a, _| {
        assert_eq!(a.toast.as_deref(), Some("That song has no album page"))
    });
    app.update(cx, |a, cx| a.with_song("333".into(), false, cx));
    settle(cx);
    app.read_with(cx, |a, _| {
        assert_eq!(a.toast.as_deref(), Some("Could not find that song"))
    });
    app.update(cx, |a, cx| a.with_song("111".into(), true, cx));
    settle(cx);
    app.read_with(cx, |a, _| {
        assert!(a.queue.iter().any(|i| i.id == "111" && i.name == "One"))
    });
}

/// Only where the tray is switched off and the runtime folder is a throwaway one: the launcher starts a socket listener.
#[gpui::test]
fn launching_opens_a_window_and_applies_the_links_it_was_given(cx: &mut TestAppContext) {
    let throwaway = std::env::var("XDG_RUNTIME_DIR").is_ok_and(|d| !d.starts_with("/run/"));
    if std::env::var_os("ADAM_NO_TRAY").is_none() || std::env::var_os("ADAM_NO_MPRIS").is_none() || !throwaway {
        return;
    }
    let _l = crate::prefs::test_lock();
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    cx.update(|cx| launch(Source::New, cx, vec![crate::instance::Msg::Link("adam://open/a/5".into())]));
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    crate::instance::cleanup();
}

#[gpui::test]
fn closing_the_window_without_a_tray_quits_the_app(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
    let app = cx.update(|cx| cx.new(|cx| App::bare(Source::New, false, String::new(), cx)));
    cx.update(|cx| open_main(&app, cx));
    cx.run_until_parked();
    let window = cx.update(|cx| cx.windows()[0]);
    let mut vcx = VisualTestContext::from_window(window, cx);
    assert!(vcx.simulate_close(), "nothing keeps it open");
}
