//! Keyboard shortcuts and the Settings dropdowns, by what they change.

use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};

use super::render_tests::{open, playing_now};
use crate::engine::fake;

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
    }
}

fn sent(path: &str) -> Vec<Option<serde_json::Value>> {
    fake::SEEN
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.1 == path)
        .map(|r| r.2.clone())
        .collect()
}

#[gpui::test]
fn every_shortcut_does_what_its_name_says(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    super::keys::reset();
    crate::prefs::remove("hotkeys");
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    app.update_in(cx, |a, w, cx| {
        a.now = Some(playing_now(1));
        a.volume = 50;
        w.focus(&a.shell, cx);
        cx.notify();
    });
    settle(cx);
    let press = |cx: &mut VisualTestContext, k: &str| {
        cx.simulate_keystrokes(k);
        settle(cx);
    };
    press(cx, "up");
    app.read_with(cx, |a, _| assert_eq!(a.volume, 55));
    press(cx, "down");
    press(cx, "down");
    app.read_with(cx, |a, _| assert_eq!((a.volume, a.muted), (45, false)));
    assert!(sent("/api/v1/vlc/volume").len() >= 3);
    press(cx, "s");
    app.read_with(cx, |a, _| assert!(a.shuffle));
    press(cx, "r");
    press(cx, "r");
    app.read_with(cx, |a, _| assert_eq!(a.repeat, 2));
    press(cx, "r");
    app.read_with(cx, |a, _| assert_eq!(a.repeat, 0));
    press(cx, "l");
    app.read_with(cx, |a, _| assert_eq!(a.panel, 2));
    press(cx, "q");
    app.read_with(cx, |a, _| assert_eq!(a.panel, 1));
    press(cx, "q");
    app.read_with(cx, |a, _| assert_eq!(a.panel, 0));
    let before = sent("/api/v1/vlc/seek").len();
    press(cx, "right");
    press(cx, "left");
    assert_eq!(sent("/api/v1/vlc/seek").len(), before + 2);
    press(cx, "m");
    app.read_with(cx, |a, _| assert!(a.muted));
    press(cx, "space");
    press(cx, "f");
    press(cx, "ctrl-right");
    press(cx, "ctrl-left");
    // Switched off, a key does nothing.
    crate::prefs::set("hotkeys", false.into());
    let shuffle = app.read_with(cx, |a, _| a.shuffle);
    press(cx, "s");
    app.read_with(cx, |a, _| assert_eq!(a.shuffle, shuffle));
    crate::prefs::remove("hotkeys");
}

#[gpui::test]
fn a_choice_in_a_settings_dropdown_is_saved(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    for k in [
        "lossless",
        "streaming_quality",
        "xf_mode",
        "appearance",
        "output_device",
        "dl-quality",
    ] {
        crate::prefs::remove(k);
    }
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1300.), px(2400.)));
    let audio = super::settings::TABS.iter().position(|t| t.0 == "Audio");
    app.update(cx, |a, cx| {
        a.settings = audio;
        a.audio_devices = vec![("hw:1".into(), "DAC".into())];
        cx.notify();
    });
    settle(cx);
    let click = |cx: &mut VisualTestContext, tag: &'static str| {
        let b = cx.debug_bounds(tag).unwrap_or_else(|| panic!("{tag} is not drawn"));
        cx.simulate_click(b.center(), Modifiers::none());
        settle(cx);
    };
    // The button opens its menu and closes it again.
    click(cx, "dd-quality");
    app.read_with(cx, |a, _| assert_eq!(a.drop.open, Some("dd-quality")));
    click(cx, "dd-quality");
    app.read_with(cx, |a, _| assert_eq!(a.drop.open, None));
    click(cx, "dd-quality");
    click(cx, "dd-quality-0");
    assert!(!crate::prefs::get_bool("lossless", true));
    assert_eq!(
        crate::prefs::get_str("streaming_quality").as_deref(),
        Some("high-quality")
    );
    app.read_with(cx, |a, _| assert_eq!(a.drop_choices("dd-quality").1, "high-quality"));
    click(cx, "dd-quality");
    click(cx, "dd-quality-2");
    assert!(crate::prefs::get_bool("lossless", false));
    // A press elsewhere closes the menu without choosing.
    click(cx, "dd-quality");
    cx.simulate_click(gpui::point(px(5.), px(5.)), Modifiers::none());
    settle(cx);
    app.read_with(cx, |a, _| assert_eq!(a.drop.open, None));
    app.update(cx, |a, cx| {
        a.drop_pick("dd-crossfade", "manual".into(), cx);
        a.drop_pick("dd-appearance", "light".into(), cx);
        a.drop_pick("dd-target", "Harman".into(), cx);
        a.drop_pick("dd-dlquality", "aac".into(), cx);
        a.drop_pick("dd-device", "hw:1".into(), cx);
    });
    settle(cx);
    app.read_with(cx, |a, _| {
        assert_eq!(a.drop_choices("dd-crossfade").1, "manual");
        assert_eq!(a.drop_choices("dd-appearance").1, "light");
        assert_eq!(a.drop_choices("dd-target").1, "Harman");
        assert_eq!(a.drop_choices("dd-device").1, "hw:1");
    });
    // A device that has gone reads as the default, and picking the default forgets the choice.
    crate::prefs::set("output_device", "gone".into());
    app.read_with(cx, |a, _| assert_eq!(a.drop_choices("dd-device").1, ""));
    app.update(cx, |a, cx| a.drop_pick("dd-device", String::new(), cx));
    assert_eq!(crate::prefs::get_str("output_device"), None);
    for k in ["lossless", "streaming_quality", "xf_mode", "appearance", "dl-quality"] {
        crate::prefs::remove(k);
    }
}

