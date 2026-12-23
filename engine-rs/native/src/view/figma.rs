//! The desktop screens of the community "Apple Music Redesign" Figma file (Home frame, 1280x784): a floating
//! glass sidebar that collapses, a back/forward pill, the five-button menu pill, shelves of 160 px covers and a
//! glass player pill. Sizes, colours and type come from the file's design context; data is the same pages the
//! classic layout draws.

use super::Step;
use crate::theme::*;
use bad_apple_ampapi::pages::{Item, Section, SectionKind};
use gpui::{
    Animation, AnimationExt, Context, Div, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement, Rgba,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, rgb, rgba, svg,
};
use gpui::{ClipboardItem, MouseButton, relative};
use gpui::{linear_color_stop, linear_gradient};
use std::time::Duration;

use super::{App, State, art, clock, opens, song_row};
use crate::load::{Loaded, Source};

const WINDOW: u32 = 0x171717;

pub(super) fn white(a: f32) -> Rgba {
    let mut c = rgba(0xffffffff);
    c.a = a;
    c
}

/// A glass surface: translucent grey, a hairline edge, a soft drop shadow.
fn glass(radius: f32) -> Div {
    div()
        .rounded(px(radius))
        .bg(rgba(0x30303099))
        .border_1()
        .border_color(tok(SEPARATOR))
        .shadow_md()
}

/// The tooltip of the lossless badge, as in the web app: "Lossless" or "Hi-Res Lossless" (above 48 kHz), then
/// "24-bit 96 kHz ALAC" (the bit depth only above 16).
pub(super) fn quality_text(q: &crate::engine::Quality) -> (String, String) {
    let hi = q.rate > 48_000;
    let khz = if q.rate == 0 {
        String::new()
    } else if q.rate % 1000 == 0 {
        format!("{} kHz", q.rate / 1000)
    } else {
        format!("{:.1} kHz", q.rate as f32 / 1000.)
    };
    let bits = if q.bits > 16 { format!("{}-bit ", q.bits) } else { String::new() };
    (
        if hi { "Hi-Res Lossless" } else { "Lossless" }.to_owned(),
        format!("{bits}{khz} ALAC").trim().to_owned(),
    )
}

fn icon(name: &'static str, size: f32, colour: Rgba) -> impl IntoElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(colour)
}

/// A 160 px cover, 8 px radius, a 12 px title and a 12 px subtitle that may wrap.
/// Videos are drawn landscape (16:9), the rest square.
fn tile(loaded: &Loaded, item: &Item, frame: Option<Live>, cx: &mut Context<App>) -> Div {
    tile_w(loaded, item, frame, 0., cx)
}

/// An animated card: what plays on it, and the frame to draw now (none until its player has one).
struct Live {
    key: String,
    url: String,
    proxy: (u32, u32),
    frame: Option<std::sync::Arc<gpui::RenderImage>>,
}

/// The live state of a card (none for a card Apple does not animate, or with animations reduced).
fn live_of(app: &App, item: &Item, tall: bool) -> Option<Live> {
    if crate::prefs::get_bool("reduce_motion", false) {
        return None;
    }
    let url = if tall { &item.motion } else { &item.motion_square }.clone()?;
    let key = format!("{}:{}", if tall { "t" } else { "s" }, item.id);
    let frame = app.players.get(&key).and_then(|b| b.frame());
    Some(Live {
        key,
        url,
        proxy: if tall { (540, 720) } else { (600, 600) },
        frame,
    })
}

/// A probe that reports the card as visible while it is inside the window (it draws nothing).
fn visibility_probe(live: &Live) -> impl IntoElement + use<> {
    let (key, url, proxy) = (live.key.clone(), live.url.clone(), live.proxy);
    gpui::canvas(
        |bounds, _, _| bounds,
        move |_, bounds, window, _| {
            let shown = window.content_mask().bounds.intersect(&bounds);
            if shown.size.width > gpui::px(8.) && shown.size.height > gpui::px(8.) {
                let k = window.scale_factor();
                crate::banner::report(
                    &key,
                    &url,
                    Some(proxy),
                    (f32::from(bounds.size.width) * k, f32::from(bounds.size.height) * k),
                );
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A cover `w` wide (0 = the shelf default: 160, videos 240).
fn tile_w(loaded: &Loaded, item: &Item, frame: Option<Live>, w: f32, cx: &mut Context<App>) -> Div {
    if item.kind.ends_with("music-videos") || item.kind == "uploaded-videos" {
        let w = if w > 0. { w } else { 240. };
        tile_sized(loaded, item, w, (w * 9. / 16.).round(), false, None, cx)
    } else {
        let w = if w > 0. { w } else { 160. };
        tile_sized(loaded, item, w, w, false, frame, cx)
    }
}

/// A cover of the given size; `tall` uses the portrait picture Apple sends for "Top Picks" cards.
fn tile_sized(
    loaded: &Loaded,
    item: &Item,
    w: f32,
    h: f32,
    tall: bool,
    frame: Option<Live>,
    cx: &mut Context<App>,
) -> Div {
    let cover = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .overflow_hidden()
        .bg(rgb(0x1d1d1f));
    // Artists are drawn as circles.
    let cover = if item.kind.ends_with("artists") {
        cover.rounded_full()
    } else {
        cover.rounded(px(8.))
    };
    let probe = frame.as_ref().map(visibility_probe);
    let live_frame = frame.and_then(|l| l.frame);
    let picture: Option<gpui::ImageSource> = if let Some(f) = live_frame {
        Some(f.into())
    } else if tall {
        item.tall_artwork
            .as_ref()
            .or(item.artwork.as_ref())
            .and_then(|a| loaded.art.get(&a.url))
            .cloned()
            .map(Into::into)
    } else {
        art(loaded, item, false).map(Into::into)
    };
    let cover = match picture {
        Some(path) => {
            // The clip of `overflow_hidden` is a rectangle, so the picture rounds its own corners.
            let pic = img(path).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover);
            cover.child(if item.kind.ends_with("artists") {
                pic.rounded_full()
            } else {
                pic.rounded(px(8.))
            })
        }
        // No picture (Apple sends none, or its link is dead): the grey tile with a note, as the web player draws it.
        None => cover.flex().items_center().justify_center().child(icon(
            if item.kind.ends_with("artists") {
                "artists"
            } else {
                "songs"
            },
            (w.min(h) * 0.3).round(),
            white(0.18),
        )),
    };
    let cover = match probe {
        Some(p) => cover.child(p),
        None => cover,
    };
    let cover = if item.play.is_some() && !tall {
        cover.child(
            div()
                .id(("play", {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    item.id.hash(&mut h);
                    h.finish() as usize
                }))
                .absolute()
                .left(px(8.))
                .bottom(px(8.))
                .size(px(30.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x000000a6))
                .opacity(0.)
                .group_hover("cover", |s| s.opacity(1.))
                .cursor_pointer()
                .on_click({
                    let it = item.clone();
                    cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.play_item(&it, cx);
                    })
                })
                .child(icon("play", 14., rgb(0xffffff))),
        )
    } else {
        cover
    };
    let mut words = div().flex().flex_col().w(px(w)).text_size(px(12.)).line_height(px(16.));
    words = words.child(
        div()
            .text_color(tok(LABEL))
            .font_weight(FontWeight::MEDIUM)
            .truncate()
            .child(item.name.clone()),
    );
    if let Some(sub) = &item.subtitle {
        words = words.child(
            div()
                .text_color(white(0.5))
                .font_weight(FontWeight::MEDIUM)
                .child(sub.clone()),
        );
    }
    if tall {
        // A Top Picks card: the words sit in a dark chin over the picture's foot, with a play button.
        let chin = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .px(px(12.))
            .pb(px(12.))
            .pt(px(44.))
            .flex()
            .items_end()
            .gap(px(8.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x00000000), 0.),
                linear_color_stop(rgba(0x000000b8), 1.),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .children(item.badge.clone().map(|b| {
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(white(0.7))
                            .child(b.to_uppercase())
                    }))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(white(0.95))
                            .truncate()
                            .child(item.name.clone()),
                    )
                    .children(
                        item.description
                            .clone()
                            .or(item.subtitle.clone())
                            .map(|t| div().h(px(16.)).overflow_hidden().text_color(white(0.7)).child(t)),
                    ),
            )
            .child(
                div()
                    .id(("play", {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        item.id.hash(&mut h);
                        h.finish() as usize
                    }))
                    .flex_none()
                    .size(px(30.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x00000099))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0x000000d0)))
                    .on_click({
                        let it = item.clone();
                        cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            app.play_item(&it, cx);
                        })
                    })
                    .child(icon("play", 14., rgb(0xffffff))),
            );
        return div()
            .group("cover")
            .flex()
            .flex_col()
            .flex_none()
            .child(cover.child(chin));
    }
    div()
        .group("cover")
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(7.))
        .child(cover)
        .child(words)
}

/// A browse category as the web draws it: a 16:9 brick, the picture over the category's colour at full strength, the
/// name at the bottom left in white, 10 px corners.
fn genre_tile(loaded: &Loaded, item: &Item, w: f32) -> Div {
    let colour = item
        .hero_artwork
        .as_ref()
        .or(item.artwork.as_ref())
        .and_then(|a| a.bg_color.as_deref())
        .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
        .unwrap_or(0x3a3a3c);
    let h = (w * 9. / 16.).round();
    let mut cover = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(rgb(colour));
    if let Some(path) = art(loaded, item, true) {
        // The clip is a rectangle, so the picture carries the corners itself.
        cover = cover.child(
            img(path)
                .w(px(w))
                .h(px(h))
                .rounded(px(10.))
                .object_fit(ObjectFit::Cover),
        );
    }
    cover.child(
        div()
            .absolute()
            .left(px(12.))
            .right(px(12.))
            .bottom(px(9.))
            .text_size(px(17.))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0xffffff))
            .child(item.name.clone()),
    )
}

/// How many bricks the Search page puts across, as the web does by the width of the window (one fewer with a
/// side panel open), and the gap between them.
pub(super) fn brick_columns(window_w: f32, panel_open: bool) -> (f32, f32) {
    let cols: f32 = match window_w {
        w if w >= 1580. => 5.,
        w if w >= 1260. => 4.,
        w if w >= 1000. => 3.,
        _ => 2.,
    };
    let cols = if panel_open { cols - 1. } else { cols };
    (cols.max(1.), if window_w >= 1000. { 20. } else { 10. })
}

/// Library: a hairline above each shelf and a round fold button at its right.
fn library_head(title: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .pr(px(36.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(18.))
                .font_weight(FontWeight::BOLD)
                .text_color(tok(LABEL))
                .child(title.to_owned())
                .child(icon("chev", 14., white(0.5))),
        )
        .child(
            div()
                .size(px(22.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(tok(FILL_ROW))
                .child(icon("chevdown", 11., white(0.6))),
        )
}

/// The three-dot button of a row: a click opens the same menu as a right-click on it.
fn dots_btn(item: &Item, size: f32, cx: &mut Context<App>) -> Stateful<Div> {
    let item = item.clone();
    div()
        .id(SharedString::from(format!("dots-{}", item.id)))
        .cursor_pointer()
        .child(icon("dots", size, white(0.6)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, e: &gpui::MouseDownEvent, _, cx| {
                app.menu = Some((e.position, item.clone()));
                app.menu_bar = false;
                app.menu_sub = false;
                cx.stop_propagation();
                cx.notify();
            }),
        )
}

/// A song as two-column library rows: cover, title, artist, time, star, dots.
fn library_song(loaded: &Loaded, item: &Item, cx: &mut Context<App>) -> Div {
    let thumb = div()
        .size(px(30.))
        .flex_none()
        .rounded(px(4.))
        .overflow_hidden()
        .bg(rgb(0x2a2a2c));
    let thumb = match art(loaded, item, false) {
        Some(p) => thumb.child(img(p).size(px(30.)).object_fit(ObjectFit::Cover)),
        None => thumb,
    };
    div()
        .w(px(497.))
        .h(px(36.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(R_CONTROL))
        .hover(|s| s.bg(tok(FILL_ROW)))
        .child(thumb)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_size(px(11.))
                .line_height(px(14.))
                .child(
                    div()
                        .text_color(tok(LABEL))
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .text_color(white(0.5))
                        .truncate()
                        .child(item.subtitle.clone().unwrap_or_default()),
                ),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(white(0.5))
                .child(item.duration_ms.map(clock).unwrap_or_default()),
        )
        .child(icon("star", 14., white(0.6)))
        .child(dots_btn(item, 14., cx))
}

/// A small glass pill of icon buttons / a label (Play, shuffle, star, download, dots).
fn action_pill(parts: &[(&'static str, Option<&'static str>)], menu: Option<&Item>, cx: &mut Context<App>) -> Div {
    let mut row = glass(40.).h(px(32.)).px(px(10.)).flex().items_center().gap(px(12.));
    for (i, (glyph, label)) in parts.iter().enumerate() {
        if i > 0 && label.is_some() {
            row = row.child(div().w(px(1.)).h(px(14.)).bg(white(0.2)));
        }
        if let (&"dots", Some(item)) = (glyph, menu) {
            row = row.child(dots_btn(item, 14., cx));
            continue;
        }
        if let (&"download", Some(item)) = (glyph, menu) {
            row = row.child(super::downloads::download_btn(item, 14., tok(LABEL), cx));
            continue;
        }
        let mut b = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon(glyph, 14., tok(LABEL)));
        if let Some(l) = label {
            b = b.child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tok(LABEL))
                    .child(*l),
            );
        }
        row = row.child(b);
    }
    row
}

fn search_pill(label: &'static str) -> Div {
    glass(40.)
        .w(px(210.))
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon("search", 13., white(0.6)))
        .child(div().text_size(px(12.)).text_color(white(0.4)).child(label))
}

/// A tint in the album's own colour that fades out downward.
fn tint(hex: Option<&str>, height: f32) -> Div {
    let v = hex
        .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
        .unwrap_or(0x3a3a3c);
    let mut top = rgba((v << 8) | 0xff);
    top.a = 0.55;
    let mut bottom = rgba((v << 8) | 0xff);
    bottom.a = 0.0;
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(height))
        .bg(linear_gradient(
            180.,
            linear_color_stop(top, 0.),
            linear_color_stop(bottom, 1.),
        ))
}

/// Column name and width; 0 means the column shares the leftover width.
/// Below this window width the sidebar starts hidden.
pub(super) const NARROW: f32 = 900.;

/// The Search bar's room: the pill's width, whether it can sit in the middle of the bar, and whether the scope toggle
/// fits beside it. The pill shrinks (down to 150 px) before the toggle is dropped, so the two never overlap.
fn search_top_layout(app: &App, window: &Window) -> (f32, bool, bool) {
    let width = f32::from(window.viewport_size().width) / scale();
    let side = side_shown(app.sidebar_open, app.sidebar_pinned, width);
    search_bar_room(width, side, app.signed_in)
}

pub(super) fn search_bar_room(width: f32, side: bool, signed_in: bool) -> (f32, bool, bool) {
    // The bar's own width: the page less the sidebar, the 52 px kept free at the right and the 14 px side padding.
    let bar = width - if side { 213. } else { 0. } - 52. - 28.;
    let nav = 88.;
    let toggle = if signed_in { 200. } else { 120. };
    let gap = 16.;
    let full = 308.;
    // Centred: both neighbours clear the pill with the gap to spare.
    let side_room = (bar - full) / 2.;
    if side_room >= nav + gap && side_room >= toggle + 36. - 14. + gap {
        return (full, true, true);
    }
    let with_toggle = bar - nav - toggle - gap * 2.;
    if with_toggle >= 150. {
        return (with_toggle.min(full), false, true);
    }
    ((bar - nav - gap).clamp(120., full), false, false)
}

/// The song table's column widths for a page `avail` px wide: narrow windows drop Year, Genre and Album in turn,
/// and the rest share the leftover width (title 3 : artist 2 : album 2 : genre 1.2).
#[derive(Clone, Copy)]
struct Cols {
    title: f32,
    artist: f32,
    album: f32,
    genre: f32,
    year: f32,
}

pub(super) const SORT_COLS: [&str; 6] = ["Song Name", "Artist", "Album", "Genre", "Year", "Time"];

/// The songs to show: filtered by the page's search text, then in the chosen order.
pub(super) fn songs_view<'a>(items: &'a [Item], q: &str, sort: (u8, bool)) -> Vec<&'a Item> {
    let q = q.trim().to_lowercase();
    let has = |s: &Option<String>| s.as_deref().is_some_and(|t| t.to_lowercase().contains(&q));
    let mut v: Vec<&Item> = items
        .iter()
        .filter(|i| {
            q.is_empty() || i.name.to_lowercase().contains(&q) || has(&i.subtitle) || has(&i.album) || has(&i.genre)
        })
        .collect();
    let text = |o: &Option<String>| o.as_deref().unwrap_or("").to_lowercase();
    v.sort_by(|a, b| {
        let o = match sort.0 {
            1 => text(&a.subtitle).cmp(&text(&b.subtitle)),
            2 => text(&a.album).cmp(&text(&b.album)),
            3 => text(&a.genre).cmp(&text(&b.genre)),
            4 => text(&a.year).cmp(&text(&b.year)),
            5 => a.duration_ms.cmp(&b.duration_ms),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        // Ties keep a stable, readable order.
        let o = o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        if sort.1 { o } else { o.reverse() }
    });
    v
}

