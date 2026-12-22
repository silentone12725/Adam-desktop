//! Settings, laid out like the Electron app's (tabs and sections of `electron/src/engine/settings-tabs.js`).
//! Only the Account row works (it opens the sign-in or signs out); the other controls keep their state for the
//! session and change nothing yet.

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::theme::px;
use crate::theme::*;

pub enum Row {
    /// id, label, subtitle, default
    Toggle(&'static str, &'static str, &'static str, bool),
    /// label, current value (a dropdown in the Electron app)
    Value(&'static str, &'static str),
    /// A button that does nothing yet.
    Action(&'static str, &'static str),
}
use Row::*;

pub const TABS: [(&str, &[(&str, &[Row])]); 6] = [
    (
        "Overview",
        &[
            ("Engine Account", &[]),
            (
                "Engine Status",
                &[
                    Value("DRM process", "running"),
                    Value("FairPlay", "ready"),
                    Value("Session", "valid"),
                    Value("Backend", "embedded"),
                ],
            ),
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
                    Value("Play / Pause", "Space"),
                    Value("Next", "Ctrl+Right"),
                    Value("Previous", "Ctrl+Left"),
                ],
            ),
            (
                "Discord",
                &[Toggle(
                    "discord",
                    "Show what I'm listening to",
                    "Discord Rich Presence",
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
                    Value("Streaming quality", "Lossless (ALAC up to 24-bit / 48 kHz)"),
                    Toggle("lossless", "Lossless playback", "Needs a signed-in Apple Account", true),
                    Toggle(
                        "atmos",
                        "Dolby Atmos spatial audio",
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
                        "Applies to the binaural path only",
                        false,
                    ),
                    Value("Headphones", "None"),
                ],
            ),
            (
                "Outputs",
                &[
                    Value("Output device", "System default"),
                    Toggle("direct", "Direct output", "Bypass the system mixer", false),
                ],
            ),
            (
                "Playback",
                &[
                    Value("Crossfade", "Off"),
                    Toggle("gapless", "Gapless playback", "Pre-warm the next track", true),
                    Toggle("soundcheck", "Sound Check", "Match loudness between tracks", false),
                ],
            ),
            (
                "Playback Cache",
                &[
                    Toggle("cache", "Keep played songs on disk", "Faster replays", true),
                    Action("Clear songs", "Clear"),
                    Action("Clear pre-warm", "Clear"),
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
                    Toggle("sidebar", "Show the sidebar", "", true),
                    Toggle("motion", "Animated artwork", "Motion covers on cards", true),
                ],
            ),
            (
                "Theme",
                &[
                    Value("Theme", "Apple Music"),
                    Value("Accent", "#fc3c44"),
                    Value("Blur", "Off"),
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
                &[Toggle(
                    "libsync",
                    "Keep a local library cache",
                    "Encrypted on this computer",
                    true,
                )],
            ),
            (
                "Downloads",
                &[
                    Value("File name", "Artist - Title"),
                    Value("Quality", "Lossless (ALAC up to 24-bit / 48 kHz)"),
                    Value("Artwork", "1200 × 1200"),
                    Value("Video", "Best Available"),
                ],
            ),
            (
                "History",
                &[
                    Toggle("history", "Keep listening history", "", true),
                    Action("Clear history", "Clear"),
                ],
            ),
            (
                "Scrobbling",
                &[
                    Toggle("lastfm", "Last.fm", "Not connected", false),
                    Toggle("lb", "ListenBrainz", "Not connected", false),
                ],
            ),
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
                true,
            )],
        )],
    ),
    (
        "System and Data",
        &[
            ("Identity", &[Value("Device model", "Pixel 7")]),
            (
                "Privacy",
                &[Toggle("telemetry", "Share anonymous usage statistics", "", false)],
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

impl App {
    pub(super) fn settings_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let tab = self.settings?;
        let accent = rgb(0xfc3c44);
        let mut tabs = div().w(px(190.)).flex_none().p(px(10.)).flex().flex_col().gap(px(2.));
        for (i, (name, _)) in TABS.iter().enumerate() {
            tabs = tabs.child(
                div()
                    .id(("st-tab", i))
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
                        app.settings = Some(i);
                        cx.notify();
                    })),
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
                card = card.child(match row {
                    Toggle(id, label, s, default) => {
                        let on = self.toggles.get(id).copied().unwrap_or(*default);
                        let id = *id;
                        line(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(13.)).child(crate::i18n::tr(label)))
                                .child(sub(&crate::i18n::tr(s))),
                            div()
                                .id(("st-toggle", si * 100 + ri))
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
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let cur = app.toggles.get(id).copied().unwrap_or(*default_of(id));
                                    app.toggles.insert(id, !cur);
                                    cx.notify();
                                }))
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
                    Value(label, v) => line(
                        div().text_size(px(13.)).child(crate::i18n::tr(label)),
                        div()
                            .text_size(px(13.))
                            .text_color(white(0.6))
                            .child(crate::i18n::tr(v))
                            .into_any_element(),
                    ),
                    Action(label, btn) => line(
                        div().text_size(px(13.)).child(crate::i18n::tr(label)),
                        div()
                            .h(px(24.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(R_CONTROL))
                            .text_size(px(13.))
                            .bg(white(0.14))
                            .child(crate::i18n::tr(btn))
                            .into_any_element(),
                    ),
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
            .bg(rgba(0x232325f7))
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

fn default_of(id: &str) -> &'static bool {
    for (_, secs) in TABS.iter() {
        for (_, rows) in secs.iter() {
            for r in rows.iter() {
                if let Toggle(i, _, _, d) = r {
                    if *i == id {
                        return d;
                    }
                }
            }
        }
    }
    &false
}