#[gpui::test]
fn the_desktop_media_controls_drive_the_player(cx: &mut TestAppContext) {
    use crate::mpris::{Cmd, track_path};
    let _l = crate::prefs::test_lock();
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    app.update(cx, |a, cx| {
        a.queue = (0..3).map(|n| super::render_tests::item("songs", n)).collect();
        a.queue_pos = 0;
        a.now = Some(playing_now(0));
        a.on_mpris(Cmd::Play, cx);
        assert!(a.now.as_ref().is_some_and(|n| n.playing));
        a.on_mpris(Cmd::Pause, cx);
        assert!(a.now.as_ref().is_some_and(|n| !n.playing));
        a.on_mpris(Cmd::Play, cx);
        a.on_mpris(Cmd::PlayPause, cx);
        assert!(a.now.as_ref().is_some_and(|n| !n.playing));
        a.on_mpris(Cmd::SetShuffle(true), cx);
        assert!(a.shuffle);
        a.on_mpris(Cmd::SetShuffle(false), cx);
        for (mode, repeat) in [("Playlist", 1), ("Track", 2), ("None", 0)] {
            a.on_mpris(Cmd::SetLoop(mode.into()), cx);
            assert_eq!(a.repeat, repeat, "{mode}");
        }
        a.on_mpris(Cmd::SetVolume(2.), cx);
        assert_eq!((a.volume, a.muted), (100, false));
        a.on_mpris(Cmd::SetVolume(0.), cx);
        assert!(a.muted);
    });
    cx.run_until_parked();
    let before = sent("/api/v1/vlc/seek").len();
    app.update(cx, |a, cx| {
        // Only the track that is playing, and only inside it.
        a.on_mpris(Cmd::SetPosition(track_path("another"), 1_000_000), cx);
        a.on_mpris(Cmd::SetPosition(track_path("songs0"), -1), cx);
        a.on_mpris(Cmd::SetPosition(track_path("songs0"), 900_000_000), cx);
        a.on_mpris(Cmd::SetPosition(track_path("songs0"), 90_000_000), cx);
    });
    cx.run_until_parked();
    assert_eq!(sent("/api/v1/vlc/seek").len(), before + 1);
    app.update(cx, |a, cx| a.on_mpris(Cmd::SeekBy(-500_000_000), cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.as_ref().is_some_and(|n| n.pos_ms < 1000)));
    app.update(cx, |a, cx| {
        a.on_mpris(Cmd::Next, cx);
        assert_eq!(a.queue_pos, 1);
        a.on_mpris(Cmd::Previous, cx);
    });
    cx.run_until_parked();
    app.update(cx, |a, cx| a.on_mpris(Cmd::SeekBy(900_000_000), cx));
    cx.run_until_parked();
    app.update(cx, |a, cx| a.on_mpris(Cmd::Stop, cx));
    cx.run_until_parked();
    app.read_with(cx, |a, _| assert!(a.now.is_none()));
    assert!(!sent("/api/v1/vlc/stop").is_empty());
}