const TIME_W: f32 = 52.;
const YEAR_W: f32 = 48.;
/// The bottom strip the player bar covers: menus end above it.
const BAR_RESERVE: f32 = 80.;
/// The narrowest window that still shows a pinned sidebar.
const PINNED_MIN: f32 = 520.;

/// Whether the sidebar takes a column of the window: a narrow window hides it unless it is pinned, and one too narrow
/// for it and the player bar side by side hides it even then.
pub(super) fn side_shown(open: bool, pinned: bool, width: f32) -> bool {
    open && (width >= NARROW || (pinned && width >= PINNED_MIN))
}
const ACTIONS_W: f32 = 50.;
/// The same inset at both ends of a song row: the cover on the left, the last icon on the right.
const ROW_INSET: f32 = 14.;

fn table_cols(avail: f32) -> Cols {
    let year = if avail >= 760. { YEAR_W } else { 0. };
    let weights = [
        3.,
        if avail >= 380. { 2. } else { 0. },
        if avail >= 520. { 2. } else { 0. },
        if avail >= 640. { 1.2 } else { 0. },
    ];
    let flex = (avail - 2. * ROW_INSET - TIME_W - ACTIONS_W - year - 8.).max(120.);
    let total: f32 = weights.iter().sum();
    let w = |k: f32| (flex * k / total).floor();
    Cols {
        title: w(weights[0]),
        artist: w(weights[1]),
        album: w(weights[2]),
        genre: w(weights[3]),
        year,
    }
}

fn cell_w(w: f32) -> Div {
    div().w(px(w)).flex_none().overflow_hidden()
}

/// The header of the song table: Song Name, Time, Artist name, Album name, Genre, Year.
fn table_head(c: Cols) -> Div {
    let mut row = div()
        .h(px(52.))
        .w_full()
        .flex()
        .items_center()
        .px(px(ROW_INSET))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(white(0.6))
        .child(cell_w(c.title).child(div().pl(px(44.)).child(crate::i18n::tr("Song Name"))))
        .child(cell_w(TIME_W).child(crate::i18n::tr("Time")));
    for (name, w) in [
        ("Artist name", c.artist),
        ("Album name", c.album),
        ("Genre", c.genre),
        ("Year", c.year),
    ] {
        if w > 0. {
            row = row.child(cell_w(w).pr(px(8.)).child(name));
        }
    }
    row.child(div().flex_1().min_w(px(ACTIONS_W)))
}

/// A song as a table row: cover and title, time, artist, album, genre, year, then download / star / dots.
fn table_row(loaded: &Loaded, item: &Item, shaded: bool, c: Cols, loved: bool, cx: &mut Context<App>) -> Div {
    let thumb = div()
        .size(px(34.))
        .flex_none()
        .rounded(px(4.))
        .overflow_hidden()
        .bg(rgb(0x2a2a2c));
    let thumb = match art(loaded, item, false) {
        Some(p) => thumb.child(img(p).size(px(34.)).object_fit(ObjectFit::Cover)),
        None => thumb,
    };
    let cell = |w: f32, t: String| {
        cell_w(w)
            .pr(px(8.))
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(white(0.6))
            .truncate()
            .child(t)
    };
    let mut row = div()
        .h(px(58.))
        .w_full()
        .px(px(ROW_INSET))
        .flex()
        .items_center()
        .rounded(px(8.))
        .bg(if shaded { tok(FILL_ROW) } else { rgba(0x00000000) })
        .hover(|s| s.bg(tok(FILL_HOVER)))
        .child(
            cell_w(c.title).flex().items_center().gap(px(10.)).child(thumb).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(8.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tok(LABEL))
                    .truncate()
                    .child(item.name.clone()),
            ),
        )
        .child(cell(TIME_W, item.duration_ms.map(clock).unwrap_or_default()));
    for (w, t) in [
        (c.artist, item.subtitle.clone()),
        (c.album, item.album.clone()),
        (c.genre, item.genre.clone()),
        (c.year, item.year.clone()),
    ] {
        if w > 0. {
            row = row.child(cell(w, t.unwrap_or_default()));
        }
    }
    let id = item.id.clone();
    let star = div()
        .id(SharedString::from(format!("star-{}", item.id)))
        .cursor_pointer()
        .child(icon(
            if loved { "star_fill" } else { "star" },
            17.,
            if loved { rgb(0xfc3c44).into() } else { white(0.6) },
        ))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.toggle_love(id.clone(), !loved, cx);
        }));
    row.child(
        div()
            .flex_1()
            .min_w(px(ACTIONS_W))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(14.))
            .child(super::downloads::download_btn(item, 15., white(0.6), cx))
            .child(star),
    )
}

/// A numbered track row: number, title, time, then download / star / dots.
fn track_row(n: usize, item: &Item, cx: &mut Context<App>) -> Div {
    div()
        .h(px(62.))
        .w_full()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(white(0.06))
        .hover(|s| s.bg(rgba(0xffffff08)))
        .child(
            div()
                .w(px(34.))
                .pl(px(10.))
                .text_size(px(12.))
                .text_color(white(0.5))
                .child(format!("{}", n + 1)),
        )
        .child(
            div()
                .w(px(260.))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tok(LABEL))
                .truncate()
                .child(item.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(12.))
                .text_color(white(0.5))
                .child(item.duration_ms.map(clock).unwrap_or_default()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(18.))
                .pr(px(14.))
                .child(super::downloads::download_btn(item, 16., white(0.6), cx))
                .child(icon("star", 18., white(0.6)))
                .child(dots_btn(item, 16., cx)),
        )
}

/// One of the artist's top songs: cover, title, "album - year", time, then the three icons.
fn top_song(loaded: &Loaded, item: &Item, cx: &mut Context<App>) -> Div {
    let thumb = div()
        .size(px(36.))
        .flex_none()
        .rounded(px(4.))
        .overflow_hidden()
        .bg(rgb(0x2a2a2c));
    let thumb = match art(loaded, item, false) {
        Some(p) => thumb.child(img(p).size(px(36.)).object_fit(ObjectFit::Cover)),
        None => thumb,
    };
    div()
        .h(px(52.))
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(thumb)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_size(px(12.))
                .line_height(px(16.))
                .child(
                    div()
                        .text_color(tok(LABEL))
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .text_color(white(0.5))
                        .truncate()
                        .child(item.subtitle.clone().unwrap_or_default()),
                ),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(white(0.5))
                .child(item.duration_ms.map(clock).unwrap_or_default()),
        )
        .child(super::downloads::download_btn(item, 14., white(0.6), cx))
        .child(icon("star", 16., white(0.6)))
        .child(dots_btn(item, 14., cx))
}

/// A hero card of the New page: the badge in small caps, the title, the byline, then the wide picture with the
/// editorial blurb over its foot.
fn hero_card(loaded: &Loaded, item: &Item, w: f32) -> Div {
    hero_card_r(loaded, item, w, 1.7435, None)
}

/// A feature card `w` wide whose picture is `ratio` times wider than tall.
fn hero_card_r(
    loaded: &Loaded,
    item: &Item,
    w: f32,
    ratio: f32,
    frame: Option<std::sync::Arc<gpui::RenderImage>>,
) -> Div {
    let h = (w / ratio).round();
    let mut pic = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .rounded(px(R_GROUP))
        .overflow_hidden()
        .bg(rgb(0x1d1d1f));
    if let Some(f) = frame {
        pic = pic.child(img(f).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover));
    } else if let Some(p) = art(loaded, item, true) {
        pic = pic.child(img(p).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover));
    }
    if let Some(text) = item.description.as_ref().filter(|_| item.kind != "editorial-elements") {
        pic = pic.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .px(px(14.))
                .pb(px(12.))
                .pt(px(30.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgba(0x00000000), 0.),
                    linear_color_stop(rgba(0x000000b3), 1.),
                ))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(tok(LABEL))
                .max_h(px(70.))
                .overflow_hidden()
                .flex()
                .items_end()
                .gap(px(10.))
                .child(div().flex_1().child(text.clone()))
                .child(
                    div()
                        .flex_none()
                        .size(px(28.))
                        .rounded_full()
                        .bg(rgba(0x000000a0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(svg().path("icons/play.svg").size(px(14.)).text_color(white(0.95))),
                ),
        );
    }
    div()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .h(px(66.))
                .overflow_hidden()
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(white(0.5))
                        .child(item.badge.clone().unwrap_or_default().to_uppercase()),
                )
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(19.))
                        .text_color(tok(LABEL))
                        .truncate()
                        .child(item.name.clone()),
                )
                .children(item.subtitle.clone().map(|t| {
                    div()
                        .text_size(px(15.))
                        .line_height(px(19.))
                        .text_color(white(0.5))
                        .truncate()
                        .child(t)
                })),
        )
        .child(pic)
}

/// Width available to a page's content, as the shelves lay themselves out.
fn content_w(app: &App) -> f32 {
    let side = side_shown(app.sidebar_open, app.sidebar_pinned, app.view_w);
    (app.view_w - if side { 213. } else { 0. } - 72. - 24.).max(300.)
}

/// Where the page's content starts from the window's left edge: its padding, plus the floating sidebar.
fn lead_w(app: &App) -> f32 {
    let side = side_shown(app.sidebar_open, app.sidebar_pinned, app.view_w);
    36. + if side { 213. } else { 0. }
}

/// Item width for a shelf that shows `cols` items across `avail` px with `gap` between them, as the web player does:
/// 6 / 5 / 4 across by window width (portrait cards 5 / 4 / 3).
fn shelf_item_w(avail: f32, gap: f32, portrait: bool) -> f32 {
    let cols = match (avail >= 1100., avail >= 800.) {
        (true, _) => 6.,
        (_, true) => 5.,
        _ => 4.,
    } - if portrait { 1. } else { 0. };
    ((avail - gap * (cols - 1.)) / cols).floor()
}

/// A row that scrolls sideways only for a gesture that is mostly sideways (or shift + wheel), and pages with the
/// arrows at its sides. A vertical gesture, even one with a little sideways drift, passes through and scrolls the page.
/// `art_h` is the height of the pictures, so the arrows sit at their middle.
fn hrow(
    app: &App,
    key: String,
    n: usize,
    item_w: f32,
    art_h: f32,
    gap: f32,
    inner: Div,
    cx: &mut Context<App>,
) -> Stateful<Div> {
    // The page's content box: from after the sidebar to the right margin.
    let viewport = app.view_w - lead_w(app) - 36.;
    // A row whose items all fit the page does not scroll and shows no arrows; otherwise it stops with its last
    // item against the right margin, never further.
    let max = n as f32 * (item_w + gap) - gap - viewport;
    let max = if max < 2. { 0. } else { max };
    // A stale offset (another page, a wider window) never pushes the row out of view.
    let offset = app.rows.get(&key).copied().unwrap_or(0.).clamp(-max, 0.);
    let step = (((viewport + gap) / (item_w + gap)).floor().max(1.) * (item_w + gap)).min(max.max(item_w));
    let k = key.clone();
    let lead = lead_w(app);
    // The web's paging arrows: a tall, thin chevron on a small blurred pill that hangs over the edge of the content.
    let arrow = |id: &'static str, name: &'static str, delta: f32, key: String| {
        div()
            .id((id, key.len() + n))
            .absolute()
            .top(px((art_h / 2. - 26.).max(0.)))
            .w(px(28.))
            .h(px(52.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .on_hover({
                let k = key.clone();
                cx.listener(move |app, hovered: &bool, _, cx| {
                    if *hovered {
                        app.pill_hover = Some(k.clone());
                    } else if app.pill_hover.as_ref() == Some(&k) {
                        app.pill_hover = None;
                    }
                    cx.notify();
                })
            })
            .bg(rgba(0x28282880))
            .backdrop_blur(px(40.))
            .backdrop_saturate(1.8)
            .border_1()
            .border_color(white(0.14))
            .shadow_md()
            .occlude()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0x58585890)))
            .child({
                // One glyph, pointing left; the right arrow turns it half way round.
                let glyph = svg()
                    .path("icons/shelf-l.svg")
                    .w(px(8.5))
                    .h(px(30.5))
                    .text_color(rgb(0xb8baa3));
                if name == "shelf-r" {
                    glyph.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::PI)))
                } else {
                    glyph
                }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                // The page slides: an ease-out over a fifth of a second, replaced by any newer click.
                let from = app.rows.get(&key).copied().unwrap_or(0.);
                let to = (from + delta).clamp(-max, 0.);
                app.row_gen += 1;
                let gen_ = app.row_gen;
                let key = key.clone();
                cx.spawn(async move |this, cx| {
                    // Timed, not counted in frames: an ease-in-out over half a second, like a browser's smooth scroll.
                    const SLIDE: f32 = 0.5;
                    let start = std::time::Instant::now();
                    loop {
                        cx.background_executor().timer(Duration::from_millis(8)).await;
                        let t = (start.elapsed().as_secs_f32() / SLIDE).min(1.);
                        let ease = if t < 0.5 {
                            4. * t * t * t
                        } else {
                            1. - (-2. * t + 2.).powi(3) / 2.
                        };
                        let key = key.clone();
                        let alive = this.update(cx, move |app, cx| {
                            if app.row_gen != gen_ {
                                return false;
                            }
                            app.rows.insert(key, from + (to - from) * ease);
                            cx.notify();
                            true
                        });
                        if !alive.unwrap_or(false) || t >= 1. {
                            return;
                        }
                    }
                })
                .detach();
            }))
    };
    // The row runs from the window's left edge to its right edge, so the items slide under the sidebar.
    let shown = app.row_hover.as_ref() == Some(&key) || app.pill_hover.as_ref() == Some(&key);
    let hover_key = key.clone();
    let wrap = div()
        .id(SharedString::from(format!("hw-{key}")))
        .on_hover(cx.listener(move |app, hovered: &bool, _, cx| {
            if *hovered {
                app.row_hover = Some(hover_key.clone());
            } else if app.row_hover.as_ref() == Some(&hover_key) {
                app.row_hover = None;
            }
            cx.notify();
        }))
        .relative()
        .flex_none()
        .w(px(app.view_w))
        .ml(px(-lead));
    let mut wrap = wrap.child(
        div()
            .id(SharedString::from(key.clone()))
            .w_full()
            .overflow_hidden()
            .on_scroll(cx.listener(move |app, e: &gpui::ScrollEvent, window, cx| {
                let d = e.delta.pixel_delta(window.line_height());
                let (mut dx, dy) = (f32::from(d.x), f32::from(d.y));
                if e.modifiers.shift && dx == 0. {
                    dx = dy;
                } else if dx.abs() <= dy.abs() * 2. || dx.abs() < 0.5 {
                    return;
                }
                app.row_gen += 1;
                let now = app.rows.get(&k).copied().unwrap_or(0.);
                app.rows.insert(k.clone(), (now + dx).clamp(-max, 0.));
                cx.stop_propagation();
                cx.notify();
            }))
            .child(inner.ml(px(lead + offset))),
    );
    if shown && offset < -0.5 {
        wrap = wrap.child(arrow("row-left", "shelf-l", step, key.clone()).left(px((lead - 25.).max(4.))));
    }
    if shown && offset > -max + 0.5 && max > 0. {
        wrap = wrap.child(arrow("row-right", "shelf-r", -step, key.clone()).right(px(11.)));
    }
    wrap
}

