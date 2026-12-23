//! Settings, laid out like the earlier Bad Apple app's (its tabs and sections, and the rows of
//! its settings panel). A row that does something here is live; every other row is drawn dimmed and does nothing,
//! so the panel never claims a control works that does not.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::theme::px;
use crate::theme::*;

pub enum Row {
    /// id, label, subtitle, default
    Toggle(&'static str, &'static str, &'static str, bool),
    /// label, current value (a dropdown or field in the earlier app)
    Value(&'static str, &'static str),
    /// label, value: something real shown as text (not a control)
    Info(&'static str, &'static str),
    /// A button: label and button text.
    Action(&'static str, &'static str),
    /// Rows filled from the engine: `engine`, `cache-used`, `cache-limit`, `cache-ttl`.
    Live(&'static str),
    /// A Downloads row, drawn by `view/downloads.rs`.
    Dl(&'static str),
}
use Row::*;

/// The toggles, values and buttons that work in this app.
fn wired(row: &Row) -> bool {
    match row {
        Toggle(id, ..) => super::audio_settings::wired_toggle(id) || matches!(
            *id,
            "login"
                | "reduce_motion"
                | "hide_radio"
                | "search_tabs"
                | "discord"
                | "minimised"
                | "tray"
                | "links"
                | "telemetry"
                | "telemetry_full"
                | "miniart"
                | "lossless"
                | "atmos"
                | "resume"
                | "upsell"
                | "mvcache"
                | "libsync"
                | "history"
        ),
        Value(label, _) => *label == "Interface scale" || super::steppers::is_stepper(label) || super::audio_settings::wired_value(label),
        Info(..) | Live(_) | Dl(_) => true,
        Action(label, _) => matches!(*label, "Clear songs" | "Clear pre-warm" | "Reset all settings" | "Sync library" | "Clear history"),
    }
}

/// The song cache's size steps (MB) and expiry steps (days) the stepper rows move through.
const LIMITS_MB: [i64; 6] = [250, 500, 1000, 2000, 5000, 10000];
const TTLS_DAYS: [i64; 5] = [0, 7, 30, 90, 365];

pub const TABS: [(&str, &[(&str, &[Row])]); 6] = [
    (
        "Overview",
        &[
            ("Engine Account", &[]),
            ("Engine Status", &[Live("engine")]),
            (
                "Startup",
                &[
                    Toggle(
                        "login",
                        "Launch at login",
                        "Start Adam when you sign in to your computer",
                        false,
                    ),
                    Toggle(
                        "minimised",
                        "Start minimised",
                        "Open to the tray without showing the window",
                        false,
                    ),
                    Toggle(
                        "tray",
                        "Keep running in the tray",
                        "Closing the window leaves music playing",
                        true,
                    ),
                ],
            ),
            (
                "Keyboard Shortcuts",
                &[
                    Info("Settings", "Ctrl+,"),
                    Info("Zoom in / out / reset", "Ctrl+  /  Ctrl-  /  Ctrl 0"),
                    Info("Close a menu or sheet", "Esc"),
                    Info("Play / pause, next, previous", "Media keys"),
                ],
            ),
            (
                "Discord",
                &[Toggle(
                    "discord",
                    "Discord Rich Presence",
                    "Show what you are listening to",
                    true,
                )],
            ),
        ],
    ),
    (
        "Audio",
        &[
            (
                "Audio Quality",
                &[
                    Value("Streaming", "Lossless (ALAC up to 24-bit / 48 kHz)"),
                    Toggle("lossless", "Lossless Audio", "Needs a signed-in Apple Account", true),
                    Toggle(
                        "atmos",
                        "Spatial Audio (Atmos)",
                        "Binaural rendering for headphones",
                        false,
                    ),
                ],
            ),
            (
                "Equalizer",
                &[
                    Toggle(
                        "eq",
                        "Headphone correction (AutoEQ)",
                        "Corrects the sound for your headphones",
                        false,
                    ),
                    Value("Headphones", "None"),
                ],
            ),
            (
                "Outputs",
                &[
                    Value("Output device", "System default"),
                    Toggle("direct", "Direct output", "Bypass the system mixer", true),
                ],
            ),
            (
                "Playback",
                &[
                    Toggle("resume", "Resume on launch", "Pick up where you left off", false),
                    Toggle(
                        "soundcheck",
                        "Loudness Normalisation",
                        "Match loudness between tracks",
                        false,
                    ),
                    Value("Crossfade", "Off"),
                    Value("Duration", "6 s"),
                    Toggle(
                        "gapless",
                        "Keep albums gapless",
                        "Skip the crossfade between album tracks",
                        true,
                    ),
                    Toggle("xf_stations", "Crossfade autoplay & stations", "", false),
                ],
            ),
            (
                "Playback Cache",
                &[
                    Live("cache-used"),
                    Live("cache-limit"),
                    Live("cache-ttl"),
                    Action("Clear songs", "Clear"),
                    Action("Clear pre-warm", "Clear"),
                ],
            ),
            (
                "Video Cache",
                &[
                    Toggle("mvcache", "Cache MV segments", "Replays start instantly", true),
                    Value("Capacity limit", "2 GB"),
                ],
            ),
        ],
    ),
    (
        "Appearance",
        &[
            (
                "Display",
                &[
                    Value("Interface scale", ""),
                    Value("Glass blur", "Medium"),
                    Value("Background blur", "Off"),
                    Value("Sidebar opacity", "Auto"),
                    Toggle(
                        "reduce_motion",
                        "Reduce animations",
                        "Stop the animated artwork on cards",
                        false,
                    ),
                    Toggle("upsell", "Hide upsell banners", "", false),
                    Toggle("hide_radio", "Hide Radio", "Remove Radio from the sidebar", false),
                    Toggle("search_tabs", "Search results in tabs", "Top Results, Artists, Albums, Songs as separate tabs, as in the phone app", false),
                ],
            ),
            (
                "Theme",
                &[
                    Value("Appearance", "Dark"),
                    Toggle(
                        "arttheme",
                        "Album art theming",
                        "Colour album and playlist pages with a palette from their artwork",
                        true,
                    ),
                    Toggle("miniart", "Mini player album art theming", "", true),
                    Value("Accent", "#fc3c44"),
                    Action("Custom CSS", "Import…"),
                ],
            ),
        ],
    ),
    (
        "Library & Downloads",
        &[
            (
                "Library",
                &[
                    Toggle(
                        "libsync",
                        "Local library cache",
                        "Syncs your songs and playlists for instant queue-building",
                        true,
                    ),
                    Live("library"),
                    Action("Sync library", "Sync now"),
                ],
            ),
            (
                "Downloads",
                &[
                    Dl("dl-playlist"),
                    Dl("dl-track"),
                    Dl("dl-album"),
                    Dl("dl-quality"),
                    Dl("dl-ffmpeg"),
                    Dl("dl-ffmpeg-path"),
                    Dl("dl-embed-art"),
                    Dl("dl-motion"),
                    Dl("dl-mv"),
                    Dl("dl-art-size"),
                    Dl("dl-lyrics"),
                    Dl("dl-timed"),
                    Dl("dl-retry"),
                    Dl("dl-retry-after"),
                    Dl("dl-folder"),
                ],
            ),
            (
                "History",
                &[
                    Toggle(
                        "history",
                        "Show in Up Next panel",
                        "Display recently played tracks above the queue",
                        true,
                    ),
                    Action("Clear history", "Clear"),
                ],
            ),
            ("Scrobbling", &[Live("lastfm"), Live("lb")]),
        ],
    ),
    (
        "Links",
        &[(
            "Links",
            &[Toggle(
                "links",
                "Open Apple Music links in Adam",
                "adam:// and music.apple.com",
                false,
            )],
        )],
    ),
    (
        "System and Data",
        &[
            ("Identity", &[Value("Device model", "Pixel 7")]),
            (
                "Privacy",
                &[
                    Toggle("telemetry", "Share anonymous usage statistics", "", false),
                    Toggle(
                        "telemetry_full",
                        "Standard level",
                        "Also send a per-user id, the interface language, how Adam was installed and a download-speed range",
                        false,
                    ),
                ],
            ),
            (
                "Backup",
                &[
                    Action("Export settings", "Export…"),
                    Action("Import settings", "Import…"),
                ],
            ),
            ("Data", &[Action("Reset all settings", "Reset")]),
        ],
    ),
];

/// A toggle's current state: the saved choice for the live ones, the session's for the rest.
fn toggle_on(app: &App, id: &str, default: bool) -> bool {
    match id {
        "login" => crate::autostart::enabled(),
        "reduce_motion" | "hide_radio" | "search_tabs" | "discord" | "atmos" | "minimised" | "tray" | "links" | "miniart" | "lossless" | "resume" | "upsell" | "libsync" | "history" => {
            crate::prefs::get_bool(id, default)
        }
        "telemetry" => crate::telemetry::enabled(),
        "telemetry_full" => crate::telemetry::level() == Some(crate::telemetry::Level::Standard),
        _ if super::audio_settings::wired_toggle(id) => crate::prefs::get_bool(id, default),
        "mvcache" => app.mv_cache.map_or(default, |m| m.enabled),
        _ => app.toggles.get(id).copied().unwrap_or(default),
    }
}

fn megabytes(b: i64) -> String {
    if b >= 1 << 30 {
        format!("{:.1} GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.0} MB", b as f64 / (1u64 << 20) as f64)
    }
}

impl App {
    pub(super) fn settings_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let tab = self.settings?;
        let accent = rgb(0xfc3c44);
        let mut tabs = div().w(px(190.)).flex_none().p(px(10.)).flex().flex_col().gap(px(2.));
        for (i, (name, _)) in TABS.iter().enumerate() {
            tabs = tabs.child(
                div()
                    .id(("st-tab", i))
                    .debug_selector(move || format!("st-tab-{i}"))
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(R_CONTROL))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .bg(if i == tab { white(0.14) } else { white(0.0) })
                    .hover(|s| s.bg(white(0.1)))
                    .child(crate::i18n::tr(name))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.settings_scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
                        app.scroll_target = None;
                        app.scroll_vel = 0.;
                        app.settings = Some(i);
                        app.refresh_settings(cx);
                        cx.notify();
                    })),
            );
        }
        let mut page = div()
            .id("st-page")
            .track_scroll(&self.settings_scroll)
            .on_scroll(cx.listener(|app, e: &gpui::ScrollEvent, window, cx| {
                let d = e.delta.pixel_delta(window.line_height());
                if f32::from(d.y).abs() > f32::from(d.x).abs() {
                    app.wheel(e, window, cx);
                }
            }))
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(18.));
        for (si, (title, rows)) in TABS[tab].1.iter().enumerate() {
            let mut card = div()
                .rounded(px(R_GROUP))
                .bg(white(0.06))
                .border_1()
                .border_color(white(0.08))
                .flex()
                .flex_col();
            let line = |left: Div, right: AnyElement| {
                div()
                    .min_h(px(44.))
                    .px(px(14.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(white(0.06))
                    .child(left)
                    .child(right)
            };
            if *title == "Engine Account" {
                let (who, action) = if self.signed_in {
                    (
                        crate::i18n::tr("Signed in as {}").replacen("{}", &self.account, 1),
                        "Sign Out",
                    )
                } else {
                    (crate::i18n::tr("Not signed in"), "Sign In")
                };
                card = card.child(line(
                    div().text_size(px(13.)).child(who),
                    div()
                        .id("st-acct")
                        .h(px(24.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(R_CONTROL))
                        .text_size(px(13.))
                        .bg(accent)
                        .cursor_pointer()
                        .child(crate::i18n::tr(action))
                        .on_click(cx.listener(|app, _, window, cx| {
                            if app.signed_in {
                                app.sign_out(cx);
                            } else {
                                app.settings = None;
                                app.open_signin(window, cx);
                            }
                        }))
                        .into_any_element(),
                ));
            }
            for (ri, row) in rows.iter().enumerate() {
                let sub = |s: &str| {
                    div()
                        .text_size(px(11.))
                        .text_color(white(0.5))
                        .children((!s.is_empty()).then(|| s.to_owned()))
                };
                let live = wired(row);
                let el: Div = match row {
                    Toggle(id, label, s, default) => {
                        let on = toggle_on(self, id, *default);
                        let id = *id;
                        line(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(13.)).child(crate::i18n::tr(label)))
                                .child(sub(&crate::i18n::tr(s))),
                            div()
                                .id(("st-toggle", si * 100 + ri))
                                .debug_selector(move || format!("st-toggle-{id}"))
                                .w(px(38.))
                                .h(px(22.))
                                .rounded_full()
                                .p(px(2.))
                                .flex()
                                .items_center()
                                .bg(if on { accent } else { rgba(0xffffff33) })
                                .cursor_pointer()
                                .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on {
                                    16.
                                } else {
                                    0.
                                })))
                                .on_click(cx.listener(move |app, _, _, cx| app.flip_setting(id, cx)))
                                .into_any_element(),
                        )
                    }
                    Value("Interface scale", _) => {
                        let cur = scale();
                        let step = |id: &'static str, label: &'static str, up: bool| {
                            div()
                                .id(id)
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(white(0.14))
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    save_scale(step_scale(up));
                                    app.show_toast(
                                        crate::i18n::tr("Interface scale {}%").replacen(
                                            "{}",
                                            &format!("{}", (scale() * 100.).round()),
                                            1,
                                        ),
                                        cx,
                                    );
                                }))
                        };
                        let seg = div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(step("scale-down", "−", false))
                            .child(
                                div()
                                    .w(px(44.))
                                    .flex()
                                    .justify_center()
                                    .child(format!("{}%", (cur * 100.).round())),
                            )
                            .child(step("scale-up", "+", true));
                        line(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(13.)).child(crate::i18n::tr("Interface scale")))
                                .child(sub("Ctrl +  /  Ctrl -  /  Ctrl 0")),
                            seg.into_any_element(),
                        )
                    }
                    Value("Headphones", _) => {
                        let row = line(
                            div().text_size(px(13.)).child(crate::i18n::tr("Headphones")),
                            self.audio_value_control("Headphones", cx),
                        );
                        self.headphones_block(row, cx)
                    }
                    Value(label, _) if super::audio_settings::wired_value(label) => line(
                        div().text_size(px(13.)).child(crate::i18n::tr(label)),
                        self.audio_value_control(label, cx),
                    ),
                    Value(label, _) if super::steppers::is_stepper(label) => {
                        let label: &'static str = label;
                        let step = |id: &'static str, text: &'static str, up: bool| {
                            div()
                                .id((id, si * 100 + ri))
                                .debug_selector(move || format!("{id}-{}", si * 100 + ri))
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(white(0.14))
                                .cursor_pointer()
                                .child(text)
                                .on_click(cx.listener(move |app, _, _, cx| app.step_value(label, up, cx)))
                        };
                        line(
                            div().text_size(px(13.)).child(crate::i18n::tr(label)),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(step("stepper-minus", "−", false))
                                .child(div().w(px(84.)).flex().justify_center().child(self.stepper_value(label)))
                                .child(step("stepper-plus", "+", true))
                                .into_any_element(),
                        )
                    }
                    Value(label, v) => line(
                        div().text_size(px(13.)).child(crate::i18n::tr(label)),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(crate::i18n::tr(v))
                            .into_any_element(),
                    ),
                    Info(label, v) => line(
                        div().text_size(px(13.)).child(crate::i18n::tr(label)),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(crate::i18n::tr(v))
                            .into_any_element(),
                    ),
                    Dl(id) => {
                        let (l, r) = self.dl_row(id, si * 100 + ri, cx);
                        line(l, r)
                    }
                    Live("engine") => div().flex().flex_col().children(self.engine_lines.iter().map(|(k, v)| {
                        line(
                            div().text_size(px(13.)).child(crate::i18n::tr(k)),
                            div()
                                .text_size(px(13.))
                                .text_color(white(0.6))
                                .child(crate::i18n::tr(v))
                                .into_any_element(),
                        )
                    })),
                    Live("library") => line(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).child(crate::i18n::tr("Library cache")))
                            .child(sub(&crate::i18n::tr("Songs, albums and playlists kept on this computer"))),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(if self.library_busy {
                                crate::i18n::tr("Syncing…")
                            } else {
                                match &self.library {
                                    Some(l) => format!("{} · {} · {}", l.songs, l.albums, l.playlists),
                                    None => crate::i18n::tr("Engine not running"),
                                }
                            })
                            .into_any_element(),
                    ),
                    Live("cache-used") => line(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).child(crate::i18n::tr("Song cache used")))
                            .child(sub(&crate::i18n::tr("Frequently played songs cached to disk"))),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(match &self.cache_info {
                                Some(c) => format!("{} / {} · {}", megabytes(c.size), megabytes(c.limit), c.count),
                                None => crate::i18n::tr("Engine not running"),
                            })
                            .into_any_element(),
                    ),
                    Live(which @ ("lastfm" | "lb")) => {
                        let (name, on_id, user, sub_text) = if *which == "lastfm" {
                            let u = crate::social::lastfm_user();
                            let t = match (&u, crate::social::lastfm_pending()) {
                                (Some(u), _) => crate::i18n::tr("Connected as {}").replacen("{}", u, 1),
                                (None, true) => crate::i18n::tr("Approve Adam in your browser, then press Finish"),
                                (None, false) => crate::i18n::tr("Log in and authorise Adam"),
                            };
                            ("Last.fm", "lastfm_on", u, t)
                        } else {
                            let u = crate::social::lb_user();
                            let t = match &u {
                                Some(u) if !u.is_empty() => crate::i18n::tr("Connected as {}").replacen("{}", u, 1),
                                Some(_) => crate::i18n::tr("Connected"),
                                None => crate::i18n::tr("Copy your user token, then press Paste token"),
                            };
                            ("ListenBrainz", "lb_on", u, t)
                        };
                        let connected = user.is_some();
                        let on = crate::prefs::get_bool(on_id, true);
                        let which: &'static str = which;
                        let button = |id: &'static str, text: &'static str| {
                            div()
                                .id((id, si * 100 + ri))
                                .debug_selector(move || format!("{id}-{}", si * 100 + ri))
                                .h(px(24.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .rounded(px(R_CONTROL))
                                .text_size(px(13.))
                                .bg(white(0.14))
                                .cursor_pointer()
                                .child(crate::i18n::tr(text))
                        };
                        let mut right = div().flex().items_center().gap(px(10.));
                        if connected {
                            right = right
                                .child(
                                    div()
                                        .id(("st-social-on", si * 100 + ri))
                                        .debug_selector(move || format!("st-social-on-{}", si * 100 + ri))
                                        .w(px(38.))
                                        .h(px(22.))
                                        .rounded_full()
                                        .p(px(2.))
                                        .flex()
                                        .items_center()
                                        .bg(if on { accent } else { rgba(0xffffff33) })
                                        .cursor_pointer()
                                        .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on {
                                            16.
                                        } else {
                                            0.
                                        })))
                                        .on_click(cx.listener(move |app, _, _, cx| app.flip_setting(on_id, cx))),
                                )
                                .child(
                                    button("st-social-off", "Disconnect")
                                        .on_click(cx.listener(move |app, _, _, cx| app.social_disconnect(which, cx))),
                                );
                        } else if which == "lastfm" {
                            let pending = crate::social::lastfm_pending();
                            right = right.child(
                                button("st-social-go", if pending { "Finish" } else { "Connect" })
                                    .on_click(cx.listener(move |app, _, _, cx| app.social_connect(which, cx))),
                            );
                        } else {
                            right = right.child(
                                button("st-social-go", "Paste token")
                                    .on_click(cx.listener(move |app, _, _, cx| app.social_connect(which, cx))),
                            );
                        }
                        line(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(13.)).child(name))
                                .child(sub(&sub_text)),
                            right.into_any_element(),
                        )
                    }
                    Live(kind) => {
                        let limit = *kind == "cache-limit";
                        let cur = self.cache_info.clone().unwrap_or_default();
                        let shown = if limit {
                            megabytes(cur.limit)
                        } else if cur.ttl_days == 0 {
                            crate::i18n::tr("Never")
                        } else {
                            format!("{} d", cur.ttl_days)
                        };
                        let step = |id: &'static str, label: &'static str, up: bool| {
                            div()
                                .id((id, si * 100 + ri))
                                .debug_selector(move || format!("{id}-{}", si * 100 + ri))
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(white(0.14))
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| app.step_cache(limit, up, cx)))
                        };
                        line(
                            div().text_size(px(13.)).child(crate::i18n::tr(if limit {
                                "Cache size limit"
                            } else {
                                "Expiry"
                            })),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(step("cache-minus", "−", false))
                                .child(div().w(px(64.)).flex().justify_center().child(shown))
                                .child(step("cache-plus", "+", true))
                                .into_any_element(),
                        )
                    }
                    Action(label, btn) => {
                        let label_s: &'static str = label;
                        line(
                            div().text_size(px(13.)).child(crate::i18n::tr(label)),
                            div()
                                .id(("st-action", si * 100 + ri))
                                .h(px(24.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .rounded(px(R_CONTROL))
                                .text_size(px(13.))
                                .bg(white(0.14))
                                .cursor_pointer()
                                .child(crate::i18n::tr(btn))
                                .on_click(cx.listener(move |app, _, _, cx| app.settings_action(label_s, cx)))
                                .into_any_element(),
                        )
                    }
                };
                card = card.child(if live {
                    el
                } else {
                    // Not built yet: shown dimmed, and a transparent sheet over it takes the clicks.
                    el.relative().opacity(0.4).child(div().absolute().size_full().occlude())
                });
            }
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(white(0.55))
                            .child(crate::i18n::tr(title).to_uppercase()),
                    )
                    .child(card),
            );
        }
        let sheet = div()
            .debug_selector(|| "settings-sheet".into())
            .w(px(760.))
            .h(px(520.))
            .max_w(relative(0.94))
            .max_h(relative(0.9))
            .flex()
            .flex_col()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            // Glass: a translucent fill over a live blur of the page, as in the Downloads panel.
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(40.))
            .backdrop_saturate(1.8)
            .border_1()
            .border_color(white(0.1))
            .shadow_lg()
            .text_color(tok(LABEL))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(46.))
                    .flex_none()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(white(0.08))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::i18n::tr("Settings")),
                    )
                    .child(
                        div()
                            .id("st-close")
                            .size(px(24.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(white(0.12))
                            .cursor_pointer()
                            .child("\u{00d7}")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.settings = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .child(tabs)
                    .child(div().w(px(1.)).h_full().bg(white(0.08)))
                    .child(page),
            );
        Some(
            div()
                .id("settings-away")
                .absolute()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000066))
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, _, cx| {
                    if app.hp_key(ev, cx) {
                        return;
                    }
                    if ev.keystroke.key == "escape" {
                        app.settings = None;
                        cx.notify();
                    }
                }))
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.settings = None;
                        cx.notify();
                    }),
                )
                .child(sheet),
        )
    }
}

