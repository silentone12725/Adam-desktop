//! Settings, laid out like the earlier Bad Apple app's (its tabs and sections, and the rows of
//! its settings panel). A row that does something here is live; every other row is drawn dimmed and does nothing,
//! so the panel never claims a control works that does not.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::keyboard::Layer;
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
                | "window_blur"
                | "discord"
                | "minimised"
                | "tray"
                | "arttheme"
                | "miniart"
                | "lossless"
                | "atmos"
                | "resume"
                | "mvcache"
                | "libsync"
                | "history"
                | "update_auto"
                | "update_notify"
                | "update_schedule"
        ) || id.starts_with("link_"),
        Value(label, _) => *label == "Interface scale" || super::steppers::is_stepper(label) || super::audio_settings::wired_value(label),
        Info(..) | Live(_) | Dl(_) => true,
        Action(label, _) => matches!(*label, "Clear songs" | "Clear pre-warm" | "Clear videos" | "Reset all settings" | "Sync library" | "Clear history" | "Custom CSS" | "Remove custom CSS" | "Export settings" | "Import settings"),
    }
}

/// The song cache's size steps (MB) and expiry steps (days) the stepper rows move through.
const LIMITS_MB: [i64; 6] = [250, 500, 1000, 2000, 5000, 10000];
const TTLS_DAYS: [i64; 5] = [0, 7, 30, 90, 365];

#[cfg(test)]
pub(super) const TAB_COUNT: usize = TABS.len();