pub(super) fn shelf(app: &mut App, loaded: &Loaded, index: usize, s: &Section, cx: &mut Context<App>) -> Div {
    let library = matches!(app.source, Source::LibraryHome);
    let mut block = div().flex().flex_col().gap(px(14.)).w_full();
    if library {
        block = block.pt(px(14.)).border_t_1().border_color(white(0.1));
        if let Some(title) = &s.title {
            block = block.child(library_head(title));
        }
    } else if let Some(title) = &s.title {
        let mut head = div().flex().items_center().gap(px(4.)).child(
            div()
                .text_size(px(18.))
                .font_weight(FontWeight::BOLD)
                .font_family(super::font())
                .text_color(rgb(0xffffff))
                .child(crate::i18n::tr(title)),
        );
        if s.has_more {
            head = head.child(icon("chev", 14., white(0.5)));
            // On the New and Radio pages the shelf's id is the room that lists all of it.
            if matches!(app.source, Source::New | Source::Radio) {
                let target = Source::Room(s.id.clone(), s.title.clone().unwrap_or_default());
                block = block.child(
                    head.id(("see-all", index))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx))),
                );
            } else {
                block = block.child(head);
            }
        } else {
            block = block.child(head);
        }
    }
    if s.id == "topResults" && !library {
        let mut col = div().flex().flex_col();
        for (n, i) in s.items.iter().take(6).enumerate() {
            col = col.child(result_row(loaded, n, i, cx));
        }
        return block.child(col);
    }
    match s.kind {
        SectionKind::List => {
            if library {
                let mut grid = div().flex().flex_row().flex_wrap().gap(px(8.));
                for i in s.items.iter().take(6) {
                    grid = grid.child(library_song(loaded, i, cx));
                }
                return block.child(grid);
            }
            let mut col = div().flex().flex_col();
            for (n, i) in s.items.iter().take(25).enumerate() {
                col = col.child(song_row(loaded, n, i));
            }
            block.child(col)
        }
        SectionKind::Banner => block,
        SectionKind::Links => {
            let mut col = div().flex().flex_col().gap(px(20.)).w_full().pr(px(36.));
            for (r, chunk) in s.items.chunks(3).enumerate() {
                let mut line = div().flex().flex_row().gap(px(20.)).w_full();
                for (k, i) in chunk.iter().enumerate() {
                    let n = r * 3 + k;
                    let url = i
                        .url
                        .clone()
                        .filter(|u| u.starts_with("https://music.apple.com/concerts"));
                    let target = opens(i);
                    line = line.child(
                        div()
                            .id(("more", index * 100 + n))
                            .flex_1()
                            .h(px(44.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .rounded(px(10.))
                            .bg(white(0.06))
                            .cursor_pointer()
                            .text_size(px(15.))
                            .text_color(rgb(0xffffff))
                            .child(crate::i18n::tr(&i.name))
                            .child(icon("chev", 14., white(0.5)))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(t) = target.clone() {
                                    app.open(t, cx);
                                } else if let Some(u) = &url {
                                    let _ = std::process::Command::new("xdg-open").arg(u).spawn();
                                }
                            })),
                    );
                }
                col = col.child(line);
            }
            block.child(col)
        }
        SectionKind::Bricks => {
            let side = side_shown(app.sidebar_open, app.sidebar_pinned, app.view_w);
            let avail = app.view_w - if side { 213. } else { 0. } - 72. - 24.;
            let (cols, gap) = brick_columns(app.view_w, app.panel != 0);
            let cw = ((avail - gap * (cols - 1.)) / cols).floor().max(120.);
            let mut row = div().id(("genres", index)).flex().flex_row().flex_wrap().gap(px(gap));
            for (n, i) in s.items.iter().enumerate() {
                let t = genre_tile(loaded, i, cw);
                row = row.child(match opens(i) {
                    Some(target) => t
                        .id(("gt", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                        .into_any_element(),
                    None => t.into_any_element(),
                });
            }
            block.child(row)
        }
        SectionKind::Hero => {
            let mut row = div().flex().flex_row().gap(px(20.)).pr(px(36.));
            let sq = shelf_item_w(content_w(app), 20., true).max(120.);
            // Two cards fill the page's width, as on the web (never wider than the design's 475).
            let hw = ((((app.view_w - 320.).max(300.)) - 20.) / 2.).clamp(260., 475.).floor();
            match s.display.as_deref() {
                // Home's "Top Picks": portrait cards (Apple animates them; the still is drawn here).
                Some("MusicNotesHeroShelf") => {
                    for (n, i) in s.items.iter().enumerate() {
                        let frame = live_of(app, i, true);
                        let t = menu_on(
                            tile_sized(loaded, i, sq, (sq * 4. / 3.).round(), true, frame, cx),
                            i,
                            cx,
                        );
                        // A promo card (Replay 2026) opens its own web page.
                        let web = i
                            .url
                            .clone()
                            .filter(|u| u.starts_with("https://replay.music.apple.com/"));
                        row = row.child(match (opens(i), web) {
                            (Some(target), _) => t
                                .id(("tall", index * 1000 + n))
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                                .into_any_element(),
                            (None, Some(url)) => t
                                .id(("tall", index * 1000 + n))
                                .cursor_pointer()
                                .on_click(move |_, _, _| {
                                    let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
                                })
                                .into_any_element(),
                            (None, None) => t.into_any_element(),
                        });
                    }
                }
                // Home's single wide feature.
                Some("MusicSuperHeroShelf") => {
                    // Home's feature spans the whole page, as on the web (a 2.4 : 1 picture).
                    let full = (app.view_w - lead_w(app) - 36.).floor().max(300.);
                    for i in s.items.iter().take(1) {
                        // Apple animates it: the live frame, decoded at the size drawn (device pixels).
                        let frame = app.banner.as_ref().and_then(|b| {
                            let k = app.win_scale * f32::from(crate::theme::px(1.));
                            b.want(full * k, (full * 3. / 7.).round() * k);
                            b.frame()
                        });
                        row = row.child(hero_card_r(loaded, i, full, 7. / 3., frame));
                    }
                }
                _ => {
                    for (n, i) in s.items.iter().enumerate() {
                        let c = menu_on(hero_card(loaded, i, hw), i, cx);
                        row = row.child(match opens(i) {
                            Some(target) => c
                                .id(("hero", index * 1000 + n))
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                                .into_any_element(),
                            None => c.into_any_element(),
                        });
                    }
                }
            }
            let w = match s.display.as_deref() {
                Some("MusicNotesHeroShelf") => sq,
                Some("MusicSuperHeroShelf") => (app.view_w - lead_w(app) - 36.).floor().max(300.),
                _ => hw,
            };
            block.child(hrow(
                app,
                format!("hero{index}"),
                s.items.len(),
                w,
                if s.display.as_deref() == Some("MusicNotesHeroShelf") {
                    (w * 4. / 3.).round()
                } else if s.display.as_deref() == Some("MusicSuperHeroShelf") {
                    (w * 3. / 7.).round()
                } else {
                    // The picture sits under the card's 66 px header and 6 px gap; the arrows centre on the picture.
                    2. * 72. + (w / 1.7435).round()
                },
                20.,
                row,
                cx,
            ))
        }
        // Grids (library lists, genres, search groups) are a matrix of covers that wraps, never a sideways row.
        SectionKind::Grid if !library && !matches!(app.source, Source::Home | Source::New | Source::Radio) => {
            // Columns of at least 160 px that share the whole width of the page.
            let side = side_shown(app.sidebar_open, app.sidebar_pinned, app.view_w);
            let avail = app.view_w - if side { 213. } else { 0. } - 72. - 24.;
            let video = s.items.first().is_some_and(|i| i.kind.ends_with("videos"));
            let least = if video { 240. } else { 160. };
            let cols = ((avail + 20.) / (least + 20.)).floor().max(1.);
            let cw = ((avail - 20. * (cols - 1.)) / cols).floor();
            let mut grid = div().flex().flex_row().flex_wrap().gap_x(px(20.)).gap_y(px(24.));
            for (n, i) in s.items.iter().take(100).enumerate() {
                let frame = live_of(app, i, false);
                let t = menu_on(tile_w(loaded, i, frame, cw, cx), i, cx);
                grid = grid.child(match opens(i) {
                    Some(target) => t
                        .id(("gtile", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                        .into_any_element(),
                    None => t.into_any_element(),
                });
            }
            block.child(grid)
        }
        _ if !library && s.items.iter().take(4).all(|i| i.kind == "songs") => {
            // Songs as columns of two rows, scrolling sideways, as the web player lays out "Best New Songs".
            let mut row = div().flex().flex_row().gap(px(24.)).pr(px(36.));
            for (n, pair) in s.items.chunks(2).take(10).enumerate() {
                let mut colm = div().w(px(330.)).flex_none().flex().flex_col();
                for (k, i) in pair.iter().enumerate() {
                    let play = i.clone();
                    let r = div()
                        .id(("topsong", index * 10_000 + n * 2 + k))
                        .cursor_pointer()
                        .border_b_1()
                        .border_color(white(0.08))
                        .child(top_song(loaded, i, cx))
                        .on_click(cx.listener(move |app, _, _, cx| app.play_item(&play, cx)));
                    colm = colm.child(menu_on(r, i, cx));
                }
                row = row.child(colm);
            }
            block.child(hrow(
                app,
                format!("songs{index}"),
                s.items.len().div_ceil(2).min(10),
                330.,
                110.,
                24.,
                row,
                cx,
            ))
        }
        _ => {
            let video = s.items.first().is_some_and(|i| i.kind.ends_with("videos"));
            let portrait = false;
            let gap = if library { 26. } else { 20. };
            let w = if library {
                160.
            } else if video {
                240.
            } else {
                shelf_item_w(content_w(app), gap, portrait).max(120.)
            };
            let mut row = div().flex().flex_row().gap(px(gap)).pr(px(36.));
            for (n, i) in s.items.iter().take(if library { 6 } else { 30 }).enumerate() {
                let frame = live_of(app, i, portrait);
                let t = if portrait {
                    tile_sized(loaded, i, w, (w * 4. / 3.).round(), true, frame, cx)
                } else {
                    tile_w(loaded, i, frame, w, cx)
                };
                let t = menu_on(t, i, cx);
                row = row.child(match opens(i) {
                    Some(target) => t
                        .id(("tile", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                        .into_any_element(),
                    None => t.into_any_element(),
                });
            }
            block.child(hrow(
                app,
                format!("shelf{index}"),
                s.items.len().min(30),
                w,
                if video { (w * 9. / 16.).round() } else { w },
                gap,
                row,
                cx,
            ))
        }
    }
}

impl App {
    fn side_item(
        &self,
        id: impl Into<gpui::ElementId>,
        glyph: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        target: Source,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        div()
            .id(id)
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .bg(if active { rgba(0x7676801f) } else { rgba(0x00000000) })
            .hover(|s| s.bg(rgba(0x76768024)))
            .child(div().w(px(22.)).flex().justify_center().child(icon(
                glyph,
                15.,
                if active { tok(LABEL) } else { white(0.6) },
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(16.))
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { tok(LABEL) } else { white(0.6) })
                    .truncate()
                    .child(crate::i18n::tr(&label)),
            )
            .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
    }

    fn side_header(label: &'static str) -> Div {
        div()
            .w_full()
            .flex()
            .items_center()
            .pl(px(10.))
            .pr(px(4.))
            .pt(px(17.))
            .pb(px(8.))
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(white(0.5))
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::BOLD)
                    .child(crate::i18n::tr(label)),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child(crate::i18n::tr("Edit")))
            .child(
                div()
                    .w(px(24.))
                    .flex()
                    .justify_center()
                    .child(icon("chevdown", 11., white(0.25))),
            )
    }

    /// The floating glass sidebar (197 wide, 18 radius) that the panel button folds away.
    fn glass_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.source;
        let mut list = div()
            .id("fig-nav")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .px(px(8.))
            .py(px(10.))
            .pt(px(18.))
            .child(
                div().pl(px(10.)).pb(px(18.)).child(
                    svg()
                        .path("icons/logo.svg")
                        .w(px(104.))
                        .h(px(19.5))
                        .flex_none()
                        .text_color(rgb(0xffffff)),
                ),
            )
            .child(self.side_item(
                "f-search",
                "search",
                "Search",
                matches!(s, Source::Landing | Source::Search(_)),
                Source::Landing,
                cx,
            ))
            .child(self.side_item("f-home", "home", "Home", *s == Source::Home, Source::Home, cx))
            .child(self.side_item(
                "f-new",
                "new",
                "New",
                matches!(s, Source::New | Source::Genres | Source::Genre(_)),
                Source::New,
                cx,
            ))
            .children((!crate::prefs::get_bool("hide_radio", false)).then(|| {
                self.side_item(
                    "f-radio",
                    "airplay",
                    "Radio",
                    matches!(s, Source::Radio),
                    Source::Radio,
                    cx,
                )
            }));
        if self.signed_in {
            list = list.child(Self::side_header("Library"));
            for (i, (kind, glyph, label)) in [
                ("recent", "recent", "Recently Added"),
                ("songs", "songs", "Songs"),
                ("artists", "artists", "Artists"),
                ("albums", "albums", "Albums"),
                ("music-videos", "videos", "Videos"),
            ]
            .into_iter()
            .enumerate()
            {
                list = list.child(self.side_item(
                    ("f-lib", i),
                    glyph,
                    label,
                    *s == Source::Library(kind),
                    Source::Library(kind),
                    cx,
                ));
            }
            list = list.child(Self::side_header("Playlists")).child(self.side_item(
                "f-allpl",
                "playlist",
                "All Playlists",
                *s == Source::Library("playlists"),
                Source::Library("playlists"),
                cx,
            ));
            for (i, (id, name)) in self.playlists.iter().enumerate() {
                let active = matches!(s, Source::Playlist(p, _) if p == id);
                list = list.child(self.side_item(
                    ("f-pl", i),
                    "playlist",
                    name.clone(),
                    active,
                    Source::Playlist(id.clone(), name.clone()),
                    cx,
                ));
            }
        }
        let account = if self.signed_in {
            div()
                .id("f-signout")
                .mt(px(14.))
                .mx(px(6.))
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(R_CONTROL))
                .text_size(px(13.))
                .text_color(white(0.6))
                .cursor_pointer()
                .hover(|s| s.bg(white(0.08)))
                .child(crate::i18n::tr("Sign Out"))
                .on_click(cx.listener(|app, _, _, cx| app.sign_out(cx)))
        } else {
            div()
                .id("f-signin")
                .mt(px(14.))
                .mx(px(6.))
                .h(px(34.))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(white(0.12))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tok(LABEL))
                .cursor_pointer()
                .hover(|s| s.bg(white(0.18)))
                .child(crate::i18n::tr("Sign In"))
                .on_click(cx.listener(|app, _, window, cx| app.open_signin(window, cx)))
        };
        glass(18.)
            .bg(rgba(0x30303000 | (super::steppers::sidebar_alpha() * 255.).round() as u32))
            .backdrop_blur(px(super::steppers::glass_blur()))
            .backdrop_saturate(1.6)
            .occlude()
            .w(px(197.))
            .h_full()
            .child(list.child(account))
    }

    /// The button that shows or hides the sidebar.
    fn sidebar_toggle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("fig-toggle")
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(tok(FILL_ROW)))
            .child(icon("panel", 18., white(0.6)))
            .on_click(cx.listener(|app, _, window, cx| {
                // Below 900 px the sidebar starts hidden; the button flips whatever is showing now.
                let width = f32::from(window.viewport_size().width) / scale();
                let shown = side_shown(app.sidebar_open, app.sidebar_pinned, width);
                app.sidebar_pinned = !shown;
                app.sidebar_open = !shown || (f32::from(window.viewport_size().width) / scale()) < NARROW;
                cx.notify();
            }))
    }

    fn top_bar(&self, _main_w: f32, cx: &mut Context<Self>) -> Div {
        let toggle = self.sidebar_toggle(cx);
        let nav = glass(40.)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id("fig-back")
                    .cursor_pointer()
                    .child(icon(
                        "left",
                        13.,
                        if self.trail.is_empty() { white(0.25) } else { white(0.6) },
                    ))
                    .on_click(cx.listener(|app, _, _, cx| app.back(cx))),
            )
            .child(div().w(px(1.)).h(px(15.)).bg(white(0.2)))
            .child(icon("right", 13., white(0.25)));
        let bar = div()
            .relative()
            .h(px(62.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.))
            .gap(px(12.))
            .child(toggle)
            .child(nav);
        bar
    }

    /// The Songs page's bar: back/forward and the title at the left, sort / view / search at the right.
    fn songs_top(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let songs = matches!(self.source, Source::Library("songs"));
        let title: SharedString = match &self.state {
            State::Ready(l) => crate::i18n::tr(&l.page.title).into(),
            // While loading, show the page's own name, not a generic one.
            _ => match &self.source {
                Source::Library(k) => crate::load::LIBRARY
                    .iter()
                    .find(|l| l.0 == *k)
                    .map_or("Library", |l| l.1),
                _ => "Library",
            }
            .pipe_tr(),
        };
        let nav = glass(40.)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id("fsg-back")
                    .cursor_pointer()
                    .child(icon(
                        "left",
                        13.,
                        if self.trail.is_empty() { white(0.25) } else { white(0.6) },
                    ))
                    .on_click(cx.listener(|app, _, _, cx| app.back(cx))),
            )
            .child(div().w(px(1.)).h(px(15.)).bg(white(0.2)))
            .child(icon("right", 13., white(0.25)));
        div()
            .h(px(62.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.))
            .gap(px(12.))
            .child(self.sidebar_toggle(cx))
            .child(nav)
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tok(LABEL))
                    .child(title),
            )
            .child(div().flex_1())
            .children(songs.then(|| self.sort_button(cx)))
            .children(songs.then(|| self.songs_search(window, cx)))
            .child(div().w(px(22.)))
    }

    /// The sort button of the Songs page; its menu is `sort_layer`.
    fn sort_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.sort_menu;
        glass(40.)
            .id("songs-sort")
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .bg(if open { rgba(0x5c5c60cc) } else { rgba(0x30303099) })
            .child(icon("sort", 14., tok(LABEL)))
            .child(icon("chevdown", 11., white(0.6)))
            .on_click(cx.listener(|app, _, _, cx| {
                app.sort_menu = !app.sort_menu;
                cx.notify();
            }))
    }

    /// The Songs page's filter box: typing narrows the list to songs whose title, artist, album or genre match.
    fn songs_search(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let focused = self.songs_focus.is_focused(window);
        let shown: SharedString = if focused {
            format!("{}|", self.songs_q).into()
        } else if self.songs_q.is_empty() {
            "Search Songs".into()
        } else {
            self.songs_q.clone().into()
        };
        glass(40.)
            .id("songs-search")
            .track_focus(&self.songs_focus)
            .w(px(210.))
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_text()
            .child(icon("search", 13., white(0.6)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(if self.songs_q.is_empty() && !focused {
                        white(0.4)
                    } else {
                        tok(LABEL)
                    })
                    .truncate()
                    .child(shown),
            )
            .on_click(cx.listener(|app, _, window, cx| {
                window.focus(&app.songs_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "backspace" => {
                        app.songs_q.pop();
                    }
                    "escape" => app.songs_q.clear(),
                    "v" if k.modifiers.control || k.modifiers.platform => {
                        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                            app.songs_q.push_str(t.lines().next().unwrap_or(""));
                        }
                    }
                    _ if !k.modifiers.control && !k.modifiers.platform => {
                        if let Some(c) = &k.key_char {
                            app.songs_q.push_str(c);
                        }
                    }
                    _ => {}
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The sort menu: the column to sort by (check mark on the current one), then the direction.
    fn sort_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.sort_menu || !matches!(self.source, Source::Library("songs")) {
            return None;
        }
        let (col, asc) = self.songs_sort;
        let item = |id: (&'static str, usize), label: String, on: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(R_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(tok(MENU_HOVER)).backdrop_blur(px(12.)))
                .child(
                    div()
                        .w(px(18.))
                        .flex()
                        .justify_center()
                        .children(on.then(|| icon("check", 12., tok(LABEL)))),
                )
                .child(div().ml(px(4.)).child(label))
        };
        let mut list = div()
            .absolute()
            .top(px(48.))
            .right(px(258.))
            .w(px(190.))
            .p(px(5.))
            .flex()
            .flex_col()
            .rounded(px(R_GROUP))
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(24.))
            .backdrop_saturate(1.6)
            .border_1()
            .border_color(tok(SEPARATOR))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(tok(LABEL))
            .occlude();
        for (n, name) in SORT_COLS.iter().enumerate() {
            list = list.child(
                item(("sort-col", n), crate::i18n::tr(name), col as usize == n).on_click(cx.listener(
                    move |app, _, _, cx| {
                        app.songs_sort.0 = n as u8;
                        app.sort_menu = false;
                        cx.notify();
                    },
                )),
            );
        }
        list = list.child(div().h(px(1.)).my(px(4.)).mx(px(8.)).bg(tok(SEPARATOR)));
        for (n, name) in ["Ascending", "Descending"].iter().enumerate() {
            let name = &crate::i18n::tr(name);
            list = list.child(
                item(("sort-dir", n), crate::i18n::tr(name), asc == (n == 0)).on_click(cx.listener(
                    move |app, _, _, cx| {
                        app.songs_sort.1 = n == 0;
                        app.sort_menu = false;
                        cx.notify();
                    },
                )),
            );
        }
        Some(
            div()
                .id("sort-away")
                .absolute()
                .size_full()
                .occlude()
                .on_click(cx.listener(|app, _, _, cx| {
                    app.sort_menu = false;
                    cx.notify();
                }))
                .child(list),
        )
    }

    /// The frosted dropdown under the search box: Apple's text completions, then the best matches with their covers.
    fn hint_panel(&self, pill_w: f32, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Deferred> {
        let h = self.hints.clone()?;
        let term = self.query.trim();
        if !self.hints_open || !self.focus.is_focused(window) || term.is_empty() || self.hint_count() == 0 {
            return None;
        }
        let max_h = (f32::from(window.viewport_size().height) / scale() - 130.).max(160.);
        let typed = term.to_lowercase();
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for (i, t) in h.terms.iter().enumerate() {
            let on = self.hint_sel == Some(i);
            let shown = t.display.clone();
            // The part already typed is bright, the completion is dimmer.
            let n = if shown.to_lowercase().starts_with(&typed) {
                typed.len().min(shown.len())
            } else {
                0
            };
            let (head, tail) = match shown.is_char_boundary(n) {
                true => (shown[..n].to_owned(), shown[n..].to_owned()),
                false => (String::new(), shown.clone()),
            };
            rows.push(
                div()
                    .id(("hint-term", i))
                    .mx(px(6.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when_selected(on)
                    .child(icon("search", 12., white(0.55)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(white(0.55))
                            .child(
                                div()
                                    .flex()
                                    .child(div().text_color(white(0.95)).child(head))
                                    .child(tail),
                            ),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |app, _, _, cx| app.pick_hint(i, cx)),
                    )
                    .into_any_element(),
            );
        }
        for (j, item) in h.top.iter().enumerate() {
            let i = h.terms.len() + j;
            let on = self.hint_sel == Some(i);
            let what = match item.kind.as_str() {
                "songs" => "Song",
                "albums" => "Album",
                "artists" => "Artist",
                "playlists" => "Playlist",
                "music-videos" => "Music Video",
                "stations" => "Station",
                "record-labels" => "Record Label",
                "activities" => "Activity",
                "apple-curators" | "curators" => "Curator",
                _ => "Result",
            };
            let sub = match (&item.subtitle, item.kind.as_str()) {
                (Some(s), k) if k != "artists" => format!("{} \u{b7} {s}", crate::i18n::tr(what)),
                _ => crate::i18n::tr(what),
            };
            let cover = div().size(px(46.)).flex_none().overflow_hidden().bg(white(0.06));
            let cover = if item.kind == "artists" {
                cover.rounded_full()
            } else {
                cover.rounded(px(5.))
            };
            let cover = match item.artwork.as_ref().and_then(|a| h.art.get(&a.url)) {
                Some(path) => {
                    let r = if item.kind == "artists" { 23. } else { 5. };
                    cover.child(
                        img(path.clone())
                            .size(px(46.))
                            .rounded(px(r))
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                }
                None => cover,
            };
            rows.push(
                div()
                    .id(("hint-top", j))
                    .mx(px(6.))
                    .px(px(6.))
                    .h(px(61.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .when_selected(on)
                    .border_t_1()
                    .border_color(if on || j == 0 { rgba(0) } else { white(0.1) })
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .text_color(white(0.95))
                                    .child(item.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .mt(px(1.))
                                    .text_size(px(12.))
                                    .text_color(white(0.55))
                                    .child(sub),
                            ),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |app, _, _, cx| app.pick_hint(i, cx)),
                    )
                    .into_any_element(),
            );
        }
        Some(
            gpui::deferred(
                div()
                    .id("search-hints")
                    .debug_selector(|| "search-hints".to_owned())
                    .absolute()
                    .top(px(46.))
                    .left_0()
                    .w(px(pill_w.max(302.)))
                    .max_h(px(max_h))
                    .overflow_y_scroll()
                    .py(px(6.))
                    .rounded(px(9.))
                    .bg(rgba(0x28282899))
                    .border_1()
                    .border_color(white(0.14))
                    .shadow_lg()
                    .backdrop_blur(px(30.))
                    .backdrop_saturate(2.1)
                    .occlude()
                    .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                        app.drop_hints();
                        cx.notify();
                    }))
                    .children(rows),
            )
            .with_priority(10),
        )
    }

    /// Search's top bar: back/forward at the left, a 308 x 42 glass search pill in the middle.
    fn search_top(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.focus.is_focused(window);
        let shown: SharedString = if focused {
            format!("{}|", self.query).into()
        } else if self.query.is_empty() {
            crate::i18n::tr("Search...").into()
        } else {
            self.query.clone().into()
        };
        let (pill_w, centred, show_toggle) = search_top_layout(self, window);
        let pill = glass(40.)
            .id("fig-search")
            .track_focus(&self.focus)
            .w(px(pill_w))
            .flex_none()
            .h(px(42.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_text()
            .child(icon("search", 15., tok(LABEL)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .text_color(if self.query.is_empty() && !focused {
                        white(0.5)
                    } else {
                        tok(LABEL)
                    })
                    .truncate()
                    .child(shown),
            )
            .on_click(cx.listener(|app, _, window, cx| {
                window.focus(&app.focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                let before = app.query.clone();
                let shown = app.hints_open && app.hint_count() > 0;
                match k.key.as_str() {
                    "down" | "up" if shown => {
                        let n = app.hint_count();
                        app.hint_sel = Some(match (app.hint_sel, k.key.as_str()) {
                            (None, "down") => 0,
                            (None, _) => n - 1,
                            (Some(i), "down") => (i + 1) % n,
                            (Some(i), _) => (i + n - 1) % n,
                        });
                    }
                    "enter" => {
                        match app.hint_sel.filter(|_| shown) {
                            Some(i) => app.pick_hint(i, cx),
                            None => app.submit(cx),
                        }
                    }
                    "backspace" => {
                        app.query.pop();
                    }
                    // The first Escape closes the dropdown, the next one empties the box.
                    "escape" if shown => app.drop_hints(),
                    "escape" => app.query.clear(),
                    "v" if k.modifiers.control || k.modifiers.platform => {
                        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                            app.query.push_str(t.lines().next().unwrap_or(""));
                        }
                    }
                    _ if !k.modifiers.control && !k.modifiers.platform => {
                        if let Some(c) = &k.key_char {
                            app.query.push_str(c);
                        }
                    }
                    _ => {}
                }
                if app.query != before {
                    app.live_search(cx);
                }
                cx.notify();
            }));
        let nav = glass(40.)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id("fs-back")
                    .cursor_pointer()
                    .child(icon(
                        "left",
                        13.,
                        if self.trail.is_empty() { white(0.25) } else { white(0.6) },
                    ))
                    .on_click(cx.listener(|app, _, _, cx| app.back(cx))),
            )
            .child(div().w(px(1.)).h(px(15.)).bg(white(0.2)))
            .child(icon("right", 13., white(0.25)));
        let toggle = show_toggle.then(|| self.scope_toggle(cx));
        let drop = self.hint_panel(pill_w, window, cx);
        let pill = div().relative().flex_none().child(pill).children(drop);
        if centred {
            // Room for all three: the pill sits in the middle of the bar, the toggle at the right.
            return div()
                .relative()
                .h(px(62.))
                .flex_none()
                .flex()
                .items_center()
                .px(px(14.))
                .child(nav)
                .child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(pill),
                )
                .children(toggle.map(|t| div().absolute().right(px(36.)).top(px(12.)).child(t)));
        }
        // Not enough room to centre it: the pill follows the arrows, the toggle follows the pill, and the pill
        // gives up width before anything overlaps.
        div()
            .h(px(62.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(16.))
            .px(px(14.))
            .child(nav)
            .child(pill)
            .children(toggle)
    }

    /// The glass player pill at the bottom: cover, title, progress, transport, extras.
    fn glass_player(&self, main_w: f32, cx: &mut Context<Self>) -> Div {
        let btn = |name: &'static str, size: f32| icon(name, size, tok(LABEL));
        let playing = self.now.as_ref().is_some_and(|n| n.playing);
        let accent: Rgba = rgb(0xfc3c44);
        let (shuffle_on, repeat_mode) = (self.shuffle, self.repeat);
        let transport = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .id("transport-shuffle")
                    .debug_selector(|| "transport-shuffle".into())
                    .cursor_pointer()
                    .child(icon("shuffle", 15., if shuffle_on { accent } else { tok(LABEL) }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.shuffle = !app.shuffle;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("transport-prev")
                    .debug_selector(|| "transport-prev".into())
                    .cursor_pointer()
                    .child(btn("prev", 16.))
                    .on_click(cx.listener(|app, _, _, cx| app.previous(cx))),
            )
            .child(
                div()
                    .id("transport-play")
                    .cursor_pointer()
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_play(cx)))
                    .child(btn(if playing { "pause" } else { "play" }, 20.)),
            )
            .child(
                div()
                    .id("transport-next")
                    .debug_selector(|| "transport-next".into())
                    .cursor_pointer()
                    .child(btn("next", 16.))
                    .on_click(cx.listener(|app, _, _, cx| app.skip(1, cx))),
            )
            .child(
                div()
                    .id("transport-repeat")
                    .debug_selector(|| "transport-repeat".into())
                    .cursor_pointer()
                    .relative()
                    .child(icon("repeat", 15., if repeat_mode > 0 { accent } else { tok(LABEL) }))
                    .children((repeat_mode == 2).then(|| {
                        div()
                            .absolute()
                            .top(px(-3.))
                            .right(px(-4.))
                            .text_size(px(8.))
                            .text_color(accent)
                            .child("1")
                    }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.repeat = (app.repeat + 1) % 3;
                        cx.notify();
                    })),
            );
        let (title, sub, thumb, progress) = match &self.now {
            Some(n) => {
                let sub = if let Some(e) = &n.error {
                    e.clone()
                } else if n.loading {
                    crate::i18n::tr("Loading…")
                } else {
                    n.subtitle.clone()
                };
                let frac = if n.len_ms > 0 {
                    (n.live_pos() as f32 / n.len_ms as f32).clamp(0., 1.)
                } else {
                    0.
                };
                (n.name.clone(), sub, n.art.clone(), frac)
            }
            None => (String::new(), String::new(), None, 0.),
        };
        let cover = div()
            .size(px(24.))
            .flex_none()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(tok(FILL_HOVER));
        let cover = match thumb {
            Some(p) => cover.child(img(p).size(px(24.)).object_fit(ObjectFit::Cover)),
            None => cover,
        };
        let hover = self.bar_hover && self.now.as_ref().is_some_and(|n| n.len_ms > 0);
        let (elapsed, remaining) = match &self.now {
            Some(n) => (
                clock_text(n.live_pos()),
                format!("-{}", clock_text((n.len_ms - n.live_pos()).max(0))),
            ),
            None => (String::new(), String::new()),
        };
        let track = div()
            .id("transport-track")
            .on_hover(cx.listener(|app, on: &bool, _, cx| {
                if app.bar_hover != *on {
                    app.bar_hover = *on;
                    cx.notify();
                }
            }))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child({
                        let line = if sub.is_empty() {
                            title
                        } else {
                            format!("{title} · {sub}")
                        };
                        let name = div()
                            .text_size(px(11.))
                            .min_h(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tok(LABEL))
                            .truncate()
                            .child(line);
                        // Hovering lays the time played and the time left over the title, which fades and blurs
                        // behind them, as on the web.
                        let mut top = div().relative().w_full();
                        top = if hover {
                            top.child(div().opacity(0.3).child(div().blur(px(2.5)).child(name)))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .flex()
                                        .justify_between()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tok(LABEL))
                                        .child(elapsed)
                                        .child(remaining),
                                )
                        } else {
                            top.child(name)
                        };
                        let lossless = self.quality.as_ref().filter(|q| q.lossless).map(quality_text);
                        let badge = lossless.map(|(heading, detail)| {
                            let tip = self.quality_hover.then(|| {
                                div()
                                    .absolute()
                                    .bottom(px(20.))
                                    .right(px(-8.))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .rounded(px(10.))
                                    .bg(rgba(0x303030f2))
                                    .border_1()
                                    .border_color(white(0.12))
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .whitespace_nowrap()
                                    .occlude()
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tok(LABEL))
                                            .child(heading),
                                    )
                                    .child(div().text_size(px(12.)).text_color(white(0.55)).child(detail))
                            });
                            div()
                                .id("bar-quality")
                                .relative()
                                .flex_none()
                                .on_hover(cx.listener(|app, on: &bool, _, cx| {
                                    if app.quality_hover != *on {
                                        app.quality_hover = *on;
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    svg()
                                        .path("icons/lossless.svg")
                                        .w(px(17.))
                                        .h(px(11.))
                                        .text_color(white(0.6)),
                                )
                                .children(tip)
                        });
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_1().min_w_0().child(top))
                            .children(badge)
                    })
                    .child({
                        let me = cx.entity();
                        div()
                            .id("transport-seek")
                            .debug_selector(|| "transport-seek".into())
                            .h(px(11.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .relative()
                            .child(
                                div()
                                    .w_full()
                                    .h(px(if hover { 5. } else { 3. }))
                                    .rounded_full()
                                    .bg(white(0.2))
                                    .child(div().h_full().w(relative(progress)).rounded_full().bg(white(0.85))),
                            )
                            .child(
                                gpui::canvas(
                                    move |b, _, cx| {
                                        me.update(cx, |app, _| app.bar = b);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|app, e: &gpui::MouseDownEvent, _, cx| {
                                    let b = app.bar;
                                    let w = f32::from(b.size.width);
                                    let len = app.now.as_ref().map_or(0, |n| n.len_ms);
                                    if w > 0. && len > 0 {
                                        let f = ((f32::from(e.position.x) - f32::from(b.origin.x)) / w).clamp(0., 1.);
                                        app.seek_to((len as f32 * f) as i64, cx);
                                    }
                                }),
                            )
                    }),
            );
        let now_id = self.now.as_ref().map(|n| n.id.clone());
        let loved = now_id
            .as_ref()
            .is_some_and(|id| self.loved.get(id).copied().unwrap_or(false));
        let muted = self.muted;
        let extras = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .id("bar-dots")
                    .debug_selector(|| "bar-dots".into())
                    .cursor_pointer()
                    .child(icon("dots", 14., white(0.6)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, e: &gpui::MouseDownEvent, _, cx| {
                            let Some(n) = app.now.clone() else { return };
                            let item = match app.queue.get(app.queue_pos) {
                                Some(q) if q.id == n.id => q.clone(),
                                _ => Item {
                                    id: n.id.clone(),
                                    kind: "songs".into(),
                                    name: n.name.clone(),
                                    subtitle: Some(n.subtitle.clone()),
                                    ..Item::default()
                                },
                            };
                            app.menu = Some((e.position, item));
                            app.menu_bar = true;
                            app.menu_sub = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .id("bar-star")
                    .cursor_pointer()
                    .child(icon(
                        if loved { "star_fill" } else { "star" },
                        15.,
                        if loved { accent } else { white(0.6) },
                    ))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(id) = app.now.as_ref().map(|n| n.id.clone()) {
                            let now = !app.loved.get(&id).copied().unwrap_or(false);
                            app.toggle_love(id, now, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id("bar-station")
                    .debug_selector(|| "bar-station".into())
                    .cursor_pointer()
                    .child(icon("stationwave", 15., white(0.6)))
                    .on_click(cx.listener(|app, _, _, cx| app.create_station(cx))),
            )
            .child(icon("airplay", 15., white(0.6)))
            .child({
                let me = cx.entity();
                let frac = if muted { 0. } else { self.volume as f32 / 100. };
                let popover = div()
                    .absolute()
                    .bottom(px(30.))
                    .left(px(-9.))
                    .w(px(36.))
                    .h(px(150.))
                    .py(px(12.))
                    .rounded(px(18.))
                    .bg(rgba(0x303030f2))
                    .border_1()
                    .border_color(white(0.12))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .occlude()
                    .child(
                        div()
                            .id("bar-volume-slider")
                            .w(px(14.))
                            .flex_1()
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .relative()
                            .child(
                                div()
                                    .w(px(3.))
                                    .h_full()
                                    .rounded_full()
                                    .bg(white(0.2))
                                    .flex()
                                    .flex_col()
                                    .justify_end()
                                    .child(div().w_full().h(relative(frac)).rounded_full().bg(white(0.85))),
                            )
                            .child(
                                gpui::canvas(
                                    move |b, _, cx| {
                                        me.update(cx, |app, _| app.vol_bar = b);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|app, e: &gpui::MouseDownEvent, _, cx| {
                                    app.set_volume_at(f32::from(e.position.y), cx)
                                }),
                            )
                            .on_mouse_move(cx.listener(|app, e: &gpui::MouseMoveEvent, _, cx| {
                                if e.pressed_button == Some(MouseButton::Left) {
                                    app.set_volume_at(f32::from(e.position.y), cx);
                                }
                            })),
                    );
                div()
                    .relative()
                    .child(
                        div()
                            .id("bar-volume")
                            .cursor_pointer()
                            .child(icon("volume", 15., if muted { white(0.3) } else { white(0.6) }))
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.vol_open = !app.vol_open;
                                cx.notify();
                            })),
                    )
                    .children(self.vol_open.then(|| {
                        popover.child(
                            div()
                                .id("bar-mute")
                                .cursor_pointer()
                                .text_size(px(10.))
                                .text_color(white(0.6))
                                .child(crate::i18n::tr(if muted { "Unmute" } else { "Mute" }))
                                .on_click(cx.listener(|app, _, _, cx| app.toggle_mute(cx))),
                        )
                    }))
            })
            .child(
                div()
                    .id("bar-lyrics")
                    .cursor_pointer()
                    .child(icon("lyrics", 15., if self.panel == 2 { accent } else { white(0.6) }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.panel = if app.panel == 2 { 0 } else { 2 };
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("bar-queue")
                    .cursor_pointer()
                    .child(icon("queue", 15., if self.panel == 1 { accent } else { white(0.6) }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.panel = if app.panel == 1 { 0 } else { 1 };
                        cx.notify();
                    })),
            );
        div()
            .absolute()
            .bottom(px(10.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                // Real frosted glass: the page scrolling underneath is blurred live (Sonora's GPUI fork); the controls
                // and text sit above it and stay sharp.
                glass(30.)
                    .bg(rgba(0x30303073))
                    .border_color(white(0.14))
                    .shadow_lg()
                    .backdrop_blur(px(14.))
                    .backdrop_saturate(1.6)
                    .occlude()
                    .w(px(
                        (if main_w >= 700. { 660.0_f32 } else { 592.0_f32 }).min((main_w - 28.).max(240.))
                    ))
                    .h(px(48.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(track)
                    .child(transport)
                    .children((main_w >= 560.).then_some(extras)),
            )
    }

    pub(super) fn render_figma(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.win_scale = window.scale_factor();
        crate::banner::drew();
        if let Some(b) = &self.banner {
            for old in b.take_retired() {
                let _ = window.drop_image(old);
            }
        }
        let page = div()
            .id("fig-page")
            .track_scroll(&self.page_scroll)
            .on_scroll(cx.listener(|app, e: &gpui::ScrollEvent, window, cx| {
                let d = e.delta.pixel_delta(window.line_height());
                if f32::from(d.y).abs() > f32::from(d.x).abs() {
                    app.wheel(e, window, cx);
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .pb(px(90.));
        // The page itself spans the window, so a shelf can run to its edges; the rest of the content is inset.
        let mut pg = div().w_full().flex().flex_col().pl(px(lead_w(self))).pr(px(36.));
        match &self.state {
            State::Loading => pg = pg.child(self.skeleton()),
            State::Failed(e) => pg = pg.child(div().pt(px(24.)).text_color(rgb(0xfc3c44)).child(e.clone())),
            State::Ready(l) => {
                let l = l.clone();
                let searching = matches!(
                    self.source,
                    Source::Landing | Source::Search(_) | Source::LibrarySearch(_)
                );
                if matches!(self.source, Source::MusicVideo(..)) {
                    let body = self.mv_body(&l, cx);
                    pg = pg.child(body.with_animation(
                        ("fig-fade", self.generation),
                        Animation::new(Duration::from_millis(260)),
                        |el, v| el.opacity(v),
                    ));
                    return self.finish_figma(page, pg, window, cx);
                }
                if matches!(
                    self.source,
                    Source::Album(_) | Source::Artist(_) | Source::Playlist(..) | Source::Station(..)
                ) {
                    let body = if matches!(
                        self.source,
                        Source::Album(_) | Source::Playlist(..) | Source::Station(..)
                    ) {
                        self.album_body(
                            &l,
                            cx,
                            matches!(self.source, Source::Playlist(..) | Source::Station(..)),
                        )
                    } else {
                        self.artist_body(&l, cx)
                    };
                    pg = pg.child(body.with_animation(
                        ("fig-fade", self.generation),
                        Animation::new(Duration::from_millis(260)),
                        |el, v| el.opacity(v),
                    ));
                    return self.finish_figma(page, pg, window, cx);
                }
                if matches!(self.source, Source::Library("songs")) {
                    let side = side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
                    let cols = table_cols(self.view_w - if side { 213. } else { 0. } - 72.);
                    let mut list = div().flex().flex_col().w_full().child(table_head(cols));
                    if let Some(t) = l.page.sections.first() {
                        for (n, i) in songs_view(&t.items, &self.songs_q, self.songs_sort)
                            .into_iter()
                            .enumerate()
                        {
                            list = list.child(play_on(
                                menu_on(
                                    table_row(
                                        &l,
                                        i,
                                        n % 2 == 0,
                                        cols,
                                        self.loved
                                            .get(&i.id)
                                            .copied()
                                            .unwrap_or_else(|| l.loved.contains(&i.id)),
                                        cx,
                                    ),
                                    i,
                                    cx,
                                ),
                                i,
                                n,
                                cx,
                            ));
                        }
                    }
                    pg = pg.child(list.with_animation(
                        ("fig-fade", self.generation),
                        Animation::new(Duration::from_millis(260)),
                        |el, v| el.opacity(v),
                    ));
                    return self.finish_figma(page, pg, window, cx);
                }
                let mut content = div().flex().flex_col().gap(px(if searching { 40. } else { 26. }));
                if searching {
                    content = content.children(
                        matches!(self.source, Source::Landing)
                            .then(|| self.recent_block(cx, false))
                            .flatten(),
                    );
                } else if matches!(self.source, Source::Library(_)) {
                    // The title sits in the top bar.
                } else if !matches!(self.source, Source::LibraryHome) {
                    content = content.child(
                        div()
                            .text_size(px(34.))
                            .font_weight(FontWeight::BOLD)
                            .font_family(super::font())
                            .text_color(rgb(0xffffff))
                            .child(crate::i18n::tr(&l.page.title)),
                    );
                }
                if matches!(self.source, Source::Landing) {
                    // The categories are one grid: Apple splits the first card off into its own shelf.
                    let mut all = l.page.sections.first().cloned();
                    if let Some(a) = all.as_mut() {
                        for extra in l.page.sections.iter().skip(1).filter(|x| x.kind == a.kind) {
                            a.items.extend(extra.items.iter().cloned());
                        }
                        content = content.child(shelf(self, &l, 0, a, cx));
                    }
                } else {
                    let hide = super::steppers::hide_upsell();
                    let tabbed = matches!(self.source, Source::Search(_)) && crate::prefs::get_bool("search_tabs", false);
                    if tabbed && !l.page.sections.is_empty() {
                        content = content.child(search_tabs(self, &l, cx));
                    } else {
                        for (i, s) in l.page.sections.iter().enumerate() {
                            if hide && super::steppers::is_upsell(s) {
                                continue;
                            }
                            content = content.child(shelf(self, &l, i, s, cx));
                        }
                    }
                }
                pg = pg.child(content.with_animation(
                    ("fig-fade", self.generation),
                    Animation::new(Duration::from_millis(260)),
                    |el, v| el.opacity(v),
                ));
            }
        }
        self.finish_figma(page, pg, window, cx)
    }

    fn finish_figma(&mut self, page: Stateful<Div>, pg: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let page = page.child(pg);
        let searching = matches!(
            self.source,
            Source::Landing | Source::Search(_) | Source::LibrarySearch(_)
        );
        let width = f32::from(window.viewport_size().width) / scale();
        let panel_w = 0.; // the side panel floats over the page instead of making room
        if self.bar_hover && self.now.as_ref().is_some_and(|n| n.playing) {
            window.request_animation_frame();
        }
        if self.panel == 2 && (self.lyric_moving || self.now.as_ref().is_some_and(|n| n.playing)) {
            // The lyrics are lit syllable by syllable, so they redraw every frame while the song plays.
            window.request_animation_frame();
        }
        self.view_w = width - panel_w;
        self.view_h = f32::from(window.viewport_size().height) / scale();
        // The video player takes the whole window, so the sidebar steps out of its way.
        let show_side = side_shown(self.sidebar_open, self.sidebar_pinned, width) && self.mv.is_none();
        let main_w = width - panel_w - if show_side { 213. } else { 0. };
        let top = if searching {
            self.search_top(window, cx)
        } else if matches!(self.source, Source::Library(_)) {
            self.songs_top(window, cx)
        } else {
            self.top_bar(main_w, cx)
        };
        let side_w = if show_side { 213. } else { 0. };
        let top = div().w_full().flex_none().pl(px(side_w)).pr(px(52.)).child(top);
        let initial = self
            .account
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let circle = div()
            .id("acct")
            .absolute()
            .top(px(15.))
            .right(px(14.))
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(if self.signed_in { white(0.22) } else { white(0.12) })
            .border_1()
            .border_color(white(0.18))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tok(LABEL))
            .cursor_pointer()
            .hover(|s| s.bg(white(0.3)))
            .child(if self.signed_in && !initial.is_empty() {
                div().child(initial)
            } else {
                div().child(icon("artists", 16., white(0.8)))
            })
            .on_click(cx.listener(|app, _, _, cx| {
                app.acct_menu = !app.acct_menu;
                cx.notify();
            }));
        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(top)
            .child(div().flex_1().min_h_0().child(page))
            .child(self.glass_player(main_w, cx).pl(px(side_w)))
            .child(circle)
            .child(self.downloads_button(cx));
        let mut root = div()
            .flex()
            .flex_row()
            .size_full()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .bg(rgb(WINDOW))
            .font_family(super::font())
            .text_size(px(13.))
            .text_color(rgb(0xffffff));
        if show_side {
            root = root.child(
                div()
                    .h_full()
                    .flex_none()
                    .w(px(205.))
                    .mr(px(-205.))
                    .p(px(8.))
                    .pr(px(0.))
                    .child(gpui::deferred(self.glass_sidebar(cx)).with_priority(1)),
            );
        }
        // The Mac habits: Esc dismisses the topmost menu or sheet, and the comma with the command key opens Settings.
        let root = root
            .relative()
            .track_focus(&self.shell)
            .child(main)
            .children((self.panel > 0).then(|| self.side_panel(cx)))
            .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                if k.key == "escape" && app.signin.is_none() && app.mv.is_some() {
                    app.close_mv(cx);
                } else if k.key == "escape" && app.signin.is_none() {
                    if app.settings.take().is_some() || std::mem::take(&mut app.acct_menu)
                        || std::mem::take(&mut app.dl.open)
                        || app.menu.take().is_some()
                    {
                        app.menu_sub = false;
                        cx.notify();
                    }
                } else if (k.modifiers.control || k.modifiers.platform)
                    && matches!(k.key.as_str(), "=" | "+" | "-" | "0")
                {
                    let v = match k.key.as_str() {
                        "0" => 1.0,
                        "-" => step_scale(false),
                        _ => step_scale(true),
                    };
                    save_scale(v);
                    app.show_toast(format!("Interface scale {}%", (scale() * 100.).round()), cx);
                } else if k.key == "," && (k.modifiers.control || k.modifiers.platform) && app.signin.is_none() {
                    app.settings = Some(app.settings.unwrap_or(0));
                    app.refresh_settings(cx);
                    cx.notify();
                }
            }));
        let root = match self.menu_layer(cx) {
            Some(m) => root.child(m),
            None => root,
        };
        let root = if self.acct_menu {
            root.child(self.account_layer(cx))
        } else {
            root
        };
        let root = if self.dl.open {
            root.child(self.downloads_layer(window, cx))
        } else {
            root
        };
        let root = match self.sort_layer(cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        };
        let root = match self.settings_layer(cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        };
        let root = match self.toast.clone() {
            Some(t) => root.child(
                div().absolute().top(px(16.)).w_full().flex().justify_center().child(
                    div()
                        .px(px(14.))
                        .py(px(8.))
                        .rounded_full()
                        .bg(tok(MENU_GLASS))
                        .backdrop_blur(px(24.))
                        .backdrop_saturate(1.6)
                        .border_1()
                        .border_color(tok(SEPARATOR))
                        .shadow_lg()
                        .text_size(px(13.))
                        .text_color(tok(LABEL))
                        .child(t),
                ),
            ),
            None => root,
        };
        let root = match self.mv_layer(window, cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        };
        match self.signin_layer(cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        }
    }
}

/// A click on a song row plays it.
fn play_on(el: Div, item: &Item, n: usize, cx: &mut Context<App>) -> Stateful<Div> {
    let item = item.clone();
    el.id(("song-row", n))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| app.play_item(&item, cx)))
}

/// Right-click opens the context menu for `item` at the pointer.
fn menu_on<T: InteractiveElement>(el: T, item: &Item, cx: &mut Context<App>) -> T {
    let item = item.clone();
    el.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |app, e: &gpui::MouseDownEvent, _, cx| {
            app.menu = Some((e.position, item.clone()));
            app.menu_bar = false;
            app.menu_sub = false;
            cx.notify();
        }),
    )
}

impl App {
    /// The Apple Account sheet over a dimmed window (the earlier account sheet's flow and layout).
    fn signin_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        use super::signin::CODE_LENGTH;
        let s = self.signin.as_ref()?;
        let accent = rgb(0xfc3c44);
        let icon_tile = div()
            .size(px(56.))
            .rounded(px(12.5))
            .flex()
            .items_center()
            .justify_center()
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(0xfb5c74), 0.),
                linear_color_stop(rgb(0xfa233b), 1.),
            ))
            .child(icon("songs", 28., rgb(0xffffff)));
        let (title, sub) = match s.step {
            Step::Form => (
                crate::i18n::tr("Sign in with your Apple Account"),
                crate::i18n::tr(
                    "Lossless and Hi-Res Lossless use Apple\u{2019}s FairPlay, which needs its own sign-in.",
                ),
            ),
            Step::Code => (
                crate::i18n::tr("Enter Verification Code"),
                crate::i18n::tr("A verification code was sent to your other devices. Enter it to continue."),
            ),
            Step::Choice => (
                crate::i18n::tr(&s.choice_title),
                if s.wrong_password_dialog {
                    crate::i18n::tr("Your Apple Account or password was not accepted.")
                } else {
                    crate::i18n::tr("Choose how to receive your verification code.")
                },
            ),
        };
        let mut body = div()
            .p(px(22.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .child(div().mb(px(8.)).child(icon_tile))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xffffff))
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .max_w(px(300.))
                    .mb(px(12.))
                    .text_size(px(12.))
                    .text_center()
                    .text_color(tok(LABEL_2))
                    .child(sub.to_owned()),
            );
        let dim = tok(LABEL_3);
        match s.step {
            Step::Form => {
                let row =
                    |id: &'static str, label: String, value: String, active: bool, n: usize, cx: &mut Context<Self>| {
                        let empty = value.is_empty();
                        div()
                            .id(id)
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .text_color(if empty { dim } else { tok(LABEL) })
                            .cursor_text()
                            .overflow_hidden()
                            .child(if active {
                                if empty {
                                    format!("\u{2502}{label}")
                                } else {
                                    format!("{value}\u{2502}")
                                }
                            } else if empty {
                                label.to_owned()
                            } else {
                                value
                            })
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if let Some(s) = app.signin.as_mut() {
                                    s.field = n;
                                }
                                window.focus(&app.focus, cx);
                                cx.notify();
                            }))
                    };
                let masked = if s.show_password {
                    s.password.clone()
                } else {
                    "\u{2022}".repeat(s.password.chars().count())
                };
                let eye = div()
                    .id("si-eye")
                    .size(px(24.))
                    .rounded(px(R_CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(if s.show_password { accent } else { white(0.5) })
                    .child(crate::i18n::tr(if s.show_password { "Hide" } else { "Show" }))
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(s) = app.signin.as_mut() {
                            s.show_password = !s.show_password;
                        }
                        cx.notify();
                    }));
                body = body.child(
                    div()
                        .w_full()
                        .rounded(px(R_CONTROL))
                        .bg(tok(WELL))
                        .border_1()
                        .border_color(white(0.14))
                        .overflow_hidden()
                        .child(row(
                            "si-mail",
                            crate::i18n::tr("Email or Phone Number"),
                            s.email.clone(),
                            !s.busy && s.field == 0,
                            0,
                            cx,
                        ))
                        .child(div().h(px(1.)).bg(white(0.12)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .pr(px(4.))
                                .child(div().flex_1().min_w_0().child(row(
                                    "si-pass",
                                    crate::i18n::tr("Password"),
                                    masked,
                                    !s.busy && s.field == 1,
                                    1,
                                    cx,
                                )))
                                .child(eye),
                        ),
                );
                body = body.child(
                    div()
                        .w_full()
                        .pt(px(8.))
                        .text_size(px(11.))
                        .text_color(tok(LABEL_3))
                        .child(crate::i18n::tr(
                            "Your password is sent only to Apple and is not kept on this computer.",
                        )),
                );
            }
            Step::Code => {
                let mut digits = div().flex().items_center().justify_center().gap(px(7.));
                let typed: Vec<char> = s.code.chars().collect();
                for i in 0..CODE_LENGTH {
                    if i == CODE_LENGTH / 2 {
                        digits = digits.child(div().w(px(8.)).h(px(1.)).bg(white(0.25)).mx(px(2.)));
                    }
                    let current = !s.busy && i == typed.len().min(CODE_LENGTH - 1);
                    digits = digits.child(
                        div()
                            .w(px(38.))
                            .h(px(46.))
                            .rounded(px(R_CONTROL))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(tok(WELL))
                            .border_1()
                            .border_color(if current { white(0.5) } else { white(0.14) })
                            .text_size(px(22.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0xffffff))
                            .opacity(if s.busy { 0.55 } else { 1. })
                            .child(typed.get(i).map(|c| c.to_string()).unwrap_or_default()),
                    );
                }
                body = body.child(digits);
                let link = |id: &'static str, label: String| {
                    div()
                        .id(id)
                        .text_size(px(12.))
                        .text_color(white(0.55))
                        .underline()
                        .cursor_pointer()
                        .hover(|s| s.text_color(white(0.8)))
                        .child(label)
                };
                body =
                    body.child(
                        div()
                            .pt(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(white(0.5))
                            .child(link("si-resend", crate::i18n::tr("Resend code")).on_click(
                                cx.listener(|app, _, _, cx| app.signin_special("__resend__", "Resending…", cx)),
                            ))
                            .child("\u{00b7}")
                            .child(
                                link("si-cant", crate::i18n::tr("Can\u{2019}t get to your devices?")).on_click(
                                    cx.listener(|app, _, _, cx| {
                                        if let Some(s) = app.signin.as_mut() {
                                            if !s.busy {
                                                s.phone_options = !s.phone_options;
                                            }
                                        }
                                        cx.notify();
                                    }),
                                ),
                            ),
                    );
                if s.phone_options {
                    body = body.child(
                        div()
                            .w_full()
                            .mt(px(8.))
                            .p(px(8.))
                            .rounded(px(8.))
                            .bg(white(0.06))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("si-sms")
                                    .h(px(34.))
                                    .px(px(10.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(R_CONTROL))
                                    .text_size(px(13.))
                                    .bg(white(0.14))
                                    .cursor_pointer()
                                    .child(crate::i18n::tr("Text me a verification code"))
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.signin_special("__cant_devices__", "Sending SMS…", cx)
                                    })),
                            ),
                    );
                }
                body = body.child(
                    div()
                        .w_full()
                        .pt(px(10.))
                        .text_size(px(11.))
                        .text_color(tok(LABEL_3))
                        .child(crate::i18n::tr("No code? Apple shows it on your other devices signed in to this Apple Account, and a code can also be read in Settings > your name > Sign-In & Security on an iPhone or iPad.")),
                );
            }
            Step::Choice => {
                let mut list = div().w_full().flex().flex_col().gap(px(6.));
                for (i, label) in s.buttons.iter().enumerate() {
                    list = list.child(
                        div()
                            .id(("si-choice", i))
                            .h(px(36.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .bg(white(0.14))
                            .text_size(px(13.))
                            .cursor_pointer()
                            .opacity(if s.busy { 0.55 } else { 1. })
                            .child(label.clone())
                            .on_click(cx.listener(move |app, _, _, cx| app.signin_choice(i, cx))),
                    );
                }
                body = body.child(list);
            }
        }
        if !s.message.is_empty() {
            let mut msg = div()
                .w_full()
                .pt(px(8.))
                .text_size(px(12.))
                .text_color(if s.error { tok(DESTRUCTIVE) } else { tok(LABEL_2) })
                .child(s.message.clone());
            if let Some(url) = s.fix_url.clone() {
                let host = url.split('/').nth(2).unwrap_or("the page").to_owned();
                msg = msg.child(
                    div()
                        .id("si-fix")
                        .mt(px(4.))
                        .text_color(rgb(0xff9a94))
                        .underline()
                        .cursor_pointer()
                        .child(format!("Open {host}"))
                        .on_click(cx.listener(move |_, _, _, _| {
                            let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
                        })),
                );
            }
            body = body.child(msg);
        }
        let primary_label = if s.busy {
            crate::i18n::tr(s.busy_label)
        } else if s.step == Step::Code {
            crate::i18n::tr("Continue")
        } else {
            crate::i18n::tr("Sign In")
        };
        let can_go = !s.busy
            && match s.step {
                Step::Form => !s.email.trim().is_empty() && !s.password.is_empty(),
                Step::Code => s.code_ready(),
                Step::Choice => false,
            };
        let button = |id: &'static str, label: String, primary: bool, enabled: bool| {
            div()
                .id(id)
                .min_w(px(76.))
                .h(px(24.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(R_CONTROL))
                .text_size(px(13.))
                .text_color(rgb(0xffffff))
                .bg(if primary { accent } else { white(0.14) })
                .opacity(if enabled { 1. } else { 0.45 })
                .cursor_pointer()
                .child(label)
        };
        let bar = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(white(0.08))
            .bg(white(0.02))
            .child(
                button(
                    "si-cancel",
                    if s.step == Step::Choice {
                        crate::i18n::tr("Cancel Sign-In")
                    } else {
                        crate::i18n::tr("Cancel")
                    },
                    false,
                    true,
                )
                .on_click(cx.listener(|app, _, _, cx| app.close_signin(cx))),
            )
            .children((s.step != Step::Choice).then(|| {
                button("si-go", primary_label, true, can_go)
                    .on_click(cx.listener(|app, _, _, cx| app.submit_signin(cx)))
            }));
        let card = div()
            .w(px(380.))
            .max_w(relative(0.92))
            .flex()
            .flex_col()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .bg(tok(SHEET))
            .border_1()
            .border_color(white(0.1))
            .shadow_lg()
            .text_color(tok(LABEL))
            .child(body)
            .child(bar)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(
            div()
                .id("signin-away")
                .absolute()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000052))
                .track_focus(&self.focus)
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, _, cx| {
                    let k = &ev.keystroke;
                    let Some(s) = app.signin.as_mut() else { return };
                    if k.key == "escape" {
                        return app.close_signin(cx);
                    }
                    if s.busy {
                        return;
                    }
                    match s.step {
                        Step::Choice => {}
                        Step::Code => match k.key.as_str() {
                            "enter" => return app.submit_signin(cx),
                            "backspace" => {
                                s.code.pop();
                            }
                            "v" if k.modifiers.control || k.modifiers.platform => {
                                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                                    s.code = t.chars().filter(char::is_ascii_digit).take(CODE_LENGTH).collect();
                                }
                                if s.code_ready() {
                                    return app.submit_signin(cx);
                                }
                            }
                            _ if !k.modifiers.control && !k.modifiers.platform => {
                                if let Some(c) = k
                                    .key_char
                                    .as_ref()
                                    .and_then(|c| c.chars().next())
                                    .filter(char::is_ascii_digit)
                                {
                                    if s.code.chars().count() < CODE_LENGTH {
                                        s.code.push(c);
                                    }
                                    if s.code_ready() {
                                        return app.submit_signin(cx);
                                    }
                                }
                            }
                            _ => {}
                        },
                        Step::Form => {
                            let ready_enter = !s.email.trim().is_empty() && !s.password.is_empty();
                            match k.key.as_str() {
                                "enter" if ready_enter => return app.submit_signin(cx),
                                "enter" => s.field = 1,
                                "tab" => s.field = 1 - s.field.min(1),
                                "backspace" => {
                                    if s.field == 0 {
                                        s.email.pop();
                                    } else {
                                        s.password.pop();
                                    }
                                }
                                "v" if k.modifiers.control || k.modifiers.platform => {
                                    if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                                        let t = t.lines().next().unwrap_or("").trim().to_owned();
                                        if s.field == 0 {
                                            s.email.push_str(&t);
                                        } else {
                                            s.password.push_str(&t);
                                        }
                                    }
                                }
                                _ if !k.modifiers.control && !k.modifiers.platform => {
                                    if let Some(c) = &k.key_char {
                                        if s.field == 0 {
                                            s.email.push_str(c);
                                        } else {
                                            s.password.push_str(c);
                                        }
                                    }
                                }
                                _ => {}
                            }
                            if !s.message.is_empty() && s.error {
                                s.message.clear();
                            }
                        }
                    }
                    cx.notify();
                }))
                .child(card),
        )
    }

    /// The account circle's popover: who is signed in, and Sign In / Sign Out.
    fn account_layer(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = |id: &'static str, label: String| {
            div()
                .id(id)
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(R_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(tok(MENU_HOVER)).backdrop_blur(px(12.)))
                .child(label)
        };
        let mut card = div()
            .absolute()
            .top(px(52.))
            .right(px(14.))
            .w(px(210.))
            .p(px(5.))
            .flex()
            .flex_col()
            .rounded(px(R_GROUP))
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(24.))
            .backdrop_saturate(1.6)
            .border_1()
            .border_color(tok(SEPARATOR))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(tok(LABEL));
        card = card.child(
            row("acct-set", crate::i18n::tr("Settings").to_owned() + "\u{2026}").on_click(cx.listener(
                |app, _, _, cx| {
                    app.acct_menu = false;
                    app.settings = Some(0);
                    app.refresh_settings(cx);
                    cx.notify();
                },
            )),
        );
        if self.signed_in {
            card = card
                .child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .text_color(white(0.6))
                        .child(self.account.clone()),
                )
                .child(div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(white(0.12)))
                .child(
                    row("acct-out", crate::i18n::tr("Sign Out")).on_click(cx.listener(|app, _, _, cx| {
                        app.acct_menu = false;
                        app.sign_out(cx);
                    })),
                );
        } else {
            card = card.child(row("acct-in", crate::i18n::tr("Sign In")).on_click(cx.listener(
                |app, _, window, cx| {
                    app.acct_menu = false;
                    app.open_signin(window, cx);
                },
            )));
        }
        let card = card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        div()
            .id("acct-away")
            .absolute()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    app.acct_menu = false;
                    cx.notify();
                }),
            )
            .child(card)
    }

    /// The nested "Add to Playlist" menu: New Playlist, Recents (3), then every playlist.
    fn playlist_menu(&self, flip: bool, top: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut m = div()
            .id("menu-sub")
            .debug_selector(|| "menu-sub".into())
            .absolute()
            .top(px(top))
            .w(px(224.))
            .max_h(px(350.))
            .overflow_y_scroll()
            .p(px(5.))
            .flex()
            .flex_col()
            .rounded(px(R_GROUP))
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(24.))
            .backdrop_saturate(1.6)
            .border_1()
            .border_color(tok(SEPARATOR))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(tok(LABEL));
        m = if flip { m.right(px(220.)) } else { m.left(px(220.)) };
        let entry = |label: String, n: usize, glyph: Option<&'static str>, cx: &mut Context<Self>| {
            let mut r = div()
                .id(("pl", n))
                .h(px(26.))
                .px(px(10.))
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .rounded(px(R_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(tok(MENU_HOVER)).backdrop_blur(px(12.)).text_color(rgb(0xffffff)))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.menu = None;
                    app.menu_sub = false;
                    cx.notify();
                }))
                .child(div().truncate().child(label));
            if let Some(g) = glyph {
                r = r.child(icon(g, 14., white(0.85)));
            }
            r
        };
        let head = |t: &'static str| {
            let t = crate::i18n::tr(t);
            div()
                .px(px(10.))
                .pt(px(6.))
                .pb(px(2.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(white(0.5))
                .child(t)
        };
        let rule = || div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(white(0.12));
        m = m
            .child(head("Add to Playlist"))
            .child(entry(crate::i18n::tr("New Playlist"), 0, Some("plus"), cx))
            .child(rule());
        if !self.playlists.is_empty() {
            m = m.child(head("Recents"));
            for (i, (_, name)) in self.playlists.iter().take(3).enumerate() {
                m = m.child(entry(name.clone(), 1 + i, None, cx));
            }
            m = m.child(rule()).child(head("All playlists"));
            for (i, (_, name)) in self.playlists.iter().enumerate() {
                m = m.child(entry(name.clone(), 10 + i, None, cx));
            }
        }
        m
    }

    /// The open context menu (macOS look, the web player's entries), over a click-away layer.
    fn menu_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (at, item) = self.menu.clone()?;
        let x = (f32::from(at.x) / scale()).min(self.view_w - 236.).max(4.);
        let y = f32::from(at.y) / scale();
        let list = div().absolute().left(px(x));
        let mut list = list
            .w(px(224.))
            .p(px(5.))
            .flex()
            .flex_col()
            .rounded(px(R_GROUP))
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(24.))
            .backdrop_saturate(1.6)
            .border_1()
            .border_color(tok(SEPARATOR))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(tok(LABEL));
        let rows = std::cell::Cell::new(0_u32);
        let rules = std::cell::Cell::new(0_u32);
        let row = |label: &'static str, glyph: Option<&'static str>, n: usize| {
            rows.set(rows.get() + 1);
            // macOS style: the symbol leads the label in its own column.
            div()
                .id(("menu", n))
                .debug_selector(move || format!("menu-row-{n}"))
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(R_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(tok(MENU_HOVER)).backdrop_blur(px(12.)).text_color(rgb(0xffffff)))
                .child(
                    div()
                        .w(px(16.))
                        .flex()
                        .justify_center()
                        .children(glyph.map(|g| icon(g, 13., white(0.85)))),
                )
                .child(crate::i18n::tr(label))
        };
        let rule = || {
            rules.set(rules.get() + 1);
            div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(white(0.12))
        };
        let library = item.id.starts_with("l.")
            || item.id.starts_with("i.")
            || item.id.starts_with("p.")
            || item.kind.starts_with("library")
            || matches!(self.source, Source::Library(_) | Source::LibraryHome);
        if !self.menu_bar {
            let it = item.clone();
            list = list.child(
                row("Play", Some("play"), 20)
                    .debug_selector(|| "menu-play".into())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.menu = None;
                        app.play_item(&it, cx);
                    })),
            );
        }
        if !self.menu_bar {
            list = list.child(rule());
        }
        // Entries that need the player or the library API close the menu for now.
        let idle = |label: &'static str, glyph: Option<&'static str>, n: usize, cx: &mut Context<Self>| {
            row(label, glyph, n)
                .on_hover(cx.listener(|app, on: &bool, _, cx| {
                    if *on && app.menu_sub {
                        app.menu_sub = false;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.menu = None;
                    cx.notify();
                }))
        };
        if library {
            list = list.child(idle("Delete from Library", Some("trash"), 11, cx));
            list = list.child(rule());
        }
        let addable = ["song", "album", "music-video"].iter().any(|k| item.kind.contains(k));
        if addable {
            let flip = x + 224. * 2. > self.view_w;
            // Where the Add row sits (the menu's top is a guess until all rows exist), and the submenu's top
            // so that its 350 px stays inside the window.
            let guess_top = if self.menu_bar {
                y - 8. - 290.
            } else {
                y.min(self.view_h - 290. - 8.)
            };
            let add_y = guess_top + 5. + rows.get() as f32 * 26. + rules.get() as f32 * 9.;
            let limit = self.view_h - BAR_RESERVE;
            let sub_top = if add_y - 6. + 350. > limit {
                (limit - 350. - add_y).max(8. - add_y)
            } else {
                -6.
            };
            let mut add = row("Add to Playlist", Some("addpl"), 12)
                .relative()
                .on_hover(cx.listener(|app, on: &bool, _, cx| {
                    if *on && !app.menu_sub {
                        app.menu_sub = true;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.menu_sub = !app.menu_sub;
                    cx.notify();
                }));
            if self.menu_sub {
                add = add.child(self.playlist_menu(flip, sub_top, cx));
            }
            list = list.child(add).child(rule());
        }
        for (label, glyph, n, next) in [("Play Next", "nextq", 13, true), ("Play Last", "lastq", 14, false)] {
            let it = item.clone();
            list = list.child(
                row(label, Some(glyph), n)
                    .on_hover(cx.listener(|app, on: &bool, _, cx| {
                        if *on && app.menu_sub {
                            app.menu_sub = false;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.menu = None;
                        app.enqueue(&it, next, cx);
                    })),
            );
        }
        if super::station_source(&item).is_some() {
            let it = item.clone();
            list = list.child(
                row("Start Station", Some("stationwave"), 18)
                    .on_hover(cx.listener(|app, on: &bool, _, cx| {
                        if *on && app.menu_sub {
                            app.menu_sub = false;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.menu = None;
                        app.start_station(&it, cx);
                    })),
            );
        }
        list = list.child(rule());
        list = list.child(idle("Favourite", Some("favourite"), 15, cx));
        list = list.child(idle("Suggest Less", Some("thumbdown"), 16, cx));
        list = list.child(rule());
        let link = item.url.clone().or_else(|| {
            let id = item
                .catalog_id
                .as_deref()
                .filter(|c| c.chars().all(|ch| ch.is_ascii_digit()))?;
            let k = ["song", "album", "playlist", "music-video", "artist"]
                .iter()
                .find(|k| item.kind.contains(*k))?;
            Some(format!("https://music.apple.com/{k}/{id}"))
        });
        if let Some(u) = link {
            list = list.child(
                row("Copy Link", Some("link"), 1).on_click(cx.listener(move |app, _, _, cx| {
                    app.menu = None;
                    cx.write_to_clipboard(ClipboardItem::new_string(u.clone()));
                    cx.notify();
                })),
            );
        }
        let dl_item = item.clone();
        list = list.child(row("Download", Some("download"), 17).on_click(cx.listener(move |app, _, _, cx| {
            app.menu = None;
            app.download_item(&dl_item, cx);
            cx.notify();
        })));
        // Now the height is known: keep the whole menu inside the window.
        let h = rows.get() as f32 * 26. + rules.get() as f32 * 9. + 12.;
        let room = (self.view_h - BAR_RESERVE - h).max(8.);
        list = if self.menu_bar {
            list.bottom(px((self.view_h - y + 8.).max(0.).min(room)))
        } else {
            list.top(px(y.min(room)))
        };
        let list = list
            .id("menu-card")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(
            div()
                .id("menu-away")
                .absolute()
                .size_full()
                .occlude()
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|app, _, _, cx| {
                        app.menu = None;
                        cx.notify();
                    }),
                )
                .child(list),
        )
    }
}