#[gpui::test]
fn signing_out_and_forgetting_the_device_clear_what_the_account_showed(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    // An engine that fails leaves the sign-out for a fresh one, and the app restarts to get it.
    for (forget, answer, said) in [
        (true, 200, Some("This device was forgotten")),
        (true, 500, None),
        (false, 200, None),
        (false, 500, None),
    ] {
        crate::engine::clear_restart_request();
        let _e = fake::install(move |_, _, _| Some((answer, "{}".into())));
        let (app, cx) = open(cx);
        crate::prefs::set("apple_id", "a@b.test".into());
        app.update(cx, |a, cx| {
            a.now = Some(playing_now(1));
            a.playlists = vec![("p".into(), "P".into())];
            a.leave_account(forget, cx);
        });
        cx.run_until_parked();
        assert_eq!(crate::prefs::get_str("apple_id"), None);
        if answer != 200 {
            // The message comes first, and the restart after there was time to read it.
            app.read_with(cx, |a, _| assert!(a.toast.as_ref().is_some_and(|t| t.contains("Restarting Adam"))));
            assert!(!crate::engine::restart_requested());
            cx.executor().advance_clock(std::time::Duration::from_secs(2));
            cx.run_until_parked();
        }
        assert_eq!(crate::engine::restart_requested(), answer != 200);
        assert_eq!(crate::engine::sign_out_pending(), answer != 200);
        let _ = std::fs::remove_dir_all(crate::engine::drm_base_dir());
        app.read_with(cx, |a, _| {
            assert_eq!(a.now.is_none(), answer == 200);
            if answer == 200 {
                assert_eq!(
                    a.toast.as_ref().map(|t| format!("{t:?}").contains(said.unwrap_or("-"))),
                    said.map(|_| true)
                );
            }
        });
        let path = if forget {
            "/api/v1/drm/forget-device"
        } else {
            "/api/v1/drm/logout"
        };
        assert!(!sent(path).is_empty(), "{path}");
        if answer == 200 {
            assert!(!sent("/api/v1/vlc/stop").is_empty(), "the song does not play on without its controls");
        }
    }
}

