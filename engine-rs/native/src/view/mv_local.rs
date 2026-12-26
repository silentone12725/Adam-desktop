//! What the video player adds for a video from disk: speed, sound track, and subtitles.

use std::sync::Arc;

use bad_apple_localmedia::Burn;
use bad_apple_localmedia::rich::{Align, Block, Run};
use bad_apple_localmedia::subtitles::{self, Cue};
use gpui::{
    Context, Div, FontStyle, FontWeight, HighlightStyle, MouseButton, PathPromptOptions, StyledText, UnderlineStyle,
    div, prelude::*, rgb, rgba,
};

use super::App;
use crate::engine::Subtitle;
use crate::theme::{MENU_GLASS, MENU_HOVER, SEPARATOR, px, tok};

const SPEEDS: [u32; 6] = [50, 75, 100, 125, 150, 200];
/// The menu's widths, the gap between it and a submenu, and a row's height.
const ROOT: f32 = 210.;
const SUB: f32 = 200.;
const GAP: f32 = 4.;
const ROW: f32 = 26.;

/// A submenu's row: its words, whether it is ticked, and what a click does.
type Row = (String, bool, Option<Act>);

#[derive(Default)]
pub(crate) struct Extras {
    tracks: Vec<(u32, String)>,
    track: Option<u32>,
    subtitles: Vec<Subtitle>,
    chosen: Option<usize>,
    cues: Arc<Vec<Cue>>,
    /// Added to the subtitles' times.
    offset_ms: i64,
    /// The fonts installed, for the subtitles' own style.
    fonts: Arc<Vec<String>>,
}

impl Extras {
    /// The text to show at `ms` of the video.
    fn blocks(&self, ms: i64) -> Vec<Block> {
        subtitles::blocks_at(&self.cues, ms - self.offset_ms)
    }
}

/// "1.25×"
pub(super) fn speed_label(percent: u32) -> String {
    let s = format!("{:.2}", f64::from(percent) / 100.0);
    format!("{}\u{d7}", s.trim_end_matches('0').trim_end_matches('.'))
}

#[derive(Clone)]
enum Act {
    Speed(u32),
    Quality(i32),
    Audio(u32),
    Subtitles(Option<usize>),
    /// The closed captions the video carries: a channel, or off.
    Captions(Option<u8>),
    Font(String),
    /// Authored (ASS) style, or the user's own.
    OwnStyle,
    Load,
    Offset(i64),
    /// Steps a look setting on to its next choice.
    Look(&'static str, i64),
}

/// The looks of the subtitle box: pref, title, choices.
const LOOKS: [(&str, &str, &[&str]); 5] = [
    ("sub_size", "Size", &["Small", "Medium", "Large"]),
    ("sub_colour", "Colour", &["Default", "Yellow", "White"]),
    ("sub_box", "Background", &["Blurred", "Solid", "None"]),
    ("sub_place", "Position", &["Default", "Top", "Bottom"]),
    ("sub_opacity", "Opacity", &["40%", "65%", "90%"]),
];

/// The font chosen for subtitles; empty is the app's own.
fn font() -> String {
    crate::prefs::get("sub_font")
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Whether styled (ASS) subtitles are shown in the user's style rather than their authored one.
fn own_style() -> bool {
    look("sub_own") == 1
}

fn look(key: &str) -> i64 {
    let default = i64::from(key == "sub_size");
    crate::prefs::get(key).and_then(|v| v.as_i64()).unwrap_or(default)
}

/// What is on screen.
pub(super) type Shown = Vec<Block>;

/// The caption channel chosen, if any.
fn caption_channel() -> Option<u8> {
    u8::try_from(look("mv_cc") - 1).ok()
}

fn set_caption_channel(channel: Option<u8>) {
    crate::prefs::set("mv_cc", serde_json::json!(channel.map_or(0, |c| i64::from(c) + 1)));
}

/// What to show at `pos`: the chosen subtitle file or stream, else the chosen closed captions.
pub(super) fn on_screen(extras: Option<&Extras>, pos: i64) -> Option<Shown> {
    let mut blocks = match extras.filter(|e| e.chosen.is_some()) {
        Some(extras) => extras.blocks(pos),
        None => crate::engine::mv_caption(caption_channel()?, pos)?.blocks,
    };
    // Flashing letters are there for half of each second.
    if pos.rem_euclid(1000) >= 500 {
        for run in blocks
            .iter_mut()
            .flat_map(|b| b.lines.iter_mut().flatten())
            .filter(|r| r.style.flash)
        {
            run.text = run.text.chars().map(|_| '\u{2007}').collect();
        }
    }
    (!blocks.is_empty()).then_some(blocks)
}

fn caption_name(channel: u8, streamed: bool) -> String {
    // Apple's own videos say what their first channel is.
    if streamed && channel == 0 {
        "English [CC]".into()
    } else {
        bad_apple_server::captions::channel_name(channel)
    }
}

/// Every font installed, listed once.
fn all_fonts(cx: &mut Context<App>) -> Arc<Vec<String>> {
    static FONTS: std::sync::OnceLock<Arc<Vec<String>>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = cx.text_system().all_font_names();
            fonts.retain(|f| !f.starts_with('.'));
            Arc::new(fonts)
        })
        .clone()
}