impl App {
    fn album_body(&self, l: &Loaded, cx: &mut Context<Self>, playlist: bool) -> Div {
        let head = l.page.sections.iter().find(|s| s.id == "head");
        let tracks = l.page.sections.iter().find(|s| s.id == "tracks");
        // A live station (Apple Music 1 and the others, ids `ra.*`) has no track list: it is a stream, played or paused.
        let live_station = matches!(&self.source, Source::Station(id, _) if id.starts_with("ra."));
        let mut col = div().relative().flex().flex_col().gap(px(24.)).w_full().pt(px(10.));
        if let Some(h) = head {
            let it = &h.items[0];
            col = col.child(tint(it.artwork.as_ref().and_then(|a| a.bg_color.as_deref()), 420.));
            let cover = div()
                .size(px(200.))
                .flex_none()
                .rounded(px(R_CONTROL))
                .overflow_hidden()
                .bg(rgb(0x1d1d1f))
                .shadow_md();
            // Apple's animated cover plays live while the header is on screen.
            let live = live_of(self, it, false);
            let probe = live.as_ref().map(visibility_probe);
            let still: Option<gpui::ImageSource> = live
                .and_then(|l| l.frame)
                .map(Into::into)
                .or_else(|| art(l, it, false).map(Into::into));
            let cover = match still {
                Some(p) => cover.child(img(p).size(px(200.)).object_fit(ObjectFit::Cover)),
                None => cover,
            };
            let cover = match probe {
                Some(p) => cover.child(p),
                None => cover,
            };
            let mut text = div().flex().flex_col().gap(px(6.)).pt(px(6.)).flex_1().min_w_0();
            text = text
                .child(
                    div()
                        .text_size(px(28.))
                        .line_height(px(34.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffffff))
                        .child(it.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(white(0.6))
                        .child(if live_station { String::new() } else { h.subtitle.clone().unwrap_or_default() }),
                );
            if live_station && h.subtitle.as_deref() != Some(crate::load::EPISODE) {
                text = text.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xfc3c44))
                        .child(div().size(px(8.)).rounded_full().bg(rgb(0xfc3c44)))
                        .child(crate::i18n::tr("Live")),
                );
            }
            if !playlist {
                text = text.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(16.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xf0b987))
                        .child(it.subtitle.clone().unwrap_or_default())
                        .child(icon("chev", 14., rgb(0xf0b987))),
                );
            }
            if let Some(n) = &h.display {
                text = text.child(
                    div()
                        .max_w(px(640.))
                        .h(px(48.))
                        .overflow_hidden()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(white(0.5))
                        .child(n.clone()),
                );
            }
            col = col.child(div().relative().flex().gap(px(28.)).child(cover).child(text));
        }
        col = col.child(
            div()
                .relative()
                .flex()
                .items_center()
                .justify_between()
                .pr(px(36.))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child({
                            let it = head.and_then(|h| h.items.first().cloned());
                            // The button follows the player: a station that is playing offers Pause.
                            let on_air = live_station
                                && it.as_ref().is_some_and(|i| {
                                    self.now.as_ref().is_some_and(|n| n.id == i.id && n.playing)
                                });
                            let pill = if live_station {
                                let (glyph, label) = if on_air { ("pause", "Pause") } else { ("play", "Play") };
                                action_pill(&[(glyph, Some(label))], None, cx)
                            } else {
                                action_pill(&[("play", Some("Play")), ("shuffle", None)], None, cx)
                            };
                            pill.id("album-play")
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let Some(it) = &it else { return };
                                    if live_station && app.now.as_ref().is_some_and(|n| n.id == it.id) {
                                        app.toggle_play(cx);
                                    } else {
                                        app.play_item(it, cx);
                                    }
                                }))
                        })
                        .child(action_pill(
                            &[("star", None), ("download", None), ("dots", None)],
                            head.and_then(|h| h.items.first()),
                            cx,
                        )),
                )
                .child(if live_station {
                    div()
                } else if playlist {
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(action_pill(&[("sort", None), ("filter", None)], None, cx))
                        .child(search_pill("Search Playlist"))
                } else {
                    div().child(search_pill("Search Album"))
                }),
        );
        if let Some(t) = tracks.filter(|_| !live_station) {
            let mut list = div().relative().flex().flex_col().w_full();
            if playlist {
                let side = side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
                let cols = table_cols(self.view_w - if side { 213. } else { 0. } - 72.);
                list = list.child(table_head(cols));
                for (n, i) in t.items.iter().enumerate() {
                    list = list.child(play_on(
                        menu_on(
                            table_row(
                                l,
                                i,
                                n % 2 == 0,
                                cols,
                                self.loved
                                    .get(&i.id)
                                    .copied()
                                    .unwrap_or_else(|| l.loved.contains(&i.id)),
                                cx,
                            ),
                            i,
                            cx,
                        ),
                        i,
                        n + 5000,
                        cx,
                    ));
                }
            } else {
                for (n, i) in t.items.iter().enumerate() {
                    list = list.child(track_row(n, i, cx));
                }
            }
            col = col.child(list);
        }
        col
    }

    fn artist_body(&self, l: &Loaded, cx: &mut Context<Self>) -> Div {
        let section = |id: &str| l.page.sections.iter().find(|s| s.id == id);
        let mut col = div().flex().flex_col().gap(px(26.)).w_full().pr(px(36.));
        if let Some(h) = section("head") {
            let it = &h.items[0];
            let hero = div()
                .relative()
                .w_full()
                .h(px(380.))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(rgb(0x1d1d1f));
            let hero = match art(l, it, true) {
                Some(p) => hero.child(img(p).w_full().h(px(380.)).object_fit(ObjectFit::Cover)),
                None => hero,
            };
            let fade = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(160.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgba(0x17171700), 0.),
                    linear_color_stop(rgba(0x171717ff), 1.),
                ));
            let name = div()
                .absolute()
                .left(px(24.))
                .right(px(24.))
                .bottom(px(16.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(28.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffffff))
                        .child(it.name.clone()),
                )
                .child(action_pill(&[("play", Some("Play")), ("shuffle", None)], None, cx))
                .child(action_pill(&[("star", None), ("dots", None)], Some(it), cx))
                .child(div().flex_1())
                .child(search_pill("Search Artist"));
            col = col.child(hero.child(fade).child(name));
        }
        let mut cols = div().flex().flex_wrap().gap(px(40.)).w_full();
        if let Some(top) = section("top-songs") {
            let mut list = div().flex().flex_col().w(px(520.)).flex_none();
            list = list.child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0xffffff))
                    .pb(px(8.))
                    .child(crate::i18n::tr("Top Songs")),
            );
            for i in top.items.iter().take(10) {
                list = list.child(top_song(l, i, cx));
            }
            cols = cols.child(list);
        }
        let mut side = div().flex().flex_col().gap(px(20.)).flex_none().min_w(px(340.));
        for (id, title) in [
            ("latest-release", "Latest Release"),
            ("featured-albums", "Essential Albums"),
        ] {
            if let Some(sec) = section(id) {
                let mut row = div().flex().gap(px(16.));
                for i in sec.items.iter().take(2) {
                    row = row.child(tile(l, i, None, cx));
                }
                side = side.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffffff))
                                .child(crate::i18n::tr(title)),
                        )
                        .child(row),
                );
            }
        }
        col = col.child(cols.child(side));
        for (n, id) in ["full-albums", "singles"].into_iter().enumerate() {
            if let Some(sec) = section(id) {
                let mut sh = div().flex().flex_col().gap(px(14.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffffff))
                        .child(crate::i18n::tr(&sec.title.clone().unwrap_or_default()))
                        .child(icon("chev", 14., white(0.5))),
                );
                let mut row = div().flex().flex_row().gap(px(26.));
                for (k, i) in sec.items.iter().take(20).enumerate() {
                    let t = tile(l, i, None, cx);
                    row = row.child(match opens(i) {
                        Some(target) => t
                            .id(("art-tile", n * 100 + k))
                            .cursor_pointer()
                            .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                            .into_any_element(),
                        None => t.into_any_element(),
                    });
                }
                let count = sec.items.len().min(20);
                sh = sh.child(hrow(self, format!("art-shelf{n}"), count, 160., 160., 26., row, cx));
                col = col.child(sh);
            }
        }
        col
    }
}