/// Once FairPlay has run, this process cannot sign in again: signing out starts a fresh one.
#[gpui::test]
fn signing_out_after_fairplay_ran_restarts_the_app(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    crate::engine::clear_restart_request();
    let _e = fake::install(|_, path, _| {
        Some(if path.contains("/drm/status") { (200, r#"{"state":{"fairplay":"ready"}}"#.into()) } else { (200, "{}".into()) })
    });
    let (app, cx) = open(cx);
    app.update(cx, |a, cx| a.leave_account(false, cx));
    cx.run_until_parked();
    assert!(crate::engine::restart_requested());
    crate::engine::clear_restart_request();
}

#[test]
fn the_engine_helpers_read_their_answers() {
    let _e = fake::install(|_, p, _| {
        Some(match p.split('?').next().unwrap_or(p) {
            "/api/v1/audioanalysis/1" => (200, r#"{"fadeOut":{"startMs":1000,"endMs":60000}}"#.into()),
            "/api/v1/audioanalysis/2" => (200, r#"{"fadeOut":{"startMs":5,"endMs":5}}"#.into()),
            "/api/v1/drm/status" => (200, r#"{"available":true}"#.into()),
            _ => (200, "{}".into()),
        })
    });
    assert_eq!(crate::engine::analysis_fade_ms("1", "us"), Some(12_000));
    assert_eq!(crate::engine::analysis_fade_ms("2", "us"), None);
    assert_eq!(crate::engine::drm_status().map(|v| v["available"] == true), Some(true));
    crate::engine::sign_in_unattended("a@b.test", "not-a-real-one").unwrap();
    assert!(crate::engine::forget_device());
    assert!(crate::engine::set_mv_cache_ttl(30));
    assert!(crate::engine::clear_mv_cache());
    let body = sent("/api/v1/drm/authenticate").pop().flatten().unwrap();
    assert_eq!(body["unattended"], true);
}

#[gpui::test]
fn a_station_starts_from_the_song_that_is_playing(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    app.update(cx, |a, cx| {
        a.create_station(cx);
        assert!(a.toast.is_none());
        a.now = Some(playing_now(7));
        a.create_station(cx);
        a.queue = vec![super::render_tests::item("songs", 7)];
        a.queue_pos = 0;
        a.create_station(cx);
        a.start_station(&super::render_tests::item("apple-curators", 1), cx);
        assert!(a.toast.is_some(), "there is no station for a curator");
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_search_boxes_take_typing_pasting_and_escape(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    app.update_in(cx, |a, w, cx| {
        super::render_tests::ready(
            a,
            crate::load::Source::Library("songs"),
            super::render_tests::page_of("Songs", None),
            cx,
        );
        w.focus(&a.songs_focus, cx);
    });
    settle(cx);
    let press = |cx: &mut VisualTestContext, k: &str| {
        cx.simulate_keystrokes(k);
        settle(cx);
    };
    press(cx, "a");
    press(cx, "b");
    press(cx, "backspace");
    app.read_with(cx, |a, _| assert_eq!(a.songs_q, "a"));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("bc\nsecond line".into()));
    press(cx, "ctrl-v");
    app.read_with(cx, |a, _| assert_eq!(a.songs_q, "abc", "only the first line is pasted"));
    press(cx, "ctrl-x");
    press(cx, "escape");
    app.read_with(cx, |a, _| assert_eq!(a.songs_q, ""));
    // The sort menu draws over the songs.
    app.update_in(cx, |a, _, cx| {
        a.sort_menu = true;
        cx.notify();
    });
    settle(cx);
    // The catalog search box.
    app.update_in(cx, |a, w, cx| {
        a.sort_menu = false;
        a.source = crate::load::Source::Search(String::new());
        w.focus(&a.focus, cx);
        cx.notify();
    });
    settle(cx);
    press(cx, "h");
    press(cx, "i");
    press(cx, "backspace");
    app.read_with(cx, |a, _| assert_eq!(a.query, "h"));
    press(cx, "ctrl-v");
    app.read_with(cx, |a, _| assert_eq!(a.query, "hbc"));
    press(cx, "escape");
    press(cx, "escape");
    app.read_with(cx, |a, _| assert_eq!(a.query, ""));
}

#[gpui::test]
fn escape_closes_what_is_on_top_and_the_zoom_keys_change_the_scale(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    let (app, cx) = open(cx);
    let press = |cx: &mut VisualTestContext, k: &str| {
        app.update_in(cx, |a, w, cx| w.focus(&a.shell, cx));
        settle(cx);
        cx.simulate_keystrokes(k);
        settle(cx);
    };
    press(cx, "ctrl-,");
    app.read_with(cx, |a, _| assert_eq!(a.settings, Some(0)));
    press(cx, "escape");
    app.read_with(cx, |a, _| assert_eq!(a.settings, None));
    app.update(cx, |a, _| a.acct_menu = true);
    press(cx, "escape");
    app.read_with(cx, |a, _| assert!(!a.acct_menu));
    app.update(cx, |a, _| a.np.open = true);
    press(cx, "escape");
    app.read_with(cx, |a, _| assert!(!a.np.open));
    press(cx, "ctrl-0");
    let base = crate::theme::scale();
    press(cx, "ctrl-=");
    assert!(crate::theme::scale() > base);
    press(cx, "ctrl--");
    press(cx, "ctrl--");
    assert!(crate::theme::scale() < base);
    press(cx, "ctrl-0");
    assert_eq!(crate::theme::scale(), 1.0);
}

#[gpui::test]
fn the_quick_eq_switch_and_the_sort_menu_change_what_they_name(cx: &mut TestAppContext) {
    let _l = crate::prefs::test_lock();
    let _net = crate::load::nettest::start(false, |_, _| (404, Vec::new()));
    let _e = fake::install(|_, _, _| Some((200, "{}".into())));
    crate::prefs::set("showEqButton", true.into());
    crate::prefs::set("eq_setup", true.into());
    crate::prefs::set("eq", false.into());
    let (app, cx) = open(cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    app.update_in(cx, |a, _, cx| {
        super::render_tests::ready(
            a,
            crate::load::Source::New,
            super::render_tests::page_of("New", None),
            cx,
        );
    });
    settle(cx);
    let at = cx.debug_bounds("eq-quick-bar").expect("the switch is drawn").center();
    cx.simulate_click(at, Modifiers::none());
    settle(cx);
    assert!(crate::prefs::get_bool("eq", false));
    app.update_in(cx, |a, _, cx| {
        super::render_tests::ready(
            a,
            crate::load::Source::Library("songs"),
            super::render_tests::page_of("Songs", None),
            cx,
        );
    });
    settle(cx);
    // The menu lists the columns, then the directions; a click outside closes it.
    let pick = |cx: &mut VisualTestContext, y: f32| {
        app.update(cx, |a, cx| {
            a.sort_menu = true;
            cx.notify();
        });
        settle(cx);
        cx.simulate_click(gpui::point(px(847.), px(y)), Modifiers::none());
        settle(cx);
        app.read_with(cx, |a, _| {
            assert!(!a.sort_menu);
            a.songs_sort
        })
    };
    let seen: std::collections::HashSet<_> = (0..14).map(|n| pick(cx, 60. + 20. * n as f32)).collect();
    assert!(seen.len() >= 3, "different rows sort differently: {seen:?}");
    for k in ["showEqButton", "eq_setup", "eq"] {
        crate::prefs::remove(k);
    }
}

#[gpui::test]
fn the_full_screen_key_acts_only_while_a_video_is_up(cx: &mut TestAppContext) {
    let (app, cx) = cx.add_window_view(|_, cx| crate::view::App::bare(crate::load::Source::Home, true, "T".into(), cx));
    let press = gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("f11").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    app.update_in(cx, |app, window, cx| {
        assert!(!app.hotkey(&press, window, cx), "nothing to fill the screen with");
        app.mv = Some(crate::view::mv::tests::waiting(Default::default(), 1000, true));
        assert!(app.hotkey(&press, window, cx));
    });
}