/// One line with each run's looks. The viewer's chosen colour replaces the video's.
fn styled_line(line: &[Run], ink: Option<u32>) -> StyledText {
    let mut text = String::new();
    let mut looks = Vec::new();
    for run in line {
        let from = text.len();
        text.push_str(&run.text);
        let s = run.style;
        let look = HighlightStyle {
            color: ink.is_none().then(|| s.colour.map(|c| rgb(c).into())).flatten(),
            font_style: s.italic.then_some(FontStyle::Italic),
            font_weight: s.bold.then_some(FontWeight::BOLD),
            underline: s.underline.then(|| UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            background_color: s.background.map(|c| rgba(c).into()),
            ..Default::default()
        };
        if look != HighlightStyle::default() {
            looks.push((from..text.len(), look));
        }
    }
    StyledText::new(text).with_highlights(looks)
}

/// The subtitles, each block in its box, over the picture at (`left`, `top`) that is `w` by `height`, with `under` px of
/// controls over its foot. Places are the video's own, so they are measured against the picture and not the window.
pub(super) fn subtitle_box(shown: Shown, left: f32, top: f32, under: f32, w: f32, height: f32) -> Div {
    // Smaller in a small window (picture-in-picture).
    let usual = [15., 20., 28.][look("sub_size").clamp(0, 2) as usize] * (w / 900.).clamp(0.65, 1.);
    let ink = match look("sub_colour") {
        1 => Some(0xffe14d),
        2 => Some(0xffffff),
        _ => None,
    };
    let back = look("sub_box");
    let alpha = [0x66, 0xa6, 0xe6][look("sub_opacity").clamp(0, 2) as usize];
    let family = font();
    let place = look("sub_place");
    let mut holder = div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(height));
    // Blocks without a place of their own stack at the usual one.
    let mut stacks: [Vec<Div>; 2] = [Vec::new(), Vec::new()];
    for block in shown {
        let size = usual * block.scale;
        let side = px(block.inset.unwrap_or(0.05) * w);
        let lines = block
            .lines
            .iter()
            .map(|l| div().child(styled_line(l, ink)))
            .collect::<Vec<_>>();
        let letters = div()
            .debug_selector(|| "mv-subtitle".into())
            .flex()
            .flex_col()
            .max_w(px(w * 0.9))
            .px(px(12.))
            .py(px(4.))
            .rounded(px(10.))
            .when(back == 0, |d| d.bg(rgba(alpha)).backdrop_blur(px(24.)))
            .when(back == 1, |d| d.bg(rgba(alpha)))
            .when(!family.is_empty(), |d| d.font_family(family.clone()))
            .text_size(px(size))
            .line_height(px(size * 1.3))
            .text_color(rgb(ink.unwrap_or(0xffffff)));
        let letters = match block.align {
            Align::Left => letters.items_start(),
            Align::Center => letters.items_center().text_center(),
            Align::Right => letters.items_end().text_right(),
        }
        .children(lines);
        let row = div().w_full().flex();
        let row = match block.align {
            Align::Left => row.justify_start().pl(side),
            Align::Center => row.justify_center(),
            Align::Right => row.justify_end().pr(side),
        }
        .child(letters);
        match (place, block.vertical) {
            (1, _) => stacks[0].push(row),
            (2, _) | (_, None) => stacks[1].push(row),
            (_, Some((true, at))) => {
                holder = holder.child(div().absolute().left_0().w_full().top(px(at * height)).child(row))
            }
            // Never under the controls.
            (_, Some((false, at))) => {
                let bottom = (at * height).max(under + 8.);
                holder = holder.child(div().absolute().left_0().w_full().bottom(px(bottom)).child(row));
            }
        }
    }
    let [top, bottom] = stacks;
    let stack = || div().absolute().left_0().w_full().flex().flex_col().gap(px(4.));
    holder
        .children((!top.is_empty()).then(|| stack().top(px(24.)).children(top)))
        .children((!bottom.is_empty()).then(|| stack().bottom(px(under + 28.)).children(bottom)))
}