// ---- Skeleton loading: grey blocks in the shape of the page that is on its way. ----

fn sk(w: f32, h: f32, radius: f32) -> Div {
    div().w(px(w)).h(px(h)).flex_none().rounded(px(radius)).bg(white(0.07))
}

/// A section title bar and a row of covers.
fn sk_shelf(n: usize, w: f32, h: f32, radius: f32, lines: bool) -> Div {
    let mut row = div().flex().flex_row().gap(px(20.)).overflow_hidden();
    for _ in 0..n {
        let mut t = div().flex().flex_col().gap(px(8.)).child(sk(w, h, radius));
        if lines {
            t = t.child(sk(w * 0.7, 10., 5.)).child(sk(w * 0.45, 9., 4.5));
        }
        row = row.child(t);
    }
    div().flex().flex_col().gap(px(14.)).child(sk(150., 18., 6.)).child(row)
}

/// Song rows: cover, a title and a shorter line, and a column of time.
fn sk_rows(n: usize, row_h: f32) -> Div {
    let mut col = div().flex().flex_col();
    for i in 0..n {
        col = col.child(
            div()
                .h(px(row_h))
                .px(px(ROW_INSET))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(8.))
                .bg(if i % 2 == 0 { white(0.03) } else { rgba(0x00000000) })
                .child(sk(34., 34., 4.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(sk(180., 10., 5.))
                        .child(sk(110., 9., 4.5)),
                )
                .child(div().flex_1())
                .child(sk(34., 10., 5.)),
        );
    }
    col
}