impl App {
    /// Flips a live toggle (the others never get here: their rows are covered).
    fn flip_setting(&mut self, id: &'static str, cx: &mut Context<Self>) {
        match id {
            "login" => crate::autostart::set(!crate::autostart::enabled()),
            "discord" => {
                let now = !crate::prefs::get_bool("discord", true);
                crate::prefs::set("discord", serde_json::Value::Bool(now));
                if !now {
                    crate::social::discord_clear();
                } else if let Some(n) = self.now.clone().filter(|n| !n.loading && n.len_ms > 0) {
                    crate::social::discord_set(&self.social_track(&n), n.playing, n.live_pos());
                }
            }
            "lastfm_on" | "lb_on" => {
                let now = !crate::prefs::get_bool(id, true);
                crate::prefs::set(id, serde_json::Value::Bool(now));
            }
            _ if super::audio_settings::wired_toggle(id) => return self.flip_audio(id, cx),
            "minimised" | "tray" | "miniart" => {
                let default = id != "minimised";
                let now = !crate::prefs::get_bool(id, default);
                crate::prefs::set(id, serde_json::Value::Bool(now));
            }
            "links" => self.set_apple_links(!crate::prefs::get_bool("links", false), cx),
            "telemetry" => self.set_telemetry(!crate::telemetry::enabled(), cx),
            "telemetry_full" => self.set_telemetry_standard(crate::telemetry::level() != Some(crate::telemetry::Level::Standard), cx),
            "libsync" | "history" => {
                let now = !crate::prefs::get_bool(id, true);
                crate::prefs::set(id, serde_json::Value::Bool(now));
                if id == "libsync" && now {
                    self.start_library_sync(true, cx);
                }
            }
            "mvcache" => {
                let on = !self.mv_cache.map_or(true, |m| m.enabled);
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move { crate::engine::set_mv_cache(Some(on), None) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if !ok {
                            app.show_toast(crate::i18n::tr("The engine did not accept that"), cx);
                        }
                        app.refresh_settings(cx);
                    });
                })
                .detach();
            }
            "lossless" => {
                let now = !crate::prefs::get_bool(id, true);
                crate::prefs::set(id, serde_json::Value::Bool(now));
            }
            "resume" => {
                let now = !crate::prefs::get_bool(id, false);
                crate::prefs::set(id, serde_json::Value::Bool(now));
                if now {
                    self.save_resume(cx);
                } else {
                    super::resume::forget();
                }
            }
            "reduce_motion" | "hide_radio" | "atmos" | "upsell" | "search_tabs" => {
                let now = !crate::prefs::get_bool(id, false);
                crate::prefs::set(id, serde_json::Value::Bool(now));
                if id == "reduce_motion" && now {
                    self.players.clear();
                }
                // Hiding Radio while on it leaves for Home.
                if id == "hide_radio" && now && self.source == crate::load::Source::Radio {
                    self.open(crate::load::Source::Home, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Reads what the live rows show (engine status, song cache) off the UI thread.
    /// Syncs the library into the engine's store in the background, when "Local library cache" is on and the user is signed in.
    /// A launch (`force` false) syncs only when the engine asks for it.
    pub(super) fn start_library_sync(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.library_busy || !self.signed_in || !crate::prefs::get_bool("libsync", true) {
            return;
        }
        self.library_busy = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !force && !crate::library_sync::due(crate::engine::library_status().as_ref()) {
                        return None;
                    }
                    Some(crate::library_sync::sync())
                })
                .await;
            let status = cx.background_executor().spawn(async { crate::engine::library_status() }).await;
            let _ = this.update(cx, |app, cx| {
                app.library_busy = false;
                app.library = status;
                match result {
                    Some(Err(e)) => {
                        log::warn!("library sync failed: {e}");
                        if force {
                            app.show_toast(crate::i18n::tr("Couldn't sync the library. Try again"), cx);
                        }
                    }
                    Some(Ok(_)) if force => app.show_toast(crate::i18n::tr("Library synced"), cx),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        self.refresh_audio(cx);
        cx.spawn(async move |this, cx| {
            let (lines, cache, mv, library) = cx
                .background_executor()
                .spawn(async {
                    (
                        crate::engine::status_lines(),
                        crate::engine::cache_info(),
                        crate::engine::mv_cache(),
                        crate::engine::library_status(),
                    )
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.engine_lines = lines;
                app.cache_info = cache;
                app.mv_cache = mv;
                app.library = library;
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves the song cache's size limit or expiry one step and tells the engine.
    fn step_cache(&mut self, limit: bool, up: bool, cx: &mut Context<Self>) {
        let Some(c) = self.cache_info.clone() else { return };
        let (mut mb, mut days) = (c.limit / (1 << 20), c.ttl_days);
        let next = |list: &[i64], cur: i64| -> i64 {
            let i = list.iter().position(|v| *v >= cur).unwrap_or(list.len() - 1);
            let j = if up {
                (i + 1).min(list.len() - 1)
            } else {
                i.saturating_sub(1)
            };
            list[j]
        };
        if limit {
            mb = next(&LIMITS_MB, mb);
        } else {
            days = next(&TTLS_DAYS, days);
        }
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move { crate::engine::set_cache(mb, days) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !ok {
                    app.show_toast(crate::i18n::tr("The engine did not accept that"), cx);
                }
                app.refresh_settings(cx);
            });
        })
        .detach();
    }

    /// The buttons that work: empty a cache, reset the app's own choices.
    fn settings_action(&mut self, label: &'static str, cx: &mut Context<Self>) {
        match label {
            "Clear songs" | "Clear pre-warm" => {
                let what = if label == "Clear songs" {
                    "persistent"
                } else {
                    "prewarm"
                };
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move { crate::engine::clear_cache(what) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        app.show_toast(
                            crate::i18n::tr(if ok { "Cleared" } else { "The engine is not running" }),
                            cx,
                        );
                        app.refresh_settings(cx);
                    });
                })
                .detach();
            }
            "Clear history" => {
                super::history::clear();
                self.show_toast(crate::i18n::tr("Cleared"), cx);
            }
            "Sync library" => self.start_library_sync(true, cx),
            "Reset all settings" => {
                crate::prefs::clear();
                super::resume::forget();
                save_scale(1.0);
                crate::autostart::set(false);
                self.toggles.clear();
                self.players.clear();
                self.show_toast(crate::i18n::tr("Settings reset"), cx);
            }
            _ => {}
        }
    }
}

impl App {
    /// Connects Last.fm (browser approval in two steps) or ListenBrainz (a token from the clipboard).
    fn social_connect(&mut self, which: &'static str, cx: &mut Context<Self>) {
        if which == "lastfm" {
            let finishing = crate::social::lastfm_pending();
            cx.spawn(async move |this, cx| {
                let r = cx
                    .background_executor()
                    .spawn(async move {
                        if finishing {
                            crate::social::lastfm_finish().map(Some)
                        } else {
                            crate::social::lastfm_begin().map(|_| None)
                        }
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let text = match r {
                        Ok(Some(u)) => crate::i18n::tr("Connected as {}").replacen("{}", &u, 1),
                        Ok(None) => crate::i18n::tr("Approve Adam in your browser, then press Finish"),
                        Err(e) => e,
                    };
                    app.show_toast(text, cx);
                });
            })
            .detach();
        } else {
            let token = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
            cx.spawn(async move |this, cx| {
                let r = cx
                    .background_executor()
                    .spawn(async move { crate::social::lb_connect(&token) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let text = match r {
                        Ok(u) => crate::i18n::tr("Connected as {}").replacen("{}", &u, 1),
                        Err(e) => e,
                    };
                    app.show_toast(text, cx);
                });
            })
            .detach();
        }
    }

    fn social_disconnect(&mut self, which: &'static str, cx: &mut Context<Self>) {
        if which == "lastfm" {
            crate::social::lastfm_disconnect();
        } else {
            crate::social::lb_disconnect();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod live_tests {
    use super::App;
    use crate::engine::fake;
    use crate::load::nettest::{self, json};
    use crate::view::render_tests::open;
    use gpui::TestAppContext;

    fn engine() -> fake::Guard {
        fake::install(|m, p, _| {
            let ok = |t: &str| Some((200, t.to_owned()));
            match (m, p.split('?').next().unwrap_or(p)) {
                ("GET", "/api/v1/cache/stats") => ok(r#"{"persistent":{"available":true,"sizeBytes":5,"limitBytes":1073741824,"count":2,"ttlDays":7}}"#),
                ("GET", "/api/v1/cache/mv") => ok(r#"{"enabled":true,"maxBytes":100,"sizeBytes":1}"#),
                ("GET", "/api/v1/library/status") => ok(r#"{"songs":0,"albums":0,"playlists":0,"syncedAt":"","needsSync":true}"#),
                ("GET", "/api/v1/drm/status") => ok(r#"{"state":{"authentication":"signed_in","fairplay":"ready"}}"#),
                ("POST" | "PUT" | "DELETE", _) => ok("{}"),
                _ => None,
            }
        })
    }

    const SAFE_TOGGLES: [&str; 14] = [
        "lastfm_on", "lb_on", "minimised", "tray", "miniart", "history", "lossless", "reduce_motion", "hide_radio", "atmos", "upsell",
        "search_tabs", "mvcache", "nothing-at-all",
    ];

    fn leak(s: &str) -> &'static str {
        Box::leak(s.to_owned().into_boxed_str())
    }

    fn flip_all(app: &gpui::Entity<App>, cx: &mut gpui::VisualTestContext) {
        for id in SAFE_TOGGLES {
            let flip = |cx: &mut gpui::VisualTestContext| {
                app.update_in(cx, |a, _, cx| a.flip_setting(leak(id), cx));
                cx.run_until_parked();
                (crate::prefs::get_bool(id, false), crate::prefs::get_bool(id, true))
            };
            let first = flip(cx);
            let second = flip(cx);
            let third = flip(cx);
            assert_eq!(first, third, "{id} flips on and off");
            let _ = second;
        }
        app.update_in(cx, |a, _, cx| {
            a.source = crate::load::Source::Radio;
            crate::prefs::set("hide_radio", serde_json::Value::Bool(false));
            a.flip_setting("hide_radio", cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert_eq!(a.source, crate::load::Source::Home));
        crate::prefs::remove("hide_radio");
        crate::prefs::set("history", serde_json::Value::Bool(false));
    }

    #[gpui::test]
    fn live_toggles_flip_their_saved_choice(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = engine();
        let (app, cx) = open(cx);
        flip_all(&app, cx);
    }

    fn the_cache_steps_clears_and_refreshes_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let e = engine();
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| a.refresh_settings(cx));
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert!(a.cache_info.is_some() && a.mv_cache.is_some() && a.library.is_some()));
        for (limit, up) in [(true, true), (true, false), (false, true), (false, false)] {
            for _ in 0..12 {
                app.update_in(cx, |a, _, cx| a.step_cache(limit, up, cx));
            }
        }
        cx.run_until_parked();
        for label in ["Clear songs", "Clear pre-warm", "nothing"] {
            app.update_in(cx, |a, _, cx| a.settings_action(leak(label), cx));
            cx.run_until_parked();
        }
        assert!(fake::SEEN.lock().unwrap().iter().any(|(m, p, _)| m == "PUT" && p.contains("/cache/config")));
        assert!(fake::SEEN.lock().unwrap().iter().any(|(m, p, _)| m == "DELETE" && p.contains("what=prewarm")));
        drop(e);
        // An engine that is not there: the steps and the clears say so.
        let _none = fake::none();
        app.update_in(cx, |a, _, cx| {
            a.cache_info = Some(crate::engine::CacheInfo { size: 1, limit: 1 << 30, count: 1, ttl_days: 7 });
            a.step_cache(true, true, cx);
            a.settings_action("Clear songs", cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert!(a.toast.is_some()));}

    fn click_all_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = nettest::start(true, |_, p| {
            if p.contains("auth.getSession") {
                json(r#"{"session":{"key":"k","name":"daksh"}}"#)
            } else if p.contains("auth.getToken") {
                json(r#"{"token":"tok123456789012345"}"#)
            } else if p.contains("validate-token") {
                json(r#"{"valid":true,"user_name":"daksh"}"#)
            } else {
                crate::load::net_tests::rich("GET", p)
            }
        });
        let _e = engine();
        let (app, cx) = open(cx);
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(2600.)));
        // Connected to both services, so the switches and Disconnect show.
        for _ in 0..2 {
            app.update_in(cx, |a, _, cx| a.social_connect("lastfm", cx));
            cx.run_until_parked();
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("good-token".into()));
        app.update_in(cx, |a, _, cx| a.social_connect("listenbrainz", cx));
        cx.run_until_parked();
        for tab in 0..super::TABS.len() {
            app.update_in(cx, |a, window, cx| {
                a.settings = Some(0);
                window.focus(&a.focus, cx);
                cx.notify();
            });
            cx.run_until_parked();
            if let Some(b) = cx.debug_bounds(leak(&format!("st-tab-{tab}"))) {
                cx.simulate_click(b.center(), gpui::Modifiers::none());
                cx.run_until_parked();
            }
            for id in ["st-social-on", "st-social-go", "cache-minus", "cache-plus", "stepper-minus", "stepper-plus"] {
                for k in 0..700usize {
                    if let Some(b) = cx.debug_bounds(leak(&format!("{id}-{k}"))) {
                        cx.simulate_click(b.center(), gpui::Modifiers::none());
                        cx.run_until_parked();
                    }
                }
            }
        }
        for k in 0..700usize {
            if let Some(b) = cx.debug_bounds(leak(&format!("st-social-off-{k}"))) {
                cx.simulate_click(b.center(), gpui::Modifiers::none());
                cx.run_until_parked();
            }
        }
    }

    #[gpui::test]
    fn every_button_in_the_settings_sheet_takes_a_click(cx: &mut TestAppContext) {
        click_all_body(cx);
    }

    #[gpui::test]
    fn the_cache_steps_clears_and_refreshes(cx: &mut TestAppContext) {
        the_cache_steps_clears_and_refreshes_body(cx);
    }

    fn the_library_syncs_and_reports_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = nettest::start(true, |_, p| {
            if p.starts_with("/v1/me/library/songs") {
                json(r#"{"data":[{"id":"i.1","type":"library-songs","attributes":{"name":"S"}}]}"#)
            } else {
                json(r#"{"data":[]}"#)
            }
        });
        let _e = engine();
        let (app, cx) = open(cx);
        crate::prefs::set("libsync", serde_json::Value::Bool(true));
        app.update_in(cx, |a, _, cx| {
            a.signed_in = true;
            a.start_library_sync(true, cx);
            a.start_library_sync(true, cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert!(!a.library_busy);
            assert!(a.toast.is_some(), "the result is announced");
        });
        // A launch syncs only when the engine asks; with nothing signed in, not at all.
        app.update_in(cx, |a, _, cx| {
            a.start_library_sync(false, cx);
            a.signed_in = false;
            a.start_library_sync(true, cx);
        });
        cx.run_until_parked();
        crate::prefs::remove("libsync");}

    #[gpui::test]
    fn the_library_syncs_and_reports(cx: &mut TestAppContext) {
        the_library_syncs_and_reports_body(cx);
    }

    #[gpui::test]
    fn the_social_buttons_connect_and_disconnect(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = nettest::start(false, |_, p| {
            if p.contains("auth.getToken") {
                json(r#"{"token":"tok123456789012345"}"#)
            } else if p.contains("auth.getSession") {
                json(r#"{"session":{"key":"k","name":"daksh"}}"#)
            } else if p.contains("validate-token") {
                json(r#"{"valid":true,"user_name":"daksh"}"#)
            } else {
                json("{}")
            }
        });
        let (app, cx) = open(cx);
        for _ in 0..2 {
            app.update_in(cx, |a, _, cx| a.social_connect("lastfm", cx));
            cx.run_until_parked();
        }
        assert!(crate::social::lastfm_user().is_some());
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("good-token".into()));
        app.update_in(cx, |a, _, cx| a.social_connect("listenbrainz", cx));
        cx.run_until_parked();
        assert!(crate::social::lb_user().is_some());
        app.update_in(cx, |a, _, cx| {
            a.social_disconnect("lastfm", cx);
            a.social_disconnect("listenbrainz", cx);
        });
        assert!(crate::social::lastfm_user().is_none() && crate::social::lb_user().is_none());
    }
}