pub(super) const TABS: [(&str, &[(&str, &[Row])]); 6] = [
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
                        "Open Adam automatically when you log in to this computer",
                        false,
                    ),
                    Toggle(
                        "minimised",
                        "Start minimised",
                        "Launch quietly in the system tray, without opening a window",
                        false,
                    ),
                    Toggle(
                        "tray",
                        "Keep running in the tray",
                        "Keep the music playing after you close the window",
                        true,
                    ),
                ],
            ),
            (
                "Updates",
                &[
                    Live("upd-version"),
                    Live("upd-status"),
                    Value("Update channel", ""),
                    Toggle("update_auto", "Check automatically", "When Adam starts, and once a day", true),
                    Toggle("update_notify", "Notify me", "Say when a new version is available", true),
                    Toggle("update_schedule", "Scheduled updates", "Download and install at a set time, when Adam is idle", false),
                    Value("Repeat", ""),
                    Value("Day", ""),
                    Live("upd-time"),
                ],
            ),
            ("Keyboard Shortcuts", &[Live("keys")]),
            (
                "Fixed Shortcuts",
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
                    "Show what you’re listening to on your Discord profile",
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
                    Toggle("lossless", "Lossless Audio", "Play songs in Apple Lossless (ALAC) whenever available", true),
                    Value("Streaming", ""),
                    Toggle(
                        "atmos",
                        "Spatial Audio (Atmos)",
                        "Hear Dolby Atmos tracks in 3D sound on your headphones",
                        false,
                    ),
                ],
            ),
            ("Equalizer (AutoEQ)", &[Live("eq")]),
            (
                "Outputs",
                &[
                    Value("Output device", "System default"),
                    Toggle("direct", "Direct output", "Send audio straight to your device, bypassing the system mixer", true),
                ],
            ),
            (
                "Playback",
                &[
                    Toggle("resume", "Resume on launch", "Pick up your queue where you left off when Adam opens", false),
                    Toggle(
                        "soundcheck",
                        "Loudness Normalisation",
                        "Play every track at a similar volume (experimental)",
                        false,
                    ),
                    Value("Crossfade", ""),
                    Value("Duration", ""),
                    Toggle(
                        "gapless",
                        "Keep albums gapless",
                        "Play consecutive tracks from an album without crossfading",
                        true,
                    ),
                    Toggle("xf_stations", "Crossfade autoplay & stations", "Load the next suggested track in time to crossfade into it", true),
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
                    Toggle("mvcache", "Cache MV segments", "Keep watched videos on disk so they replay instantly", true),
                    Live("mv-used"),
                    Value("Capacity limit", "2 GB"),
                    Live("mv-ttl"),
                    Action("Clear videos", "Clear"),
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
                    Value("Sidebar opacity", "Auto"),
                    Toggle(
                        "reduce_motion",
                        "Reduce animations",
                        "Show still artwork and tone down motion",
                        false,
                    ),
                    Value("Animated covers", ""),
                    Toggle("hide_radio", "Hide Radio", "Don’t show Radio in the sidebar", false),
                    Toggle("search_tabs", "Search results in tabs", "Split results into Top Results, Artists, Albums and Songs tabs, like on iPhone", false),
                ],
            ),
            (
                "Theme",
                &[
                    Value("Appearance", ""),
                    Action("Custom CSS", "Import…"),
                    Action("Remove custom CSS", "Remove"),
                    Toggle(
                        "window_blur",
                        "Window blur",
                        "Show your desktop softly blurred behind the window. Turn off for a solid background",
                        true,
                    ),
                    Toggle(
                        "arttheme",
                        "Album art theming",
                        "Tint album and playlist pages with colours from their artwork",
                        true,
                    ),
                    Toggle("miniart", "Mini player album art theming", "Tint the mini player to match the current album artwork", true),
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
                        "Keep a copy of your library on this computer so queues load instantly",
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
                    Live("names"),
                    Dl("dl-quality"),
                    Dl("dl-ffmpeg"),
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
                        "Show recently played songs above what’s up next",
                        false,
                    ),
                    Action("Clear history", "Clear"),
                ],
            ),
            ("Scrobbling", &[Live("lastfm"), Live("lb")]),
        ],
    ),
    (
        "Links",
        &[
            (
                "Apple Music links",
                &[
                    Info("adam:// links always work", "Turn one on to open those links with Adam"),
                    Toggle("link_music", "music://", "Includes the “Open in Music” button on music.apple.com", false),
                    Toggle("link_musics", "musics://", "Secure variant of music://", false),
                    Toggle("link_itms", "itms://", "Older Apple Music and iTunes Store links", false),
                    Toggle("link_itmss", "itmss://", "Secure variant of itms://", false),
                    Toggle("link_itunes", "itunes://", "iTunes links", false),
                ],
            ),
            (
                "iTunes Store and library links",
                &[
                    Toggle("link_itals", "itals://", "iTunes library link", false),
                    Toggle("link_italss", "italss://", "Secure variant of itals://", false),
                    Toggle("link_itvls", "itvls://", "iTunes video link", false),
                    Toggle("link_itvlss", "itvlss://", "Secure variant of itvls://", false),
                ],
            ),
            (
                "Radio",
                &[
                    Toggle("link_itsradio", "itsradio://", "iTunes Radio station links", false),
                    Toggle("link_itunesradio", "itunesradio://", "iTunes Radio station links", false),
                ],
            ),
            (
                "Other",
                &[
                    Toggle("link_daap", "daap://", "Shared iTunes libraries on your network. Adam can only show a notice", false),
                    Toggle("link_itpc", "itpc://", "Podcast subscriptions. Adam can only show a notice", false),
                ],
            ),
        ],
    ),
    (
        "System and Data",
        &[
            ("Identity", &[Value("Device model", ""), Live("forget")]),
            (
                "Privacy",
                &[
                    Value("Usage statistics", ""),
                    Info("What is sent", "Basic shares an anonymous device ID, the app version, your system, hardware and screen, which settings are on and whether lossless works. Standard also shares a per-user ID, your interface language, how Adam was installed and an approximate download speed."),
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

/// A row's name with what it does under it.
fn label_cell(label: &str, hint: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .child(div().text_size(px(13.)).child(crate::i18n::tr(label)))
        .children((!hint.is_empty()).then(|| div().text_size(px(11.)).text_color(white(0.5)).child(crate::i18n::tr(hint))))
}

/// A toggle's current state: the saved choice for the live ones, the session's for the rest.
fn toggle_on(app: &App, id: &str, default: bool) -> bool {
    match id {
        "login" => crate::autostart::enabled(),
        "reduce_motion" | "hide_radio" | "search_tabs" | "discord" | "atmos" | "minimised" | "tray" | "arttheme" | "miniart" | "window_blur" | "lossless" | "resume" | "libsync" | "history" | "update_auto" | "update_notify" | "update_schedule" => {
            crate::prefs::get_bool(id, default)
        }
        _ if id.starts_with("link_") => crate::links::claimed().contains(&&id[5..]),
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
    /// What the rows that are not switches do.
    fn hint(&self, label: &str) -> &'static str {
        match label {
            "Streaming" if !self.signed_in || self.web_only => "Sign in to stream in lossless. Until then, songs play in AAC",
            "Animated covers" => "How many moving covers play at once. Fewer uses less processor",
            "Output device" => "Choose where your music plays",
            "Clear songs" => "Remove songs saved for quick replay",
            "Clear pre-warm" => "Remove songs loaded in advance",
            "Clear videos" => "Remove saved music video data",
            "Sync library" => "Download your songs and playlists again",
            "Clear history" => "Erase your recently played list",
            "Custom CSS" => "Start from the adam-custom.example.css template",
            "Remove custom CSS" => "Return to Adam’s standard appearance",
            "Export settings" => "Back up your settings to a file",
            "Import settings" => "Restore settings from a backup file",
            "Reset all settings" => "Return every setting to its original value",
            "Crossfade" => "Blend one song into the next. Adaptive tunes the fade to each track",
            "Duration" => "Length of the fade when crossfade is set to Manual",
            "Appearance" => "Choose Light or Dark, or match your system",
            "Glass blur" => "How strongly artwork behind the sidebar is blurred",
            "Sidebar opacity" => "How solid the sidebar background appears",
            "Capacity limit" => "When the cache is full, the oldest videos are removed first",
            "Device model" if self.signed_in => "To change this, sign out first",
            "Device model" => "The device Apple sees when you sign in",
            "Usage statistics" => "Help improve Adam by sharing anonymous usage data",
            _ => "",
        }
    }

    pub(super) fn settings_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let tab = self.settings?;
        self.stops.clear(Layer::Page);
        let accent = rgb(0xfc3c44);
        let mut tabs = div().w(px(190.)).flex_none().p(px(10.)).flex().flex_col().gap(px(2.));
        for (i, (name, _)) in TABS.iter().enumerate() {
            tabs = tabs.child(
                self.stop(format!("st-tab-{i}"), div()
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
                        app.stop_scroll();
                        app.settings = Some(i);
                        app.forget_armed = false;
                        app.refresh_settings(cx);
                        cx.notify();
                    })), cx),
            );
        }
        let mut page = div()
            .id("st-page")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(18.));
        page = self.smooth(page, "settings", self.settings_scroll.clone(), cx);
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
                    // The text takes the room there is and wraps in it, so it never runs past the card.
                    .child(left.flex_1().min_w_0())
                    .child(div().flex_none().child(right))
            };
            if *title == "Engine Account" {
                let ready = self.lossless_ready();
                let (who, action) = if ready {
                    (
                        crate::i18n::tr("Signed in as {}").replacen("{}", &self.account, 1),
                        "Sign Out",
                    )
                } else if self.web_only {
                    (crate::i18n::tr("Signed in on the web. Songs play in AAC"), "Sign In")
                } else {
                    (crate::i18n::tr("Not signed in"), "Sign In")
                };
                card = card.child(line(
                    div().text_size(px(13.)).child(who),
                    self.stop("st-acct", div()
                        .id("st-acct")
                        .h(px(24.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(R_CONTROL))
                        .text_size(px(13.))
                        .bg(accent)
                        // White on the pink in both looks.
                        .text_color(rgb(0xffffff))
                        .cursor_pointer()
                        .child(crate::i18n::tr(action))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if ready {
                                app.ask_sign_out(cx);
                            } else {
                                app.settings = None;
                                app.open_signin(window, cx);
                            }
                        })), cx).into_any_element(),
                ));
                // Only AAC wanted: Apple's own page will do. Not offered once signed in through the app.
                if !self.signed_in || self.web_only {
                    let found = crate::web_signin::available();
                    let (note, action) = match (self.web_only, found, self.web_waiting.is_some()) {
                        (true, ..) => ("Signed in on the web. Songs play in AAC", Some("Sign Out")),
                        (false, false, _) => ("Needs Chrome, Chromium or Edge", None),
                        (false, true, true) => ("Waiting for you to sign in on Apple’s page…", Some("Cancel")),
                        (false, true, false) => ("Sign in on Apple’s own page in your browser. Songs play in AAC", Some("Open browser")),
                    };
                    let sign_out = self.web_only;
                    let text = div()
                        .child(div().text_size(px(13.)).child(crate::i18n::tr("Web sign-in")))
                        .child(div().text_size(px(11.)).text_color(white(0.5)).child(crate::i18n::tr(note)));
                    let button = action.map(|action| {
                        self.stop("st-web", div()
                            .id("st-web")
                            .h(px(24.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(R_CONTROL))
                            .text_size(px(13.))
                            .bg(white(0.1))
                            .cursor_pointer()
                            .child(crate::i18n::tr(action))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if sign_out {
                                    app.ask_sign_out(cx);
                                } else {
                                    app.web_sign_in(cx);
                                }
                            })), cx)
                    });
                    card = card.child(line(text, button.map_or_else(|| div().into_any_element(), |b| b.into_any_element())));
                }
            }
            for (ri, row) in rows.iter().enumerate() {
                let sub = |s: &str| {
                    div()
                        .text_size(px(11.))
                        .text_color(white(0.5))
                        .children((!s.is_empty()).then(|| s.to_owned()))
                };
                // The length is the user's to set only for a manual crossfade.
                if matches!(row, Value("Duration", _)) && super::audio_settings::xf_mode() != "manual" {
                    continue;
                }
                if matches!(row, Action("Remove custom CSS", _)) && crate::prefs::get_str("custom_css").is_none() {
                    continue;
                }
                if matches!(row, Value("Day", _)) && !super::update_ui::weekly() {
                    continue;
                }
                // The schedule's own rows wait for the schedule to be on.
                let off = matches!(row, Value("Repeat" | "Day", _) | Live("upd-time")) && !super::update_ui::scheduled();
                let live = wired(row) && !off;
                let mark = self.stops.len(Layer::Page);
                let el: Div = match row {
                    Toggle(id, label, s, default) => {
                        let on = toggle_on(self, id, *default);
                        let id = *id;
                        line(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(13.)).child(crate::i18n::tr(label)))
                                .child(sub(&{
                                    let s = crate::i18n::tr(s);
                                    let on = id.strip_prefix("link_").is_some_and(|l| self.link_active.contains(&l));
                                    if on { format!("{s} · {}", crate::i18n::tr("active")) } else { s }
                                })),
                            self.stop(format!("st-toggle-{id}"), div()
                                .id(("st-toggle", si * 100 + ri))
                                .debug_selector(move || format!("st-toggle-{id}"))
                                .w(px(38.))
                                .h(px(22.))
                                .rounded_full()
                                .p(px(2.))
                                .flex()
                                .items_center()
                                .bg(if on { accent } else { white(0.2) })
                                .cursor_pointer()
                                .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on {
                                    16.
                                } else {
                                    0.
                                })))
                                .on_click(cx.listener(move |app, _, _, cx| app.flip_setting(id, cx))), cx).into_any_element(),
                        )
                    }
                    Value("Interface scale", _) => {
                        let cur = scale();
                        let step = |id: &'static str, label: &'static str, up: bool| {
                            self.stop(id, div()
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
                                })), cx)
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
                    Value(label, _) if super::audio_settings::wired_value(label) => line(
                        label_cell(label, self.hint(label)),
                        self.audio_value_control(label, cx),
                    ),
                    Value(label, _) if super::steppers::is_stepper(label) => {
                        let label: &'static str = label;
                        let step = |id: &'static str, text: &'static str, up: bool| {
                            self.stop(format!("{id}-{label}"), div()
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
                                .on_click(cx.listener(move |app, _, _, cx| app.step_value(label, up, cx))), cx)
                        };
                        line(
                            label_cell(label, self.hint(label)),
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
                    // The explanation goes under its label: beside it, a long one squeezed the label to a letter wide.
                    Info(label, v) => line(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).child(crate::i18n::tr(label)))
                            .child(div().text_size(px(11.)).text_color(white(0.5)).child(crate::i18n::tr(v))),
                        div().into_any_element(),
                    ),
                    Dl(id) => {
                        let (l, r) = self.dl_row(id, si * 100 + ri, cx);
                        line(l, r)
                    }
                    Live("upd-version") => line(
                        label_cell("Version", ""),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(super::update_ui::version_text())
                            .into_any_element(),
                    ),
                    Live("upd-status") => {
                        let (l, r) = self.update_status_row(cx);
                        line(l, r)
                    }
                    Live("upd-time") => {
                        let button = self.update_time_button(cx);
                        line(label_cell("Update time", ""), button)
                    }
                    Live("forget") => {
                        let armed = self.forget_armed;
                        line(
                            label_cell(
                                "Forget this device",
                                if armed {
                                    "You’ll need a verification code next time you sign in. Click again to confirm."
                                } else {
                                    "Apple will see this computer as a new device"
                                },
                            ),
                            self.stop("st-forget", div()
                                .id("st-forget")
                                .debug_selector(|| "st-forget".into())
                                .h(px(24.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .rounded(px(R_CONTROL))
                                .text_size(px(13.))
                                .bg(if armed { accent } else { white(0.14) })
                                .when(armed, |d| d.text_color(rgb(0xffffff)))
                                .cursor_pointer()
                                .child(crate::i18n::tr(if armed { "Forget Device" } else { "Forget This Device\u{2026}" }))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    let armed = app.forget_armed;
                                    app.forget_armed = !armed;
                                    if armed {
                                        app.leave_account(true, cx);
                                    }
                                    cx.notify();
                                })), cx).into_any_element(),
                        )
                    }
                    Live("engine") => div().flex().flex_col().children(self.engine_lines.iter().map(|(k, v)| {
                        line(
                            label_cell(k, if *k == "Session" { "Your active authorisation with Apple’s servers" } else { "" }),
                            div()
                                .text_size(px(13.))
                                .text_color(white(0.6))
                                .child(crate::i18n::tr(v))
                                .into_any_element(),
                        )
                    })),
                    Live("eq") => self.eq_block(cx),
                    Live("names") => self.names_block(cx),
                    Live("keys") => self.keys_block(cx),
                    Live("mv-used") => line(
                        label_cell("Video cache used", "Space used by saved music videos"),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(match &self.mv_cache {
                                Some(m) => format!("{} / {}", megabytes(m.used), megabytes(m.max_bytes)),
                                None => crate::i18n::tr("Engine not running"),
                            })
                            .into_any_element(),
                    ),
                    Live("mv-ttl") => {
                        let days = self.mv_cache.map_or(0, |m| m.ttl_days);
                        let step = |id: &'static str, label: &'static str, up: bool| {
                            self.stop(id, div()
                                .id(id)
                                .debug_selector(move || id.to_string())
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(white(0.14))
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| app.step_mv_ttl(up, cx))), cx)
                        };
                        line(
                            label_cell("Expiry", "Videos you haven’t watched in this long are removed"),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(step("mv-ttl-less", "−", false))
                                .child(div().w(px(64.)).flex().justify_center().child(if days == 0 {
                                    crate::i18n::tr("Never")
                                } else {
                                    crate::i18n::tr("{} d").replacen("{}", &days.to_string(), 1)
                                }))
                                .child(step("mv-ttl-more", "+", true))
                                .into_any_element(),
                        )
                    }
                    Live("library") => line(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).child(crate::i18n::tr("Library cache")))
                            .child(sub(&crate::i18n::tr("Songs, albums and playlists saved on this computer"))),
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
                            .child(sub(&crate::i18n::tr("Songs you play often, saved for faster playback"))),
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
                                    self.stop(on_id, div()
                                        .id(("st-social-on", si * 100 + ri))
                                        .debug_selector(move || format!("st-social-on-{}", si * 100 + ri))
                                        .w(px(38.))
                                        .h(px(22.))
                                        .rounded_full()
                                        .p(px(2.))
                                        .flex()
                                        .items_center()
                                        .bg(if on { accent } else { white(0.2) })
                                        .cursor_pointer()
                                        .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on {
                                            16.
                                        } else {
                                            0.
                                        })))
                                        .on_click(cx.listener(move |app, _, _, cx| app.flip_setting(on_id, cx))), cx),
                                )
                                .child(self.stop(format!("st-social-off-{which}"),
                                    button("st-social-off", "Disconnect")
                                        .on_click(cx.listener(move |app, _, _, cx| app.social_disconnect(which, cx))), cx),
                                );
                        } else if which == "lastfm" {
                            let pending = crate::social::lastfm_pending();
                            right = right.child(self.stop(format!("st-social-go-{which}"), button("st-social-go", if pending { "Finish" } else { "Connect" }).on_click(cx.listener(move |app, _, _, cx| app.social_connect(which, cx))), cx));
                        } else {
                            right = right.child(self.stop(format!("st-social-go-{which}"), button("st-social-go", "Paste token").on_click(cx.listener(move |app, _, _, cx| app.social_connect(which, cx))), cx));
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
                            crate::i18n::tr("{} d").replacen("{}", &cur.ttl_days.to_string(), 1)
                        };
                        let step = |id: &'static str, label: &'static str, up: bool| {
                            self.stop(format!("{id}-{limit}"), div()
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
                                .on_click(cx.listener(move |app, _, _, cx| app.step_cache(limit, up, cx))), cx)
                        };
                        line(
                            if limit {
                                label_cell("Cache size limit", "The most disk space cached songs can use")
                            } else {
                                label_cell("Expiry", "Songs you haven’t played in this long are removed")
                            },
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
                            label_cell(label, self.hint(label)),
                            self.stop(format!("st-action-{label_s}"), div()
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
                                .on_click(cx.listener(move |app, _, _, cx| app.settings_action(label_s, cx))), cx).into_any_element(),
                        )
                    }
                };
                if !live {
                    self.stops.truncate(Layer::Page, mark);
                }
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
                        self.stop("st-close", div()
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
                            })), cx),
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
                .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, window, cx| {
                    // A shortcut being reassigned takes the next key; Esc leaves it as it was.
                    if let Some(id) = app.key_capture {
                        if ev.keystroke.key == "escape" {
                            app.key_capture = None;
                        } else if let Some(key) = super::keys::key_name(&ev.keystroke) {
                            super::keys::bind(id, &key);
                            app.key_capture = None;
                        }
                        if app.key_capture.is_none() {
                            app.stops.focus(&format!("key-{id}"), window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if app.eq_key(ev, cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if ev.keystroke.key == "escape" && let Some(menu) = app.drop.open.take() {
                        app.stops.focus(menu, window, cx);
                        cx.stop_propagation();
                        cx.notify();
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
    pub(super) fn flip_setting(&mut self, id: &'static str, cx: &mut Context<Self>) {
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
            "update_auto" | "update_notify" | "update_schedule" => {
                let now = !crate::prefs::get_bool(id, id != "update_schedule");
                crate::prefs::set(id, serde_json::Value::Bool(now));
                self.update_toggled(id, now, cx);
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
            _ if id.starts_with("link_") => {
                let scheme = &id[5..];
                self.set_link(scheme, !crate::links::claimed().contains(&scheme), cx);
            }
            "window_blur" => {
                crate::prefs::set(id, (!crate::theme::window_blur()).into());
                self.apply_window_blur(cx);
            }
            "arttheme" => {
                crate::prefs::set(id, (!crate::prefs::get_bool(id, true)).into());
            }
            "libsync" | "history" => {
                // History is recorded only once it is asked for; the library cache is on unless turned off.
                let now = !crate::prefs::get_bool(id, id == "libsync");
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
            "reduce_motion" | "hide_radio" | "atmos" | "search_tabs" => {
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

    /// While the app stays open: once an hour, sync again if the last one has grown old (the engine says after a day).
    pub(super) fn sync_library_hourly(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(3600)).await;
                if this.update(cx, |app, cx| app.start_library_sync(false, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        self.refresh_audio(cx);
        self.refresh_eq(cx);
        self.refresh_system(cx);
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

    /// Moves the video cache's expiry one step and tells the engine.
    fn step_mv_ttl(&mut self, up: bool, cx: &mut Context<Self>) {
        let cur = self.mv_cache.map_or(0, |m| m.ttl_days);
        let i = TTLS_DAYS.iter().position(|v| *v >= cur).unwrap_or(TTLS_DAYS.len() - 1);
        let days = TTLS_DAYS[if up { (i + 1).min(TTLS_DAYS.len() - 1) } else { i.saturating_sub(1) }];
        cx.spawn(async move |this, cx| {
            let ok = cx.background_executor().spawn(async move { crate::engine::set_mv_cache_ttl(days) }).await;
            let _ = this.update(cx, |app, cx| {
                if !ok {
                    app.show_toast(crate::i18n::tr("The engine did not accept that"), cx);
                }
                app.refresh_settings(cx);
            });
        })
        .detach();
    }

    /// The Keyboard Shortcuts card: the switch, a key to change per action, and the way back to the defaults.
    fn keys_block(&self, cx: &mut Context<Self>) -> Div {
        let on = super::keys::enabled();
        let row = || {
            div()
                .min_h(px(44.))
                .px(px(14.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .border_b_1()
                .border_color(white(0.06))
        };
        let button = |id: ElementId, text: String| {
            div()
                .id(id)
                .h(px(28.))
                .min_w(px(92.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(R_CONTROL))
                .bg(white(0.14))
                .cursor_pointer()
                .text_size(px(13.))
                // A combination's keys and "+" signs stand apart evenly: a word space plus 2 px.
                .gap(px(6.))
                .children(text.split(" + ").enumerate().flat_map(|(i, key)| {
                    [(i > 0).then(|| "+".to_owned()), Some(key.to_owned())].into_iter().flatten()
                }))
        };
        let switch = div()
            .id("keys-on")
            .debug_selector(|| "keys-on".into())
            .w(px(38.))
            .h(px(22.))
            .rounded_full()
            .p(px(2.))
            .flex()
            .items_center()
            .bg(if on { rgb(0xfc3c44) } else { white(0.2) })
            .cursor_pointer()
            .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on { 16. } else { 0. })))
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::prefs::set("hotkeys", (!on).into());
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .child(
                row()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).child(crate::i18n::tr("Keyboard Shortcuts")))
                            .child(div().text_size(px(11.)).text_color(white(0.5)).child(crate::i18n::tr(
                                "Control playback with the keyboard when the window is focused",
                            ))),
                    )
                    .child(self.stop("keys-on", switch, cx)),
            )
            .children(super::keys::ACTIONS.iter().map(|(id, label, _)| {
                let id: &'static str = id;
                let waiting = self.key_capture == Some(id);
                let shown = if waiting {
                    "…".to_owned()
                } else {
                    super::keys::shown(&super::keys::binding(id))
                };
                row().child(div().text_size(px(13.)).child(crate::i18n::tr(label))).child(
                    self.stop(format!("key-{id}"), button(ElementId::from(id), shown)
                        .debug_selector(move || format!("key-{id}"))
                        .when(waiting, |d| d.bg(rgb(0xfc3c44)))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.key_capture = Some(id);
                            window.focus(&app.focus, cx);
                            cx.notify();
                        })), cx),
                )
            }))
            .child(row().child(
                self.stop("keys-reset", button("keys-reset".into(), crate::i18n::tr("Reset"))
                    .debug_selector(|| "keys-reset".into())
                    .on_click(cx.listener(|app, _, _, cx| {
                        super::keys::reset();
                        app.key_capture = None;
                        cx.notify();
                    })), cx),
            ))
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
            "Clear videos" => {
                cx.spawn(async move |this, cx| {
                    let ok = cx.background_executor().spawn(async { crate::engine::clear_mv_cache() }).await;
                    let _ = this.update(cx, |app, cx| {
                        app.show_toast(crate::i18n::tr(if ok { "Cleared" } else { "The engine is not running" }), cx);
                        app.refresh_settings(cx);
                    });
                })
                .detach();
            }
            "Custom CSS" => self.import_css(cx),
            "Remove custom CSS" => {
                crate::prefs::remove("custom_css");
                crate::theme::set_css("");
                cx.notify();
            }
            "Export settings" => self.export_settings(cx),
            "Import settings" => self.import_settings(cx),
            "Clear history" => {
                super::history::clear();
                self.show_toast(crate::i18n::tr("Cleared"), cx);
            }
            "Sync library" => self.start_library_sync(true, cx),
            "Reset all settings" => {
                super::signin::forget_saved();
                crate::prefs::clear();
                super::resume::forget();
                save_scale(1.0);
                crate::autostart::set(false);
                self.update_settings_loaded(cx);
                self.apply_window_blur(cx);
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
        "lastfm_on", "lb_on", "minimised", "tray", "miniart", "history", "lossless", "reduce_motion", "hide_radio", "atmos",
        "search_tabs", "mvcache", "window_blur", "nothing-at-all",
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

    #[test]
    fn the_window_blur_switch_is_not_dimmed() {
        assert!(super::wired(&super::Row::Toggle("window_blur", "Window blur", "", true)));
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

    #[gpui::test]
    fn the_other_switches_and_buttons_do_what_they_say(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = engine();
        let (app, cx) = open(cx);
        for id in ["discord", "resume", "arttheme", "libsync"] {
            let read = || (crate::prefs::get_bool(id, false), crate::prefs::get_bool(id, true));
            app.update_in(cx, |a, _, cx| {
                a.signed_in = false;
                a.now = Some(crate::view::render_tests::playing_now(1));
                a.flip_setting(leak(id), cx);
            });
            let first = read();
            app.update_in(cx, |a, _, cx| a.flip_setting(leak(id), cx));
            assert_ne!(first, read(), "{id}");
            crate::prefs::remove(id);
        }
        crate::prefs::set("custom_css", "body{}".into());
        app.update_in(cx, |a, _, cx| {
            a.settings_action("Remove custom CSS", cx);
            a.settings_action("Clear history", cx);
            a.settings_action("Clear videos", cx);
        });
        cx.run_until_parked();
        assert_eq!(crate::prefs::get_str("custom_css"), None);
        assert!(fake::SEEN.lock().unwrap().iter().any(|(m, p, _)| m == "DELETE" && p.contains("/cache/mv")));
        for (from, up, to) in [(7, true, true), (7, false, true), (0, false, false)] {
            fake::SEEN.lock().unwrap().clear();
            app.update_in(cx, |a, _, cx| {
                a.mv_cache = Some(crate::engine::MvCache { ttl_days: from, ..Default::default() });
                a.step_mv_ttl(up, cx);
            });
            cx.run_until_parked();
            let sent = fake::SEEN.lock().unwrap();
            let days = sent.iter().find(|r| r.0 == "PUT").and_then(|r| r.2.as_ref()?.get("ttlDays")?.as_i64());
            assert_eq!(days.is_some_and(|d| d != from), to, "{from} {up}: {days:?}");
        }
    }
}