impl App {
    /// The grey shape of the page being loaded, laid out like the page itself.
    fn skeleton(&self) -> impl IntoElement {
        let side = side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
        let avail = (self.view_w - if side { 213. } else { 0. } - 72. - 24.).max(300.);
        let grid = |least: f32, ratio: f32, rows: usize, round: bool| {
            let cols = ((avail + 20.) / (least + 20.)).floor().max(1.);
            let cw = ((avail - 20. * (cols - 1.)) / cols).floor();
            let mut g = div().flex().flex_row().flex_wrap().gap_x(px(20.)).gap_y(px(24.));
            for _ in 0..(cols as usize * rows) {
                g = g.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(sk(cw, (cw * ratio).round(), if round { cw / 2. } else { 8. }))
                        .child(sk(cw * 0.7, 10., 5.)),
                );
            }
            g
        };
        let title = || sk(130., 30., 8.);
        let body = match &self.source {
            Source::Library("songs") => div().flex().flex_col().pt(px(40.)).child(sk_rows(12, 58.)),
            Source::Library("artists") => div().pt(px(24.)).child(grid(160., 1., 3, true)),
            Source::Library("music-videos") => div().pt(px(24.)).child(grid(240., 9. / 16., 3, false)),
            Source::Library(_) => div().pt(px(24.)).child(grid(160., 1., 3, false)),
            Source::Genres | Source::Landing | Source::Search(_) | Source::LibrarySearch(_) => {
                let mut g = div().flex().flex_row().flex_wrap().gap(px(16.)).pt(px(24.)).pr(px(36.));
                for _ in 0..18 {
                    g = g.child(sk(220., 124., 10.));
                }
                g
            }
            Source::Album(_) | Source::Playlist(..) | Source::Station(..) => div()
                .flex()
                .flex_col()
                .gap(px(26.))
                .pt(px(30.))
                .child(
                    div().flex().gap(px(28.)).child(sk(260., 260., 10.)).child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_end()
                            .gap(px(10.))
                            .child(sk(280., 26., 7.))
                            .child(sk(180., 16., 6.))
                            .child(sk(130., 12., 5.)),
                    ),
                )
                .child(sk_rows(8, 52.)),
            Source::Artist(_) => div()
                .flex()
                .flex_col()
                .gap(px(26.))
                .child(sk(avail, 300., 12.))
                .child(sk_shelf(6, 160., 160., 8., true)),
            Source::Home => div()
                .child(sk_shelf(5, 200., 267., 12., false))
                .flex_col()
                .gap(px(28.))
                .child(title())
                .child(sk_shelf(6, 190., 190., 8., true))
                .child(sk_shelf(6, 190., 190., 8., true)),
            Source::New | Source::Charts | Source::Genre(_) => div()
                .flex()
                .flex_col()
                .gap(px(28.))
                .child(title())
                .child(
                    div()
                        .flex()
                        .gap(px(20.))
                        .child(sk(430., 250., 12.))
                        .child(sk(430., 250., 12.)),
                )
                .child(sk_shelf(6, 160., 160., 8., true)),
            _ => div()
                .flex()
                .flex_col()
                .gap(px(28.))
                .child(sk_shelf(6, 160., 160., 8., true))
                .child(sk_shelf(6, 160., 160., 8., true)),
        };
        div()
            .w_full()
            .pt(px(if matches!(self.source, Source::Library("songs")) {
                0.
            } else {
                8.
            }))
            .child(body)
            .with_animation(
                "skeleton",
                Animation::new(Duration::from_millis(1100))
                    .repeat()
                    .with_easing(gpui::pulsating_between(0.55, 1.0)),
                |el, v| el.opacity(v),
            )
    }
}