/// A row for each look setting: what it is now; a click goes to the next.
fn look_rows() -> Vec<Row> {
    let row = |(key, name, choices): (&'static str, &str, &[&str])| {
        let current = choices[look(key).clamp(0, choices.len() as i64 - 1) as usize];
        let text = format!("{}: {}", crate::i18n::tr(name), crate::i18n::tr(current));
        (text, false, Some(Act::Look(key, choices.len() as i64)))
    };
    LOOKS.into_iter().map(row).collect()
}

/// The looks and font of the captions.
fn appearance(parts: &mut Vec<(&'static str, String, Vec<Row>)>, fonts: &[String]) {
    let now = crate::i18n::tr(LOOKS[0].2[look(LOOKS[0].0).clamp(0, 2) as usize]);
    parts.push(("Appearance", now, look_rows()));
    parts.push(font_part(fonts));
}

fn font_part(fonts: &[String]) -> (&'static str, String, Vec<Row>) {
    let chosen = font();
    let default = crate::i18n::tr("Default");
    let mut rows = vec![(default.clone(), chosen.is_empty(), Some(Act::Font(String::new())))];
    rows.extend(
        fonts
            .iter()
            .map(|f| (f.clone(), *f == chosen, Some(Act::Font(f.clone())))),
    );
    ("Font", if chosen.is_empty() { default } else { chosen }, rows)
}

impl App {
    /// Sets the next speed for the song from disk that is playing.
    pub(super) fn next_speed(&mut self, cx: &mut Context<Self>) {
        let now = SPEEDS
            .iter()
            .position(|&s| s == crate::engine::local_speed())
            .unwrap_or(2);
        let next = SPEEDS[(now + 1) % SPEEDS.len()];
        crate::engine::set_local_speed(next);
        cx.notify();
    }

    /// Reads what a video from disk offers, and shows the subtitles that go on by themselves.
    pub(super) fn mv_load_extras(&mut self, id: &str, cx: &mut Context<Self>) {
        if crate::local::path_of(id).is_none() {
            return;
        }
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let (tracks, subtitles) = cx
                .background_executor()
                .spawn(async { (crate::engine::local_audio_tracks(), crate::engine::local_subtitles()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(mv) = app.mv.as_mut().filter(|m| m.info.id == id) else {
                    return;
                };
                // Read once: what has been chosen since stays.
                if mv.extras.is_some() {
                    return;
                }
                let first = subtitles.1;
                let fonts = all_fonts(cx);
                mv.extras = Some(Extras {
                    tracks: tracks.0,
                    track: tracks.1,
                    subtitles: subtitles.0,
                    fonts,
                    ..Extras::default()
                });
                if first.is_some() {
                    app.mv_subtitles(first, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mv_subtitles(&mut self, chosen: Option<usize>, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut() else { return };
        let Some(extras) = mv.extras.as_mut() else { return };
        extras.chosen = chosen;
        extras.offset_ms = 0;
        self.mv_show_subtitles(cx);
    }

    /// Puts the chosen subtitles on screen: drawn into the picture, or their lines in the box.
    fn mv_show_subtitles(&mut self, cx: &mut Context<Self>) {
        let Some(extras) = self.mv.as_mut().and_then(|m| m.extras.as_mut()) else {
            return;
        };
        let chosen = extras.chosen;
        let offset_ms = extras.offset_ms;
        extras.cues = Arc::default();
        let subtitle = chosen.and_then(|i| extras.subtitles.get(i)).cloned();
        let burn = subtitle.as_ref().and_then(|s| match &s.source {
            subtitles::Source::Stream(i) if s.picture => Some(Burn::Pictures(*i)),
            source if s.styled && !own_style() => Some(Burn::Styled {
                source: source.clone(),
                offset_ms,
            }),
            _ => None,
        });
        let drawn = burn.is_some();
        self.mv_change(move || crate::engine::set_local_burn(burn), cx);
        let Some(subtitle) = subtitle.filter(|_| !drawn) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let source = subtitle.source.clone();
            let cues = cx
                .background_executor()
                .spawn(async move { crate::engine::local_cues(&source) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match cues {
                    Ok(cues) => {
                        let extras = app.mv.as_mut().and_then(|m| m.extras.as_mut());
                        // Another choice may have been made while this one was read.
                        let still = |e: &&mut Extras| {
                            e.chosen
                                .and_then(|i| e.subtitles.get(i))
                                .is_some_and(|s| s.source == subtitle.source)
                        };
                        if let Some(extras) = extras.filter(still) {
                            extras.cues = Arc::new(cues);
                        }
                    }
                    Err(e) => app.show_toast(e.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a change to the playing video off the UI thread and says if it could not be made.
    fn mv_change(&mut self, change: impl FnOnce() -> anyhow::Result<()> + Send + 'static, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { change() }).await;
            if let Err(e) = done {
                let _ = this.update(cx, |app, cx| app.show_toast(e.to_string(), cx));
            }
        })
        .detach();
    }

    fn mv_act(&mut self, act: Act, cx: &mut Context<Self>) {
        match act {
            Act::Speed(p) => crate::engine::set_local_speed(p),
            Act::Quality(h) => self.mv_requality(h, cx),
            Act::Audio(i) => {
                if let Some(e) = self.mv.as_mut().and_then(|m| m.extras.as_mut()) {
                    e.track = Some(i);
                }
                self.mv_change(move || crate::engine::set_local_audio(i), cx);
            }
            Act::Subtitles(i) => {
                if i.is_none() {
                    set_caption_channel(None);
                }
                self.mv_subtitles(i, cx);
            }
            Act::Captions(channel) => {
                set_caption_channel(channel);
                // Captions take the place of a subtitle file that was showing.
                self.mv_subtitles(None, cx);
            }
            Act::Font(name) => crate::prefs::set("sub_font", serde_json::json!(name)),
            Act::OwnStyle => {
                crate::prefs::set("sub_own", serde_json::json!(i64::from(!own_style())));
                self.mv_show_subtitles(cx);
            }
            Act::Offset(ms) => {
                let Some(e) = self.mv.as_mut().and_then(|m| m.extras.as_mut()) else {
                    return;
                };
                e.offset_ms += ms;
                // Drawn into the picture, the new time takes a new decoder.
                if e.chosen
                    .and_then(|i| e.subtitles.get(i))
                    .is_some_and(|s| s.styled && !own_style())
                {
                    self.mv_show_subtitles(cx);
                }
            }
            Act::Look(key, n) => crate::prefs::set(key, serde_json::json!((look(key) + 1) % n)),
            Act::Load => {
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: None,
                });
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(paths))) = picked.await else { return };
                    let Some(path) = paths.into_iter().next() else { return };
                    let _ = this.update(cx, |app, cx| {
                        let Some(e) = app.mv.as_mut().and_then(|m| m.extras.as_mut()) else {
                            return;
                        };
                        let path_styled = path
                            .extension()
                            .is_some_and(|x| x.eq_ignore_ascii_case("ass") || x.eq_ignore_ascii_case("ssa"));
                        e.subtitles.push(Subtitle {
                            label: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                            source: subtitles::Source::File(path),
                            picture: false,
                            styled: path_styled,
                        });
                        let last = e.subtitles.len() - 1;
                        app.mv_subtitles(Some(last), cx);
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// The video player's menu, in a picture `width` by `height`: speed, then the picture sizes of a streamed video
    /// (`quality`: the one chosen, and each with whether it is) or the sound, subtitles and their looks of one from disk,
    /// each opening its own menu, beside this one or, where there is no room for two, in its place.
    pub(super) fn mv_menu(
        &mut self,
        quality: Option<(String, Vec<(String, i32, bool)>)>,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let speed = crate::engine::local_speed();
        // What opens a menu: its name, what is chosen in it, and its rows.
        let mut parts: Vec<(&'static str, String, Vec<Row>)> = vec![(
            "Speed",
            speed_label(speed),
            SPEEDS.map(|p| (speed_label(p), p == speed, Some(Act::Speed(p)))).into(),
        )];
        if let Some((now, sizes)) = quality {
            let rows = sizes.into_iter().map(|(name, h, on)| (name, on, Some(Act::Quality(h))));
            parts.push(("Quality", now, rows.collect()));
        }
        if let Some(e) = self.mv.as_ref().and_then(|m| m.extras.as_ref()) {
            if e.tracks.len() > 1 {
                let now = e
                    .tracks
                    .iter()
                    .find(|(i, _)| e.track == Some(*i))
                    .map(|t| t.1.clone())
                    .unwrap_or_default();
                let rows = e
                    .tracks
                    .iter()
                    .map(|(i, l)| (l.clone(), e.track == Some(*i), Some(Act::Audio(*i))));
                parts.push(("Audio", now, rows.collect()));
            }
            let off = crate::i18n::tr("Off");
            let chosen = e.chosen.and_then(|i| e.subtitles.get(i));
            let captions = self.mv.as_ref().map(|m| m.captions.clone()).unwrap_or_default();
            let cc = caption_channel().filter(|c| e.chosen.is_none() && captions.contains(c));
            let mut rows = vec![(
                off.clone(),
                e.chosen.is_none() && cc.is_none(),
                Some(Act::Subtitles(None)),
            )];
            rows.extend(
                e.subtitles
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (s.label.clone(), e.chosen == Some(i), Some(Act::Subtitles(Some(i))))),
            );
            rows.extend(
                captions
                    .iter()
                    .map(|&c| (caption_name(c, false), cc == Some(c), Some(Act::Captions(Some(c))))),
            );
            rows.push((crate::i18n::tr("Load subtitle file\u{2026}"), false, Some(Act::Load)));
            let now = chosen
                .map(|s| s.label.clone())
                .or_else(|| cc.map(|c| caption_name(c, false)))
                .unwrap_or(off);
            parts.push(("Subtitles", now, rows));
            if cc.is_some() {
                appearance(&mut parts, &e.fonts);
            }
            if let Some(sub) = chosen.filter(|s| !s.picture) {
                let boxed = !sub.styled || own_style();
                let now = format!("{:+.1} s", e.offset_ms as f64 / 1000.0);
                let mut rows = vec![
                    (crate::i18n::tr("Show earlier"), false, Some(Act::Offset(-100))),
                    (crate::i18n::tr("Show later"), false, Some(Act::Offset(100))),
                ];
                if sub.styled {
                    rows.push((crate::i18n::tr("Use my style"), own_style(), Some(Act::OwnStyle)));
                }
                if boxed {
                    rows.extend(look_rows());
                }
                parts.push(("Appearance", now, rows));
                if boxed {
                    parts.push(font_part(&e.fonts));
                }
            }
        }
        let streamed = self
            .mv
            .as_ref()
            .filter(|m| m.extras.is_none() && !m.captions.is_empty())
            .map(|m| m.captions.clone());
        if let Some(captions) = streamed {
            let off = crate::i18n::tr("Off");
            let on = caption_channel().filter(|c| captions.contains(c));
            let mut rows = vec![(off.clone(), on.is_none(), Some(Act::Captions(None)))];
            rows.extend(
                captions
                    .iter()
                    .map(|&c| (caption_name(c, true), on == Some(c), Some(Act::Captions(Some(c))))),
            );
            parts.push(("Subtitles", on.map_or(off, |c| caption_name(c, true)), rows));
            if on.is_some() {
                appearance(&mut parts, &all_fonts(cx));
            }
        }
        let open = self
            .mv
            .as_ref()
            .and_then(|m| m.sub)
            .and_then(|name| parts.iter().position(|p| p.0 == name));
        let beside = width >= ROOT + SUB + GAP;
        let panel = || {
            div()
                .py(px(5.))
                .flex()
                .flex_col()
                .rounded(px(12.))
                .bg(tok(MENU_GLASS))
                .backdrop_blur(px(32.))
                .backdrop_saturate(1.8)
                .border_1()
                .border_color(tok(SEPARATOR))
                .shadow_lg()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let row = |id: (&'static str, usize)| {
            div()
                .id(id)
                .flex_none()
                .h(px(ROW))
                .pr(px(10.))
                .flex()
                .items_center()
                .text_size(px(13.))
                .text_color(crate::theme::ink(0.92))
        };
        let clickable = |d: gpui::Stateful<Div>| d.cursor_pointer().hover(|s| s.bg(tok(MENU_HOVER)));
        let show = |name: Option<&'static str>| {
            move |app: &mut App, cx: &mut Context<App>| {
                if let Some(m) = app.mv.as_mut() {
                    m.sub = name;
                }
                cx.notify();
            }
        };
        let root = (beside || open.is_none()).then(|| {
            let rows = parts.iter().enumerate().map(|(i, (name, now, _))| {
                let name = *name;
                let into = show(Some(name));
                let hover = show(Some(name));
                clickable(row(("mv-local-open", i)))
                    .debug_selector(move || format!("mv-local-open-{name}"))
                    .pl(px(12.))
                    .gap(px(8.))
                    .when(open == Some(i), |d| d.bg(tok(MENU_HOVER)))
                    .child(div().flex_none().child(crate::i18n::tr(name)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .justify_end()
                            .text_color(crate::theme::ink(0.55))
                            .child(div().min_w_0().truncate().child(now.clone())),
                    )
                    .child(div().flex_none().text_color(crate::theme::ink(0.55)).child("\u{203a}"))
                    .on_click(cx.listener(move |app, _, _, cx| into(app, cx)))
                    // Beside, the pointer is enough, as in a desktop's menus.
                    .when(beside, |d| {
                        d.on_hover(cx.listener(move |app, over, _, cx| {
                            if *over {
                                hover(app, cx);
                            }
                        }))
                    })
            });
            let rows: Vec<_> = rows.collect();
            panel()
                .w(px(ROOT.min(width)))
                .debug_selector(|| "mv-local-menu".into())
                .children(rows)
        });
        let sub = open.map(|at| {
            let (name, _, rows) = parts.swap_remove(at);
            let back = (!beside).then(|| {
                let back = show(None);
                clickable(row(("mv-local-back", 0)))
                    .debug_selector(|| "mv-local-back".into())
                    .pl(px(12.))
                    .gap(px(8.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("\u{2039}")
                    .child(crate::i18n::tr(name))
                    .on_click(cx.listener(move |app, _, _, cx| back(app, cx)))
            });
            let rows: Vec<_> = rows
                .into_iter()
                .enumerate()
                .map(|(n, (text, on, act))| {
                    clickable(row(("mv-local-row", n)))
                        .child(
                            div()
                                .flex_none()
                                .w(px(30.))
                                .pl(px(10.))
                                .child(if on { "\u{2713}" } else { "" }),
                        )
                        .child(div().min_w_0().truncate().child(text))
                        .when_some(act, |d, act| {
                            d.on_click(cx.listener(move |app, _, _, cx| app.mv_act(act.clone(), cx)))
                        })
                })
                .collect();
            let list = div()
                .id("mv-local-list")
                .max_h(px(height.max(ROW * 3.)))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            panel()
                .w(px(SUB.min(width)))
                .debug_selector(|| "mv-local-sub".into())
                .children(back)
                .child(list.children(rows))
        });
        div().flex().items_end().gap(px(GAP)).children(sub).children(root)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, px};

    use super::*;

    /// A video from disk: subtitles over the picture, and the speed and track menu where the quality menu is.
    #[gpui::test]
    fn a_local_video_has_its_menu_and_subtitles(cx: &mut TestAppContext) {
        let (app, cx) = crate::view::render_tests::open(cx);
        app.update_in(cx, |app, _, cx| {
            let info = crate::mv::MvInfo {
                id: "local:/nowhere/a.mkv".into(),
                name: "a".into(),
                ..Default::default()
            };
            let mut mv = super::super::mv::tests::waiting(info, 60_000, false);
            mv.menu = true;
            mv.extras = Some(Extras {
                tracks: vec![(1, "eng".into()), (2, "jpn".into())],
                track: Some(1),
                subtitles: vec![Subtitle {
                    label: "a.srt".into(),
                    source: subtitles::Source::File("a.srt".into()),
                    picture: false,
                    styled: false,
                }],
                chosen: Some(0),
                cues: Arc::new(vec![Cue {
                    start_ms: 0,
                    end_ms: 5_000,
                    text: "Hello\nthere".into(),
                    block: bad_apple_localmedia::rich::markup(["<i>Hello</i>", "there"]),
                }]),
                offset_ms: 0,
                fonts: Arc::new(vec!["Serif".into()]),
            });
            app.mv = Some(mv);
            cx.notify();
        });
        cx.run_until_parked();
        let menu = cx.debug_bounds("mv-local-menu").expect("the menu is open");
        assert!(
            cx.debug_bounds("mv-quality-menu").is_none(),
            "no quality choice for a file"
        );
        let line = cx.debug_bounds("mv-subtitle").expect("the line due is shown");
        let layer = cx.debug_bounds("mv-layer").unwrap();
        assert!(line.size.width > px(40.) && line.bottom() < layer.bottom(), "{line:?}");
        assert!(
            menu.top() >= layer.top() && menu.bottom() < layer.bottom(),
            "the menu stays in the window: {menu:?}"
        );
        assert!(cx.debug_bounds("mv-local-sub").is_none(), "nothing is open yet");
        let entry = cx
            .debug_bounds("mv-local-open-Subtitles")
            .expect("subtitles open a menu of their own");
        for name in [
            "mv-local-open-Speed",
            "mv-local-open-Audio",
            "mv-local-open-Appearance",
            "mv-local-open-Font",
        ] {
            assert!(cx.debug_bounds(name).is_some(), "{name}");
        }
        cx.simulate_click(entry.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        let root = cx.debug_bounds("mv-local-menu").unwrap();
        let sub = cx.debug_bounds("mv-local-sub").expect("its menu is open");
        assert!(
            sub.right() <= root.left() && sub.left() >= px(0.),
            "beside: {sub:?} {root:?}"
        );
        // No room for two: the submenu takes the menu's place, with a way back.
        cx.simulate_resize(gpui::size(px(400.), px(420.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("mv-local-menu").is_none(), "one at a time");
        let back = cx.debug_bounds("mv-local-back").expect("a way back");
        cx.simulate_click(back.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        let small = cx.debug_bounds("mv-local-menu").expect("the menu again");
        assert!(
            small.left() >= px(0.) && small.right() <= px(400.) && small.top() >= px(0.),
            "{small:?}"
        );
        // Later than the line's time, nothing is shown; an offset moves it.
        app.update_in(cx, |app, _, _| {
            let e = app.mv.as_mut().unwrap().extras.as_mut().unwrap();
            assert_eq!(e.blocks(1_000)[0].text(), "Hello\nthere");
            e.offset_ms = 2_000;
            assert!(e.blocks(1_000).is_empty());
        });
        assert_eq!(
            [50, 100, 125, 200].map(speed_label),
            ["0.5\u{d7}", "1\u{d7}", "1.25\u{d7}", "2\u{d7}"]
        );
    }

    /// Apple's music videos have the same button and menu: speed, and their picture sizes.
    #[gpui::test]
    fn a_streamed_video_has_speed_and_quality_in_the_same_menu(cx: &mut TestAppContext) {
        let (app, cx) = crate::view::render_tests::open(cx);
        app.update_in(cx, |app, _, cx| {
            let info = crate::mv::MvInfo {
                id: "123".into(),
                name: "a".into(),
                ..Default::default()
            };
            let mut mv = super::super::mv::tests::waiting(info, 60_000, false);
            mv.menu = true;
            mv.captions = vec![0];
            app.mv = Some(mv);
            cx.notify();
        });
        cx.run_until_parked();
        for name in [
            "mv-local-open-Speed",
            "mv-local-open-Quality",
            "mv-local-open-Subtitles",
        ] {
            assert!(cx.debug_bounds(name).is_some(), "{name}");
        }
        let button = cx.debug_bounds("mv-quality").expect("the gear");
        assert!(button.size.width < px(32.), "an icon alone: {button:?}");
    }
}