const PANEL_W: f32 = 320.;

impl App {
    /// The right-hand panel: Up next (the rest of the queue) or the lyrics of the song playing.
    fn side_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let title = crate::i18n::tr(if self.panel == 1 { "Up next" } else { "Lyrics" });
        let mut body = div()
            .id(("panel-body", self.panel as usize))
            .debug_selector(|| "panel-body".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if self.panel == 1 {
            if crate::prefs::get_bool("history", true) {
                let recent: Vec<Item> = super::history::recent().into_iter().filter(|i| Some(&i.id) != self.now.as_ref().map(|n| &n.id)).take(6).collect();
                if !recent.is_empty() {
                    body = body.child(
                        div()
                            .pt(px(4.))
                            .pb(px(2.))
                            .px(px(10.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(white(0.45))
                            .child(crate::i18n::tr("Recently played").to_uppercase()),
                    );
                }
                for (i, it) in recent.into_iter().enumerate() {
                    let it2 = it.clone();
                    body = body.child(
                        div()
                            .id(("history", i))
                            .debug_selector(move || format!("history-{i}"))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .opacity(0.7)
                            .hover(|s| s.bg(tok(FILL_HOVER)))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(tok(LABEL)).truncate().child(it.name.clone()))
                            .child(div().text_size(px(11.)).text_color(white(0.5)).truncate().child(it.subtitle.clone().unwrap_or_default()))
                            .on_click(cx.listener(move |app, _, _, cx| app.start_track(&it2, cx))),
                    );
                }
            }
            let upcoming: Vec<(usize, Item)> = self
                .queue
                .iter()
                .enumerate()
                .skip(self.queue_pos + 1)
                .map(|(i, it)| (i, it.clone()))
                .collect();
            if upcoming.is_empty() || self.now.is_none() {
                body = body.child(
                    div()
                        .pt(px(24.))
                        .text_size(px(13.))
                        .text_color(white(0.5))
                        .child(crate::i18n::tr("No upcoming songs")),
                );
            }
            for (i, it) in upcoming.into_iter().filter(|_| self.now.is_some()) {
                let it2 = it.clone();
                body = body.child(
                    div()
                        .id(("up-next", i))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(tok(FILL_HOVER)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tok(LABEL))
                                .truncate()
                                .child(it.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(white(0.5))
                                .truncate()
                                .child(it.subtitle.clone().unwrap_or_default()),
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.queue_pos = i;
                            app.start_track(&it2, cx);
                        })),
                );
            }
        } else {
            body = self.lyrics_body(body, cx);
        }
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(PANEL_W + 8.))
            .p(px(8.))
            .pl(px(0.))
            .child(
                div()
                    .size_full()
                    .rounded(px(14.))
                    .bg(rgba(0x30303066))
                    .border_1()
                    .border_color(white(0.14))
                    .shadow_lg()
                    .backdrop_blur(px(24.))
                    .backdrop_saturate(1.6)
                    .occlude()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xffffff))
                            .child(title),
                    )
                    .child(body),
            )
    }
}

/// A row of the lyrics list: a line, or a silent stretch drawn as three breathing dots.
enum LyricRow {
    Line(usize),
    Gap(i64, i64),
}

impl App {
    /// The lyrics, drawn like the web player: big bold lines, the line being sung lit word by word (each syllable
    /// fills as it is sung), the others dimmed and blurred by distance, three dots in the silent stretches.
    fn lyrics_body(&mut self, body: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let now_ms = self.now.as_ref().map_or(0, |n| n.live_pos());
        self.lyric_moving = false;
        if self.lyrics.is_empty() {
            let msg = match (self.now.is_some(), self.lyrics_state) {
                (false, _) => "Nothing is playing",
                (_, 1) => "Loading lyrics…",
                _ => "No lyrics for this song",
            };
            return body.child(
                div()
                    .pt(px(24.))
                    .text_size(px(13.))
                    .text_color(white(0.5))
                    .child(crate::i18n::tr(msg)),
            );
        }
        let synced = self.lyrics[0].start >= 0;
        // The rows, with a dots row wherever the song is quiet for a few seconds.
        let mut rows: Vec<LyricRow> = Vec::new();
        let mut reached = 0_i64;
        for (i, l) in self.lyrics.iter().enumerate() {
            if synced && l.start - reached >= 3500 {
                rows.push(LyricRow::Gap(reached, l.start));
            }
            rows.push(LyricRow::Line(i));
            reached = reached.max(l.end);
        }
        // The line being sung: the last one that has started.
        let cur_line = if synced {
            self.lyrics.iter().rposition(|l| l.start <= now_ms)
        } else {
            None
        };
        let cur_row = rows
            .iter()
            .position(|r| match r {
                LyricRow::Line(i) => Some(*i) == cur_line && now_ms <= self.lyrics[*i].end + 600,
                LyricRow::Gap(a, b) => now_ms >= *a && now_ms < *b,
            })
            .or_else(|| {
                rows.iter()
                    .position(|r| matches!(r, LyricRow::Line(i) if Some(*i) == cur_line))
            });

        // Glide so that the current row sits near the top, like the web player.
        if let Some(cr) = cur_row {
            if let Some(rb) = self.lyric_scroll.bounds_for_item(cr) {
                // Row bounds are the layout positions, without the scroll offset, so the offset that puts this row
                // 18% down the view is absolute; ease towards it and stop once there.
                let view = self.lyric_scroll.bounds();
                let view_h = f32::from(view.size.height);
                let row_top = f32::from(rb.origin.y) - f32::from(view.origin.y);
                let content_h = (0..rows.len())
                    .filter_map(|i| self.lyric_scroll.bounds_for_item(i))
                    .map(|b| f32::from(b.bottom_right().y) - f32::from(view.origin.y))
                    .fold(0., f32::max);
                let max_scroll = (content_h - view_h).max(0.);
                let target = -(row_top - 0.18 * view_h).clamp(0., max_scroll);
                let mut off = self.lyric_scroll.offset();
                let have = f32::from(off.y);
                if (target - have).abs() > 0.5 {
                    off.y = px(have + (target - have) * 0.14);
                    self.lyric_scroll.set_offset(off);
                    self.lyric_moving = true;
                }
            }
            self.lyric_cur = cr;
        }

        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0., |d| d.as_secs_f32());
        let mut body = body.track_scroll(&self.lyric_scroll).pt(px(8.)).pb(px(220.));
        for (ri, row) in rows.iter().enumerate() {
            match row {
                LyricRow::Gap(a, b) => {
                    let (a, b) = (*a, *b);
                    let inside = now_ms >= a && now_ms < b;
                    // Opens over the first half second, closes over the last, so the list makes room smoothly.
                    let open = if inside {
                        (((now_ms - a) as f32 / 500.).min((b - now_ms) as f32 / 500.)).clamp(0., 1.)
                    } else {
                        0.
                    };
                    let q = if inside {
                        (now_ms - a) as f32 / (b - a).max(1) as f32
                    } else {
                        0.
                    };
                    let breath = 1. + 0.18 * (t * 2.6).sin();
                    let mut dots = div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(44. * open))
                        .overflow_hidden();
                    if open > 0. {
                        for k in 0..3 {
                            let fill = (q * 3. - k as f32).clamp(0., 1.);
                            dots = dots.child(
                                div()
                                    .size(px(9. * breath * (0.7 + 0.3 * open)))
                                    .rounded_full()
                                    .bg(white((0.28 + 0.62 * fill) * open)),
                            );
                        }
                    }
                    body = body.child(div().id(("lyric-gap", ri)).child(dots));
                }
                LyricRow::Line(li) => {
                    let li = *li;
                    let line = self.lyrics[li].clone();
                    let active = synced && Some(li) == cur_line && now_ms <= line.end + 600;
                    let mut el = div()
                        .id(("lyric", ri))
                        .w_full()
                        .py(px(if active { 12. } else { 9. }))
                        .flex()
                        .flex_col()
                        .cursor_pointer();
                    if line.right {
                        // A second singer takes the right 60%, as on the web.
                        el = el.w(relative(0.6)).ml_auto();
                    }
                    if line.right {
                        el = el.items_end();
                    }
                    let main = lyric_words(&line.words, now_ms, synced, active, 22., line.right);
                    el = el.child(main);
                    if !line.bg.is_empty() {
                        el = el.child(
                            div()
                                .pt(px(2.))
                                .child(lyric_words(&line.bg, now_ms, synced, active, 16., line.right)),
                        );
                    }
                    let start = line.start;
                    let el = el.on_click(cx.listener(move |app, _, _, cx| {
                        if start >= 0 {
                            app.seek_to(start, cx);
                        }
                    }));
                    // Inactive lines fade and blur with their distance from the line being sung.
                    let wrapped = if !synced || active {
                        div().child(el)
                    } else {
                        div().opacity(0.55).child(div().blur(px(2.)).child(el))
                    };
                    body = body.child(wrapped);
                }
            }
        }
        body
    }
}

/// The words of a line. While the line is sung each syllable is lit as far as the song has got through it.
fn lyric_words(words: &[crate::load::Word], now_ms: i64, synced: bool, active: bool, size: f32, right: bool) -> Div {
    let mut line = div().flex().flex_row().flex_wrap().gap_x(px(size * 0.26));
    if right {
        line = line.justify_end();
    }
    let lit = |a: f32| white(a);
    for word in words {
        let mut w = div().flex().flex_row().flex_none();
        for syl in word {
            let text = |c: Rgba| {
                div()
                    .text_size(px(size))
                    .font_weight(FontWeight::BOLD)
                    .line_height(px(size * 1.25))
                    .text_color(c)
                    .whitespace_nowrap()
                    .child(syl.text.clone())
            };
            let p = if !synced {
                1.
            } else if !active {
                0.
            } else if syl.end <= syl.start {
                if now_ms >= syl.start { 1. } else { 0. }
            } else {
                ((now_ms - syl.start) as f32 / (syl.end - syl.start) as f32).clamp(0., 1.)
            };
            let base = if synced && active {
                lit(0.38)
            } else if synced {
                lit(0.9)
            } else {
                lit(0.92)
            };
            // A long held syllable ripples letter by letter: each letter fills in its own slot and flares up and
            // back over a second, so the glow travels through the word and trails a few letters behind the fill.
            let letters: Vec<char> = syl.text.chars().collect();
            let held = synced && active && syl.end - syl.start >= 1000 && (2..=12).contains(&letters.len());
            if held {
                let slot = (syl.end - syl.start) as f32 / letters.len() as f32;
                let mut row = div().flex().flex_row().flex_none();
                for (li, ch) in letters.iter().enumerate() {
                    let t0 = syl.start as f32 + slot * li as f32;
                    let lp = ((now_ms as f32 - t0) / slot).clamp(0., 1.);
                    // 0 -> 1 over the first half second after the letter starts, then back to 0 over the next.
                    let u = (now_ms as f32 - t0) / 1000.;
                    let flare = if (0. ..1.).contains(&u) {
                        1. - (u * 2. - 1.).abs()
                    } else {
                        0.
                    };
                    let glyph = |c: Rgba| {
                        div()
                            .text_size(px(size))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(size * 1.25))
                            .text_color(c)
                            .child(ch.to_string())
                    };
                    let mut cell = div()
                        .relative()
                        .flex_none()
                        .top(px(-2. * (lp * 2.).min(1.) - 0.6 * flare))
                        .child(glyph(lit(0.38)));
                    if flare > 0.02 {
                        cell = cell.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .opacity(0.85 * flare)
                                .blur(px(3. + 4. * flare))
                                .child(glyph(lit(1.))),
                        );
                    }
                    if lp > 0. {
                        cell = cell.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .h_full()
                                .w(relative(lp))
                                .overflow_hidden()
                                .child(glyph(lit(1.))),
                        );
                    }
                    row = row.child(cell);
                }
                w = w.child(row);
                continue;
            }
            let lift = if synced && active { -2. * (p * 3.).min(1.) } else { 0. };
            let mut cell = div().relative().flex_none().top(px(lift)).child(text(base));
            if synced && active && p > 0. && p < 1. {
                // The soft leading edge of the sweep.
                cell = cell.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative((p + 0.22).min(1.)))
                        .overflow_hidden()
                        .child(text(lit(0.66))),
                );
            }
            if synced && active && p > 0. {
                // The lit copy, clipped to how much of the syllable has been sung.
                cell = cell.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(p))
                        .overflow_hidden()
                        .child(text(lit(1.))),
                );
            }
            w = w.child(cell);
        }
        line = line.child(w);
    }
    line
}

/// m:ss, or h:mm:ss past an hour.
pub(super) fn clock_text(ms: i64) -> String {
    let s = (ms.max(0) / 1000) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A highlighted background for the row under the keyboard cursor.
trait SelectedRow: Sized {
    fn when_selected(self, on: bool) -> Self;
}
impl SelectedRow for gpui::Stateful<Div> {
    fn when_selected(self, on: bool) -> Self {
        let d = self.hover(|s| s.bg(white(0.12)));
        if on { d.bg(white(0.12)) } else { d }
    }
}

trait PipeTr {
    fn pipe_tr(self) -> SharedString;
}
impl PipeTr for &str {
    fn pipe_tr(self) -> SharedString {
        crate::i18n::tr(self).into()
    }
}

/// One row of the mixed "Top Results" list: cover, name, "Kind · detail", opens what it is.
fn result_row(loaded: &Loaded, n: usize, item: &Item, cx: &mut Context<App>) -> Stateful<Div> {
    let kind = match item.kind.as_str() {
        "songs" => "Song",
        "albums" => "Album",
        "artists" => "Artist",
        "playlists" => "Playlist",
        "music-videos" => "Music Video",
        "stations" => "Station",
        _ => "",
    };
    let sub = [kind, item.subtitle.as_deref().unwrap_or("")]
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| crate::i18n::tr(p))
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
    let round = item.kind == "artists";
    let target = opens(item);
    let play = (item.kind == "songs").then(|| item.clone());
    div()
        .id(("topres", n))
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(60.))
        .pr(px(40.))
        .border_b_1()
        .border_color(white(0.08))
        .cursor_pointer()
        .child(super::picture(loaded, item, 44., 44., false, if round { 22. } else { 4. }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(14.)).text_color(rgb(0xffffff)).truncate().child(item.name.clone()))
                .child(div().text_size(px(12.)).text_color(white(0.55)).truncate().child(sub)),
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = &play {
                app.play_item(i, cx);
            } else if let Some(t) = target.clone() {
                app.open(t, cx);
            }
        }))
}

/// The phone app's layout: a tab per kind of result (Top Results, Artists, Albums, Songs, ...), one list at a time.
fn search_tabs(app: &mut App, loaded: &Loaded, cx: &mut Context<App>) -> Div {
    let secs = &loaded.page.sections;
    let sel = app.search_tab.min(secs.len().saturating_sub(1));
    let mut bar = div().flex().flex_row().gap(px(24.)).border_b_1().border_color(white(0.1)).mb(px(12.));
    for (i, s) in secs.iter().enumerate() {
        let on = i == sel;
        bar = bar.child(
            div()
                .id(("stab", i))
                .pb(px(8.))
                .cursor_pointer()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if on { rgb(0xfc3c44) } else { white(0.6).into() })
                .border_b_2()
                .border_color(if on { gpui::Hsla::from(rgb(0xfc3c44)) } else { gpui::transparent_black() })
                .child(crate::i18n::tr(s.title.as_deref().unwrap_or("")))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.search_tab = i;
                    cx.notify();
                })),
        );
    }
    let mut body = div().flex().flex_col().w_full();
    let mut s = secs[sel].clone();
    if s.id == "topResults" || s.id == "top" {
        for (n, i) in s.items.iter().enumerate() {
            body = body.child(result_row(loaded, n, i, cx));
        }
    } else {
        if s.kind == SectionKind::Shelf {
            s.kind = SectionKind::Grid;
        }
        s.title = None;
        body = body.child(shelf(app, loaded, sel, &s, cx));
    }
    div().flex().flex_col().w_full().child(bar).child(body)
}
