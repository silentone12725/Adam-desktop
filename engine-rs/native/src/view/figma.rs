//! The desktop screens of the community "Apple Music Redesign" Figma file (Home frame, 1280x784): a floating
//! glass sidebar that collapses, a back/forward pill, the five-button menu pill, shelves of 160 px covers and a
//! glass player pill. Sizes, colours and type come from the file's design context; data is the same pages the
//! classic layout draws.

use crate::theme::*;
use bad_apple_ampapi::pages::{Item, Section, SectionKind};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Animation, AnimationExt, Context, Div, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement, Rgba,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, rgb, rgba, svg,
};
use gpui::{ClipboardItem, MouseButton, relative};
use gpui::{linear_color_stop, linear_gradient};
use std::sync::Arc;
use std::time::Duration;

use super::keyboard::Layer;
use super::lyric_script::{breakable, letters_stand_alone, right_to_left, right_to_left_order};
use super::{App, State, font_display, art, clock, opens, song_row};
use crate::load::{Loaded, Source};

/// Text and marks on the interface: white on the dark look, black on the light one.
pub(super) fn white(a: f32) -> Rgba {
    ink(a)
}

/// The artist's name under an album's title: the web's sand colour, and a deep amber where the page is pale.
fn artist_link() -> gpui::Rgba {
    rgb(if crate::theme::light() { 0x8f4a12 } else { 0xf0b987 })
}

/// Words and marks over artwork: white in both looks, as the picture behind them is what it is.
fn on_art(a: f32) -> gpui::Rgba {
    gpui::Rgba { r: 1., g: 1., b: 1., a }
}

/// A glass surface: translucent grey, a hairline edge, a soft drop shadow.
/// A small glass button with a word on it.
pub(super) fn pill(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    glass(16.)
        // A press on it is not a press on the window's ground behind (`caption`).
        .block_mouse_except_scroll()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .text_size(px(13.))
        .text_color(tok(LABEL))
        .cursor_pointer()
        .child(label.into())
}

pub(super) fn glass(radius: f32) -> Div {
    div()
        .rounded(px(radius))
        // Thin, so that the colours and shapes of what passes under show through.
        .bg(surface(0x30303066))
        .backdrop_blur(px(18.))
        .backdrop_saturate(1.8)
        .border_1()
        .border_color(tok(SEPARATOR))
        .shadow_md()
}

/// The deeper drop shadow of what floats over the page: the sidebar and the menus. A wide soft one for the height
/// and a tight one to mark the edge; lighter in the pale look, where black shows far more.
pub(super) fn lift() -> Vec<gpui::BoxShadow> {
    let k = if crate::theme::light() { 0.45 } else { 1. };
    let cast = |y: f32, blur: f32, a: f32| gpui::BoxShadow {
        color: gpui::hsla(0., 0., 0., a * k),
        offset: gpui::point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    };
    vec![cast(10., 30., 0.45), cast(2., 6., 0.25)]
}

/// The Play button: white with a dark mark whatever the page or the look.
fn play_pill(glyph: &'static str, label: &'static str) -> Div {
    div()
        .h(px(32.))
        .px(px(18.))
        .flex()
        .items_center()
        .gap(px(7.))
        .rounded(px(40.))
        .bg(rgb(0xffffff))
        .shadow_md()
        .child(icon(glyph, 14., rgb(0x1d1d1f)))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0x1d1d1f))
                .child(crate::i18n::tr(label)),
        )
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
    let bits = if q.bits > 16 {
        format!("{}-bit ", q.bits)
    } else {
        String::new()
    };
    (
        if hi { "Hi-Res Lossless" } else { "Lossless" }.to_owned(),
        format!("{bits}{khz} ALAC").trim().to_owned(),
    )
}

/// The badge for how the song reaches the speakers: its mark, name and detail. Atmos wins over lossless (the
/// binaural render is what is heard); plain AAC has none.
pub(super) fn badge_of(q: &crate::engine::Quality) -> Option<(&'static str, String, String)> {
    if !q.spatial.is_empty() {
        let detail = match q.spatial.as_str() {
            "binaural-lossless" => "Spatial Audio · Lossless Binaural",
            "binaural" | "binaural-player" => "Spatial Audio · Binaural",
            _ => "Spatial Audio",
        };
        return Some(("atmos", "Dolby Atmos".to_owned(), detail.to_owned()));
    }
    q.lossless.then(|| {
        let (heading, detail) = quality_text(q);
        ("lossless", heading, detail)
    })
}

pub(super) fn icon(name: &'static str, size: f32, colour: Rgba) -> impl IntoElement {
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
pub(super) struct Live {
    key: String,
    url: String,
    proxy: (u32, u32),
    pub(super) frame: Option<std::sync::Arc<gpui::RenderImage>>,
}

/// The live state of a card (none for a card Apple does not animate, or with animations reduced).
fn live_of(app: &App, item: &Item, tall: bool) -> Option<Live> {
    let url = if tall { &item.motion } else { &item.motion_square };
    let key = format!("{}:{}", if tall { "t" } else { "s" }, item.id);
    live_url(app, key, url.as_ref(), if tall { (540, 720) } else { (600, 600) })
}

pub(super) fn live_url(app: &App, key: String, url: Option<&String>, proxy: (u32, u32)) -> Option<Live> {
    if crate::prefs::get_bool("reduce_motion", false) {
        return None;
    }
    let url = url?.clone();
    let frame = app.players.get(&key).and_then(|b| b.frame());
    Some(Live { key, url, proxy, frame })
}

/// A probe that reports the card as visible while it is inside the window (it draws nothing).
pub(super) fn visibility_probe(live: &Live) -> impl IntoElement + use<> {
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

/// The play button of a card: a 30 px frosted disc that shows while the pointer is on the card and darkens a little
/// under it, as on the web. The caller places it.
fn cover_play(item: &Item, cx: &mut Context<App>) -> gpui::Stateful<Div> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    item.id.hash(&mut h);
    let it = item.clone();
    div()
        .id(("play", h.finish() as usize))
        .absolute()
        .size(px(30.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x28282866))
        .backdrop_blur(px(30.))
        .backdrop_saturate(1.8)
        .invisible()
        .group_hover("cover", |s| s.visible())
        .hover(|s| s.bg(rgba(0x28282880)))
        .cursor_pointer()
        // The press too: a card that saw it opens on the next click anywhere.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.play_item(&it, cx);
        }))
        .child(icon("play", 14., rgb(0xffffff)))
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
        .bg(tok(FILL_ROW));
    // Artists are drawn as circles.
    let cover = if item.kind.ends_with("artists") {
        cover.rounded_full()
    } else {
        cover.rounded(px(crate::theme::R_ART))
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
                pic.rounded(px(crate::theme::R_ART))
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
        cover.child(cover_play(item, cx).left(px(10.)).bottom(px(10.)))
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
                // A long list of singers stops at two lines, as on the web.
                .line_clamp(2)
                .text_ellipsis()
                .child(sub.clone()),
        );
    }
    if tall {
        // A Top Picks card, as the web draws it: the picture untouched, three short lines at its foot, and a play
        // button above them while the pointer is on the card.
        let line = |t: String, size: f32, high: f32| div().text_size(px(size)).line_height(px(high)).child(t);
        let under = item.description.clone().or(item.subtitle.clone());
        let words = div()
            .absolute()
            .left(px(16.))
            .right(px(16.))
            .bottom(px(16.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_color(on_art(1.))
            .children(
                item.badge
                    .clone()
                    .map(|t| line(t, 11., 14.).font_weight(FontWeight::SEMIBOLD).truncate()),
            )
            .children((!item.art_has_name).then(|| {
                line(item.name.clone(), 13., 16.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
            }))
            .children(under.map(|t| line(t, 11., 14.).line_clamp(2)));
        let cover = cover.child(words);
        let cover = if item.play.is_some() {
            cover.child(cover_play(item, cx).right(px(10.)).bottom(px(82.)))
        } else {
            cover
        };
        return div().group("cover").flex().flex_col().flex_none().child(cover);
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
                .child(crate::i18n::tr(title))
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
        .rounded(px(crate::theme::R_THUMB))
        .overflow_hidden()
        .bg(tok(FILL_ROW));
    let thumb = match art(loaded, item, false) {
        Some(p) => thumb.child(
            img(p)
                .size(px(30.))
                .rounded(px(crate::theme::R_THUMB))
                .object_fit(ObjectFit::Cover),
        ),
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
                    .child(crate::i18n::tr(l)),
            );
        }
        row = row.child(b);
    }
    row
}

/// Adding to a playlist is not built yet: the menu does not offer it until it is.
const ADD_TO_PLAYLIST: bool = false;

/// Below this window width the sidebar starts hidden.
pub(super) const NARROW: f32 = 900.;
/// The narrowest page on which Local Files shows its title beside its buttons and the search box.
const LOCAL_TITLED: f32 = 790.;

/// The Search bar's room: the pill's width, whether it can sit in the middle of the bar, and whether the scope toggle
/// fits beside it. The pill shrinks (down to 150 px) before the toggle is dropped, so the two never overlap.
fn search_top_layout(app: &App, window: &Window) -> (f32, bool, bool) {
    let width = f32::from(window.viewport_size().width) / scale();
    let side = side_shown(app.sidebar_open, app.sidebar_pinned, width);
    search_bar_room(width, side, app.signed_in)
}

/// The space the scope toggle keeps at the right of the bar. The Downloads and account buttons stand 8 px apart and
/// reach 86 px in from the edge, and the bar already ends 52 px in: this leaves the same 8 px before them.
const TOGGLE_RIGHT: f32 = 42.;

pub(super) fn search_bar_room(width: f32, side: bool, signed_in: bool) -> (f32, bool, bool) {
    // The bar's own width: the page less the sidebar, the 52 px kept free at the right and the 14 px side padding.
    let bar = width - if side { 213. } else { 0. } - 52. - 28.;
    let nav = 88.;
    let toggle = if signed_in { 200. } else { 120. };
    let gap = 16.;
    let full = 308.;
    // Centred: both neighbours clear the pill with the gap to spare.
    let side_room = (bar - full) / 2.;
    if side_room >= nav + gap && side_room >= toggle + TOGGLE_RIGHT - 14. + gap {
        return (full, true, true);
    }
    let with_toggle = bar - nav - toggle - gap * 2. - (TOGGLE_RIGHT - 14.);
    if with_toggle >= 150. {
        return (with_toggle.min(full), false, true);
    }
    ((bar - nav - gap).clamp(120., full), false, false)
}

/// The song table's column widths for a page `avail` px wide: narrow windows drop Year, Genre and Album in turn,
/// and the rest share the leftover width (title 3 : artist 2 : album 2 : genre 1.2).
#[derive(Clone, Copy)]
pub(super) struct Cols {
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
    // The keys are lowercased once per row, not at every comparison.
    let lower = |o: &Option<String>| o.as_deref().unwrap_or("").to_lowercase();
    let mut v: Vec<(String, String, &Item)> = items
        .iter()
        .filter(|i| {
            q.is_empty() || i.name.to_lowercase().contains(&q) || has(&i.subtitle) || has(&i.album) || has(&i.genre)
        })
        .map(|i| {
            let column = match sort.0 {
                1 => lower(&i.subtitle),
                2 => lower(&i.album),
                3 => lower(&i.genre),
                4 => lower(&i.year),
                _ => String::new(),
            };
            (column, i.name.to_lowercase(), i)
        })
        .collect();
    v.sort_by(|a, b| {
        let o = match sort.0 {
            1..=4 => a.0.cmp(&b.0),
            5 => a.2.duration_ms.cmp(&b.2.duration_ms),
            _ => std::cmp::Ordering::Equal,
        };
        // Ties keep a stable, readable order.
        let o = o.then_with(|| a.1.cmp(&b.1));
        if sort.1 { o } else { o.reverse() }
    });
    v.into_iter().map(|(_, _, i)| i).collect()
}

/// The order the songs table shows, kept until the list, the search or the sort changes.
pub(super) struct SongsOrder {
    page: std::sync::Arc<bad_apple_ampapi::pages::Page>,
    q: String,
    sort: (u8, bool),
    rows: std::sync::Arc<Vec<u32>>,
}

/// The saved order of the song lists: the column (an index into `SORT_COLS`) and whether it rises.
const SONGS_SORT_PREF: &str = "songs_sort";

/// The order chosen last, or by name rising.
pub(super) fn saved_songs_sort() -> (u8, bool) {
    crate::prefs::get(SONGS_SORT_PREF)
        .and_then(|v| serde_json::from_value::<(u8, bool)>(v).ok())
        .filter(|(col, _)| (*col as usize) < SORT_COLS.len())
        .unwrap_or((0, true))
}

impl App {
    /// Orders the song lists, now and the next time the app runs.
    pub(super) fn set_songs_sort(&mut self, sort: (u8, bool), cx: &mut Context<Self>) {
        self.songs_sort = sort;
        crate::prefs::set(SONGS_SORT_PREF, serde_json::json!(sort));
        cx.notify();
    }

    pub(super) fn songs_order(&mut self, page: &std::sync::Arc<bad_apple_ampapi::pages::Page>) -> std::sync::Arc<Vec<u32>> {
        if let Some(c) = &self.songs_order
            && std::sync::Arc::ptr_eq(&c.page, page)
            && c.q == self.songs_q
            && c.sort == self.songs_sort
        {
            return c.rows.clone();
        }
        let items = page.sections.first().map_or(&[][..], |s| &s.items);
        let rows: Vec<u32> = songs_view(items, &self.songs_q, self.songs_sort)
            .into_iter()
            .map(|i| items.element_offset(i).unwrap_or(0) as u32)
            .collect();
        let rows = std::sync::Arc::new(rows);
        self.songs_order = Some(SongsOrder { page: page.clone(), q: self.songs_q.clone(), sort: self.songs_sort, rows: rows.clone() });
        rows
    }
}

/// The rows worth building of a list of `len` rows of `row` height whose first is `above` below the top of the page, when
/// the page is scrolled by `offset` (0 or less) and `seen` of it shows; with a margin either side.
pub(super) fn rows_near(len: usize, row: f32, above: f32, offset: f32, seen: f32) -> std::ops::Range<usize> {
    let top = (-offset - above).max(0.);
    let first = ((top / row) as usize).saturating_sub(20).min(len);
    first..(first + (seen / row) as usize + 45).min(len)
}

const TIME_W: f32 = 52.;
/// The height of a song's row in a table.
pub(super) const SONG_ROW: f32 = 58.;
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

pub(super) fn table_cols(avail: f32) -> Cols {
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

/// A row's place in its list: the number, which gives way to a play mark while the pointer is on the row (the web's
/// song lists). The row is the group "song" and a click anywhere on it plays.
fn index_cell(n: usize) -> Div {
    div()
        .relative()
        .w(px(34.))
        .h(px(34.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .text_color(white(0.6))
        .child(div().group_hover("song", |s| s.invisible()).child(format!("{}", n + 1)))
        .child(
            div()
                .debug_selector(move || format!("index-play-{n}"))
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .invisible()
                .group_hover("song", |s| s.visible())
                .child(icon("play", 14., tok(LABEL))),
        )
}

/// The star of a song row: filled in the accent colour once loved.
fn love_star(item: &Item, loved: bool, cx: &mut Context<App>) -> Stateful<Div> {
    let id = item.id.clone();
    div()
        .id(SharedString::from(format!("star-{}", item.id)))
        .cursor_pointer()
        .child(icon(
            if loved { "star_fill" } else { "star" },
            17.,
            if loved {
                crate::theme::accent().into()
            } else {
                white(0.6)
            },
        ))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.toggle_love(id.clone(), !loved, cx);
        }))
}

/// The header of the song table: Song Name, Time, Artist name, Album name, Genre, Year.
pub(super) fn table_head(c: Cols) -> Div {
    table_head_with(c, |_, cell| cell.into_any_element())
}

/// `table_head`, with each column's heading passed through `head` under its number in `SORT_COLS`.
pub(super) fn table_head_with(c: Cols, mut head: impl FnMut(u8, Div) -> AnyElement) -> Div {
    let title = cell_w(c.title).child(div().pl(px(44.)).child(crate::i18n::tr("Song Name")));
    let row = div()
        .h(px(52.))
        .w_full()
        .flex()
        .items_center()
        .px(px(ROW_INSET))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(white(0.6));
    let mut row = row.child(head(0, title)).child(head(5, cell_w(TIME_W).child(crate::i18n::tr("Time"))));
    for (col, name, w) in [
        (1, "Artist name", c.artist),
        (2, "Album name", c.album),
        (3, "Genre", c.genre),
        (4, "Year", c.year),
    ] {
        if w > 0. {
            row = row.child(head(col, cell_w(w).pr(px(8.)).child(crate::i18n::tr(name))));
        }
    }
    row.child(div().flex_1().min_w(px(ACTIONS_W)))
}

/// A song as a table row: cover and title, time, artist, album, genre, year, then download / star / dots.
/// `place`: its number in a playlist, drawn instead of its cover (the library's song list shows covers).
pub(super) fn table_row(
    loaded: &Loaded,
    item: &Item,
    shaded: bool,
    c: Cols,
    loved: bool,
    place: Option<usize>,
    cx: &mut Context<App>,
) -> Div {
    let thumb = div()
        .size(px(34.))
        .flex_none()
        .rounded(px(crate::theme::R_THUMB))
        .overflow_hidden()
        .bg(tok(FILL_ROW));
    let thumb = match (place, art(loaded, item, false)) {
        (Some(n), _) => index_cell(n),
        (None, Some(p)) => thumb.child(
            img(p)
                .size(px(34.))
                .rounded(px(crate::theme::R_THUMB))
                .object_fit(ObjectFit::Cover),
        ),
        (None, None) => thumb,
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
        .group("song")
        .h(px(SONG_ROW))
        .flex_none()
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
    // A file on this computer is already here, so it has no download mark; it cannot be favourited, and that one is dead.
    let (download, star) = if crate::local::path_of(&item.id).is_some() {
        (None, div().child(icon("star", 17., white(0.2))).into_any_element())
    } else {
        (
            Some(super::downloads::download_btn(item, 15., white(0.6), cx)),
            love_star(item, loved, cx).into_any_element(),
        )
    };
    row.child(
        div()
            .flex_1()
            .min_w(px(ACTIONS_W))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(14.))
            .children(download)
            .child(star),
    )
}

/// A numbered track row: number, title, time, then download / star / dots.
fn track_row(n: usize, item: &Item, loved: bool, cx: &mut Context<App>) -> Div {
    div()
        .group("song")
        .debug_selector(move || format!("track-{n}"))
        .h(px(62.))
        .w_full()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(white(0.06))
        .hover(|s| s.bg(surface(0xffffff08)))
        .child(index_cell(n))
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
                .child(love_star(item, loved, cx))
                .child(dots_btn(item, 16., cx)),
        )
}

/// One of the artist's top songs: cover, title, "album - year", time, then the three icons.
fn top_song(loaded: &Loaded, item: &Item, loved: bool, cx: &mut Context<App>) -> Div {
    let thumb = div()
        .size(px(36.))
        .flex_none()
        .rounded(px(crate::theme::R_THUMB))
        .overflow_hidden()
        .bg(tok(FILL_ROW));
    let thumb = match art(loaded, item, false) {
        Some(p) => thumb.child(
            img(p)
                .size(px(36.))
                .rounded(px(crate::theme::R_THUMB))
                .object_fit(ObjectFit::Cover),
        ),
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
        .child(love_star(item, loved, cx))
        .child(dots_btn(item, 14., cx))
}

/// Apple's Top Songs row on a video artist's page: cover, title, "album · year" and the menu, ruled off below.
fn album_song(loaded: &Loaded, item: &Item, cx: &mut Context<App>) -> Div {
    let from: Vec<String> = [item.album.clone(), item.year.clone()].into_iter().flatten().collect();
    let line = |t: String, c: gpui::Rgba| div().text_color(c).truncate().child(t);
    let thumb = div().size(px(40.)).flex_none().rounded(px(crate::theme::R_THUMB)).overflow_hidden().bg(tok(FILL_ROW));
    let thumb = thumb.children(art(loaded, item, false).map(|p| {
        img(p).size(px(40.)).rounded(px(crate::theme::R_THUMB)).object_fit(ObjectFit::Cover)
    }));
    div()
        .h(px(52.))
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(white(0.1))
        .child(thumb)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_size(px(12.))
                .line_height(px(16.))
                .child(line(item.name.clone(), tok(LABEL)))
                .child(line(if from.is_empty() { item.subtitle.clone().unwrap_or_default() } else { from.join(" · ") }, white(0.5))),
        )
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
        .bg(tok(FILL_ROW));
    if let Some(f) = frame {
        pic = pic.child(
            img(f)
                .w(px(w))
                .h(px(h))
                .rounded(px(R_GROUP))
                .object_fit(ObjectFit::Cover),
        );
    } else if let Some(p) = art(loaded, item, true) {
        pic = pic.child(
            img(p)
                .w(px(w))
                .h(px(h))
                .rounded(px(R_GROUP))
                .object_fit(ObjectFit::Cover),
        );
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
                .text_color(on_art(0.9))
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
                        .child(svg().path("icons/play.svg").size(px(14.)).text_color(on_art(0.95))),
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

impl App {
    /// The sign-in card a page that needs an account shows: Apple Music's own offer artwork as a card over the page, the whole of it opening sign-in.
    fn signin_card(&self, cx: &mut Context<Self>) -> AnyElement {
        static ART: [std::sync::OnceLock<Arc<gpui::Image>>; 2] = [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
        let light = crate::theme::light();
        let art = ART[usize::from(light)].get_or_init(|| {
            let bytes: &[u8] = if light {
                include_bytes!("../../assets/signin-card-light.jpg")
            } else {
                include_bytes!("../../assets/signin-card.jpg")
            };
            Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, bytes.to_vec()))
        });
        // The words and the arrow's disc are the artwork's opposite, as the logo is.
        let (words, mark) = if light { (rgb(0x1d1d1f), rgb(0xffffff)) } else { (rgb(0xffffff), rgb(0x111111)) };
        // The card fills the page, from under the top buttons to above the player bar, and the artwork covers it. In a
        // window taller than it is wide the height is held back, so that the logo is not cut.
        let w = (self.view_w - lead_w(self) - 36.).max(280.);
        let h = (self.view_h - 160.).min(w * 0.85).max(240.);
        // Sizes in the proportions of Apple's own card (Android's `unsubscribed_upsell` layout): headline 25 and both
        // lower lines 16, all white, so 28 over 18 here; its 32 of space above and below; the last line 7/10 wide.
        let line = |size: f32| div().w_full().text_center().px(px(28.)).text_size(px(size)).line_height(px(size * 1.24));
        let card = div()
            .id("f-signin-card")
            .debug_selector(|| "signin-card".into())
            .relative()
            .w(px(w))
            .h(px(h))
            .flex()
            .flex_col()
            .justify_between()
            .pt(px(36.))
            .pb(px(36.))
            .text_color(words)
            .cursor_pointer()
            .hover(|s| s.opacity(0.94))
            .on_click(cx.listener(|app, _, window, cx| app.open_signin(window, cx)))
            .child(img(art.clone()).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover).rounded(px(18.)))
            // Above the artwork.
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .font_family(font_display())
                    .font_weight(FontWeight::BOLD)
                    .child(line(28.).child(crate::i18n::tr("Explore 100 million songs.")))
                    .child(line(28.).child(crate::i18n::tr("All ad-free."))),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::i18n::tr("Sign In"))
                            .child(
                                div()
                                    .size(px(20.))
                                    .rounded_full()
                                    .bg(words)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(svg().path("icons/chevron-right.svg").size(px(12.)).text_color(mark)),
                            ),
                    )
                    .child(line(18.).max_w(px(w * 0.7)).child(crate::i18n::tr(
                        "Your library, playlists and recommendations appear here once you sign in.",
                    ))),
            );
        div().w_full().flex().justify_center().child(card).into_any_element()
    }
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
    let cols = (shelf_cols(avail) - usize::from(portrait)) as f32;
    ((avail - gap * (cols - 1.)) / cols).floor()
}

/// How many landscape or square items a shelf shows across `avail` px.
fn shelf_cols(avail: f32) -> usize {
    match (avail >= 1100., avail >= 800.) {
        (true, _) => 6,
        (_, true) => 5,
        _ => 4,
    }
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
    let pitch = item_w + gap;
    let per = ((viewport + gap) / pitch).floor().max(1.);
    let k = key.clone();
    let lead = lead_w(app);
    // The web's paging arrows: a tall, thin chevron on a small blurred pill that hangs over the edge of the content.
    let arrow = |id: &'static str, name: &'static str, forward: bool, key: String| {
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
            // The web's colours in each look; under the pointer only the blur is left.
            .bg(if crate::theme::light() {
                rgba(0xf6f6f67a)
            } else {
                rgba(0x28282880)
            })
            .backdrop_blur(px(40.))
            .backdrop_saturate(1.8)
            .shadow_md()
            .occlude()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0x00000000)))
            .child({
                // One glyph, pointing left; the right arrow turns it half way round.
                let glyph =
                    svg()
                        .path("icons/shelf-l.svg")
                        .w(px(8.5))
                        .h(px(30.5))
                        .text_color(if crate::theme::light() {
                            rgba(0x0000008f)
                        } else {
                            rgba(0xffffffa3)
                        });
                if name == "shelf-r" {
                    glyph.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::PI)))
                } else {
                    glyph
                }
            })
            .on_click(cx.listener(move |app, _, window, cx| {
                // A section at a time, in half a second, replaced by any newer click or swipe.
                let from = app.rows.get(&key).copied().unwrap_or(0.).clamp(-max, 0.);
                let base = app.row_to.as_ref().filter(|t| t.0 == key).map_or(from, |t| t.1);
                let to = section_target(base, forward, pitch, per, max);
                app.row_to = Some((key.clone(), to));
                app.row_swipe = None;
                app.row_gen += 1;
                let gen_ = app.row_gen;
                let key = key.clone();
                app.slide_row(key, (from, to), std::time::Instant::now(), gen_, window, cx);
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
                // The offset is in layout px, the event in the window's.
                let (mut dx, mut dy) = (f32::from(d.x) / scale(), f32::from(d.y) / scale());
                if e.modifiers.shift && dx == 0. {
                    (dx, dy) = (dy, 0.);
                }
                if app.swipe_row(&k, dx, dy, max, cx) {
                    app.coast_row(&k, max, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(inner.ml(px(lead + offset))),
    );
    if shown && offset < -0.5 {
        wrap = wrap.child(arrow("row-left", "shelf-l", false, key.clone()).left(px((lead - 25.).max(4.))));
    }
    if shown && offset > -max + 0.5 && max > 0. {
        wrap = wrap.child(arrow("row-right", "shelf-r", true, key.clone()).right(px(11.)));
    }
    wrap
}

/// The offset (0 or less) an arrow slides a row to from `from`: `per` cards on or back, landing on a card's edge even
/// after a swipe left the row between two, and never past either end.
fn section_target(from: f32, forward: bool, pitch: f32, per: f32, max: f32) -> f32 {
    let at = -from / pitch;
    // A pixel's grace, so a row already on an edge counts as on it.
    let slack = 1. / pitch;
    let card = if forward {
        (at + slack).floor() + per
    } else {
        (at - slack).ceil() - per
    };
    -(card * pitch).clamp(0., max)
}

#[cfg(test)]
mod section_tests {
    use super::section_target;

    #[test]
    fn an_arrow_moves_a_section_and_lands_on_a_card() {
        let go = |from, forward| section_target(from, forward, 100., 4., 950.);
        assert_eq!(go(0., true), -400.);
        assert_eq!(go(-400., true), -800.);
        assert_eq!(go(-800., true), -950., "the last section stops at the end");
        assert_eq!(go(-950., false), -600.);
        assert_eq!(go(-250., true), -600., "from between two cards");
        assert_eq!(go(-250., false), 0.);
        assert_eq!(go(0., false), 0.);
    }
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
                .text_color(ink(1.))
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
            let search = matches!(app.source, Source::Search(_) | Source::LibrarySearch(_));
            for (n, i) in s.items.iter().take(25).enumerate() {
                let mut row = song_row(loaded, n, i).debug_selector(move || format!("list-row-{n}"));
                // Search results are shaded like the library's song list.
                row = if search {
                    row.px(px(ROW_INSET))
                        .rounded(px(8.))
                        .bg(row_shade(n))
                        .hover(|s| s.bg(tok(FILL_HOVER)))
                } else {
                    row.hover(|s| s.bg(tok(FILL_ROW)))
                };
                col = col.child(play_on(menu_on(row, i, cx), i, index * 1000 + n, cx));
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
                            .text_color(ink(1.))
                            .child(crate::i18n::tr(&i.name))
                            .child(icon("chev", 14., white(0.5)))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(t) = target.clone() {
                                    app.open(t, cx);
                                } else if let Some(u) = &url {
                                    let _ = crate::links::open_web(u);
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
                                    let _ = crate::links::open_web(&url);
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
                        app.banner_shown = true;
                        let frame = app.banner.as_ref().and_then(|b| {
                            let k = app.win_scale * f32::from(crate::theme::px(1.));
                            if !app.away {
                                b.want(full * k, (full * 3. / 7.).round() * k);
                            }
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
            // The library's grids are whole, so their far tiles go without a picture: nothing is decoded for them.
            let whole = matches!(app.source, Source::Library(_));
            let row_h = if video { cw * 9. / 16. } else { cw } + 74.;
            let (offset, seen) = (f32::from(app.page_scroll.offset().y) / scale(), app.view_h);
            let blank = Loaded {
                page: std::sync::Arc::new(bad_apple_ampapi::pages::stack_page("blank", "", Vec::new())),
                art: Default::default(),
                loved: Default::default(),
            };
            for (n, i) in s.items.iter().take(if whole { usize::MAX } else { 100 }).enumerate() {
                let far = whole && !super::scroll::near((n / cols as usize) as f32 * row_h, row_h, offset, seen);
                let from = if far { &blank } else { loaded };
                let frame = live_of(app, i, false);
                let t = menu_on(tile_w(from, i, frame, cw, cx), i, cx);
                grid = grid.child(match opens(i) {
                    Some(target) => t
                        .id(("gtile", index * 1000 + n))
                        .debug_selector(move || format!("tile-{index}-{n}"))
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
                        .child(top_song(loaded, i, loaded.loved.contains(&i.id), cx))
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
                        .debug_selector(move || format!("tile-{index}-{n}"))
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
        self.side_row(id, glyph, label, active)
            .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
    }

    /// A sidebar row without what a click on it does.
    fn side_row(
        &self,
        id: impl Into<gpui::ElementId>,
        glyph: &'static str,
        label: impl Into<SharedString>,
        active: bool,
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
            .bg(if active { surface(0x7676801f) } else { rgba(0x00000000) })
            .hover(|s| s.bg(surface(0x76768024)))
            .child(div().w(px(22.)).flex().justify_center().child(icon(
                glyph,
                15.,
                // Plain beside an album, artist, playlist or station, whose artwork colours the page.
                if !matches!(
                    self.source,
                    Source::Album(_) | Source::LibraryAlbum(_) | Source::Artist(_) | Source::Playlist(..) | Source::Station(..)
                ) {
                    crate::theme::accent()
                } else if active {
                    tok(LABEL)
                } else {
                    white(0.6)
                },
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
                        .text_color(ink(1.)),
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
        list = self.smooth(list, "sidebar", self.scroller("sidebar"), cx);
        // Local Files is part of the library, and needs no account.
        list = list.child(Self::side_header("Library"));
        if self.signed_in {
            for (i, (kind, glyph, label)) in [
                ("recent", "recent", "Recently Added"),
                ("songs", "songs", "Songs"),
                ("artists", "artists", "Artists"),
                ("albums", "albums", "Albums"),
                ("music-videos", "videos", "Music Videos"),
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
        }
        list = list.child(self.side_item("f-local", "localfiles", "Local Files", *s == Source::Local, Source::Local, cx));
        if self.signed_in {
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
        // Signing out is in the account button's menu.
        let account = (!self.signed_in || self.web_only).then(|| {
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
                .bg(crate::theme::accent())
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .child(crate::i18n::tr("Sign In"))
                .on_click(cx.listener(|app, _, window, cx| app.open_signin(window, cx)))
        });
        let alpha = super::steppers::sidebar_alpha();
        let side = match (crate::theme::var("--adam-nav-bg"), self.page_shades()) {
            (Some(c), _) => c,
            (None, Some(s)) => Rgba { a: alpha, ..s.side },
            (None, None) => surface(0x30303000 | (alpha * 255.).round() as u32),
        };
        glass(18.)
            .shadow(lift())
            .bg(side)
            .when_some(crate::theme::var("--adam-nav-border"), |d, c| d.border_color(c))
            .backdrop_blur(px(super::steppers::glass_blur()))
            .backdrop_saturate(1.6)
            .occlude()
            .w(px(197.))
            .h_full()
            .child(list.children(account))
    }

    /// The bar's first buttons: show or hide the sidebar, and the mini player.
    fn sidebar_toggle(&self, cx: &mut Context<Self>) -> Div {
        let round = |id: &'static str| {
            glass(40.)
                .id(id)
                .block_mouse_except_scroll()
                .debug_selector(move || id.to_string())
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(surface(0x48484aaa)))
        };
        let toggle = round("fig-toggle")
            .child(icon("panel", 17., white(0.7)))
            .on_click(cx.listener(|app, _, window, cx| {
                // Below 900 px the sidebar starts hidden; the button flips whatever is showing now.
                let width = f32::from(window.viewport_size().width) / scale();
                let shown = side_shown(app.sidebar_open, app.sidebar_pinned, width);
                app.sidebar_pinned = !shown;
                app.sidebar_open = !shown || (f32::from(window.viewport_size().width) / scale()) < NARROW;
                cx.notify();
            }));
        let mini = round("fig-mini")
            .child(icon("mini", 17., white(0.7)))
            .on_click(cx.listener(|app, _, window, cx| app.toggle_mini(window, cx)));
        div().flex().flex_none().gap(px(8.)).child(toggle).child(mini)
    }

    /// The quick EQ switch beside back and forward: shown when asked for in Settings and an equalizer is set up.
    fn eq_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !crate::prefs::get_bool("showEqButton", false) || !crate::prefs::get_bool("eq_setup", false) {
            return None;
        }
        let on = crate::prefs::get_bool("eq", false);
        Some(
            div()
                .id("eq-quick-bar")
                .debug_selector(|| "eq-quick-bar".into())
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded_full()
                .block_mouse_except_scroll()
                .backdrop_blur(px(24.))
                .bg(if on { crate::theme::accent().into() } else { white(0.1) })
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("EQ")
                .on_click(cx.listener(move |app, _, _, cx| app.set_eq_on(!on, cx))),
        )
    }

    /// The back and forward pill. Each half is its button, out to the pill's rounded end, not just its arrow.
    fn nav_pill(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let half = || div().h_full().w(px(29.)).flex().items_center().justify_center();
        glass(40.)
            .block_mouse_except_scroll()
            .h(px(32.))
            .flex()
            .items_center()
            .child(
                half()
                    .id(id)
                    .debug_selector(move || id.into())
                    .rounded_l_full()
                    .cursor_pointer()
                    .child(icon(
                        "left",
                        13.,
                        if self.trail.is_empty() { white(0.25) } else { white(0.6) },
                    ))
                    .on_click(cx.listener(|app, _, _, cx| app.back(cx))),
            )
            .child(div().w(px(1.)).h(px(15.)).bg(white(0.2)))
            .child(half().child(icon("right", 13., white(0.25))))
    }

    fn top_bar(&self, _main_w: f32, cx: &mut Context<Self>) -> Div {
        let toggle = self.sidebar_toggle(cx);
        let nav = self.nav_pill("fig-back", cx);
        let bar = div()
            .relative()
            .h(px(62.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.))
            .gap(px(12.))
            .child(toggle)
            .child(nav)
            .children(self.eq_button(cx));
        bar
    }

    /// The Songs page's bar: back/forward and the title at the left, sort / view / search at the right.
    fn songs_top(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let songs = matches!(self.source, Source::Library("songs"))
            || (self.source == Source::Local && !super::local_files::cards_view());
        let title: SharedString = match &self.state {
            State::Ready(l) => crate::i18n::tr(&l.page.title).into(),
            // While loading, show the page's own name, not a generic one.
            _ => match &self.source {
                Source::Library(k) => crate::load::LIBRARY
                    .iter()
                    .find(|l| l.0 == *k)
                    .map_or("Library", |l| l.1),
                Source::Local => "Local Files",
                _ => "Library",
            }
            .pipe_tr(),
        };
        let nav = self.nav_pill("fsg-back", cx);
        // Local Files has so many buttons that a narrow page has no room for the title beside them.
        let width = f32::from(window.viewport_size().width) / scale();
        let side = side_shown(self.sidebar_open, self.sidebar_pinned, width);
        let titled = self.source != Source::Local || width - if side { 213. } else { 0. } >= LOCAL_TITLED;
        div()
            .h(px(62.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.))
            .gap(px(12.))
            .child(self.sidebar_toggle(cx))
            .child(nav)
            // The title on glass of its own: rows pass under it.
            .children(titled.then(|| {
                glass(40.)
                    .block_mouse_except_scroll()
                    .h(px(32.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tok(LABEL))
                    .child(title)
            }))
            .child(div().flex_1())
            .children((self.source == Source::Local).then(|| self.local_blur_switch(cx)))
            .children((self.source == Source::Local).then(|| self.local_switch(cx)))
            .children((self.source == Source::Local).then(|| {
                pill("local-open", crate::i18n::tr("Open Files")).on_click(cx.listener(|app, _, _, cx| app.choose_files(cx)))
            }))
            .children((songs || self.local_searching()).then(|| self.sort_button(cx)))
            .children((songs || self.source == Source::Local).then(|| self.songs_search(window, cx)))
            .child(div().w(px(TOGGLE_RIGHT - 14.)).flex_none())
    }

    /// The sort button of the Songs page; its menu is `sort_layer`.
    fn sort_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.sort_menu;
        glass(40.)
            .id("songs-sort")
            .block_mouse_except_scroll()
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .bg(if open { surface(0x5c5c60cc) } else { surface(0x30303099) })
            .child(icon("sort", 14., tok(LABEL)))
            .child(icon("chevdown", 11., white(0.6)))
            .on_click(cx.listener(|app, _, _, cx| {
                app.sort_menu = !app.sort_menu;
                cx.notify();
            }))
    }

    /// The filter box of the Songs, Local Files and artist pages: typing narrows what is listed to what matches.
    fn songs_search(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let focused = self.songs_focus.is_focused(window);
        let artist = matches!(self.source, Source::Artist(_));
        let q = if artist { &self.artist_q } else { &self.songs_q };
        let shown: SharedString = if q.is_empty() && artist {
            crate::i18n::tr("Search Artist").into()
        } else if q.is_empty() && self.source == Source::Local {
            crate::i18n::tr("Search").into()
        } else if q.is_empty() {
            "Search Songs".into()
        } else {
            q.clone().into()
        };
        glass(40.)
            .id("songs-search")
            .block_mouse_except_scroll()
            .debug_selector(|| "page-search".into())
            .track_focus(&self.songs_focus)
            .w(px(210.))
            .min_w(px(80.))
            .flex_shrink(1.)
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
                    .text_color(if q.is_empty() && !focused {
                        white(0.4)
                    } else {
                        tok(LABEL)
                    })
                    .truncate()
                    .child(if focused { self.typed(q).into_any_element() } else { shown.into_any_element() }),
            )
            .on_click(cx.listener(|app, _, window, cx| {
                window.focus(&app.songs_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|app, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                let q = if matches!(app.source, Source::Artist(_)) {
                    &mut app.artist_q
                } else {
                    &mut app.songs_q
                };
                match k.key.as_str() {
                    "backspace" => {
                        q.pop();
                    }
                    "escape" => q.clear(),
                    "v" if k.modifiers.control || k.modifiers.platform => {
                        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                            q.push_str(t.lines().next().unwrap_or(""));
                        }
                    }
                    _ if !k.modifiers.control && !k.modifiers.platform => {
                        if let Some(c) = &k.key_char {
                            q.push_str(c);
                        }
                    }
                    _ => {}
                }
                // Search results are a list of their own, read from its start.
                if app.source == Source::Local {
                    app.page_to_top();
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The sort menu: the column to sort by (check mark on the current one), then the direction.
    fn sort_layer(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.sort_menu || !matches!(self.source, Source::Library("songs") | Source::Local) {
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
            .shadow(lift())
            .text_size(px(13.))
            .text_color(tok(LABEL))
            .occlude();
        for (n, name) in SORT_COLS.iter().enumerate() {
            list = list.child(
                item(("sort-col", n), crate::i18n::tr(name), col as usize == n).on_click(cx.listener(
                    move |app, _, _, cx| {
                        app.sort_menu = false;
                        app.set_songs_sort((n as u8, app.songs_sort.1), cx);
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
                        app.sort_menu = false;
                        app.set_songs_sort((app.songs_sort.0, n == 0), cx);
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
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener({
                            let item = item.clone();
                            // The list would cover the menu: it goes.
                            move |app, e: &gpui::MouseDownEvent, _, cx| {
                                app.drop_hints();
                                app.menu = Some((e.position, item.clone()));
                                app.menu_bar = false;
                                app.menu_sub = false;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                    )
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
                    .bg(surface(0x28282899))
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
        let shown: SharedString = if self.query.is_empty() {
            crate::i18n::tr("Search...").into()
        } else {
            self.query.clone().into()
        };
        let (pill_w, centred, show_toggle) = search_top_layout(self, window);
        let pill = glass(40.)
            .block_mouse_except_scroll()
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
                    .child(if focused { self.typed(&self.query).into_any_element() } else { shown.into_any_element() }),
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
                    "enter" => match app.hint_sel.filter(|_| shown) {
                        Some(i) => app.pick_hint(i, cx),
                        None => app.submit(cx),
                    },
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
        let nav = self.nav_pill("fs-back", cx).block_mouse_except_scroll();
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
                .children(toggle.map(|t| div().absolute().right(px(TOGGLE_RIGHT)).top(px(12.)).child(t)));
        }
        // Not enough room to centre it: the pill follows the arrows, the toggle follows the pill, and the pill
        // gives up width before anything overlaps.
        div()
            .h(px(62.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(16.))
            .pl(px(14.))
            .pr(px(if show_toggle { TOGGLE_RIGHT } else { 14. }))
            .child(nav)
            .child(pill)
            // At the right, beside the buttons, however much room the pill leaves.
            .children(toggle.map(|t| div().ml_auto().child(t)))
    }

    /// The glass player pill at the bottom: cover, title, progress, transport, extras.
    fn glass_player(&self, main_w: f32, cx: &mut Context<Self>) -> Div {
        let btn = |name: &'static str, size: f32| icon(name, size, tok(LABEL));
        let playing = self.now.as_ref().is_some_and(|n| n.playing);
        let accent: Rgba = crate::theme::accent();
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
                    .debug_selector(|| "transport-play".into())
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(0xffffff))
                    .shadow_sm()
                    .cursor_pointer()
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_play(cx)))
                    .child(icon(if playing { "pause" } else { "play" }, 16., rgb(0x1d1d1f))),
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
            .rounded(px(crate::theme::R_THUMB))
            .overflow_hidden()
            .bg(tok(FILL_HOVER));
        let cover = match thumb {
            Some(p) => cover.child(
                img(p)
                    .size(px(24.))
                    .rounded(px(crate::theme::R_THUMB))
                    .object_fit(ObjectFit::Cover),
            ),
            None => cover,
        };
        let cover = cover
            .id("bar-cover")
            .debug_selector(|| "bar-cover".into())
            // Under the pointer the cover offers Now Playing, as on the web: a veil and two arrows outwards.
            .relative()
            .group("bar-cover")
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::R_THUMB))
                    .bg(rgba(0x3333334d))
                    .opacity(0.)
                    .group_hover("bar-cover", |s| s.opacity(1.))
                    .child(icon("expand", 11., rgb(0xffffff))),
            )
            .cursor_pointer()
            .on_click(cx.listener(|app, _, _, cx| app.open_now_playing(cx)));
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
                        let badge = self.quality.as_ref().and_then(badge_of).map(|(mark, heading, detail)| {
                            let tip = self.quality_hover.then(|| {
                                div()
                                    .absolute()
                                    .bottom(px(20.))
                                    .right(px(-8.))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .rounded(px(10.))
                                    .bg(tok(MENU_GLASS))
                                    .backdrop_blur(px(24.))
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
                                    .child(div().text_size(px(12.)).text_color(white(0.55)).child(crate::i18n::tr(&detail)))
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
                                        .path(format!("icons/{mark}.svg"))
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
            .is_some_and(|id| self.is_loved_id(id));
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
                        cx.listener(|app, e: &gpui::MouseDownEvent, _, cx| app.open_playing_menu(e.position, cx)),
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
                            let now = !app.is_loved_id(&id);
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
            .child({
                let me = cx.entity();
                let speaker = cx.entity();
                let frac = if muted { 0. } else { self.volume as f32 / 100. };
                let popover = div()
                    .absolute()
                    .bottom(px(30.))
                    .left(px(-9.))
                    .w(px(36.))
                    .h(px(150.))
                    .py(px(12.))
                    .rounded(px(18.))
                    .bg(tok(MENU_GLASS))
                    .backdrop_blur(px(24.))
                    .border_1()
                    .border_color(white(0.12))
                    .flex()
                    .flex_col()
                    .items_center()
                    .occlude()
                    .debug_selector(|| "bar-volume-popover".into())
                    // A click anywhere else puts it away and changes nothing; the speaker has its own say.
                    .on_mouse_down_out(cx.listener(|app, e: &gpui::MouseDownEvent, _, cx| {
                        if !app.vol_button.contains(&e.position) {
                            app.vol_open = false;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .id("bar-volume-slider")
                            .w(px(24.))
                            .flex_1()
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .relative()
                            .child(
                                div()
                                    .w(px(8.))
                                    .h_full()
                                    .rounded_full()
                                    .bg(white(0.2))
                                    .flex()
                                    .flex_col()
                                    .justify_end()
                                    // White in both looks: on the pale glass the darker track sets it off.
                                    .child(div().w_full().h(relative(frac)).rounded_full().bg(rgba(0xffffffeb))),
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
                            .debug_selector(|| "bar-volume".into())
                            .relative()
                            .cursor_pointer()
                            .child(icon(
                                if muted { "volume_off" } else { "volume" },
                                15.,
                                if muted { white(0.4) } else { white(0.6) },
                            ))
                            .child(
                                gpui::canvas(
                                    move |b, _, cx| {
                                        speaker.update(cx, |app, _| app.vol_button = b);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            )
                            // The first click opens the slider; with it open, the speaker mutes and unmutes.
                            .on_click(cx.listener(|app, _, _, cx| {
                                if app.vol_open {
                                    app.toggle_mute(cx);
                                } else {
                                    app.vol_open = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .children(self.vol_open.then_some(popover))
            })
            // A song from disk can be played faster or slower; each press takes the next speed.
            .children(
                self.now
                    .as_ref()
                    .filter(|n| crate::local::path_of(&n.id).is_some())
                    .map(|_| {
                        div()
                            .id("bar-speed")
                            .debug_selector(|| "bar-speed".into())
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(if crate::engine::local_speed() == 100 {
                                white(0.6)
                            } else {
                                accent
                            })
                            .child(super::mv_local::speed_label(crate::engine::local_speed()))
                            .on_click(cx.listener(|app, _, _, cx| app.next_speed(cx)))
                    }),
            )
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
                    .bg(surface(0x30303073))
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

    /// The Mac habits: Esc dismisses the topmost menu or sheet, and the comma with the command key opens Settings.
    fn shell_key(app: &mut Self, ev: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if app.notice.is_some() {
            app.notice_key(ev, cx);
        } else if app.settings_keys(ev, window, cx) {
            cx.stop_propagation();
        } else if k.key == "escape" && app.confirm_sign_out {
            app.confirm_sign_out = false;
            cx.notify();
        } else if k.key == "escape" && app.signin.is_none() && app.mv.is_some() && !app.video_in_window() {
            app.pop_in_mv(cx);
        } else if k.key == "escape" && app.signin.is_none() && app.video_in_window() {
            // Out of full screen first, then out of the video.
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            } else {
                app.close_mv(cx);
            }
        } else if k.key == "escape"
            && app.signin.is_none()
            && app.np.open
            && app.menu.is_none()
            && app.settings.is_none()
        {
            app.np.open = false;
            cx.notify();
        } else if k.key == "escape" && app.signin.is_none() {
            if app.settings.take().is_some()
                || std::mem::take(&mut app.acct_menu)
                || std::mem::take(&mut app.dl.open)
                || app.menu.take().is_some()
            {
                app.menu_sub = false;
                cx.notify();
            }
        } else if (k.modifiers.control || k.modifiers.platform) && matches!(k.key.as_str(), "=" | "+" | "-" | "0") {
            let v = match k.key.as_str() {
                "0" => 1.0,
                "-" => step_scale(false),
                _ => step_scale(true),
            };
            save_scale(v);
            app.show_toast(crate::i18n::tr("Interface scale {}%").replacen("{}", &(scale() * 100.).round().to_string(), 1), cx);
        } else if window.focused(cx).as_ref() == Some(&app.shell) && app.hotkey(ev, window, cx) {
            cx.stop_propagation();
        } else if k.key == "," && (k.modifiers.control || k.modifiers.platform) && app.signin.is_none() {
            app.settings = Some(app.settings.unwrap_or(0));
            app.refresh_settings(cx);
            cx.notify();
        }
    }

    /// Whether the video is shown in this window (not popped out).
    pub(super) fn video_in_window(&self) -> bool {
        self.mv.as_ref().is_some_and(|m| !m.popped)
    }

    /// Whether a video has the whole window, with nothing of the app over or beside it.
    pub(super) fn video_covers(&self) -> bool {
        self.mv.is_some() && self.settings.is_none() && self.signin.is_none()
    }

    /// The window while a video covers it. The page, sidebar and player bar under it are not built: they would be laid
    /// out and painted again for every picture of the video, which made it stutter.
    fn render_video(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // Recorded as a draw with no cards on screen, so their players stop.
        crate::banner::drew();
        let mut root = div()
            .size_full()
            .relative()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .font_family(super::font())
            .text_size(px(13.))
            .text_color(ink(1.))
            .track_focus(&self.shell)
            .on_key_down(cx.listener(Self::shell_key))
            .children(self.mv_layer(window, cx))
            .children(self.notice_layer(cx).map(|l| gpui::deferred(l).with_priority(9)));
        // The video is in its own window: black here, and a click brings it back.
        if !self.video_in_window() {
            root = root.child(
                div()
                    .id("mv-away")
                    .debug_selector(|| "mv-away".into())
                    .size_full()
                    .bg(gpui::rgb(0x000000))
                    .on_click(cx.listener(|app, _, _, cx| app.pop_in_mv(cx))),
            );
        }
        root = root.child(gpui::deferred(super::caption::strip()).with_priority(7));
        root.children(self.toast.clone().map(|t| toast_pill(t, 16.)))
    }

    /// Whether the Now Playing view is all there is to see: it is opaque and covers the window, so nothing under it needs
    /// building. A sheet or popover over it brings the whole window back.
    fn np_covers(&self) -> bool {
        self.np.open
            && self.now.is_some()
            && !self.video_in_window()
            && self.mv.is_none()
            && self.settings.is_none()
            && self.signin.is_none()
            && self.consent.is_none()
            && !self.acct_menu
            && !self.dl.open
            && !self.sort_menu
    }

    fn render_now_playing_alone(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // Recorded as a draw with no cards on screen, so their players stop.
        crate::banner::drew();
        // The page was up before: it does not fade in afresh when this closes.
        self.faded = Some(self.generation);
        if !crate::prefs::get_bool("reduce_motion", false)
            || self.lyric_moving
            || self.now.as_ref().is_some_and(|n| n.playing)
        {
            // The background drifts, playing or paused, and the lyrics are lit syllable by syllable.
            window.request_animation_frame();
        }
        let mut root = div()
            .size_full()
            .relative()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .font_family(super::font())
            .text_size(px(13.))
            .text_color(ink(1.))
            .track_focus(&self.shell)
            .on_key_down(cx.listener(Self::shell_key))
            .child(gpui::deferred(self.now_playing_layer(window, cx)).with_priority(4));
        self.menu_rating(cx);
        if let Some(m) = self.menu_layer(cx) {
            root = root.child(gpui::deferred(m).with_priority(5));
        }
        root = root.child(gpui::deferred(super::caption::strip()).with_priority(7));
        root = root.children(self.notice_layer(cx).map(|l| gpui::deferred(l).with_priority(9)));
        root = root.child(super::update_ui::input_watch());
        root = root.children(self.update_banner(cx).map(|b| gpui::deferred(b).with_priority(8)));
        root.children(self.toast.clone().map(|t| toast_pill(t, BAR_RESERVE)))
    }

    pub(super) fn render_figma(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.np_covers() {
            return self.render_now_playing_alone(window, cx);
        }
        let fade = Duration::from_millis(if self.faded == Some(self.generation) { 1 } else { 260 });
        self.win_scale = window.scale_factor();
        // The page's insets and shelf widths are worked out from this while it is built, so it is this frame's size.
        self.view_w = f32::from(window.viewport_size().width) / scale();
        self.view_h = f32::from(window.viewport_size().height) / scale();
        if self.video_covers() {
            return self.render_video(window, cx);
        }
        crate::banner::drew();
        let banner_was_shown = std::mem::take(&mut self.banner_shown);
        self.drop_old_frames(window);
        let page = div()
            .id("fig-page")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .pb(px(90.));
        let page = self.smooth(page, "page", self.page_scroll.clone(), cx);
        // The page itself spans the window, so a shelf can run to its edges; the rest of the content is inset.
        let mut pg = div().w_full().flex().flex_col().pl(px(lead_w(self))).pr(px(36.));
        match &self.state {
            State::Loading => pg = pg.child(self.skeleton()),
            // A page that needs an account says how to get one, not where a session was looked for.
            State::Failed(_) if !self.signed_in && self.source.needs_user() => pg = pg.child(self.signin_card(cx)),
            State::Failed(e) => pg = pg.child(div().pt(px(24.)).text_color(crate::theme::accent()).child(e.clone())),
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
                        Animation::new(fade),
                        |el, v| el.opacity(v),
                    ));
                    return self.finish_figma(page, pg, window, cx);
                }
                if matches!(
                    self.source,
                    Source::Album(_) | Source::LibraryAlbum(_) | Source::Artist(_) | Source::Playlist(..) | Source::Station(..)
                ) {
                    let body = if matches!(
                        self.source,
                        Source::Album(_) | Source::LibraryAlbum(_) | Source::Playlist(..) | Source::Station(..)
                    ) {
                        self.album_body(
                            &l,
                            cx,
                            matches!(self.source, Source::Playlist(..) | Source::Station(..)),
                        )
                    } else {
                        self.artist_body(&l, window, cx)
                    };
                    pg = pg.child(body.with_animation(
                        ("fig-fade", self.generation),
                        Animation::new(fade),
                        |el, v| el.opacity(v),
                    ));
                    return self.finish_figma(page, pg, window, cx);
                }
                if self.source == Source::Local {
                    let body = self.local_body(&l, window, cx);
                    pg = pg.child(body.with_animation(
                        ("fig-fade", self.generation),
                        Animation::new(fade),
                        |el, v| el.opacity(v),
                    ));
                    return self.finish_figma(page, pg, window, cx);
                }
                if matches!(self.source, Source::Library("songs")) {
                    let side = side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
                    let cols = table_cols(self.view_w - if side { 213. } else { 0. } - 72.);
                    let mut list = div().flex().flex_col().w_full().child(table_head(cols));
                    if let Some(t) = l.page.sections.first() {
                        let rows = self.songs_order(&l.page);
                        // Only the rows near the window are built; the others are gaps of the same height.
                        let offset = f32::from(self.page_scroll.offset().y) / scale();
                        let seen = f32::from(window.viewport_size().height) / scale();
                        let std::ops::Range { start: first, end } = rows_near(rows.len(), SONG_ROW, 150., offset, seen);
                        let gap = |n: usize| div().w_full().flex_none().h(px(n as f32 * SONG_ROW));
                        list = list.child(gap(first));
                        for (n, i) in rows.iter().enumerate().take(end).skip(first).map(|(n, at)| (n, &t.items[*at as usize])) {
                            let loved = self.loved.get(&i.id).copied().unwrap_or_else(|| l.loved.contains(&i.id));
                            let row = table_row(&l, i, n % 2 == 0, cols, loved, None, cx)
                                .debug_selector(move || format!("song-{n}"));
                            list = list.child(play_on(menu_on(row, i, cx), i, n, cx));
                        }
                        list = list.child(gap(rows.len() - end));
                    }
                    pg = pg.child(list.with_animation(
                        ("fig-fade", self.generation),
                        Animation::new(fade),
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
                            .text_color(ink(1.))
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
                    let tabbed =
                        matches!(self.source, Source::Search(_)) && crate::prefs::get_bool("search_tabs", false);
                    if tabbed && !l.page.sections.is_empty() {
                        content = content.child(search_tabs(self, &l, cx));
                    } else {
                        for (i, s) in l.page.sections.iter().enumerate() {
                            content =
                                content.child(self.section_or_gap(i, window, cx, |app, cx| shelf(app, &l, i, s, cx)));
                        }
                    }
                }
                pg = pg.child(content.with_animation(
                    ("fig-fade", self.generation),
                    Animation::new(fade),
                    |el, v| el.opacity(v),
                ));
            }
        }
        // Scrolled away: the banner stops decoding until it is built again.
        if banner_was_shown
            && !self.banner_shown
            && let Some(b) = &self.banner
        {
            b.pause();
        }
        self.finish_figma(page, pg, window, cx)
    }

    fn finish_figma(&mut self, page: Stateful<Div>, pg: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let searching = matches!(
            self.source,
            Source::Landing | Source::Search(_) | Source::LibrarySearch(_)
        );
        // The bar floats over every page, which scrolls up behind its glass: no band of its own. The page starts below it,
        // except where an artist's header picture starts at the very top.
        let artist = matches!(self.source, Source::Artist(_));
        let below = if searching { 84. } else if artist && matches!(self.state, State::Ready(_)) { 0. } else if artist { 84. } else { 62. };
        let page = page
            .debug_selector(|| "fig-page".into())
            .pt(px(below))
            .child(pg);
        let width = f32::from(window.viewport_size().width) / scale();
        let panel_w = 0.; // the side panel floats over the page instead of making room
        if self.bar_hover && self.now.as_ref().is_some_and(|n| n.playing) {
            window.request_animation_frame();
        }
        let full = self.np.open && !self.video_in_window() && self.now.is_some();
        if full && !crate::prefs::get_bool("reduce_motion", false) {
            // The background drifts, playing or paused.
            window.request_animation_frame();
        }
        if (full || self.panel == 2) && (self.lyric_moving || self.now.as_ref().is_some_and(|n| n.playing)) {
            // The lyrics are lit syllable by syllable, so they redraw every frame while the song plays.
            window.request_animation_frame();
        }
        // The video player takes the whole window, so the sidebar steps out of its way.
        let show_side = side_shown(self.sidebar_open, self.sidebar_pinned, width) && !self.video_in_window();
        let main_w = width - panel_w - if show_side { 213. } else { 0. };
        let top = if searching {
            self.search_top(window, cx)
        } else if matches!(self.source, Source::Library(_) | Source::Local) {
            self.songs_top(window, cx)
        } else {
            self.top_bar(main_w, cx)
        };
        let side_w = if show_side { 213. } else { 0. };
        let top = div()
            .w_full()
            .flex_none()
            .pl(px(side_w))
            .pr(px(52.))
            .child(super::caption::band())
            .child(top);
        let initial = self
            .account
            .chars()
            .next()
            .map_or_else(|| "A".to_owned(), |c| c.to_uppercase().to_string());
        // The same floating glass as the buttons at the other end of the bar.
        let circle = glass(40.)
            .id("acct")
            .debug_selector(|| "acct".into())
            .block_mouse_except_scroll()
            .absolute()
            .top(px(15.))
            .right(px(14.))
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tok(LABEL))
            .cursor_pointer()
            .hover(|s| s.bg(surface(0x48484aaa)))
            // "A" until there is a name: signed out, the account is called "Account".
            .child(initial)
            .on_click(cx.listener(|app, _, _, cx| {
                app.acct_menu = !app.acct_menu;
                cx.notify();
            }));
        let main = div().relative().flex_1().min_w_0().h_full().flex().flex_col();
        // The bar is painted after the page when it floats, so its glass blurs what is under it.
        let body = div().flex_1().min_h_0().child(page);
        let main = main
            .child(body)
            .child(top.absolute().top_0().left_0())
            .child(circle)
            .child(self.downloads_button(cx));
        crate::theme::set_light(match crate::prefs::get_str("appearance").as_deref() {
            Some("light") => true,
            Some("system") => matches!(
                window.appearance(),
                gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
            ),
            _ => false,
        });
        let shades = self.page_shades();
        let mut root = div()
            .flex()
            .flex_row()
            .size_full()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .relative()
            .font_family(super::font())
            .text_size(px(13.))
            .text_color(ink(1.));
        // Where nothing blurs behind the window the blurred wallpaper stands in, and without one the ground is solid.
        // With the blur turned off the ground is solid and nothing stands in behind it.
        let on = crate::theme::window_blur();
        let blurs = crate::wallpaper::behind_window(window);
        let wallpaper = if blurs || !on {
            None
        } else {
            crate::wallpaper::blurred()
        };
        let ground = match shades {
            // Pale glass as sheer as the dark one greys the artwork's colour out over a dark desktop.
            Some(s) => crate::theme::sheer(s.page, if crate::theme::light() { 0.92 } else { 0.7 }),
            None => crate::theme::var("--adam-fallback-bg")
                .map_or_else(crate::theme::ground_glass, |c| crate::theme::sheer(c, 0.7)),
        };
        let ground = crate::theme::grounded(ground);
        let ground = if artist { self.artist_ground() } else { ground };
        if let Some(path) = &wallpaper {
            root = root.child(
                img(path.clone())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        }
        let solid = on && !blurs && wallpaper.is_none() && !cfg!(test);
        root = root.child(
            div()
                .debug_selector(|| "ground".into())
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(if solid { Rgba { a: 0.97, ..ground } } else { ground }),
        );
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
            // The full view covers the panel, and the two share the lyrics' scroll position.
            .children((self.panel > 0 && !full).then(|| self.side_panel(cx)))
            // After the panel, so that the player bar lies over it and is never hidden; menus and sheets come later still.
            .child(self.glass_player(main_w, cx).pl(px(side_w)))
            .on_key_down(cx.listener(Self::shell_key));
        let root = if full {
            root.child(gpui::deferred(self.now_playing_layer(window, cx)).with_priority(4))
        } else {
            root
        };
        self.menu_rating(cx);
        let root = match self.menu_layer(cx) {
            // Over the full view, which is itself lifted above the page.
            Some(m) if full => root.child(gpui::deferred(m).with_priority(5)),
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
        // A control that went away takes the keyboard with it: the sheet takes it back.
        if self.settings.is_some()
            && self.wheel.is_none()
            && window.focused(cx).is_some()
            && !self.shell.contains_focused(window, cx)
        {
            window.focus(&self.focus, cx);
        }
        let root = match self.settings_layer(cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        };
        // Over the Settings sheet and whatever else asked for it.
        let root = match self.sign_out_dialog(cx) {
            Some(d) => root.child(gpui::deferred(d).with_priority(9)),
            None => root,
        };
        // Above everything, so the window can always be moved and closed.
        let root = root.child(gpui::deferred(super::caption::strip()).with_priority(7));
        // The open Settings dropdown floats above the sheet.
        let root = match self.drop_layer(cx) {
            Some(l) => root.child(gpui::deferred(l).with_priority(6)),
            None => root,
        };
        let root = root.child(super::update_ui::input_watch());
        let root = match self.update_banner(cx) {
            Some(b) => root.child(gpui::deferred(b).with_priority(8)),
            None => root,
        };
        // The update time's wheel floats above the Settings sheet.
        let root = match self.wheel_layer(window, cx) {
            Some(l) => root.child(gpui::deferred(l).with_priority(10)),
            None => root,
        };
        // Clear of the player bar.
        let root = root.children(self.toast.clone().map(|t| toast_pill(t, BAR_RESERVE)));
        let root = match self.mv_layer(window, cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        };
        let root = match self.signin_layer(cx) {
            // Above the sidebar, which is deferred too (priority 1): a sheet covers the whole window.
            Some(l) => root.child(gpui::deferred(l).with_priority(5)),
            None => root,
        };
        if !crate::telemetry::has_display() {
            if let Some(d) = cx.primary_display() {
                let size = d.bounds().size;
                crate::telemetry::set_display(cx.displays().len(), size.width.into(), size.height.into(), window.scale_factor());
            }
        }
        let root = root.children(self.notice_layer(cx).map(|l| gpui::deferred(l).with_priority(9)));
        match self.consent_layer(cx) {
            Some(l) => root.child(gpui::deferred(l).with_priority(8)),
            None => root,
        }
    }
}

/// A short notice in the bottom right corner, `bottom` above the window's edge.
fn toast_pill(text: impl IntoElement, bottom: f32) -> Div {
    div().absolute().bottom(px(bottom)).right(px(16.)).w_full().flex().justify_end().child(
        div()
            .debug_selector(|| "toast".into())
            // A long notice (Apple's words, a file error) wraps inside the window instead of running past it.
            .min_w_0()
            .max_w(px(360.))
            .px(px(14.))
            .py(px(8.))
            // Half of one line's height: a pill for one line, a rounded card for more.
            .rounded(px(18.))
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(24.))
            .backdrop_saturate(1.6)
            .border_1()
            .border_color(tok(SEPARATOR))
            .shadow(lift())
            .text_size(px(13.))
            .text_color(tok(LABEL))
            .child(text),
    )
}

/// A click on a song row plays it.
fn play_on(el: Div, item: &Item, n: usize, cx: &mut Context<App>) -> Stateful<Div> {
    let item = item.clone();
    let pointed = item.clone();
    el.id(("song-row", n))
        .cursor_pointer()
        .on_hover(cx.listener(move |app, on: &bool, _, cx| app.hover_song(&pointed, *on, cx)))
        .on_click(cx.listener(move |app, _, _, cx| app.play_item(&item, cx)))
}

/// Right-click opens the context menu for `item` at the pointer.
pub(super) fn menu_on<T: InteractiveElement>(el: T, item: &Item, cx: &mut Context<App>) -> T {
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
    /// The account circle's popover: who is signed in, and Sign In / Sign Out.
    /// "Sign out?", over a dimmed window: nothing behind it takes a click until it is answered.
    fn sign_out_dialog(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.confirm_sign_out {
            return None;
        }
        self.stops.clear(Layer::Dialog);
        let button = |id: &'static str, label: &str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(30.))
                .px(px(16.))
                .flex()
                .items_center()
                .rounded(px(R_CONTROL))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .child(crate::i18n::tr(label))
        };
        let card = glass(18.)
            .shadow(lift())
            // Sheer enough for the blur behind it to show.
            .bg(surface(0x2c2c2e99))
            .backdrop_blur(px(40.))
            .w(px(340.))
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(tok(LABEL))
                    .child(crate::i18n::tr("Sign out?")),
            )
            .child(div().text_size(px(13.)).text_color(white(0.6)).child(crate::i18n::tr(
                "Your library and lossless playback will be unavailable until you sign in again.",
            )))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(6.))
                    .child(self.stop_in(Layer::Dialog, "signout-cancel", button("signout-cancel", "Cancel").bg(white(0.12)).text_color(tok(LABEL)).on_click(
                        cx.listener(|app, _, _, cx| {
                            app.confirm_sign_out = false;
                            cx.notify();
                        }),
                    ), vec![], cx))
                    .child(self.stop_in(Layer::Dialog, "signout-ok", button("signout-ok", "Sign Out").bg(crate::theme::accent()).text_color(rgb(0xffffff)).on_click(
                        cx.listener(|app, _, _, cx| {
                            app.confirm_sign_out = false;
                            app.sign_out(cx);
                            cx.notify();
                        }),
                    ), vec![], cx)),
            );
        Some(
            div()
                .id("signout-scrim")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000059))
                // The whole window goes out of focus behind the question.
                .backdrop_blur(px(18.))
                .child(card),
        )
    }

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
            .shadow(lift())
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
                        app.ask_sign_out(cx);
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
            .shadow(lift())
            .text_size(px(13.))
            .text_color(tok(LABEL));
        m = self.smooth(m, "playlist-menu", self.scroller("playlist-menu"), cx);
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
                .hover(|s| s.bg(tok(MENU_HOVER)).backdrop_blur(px(12.)).text_color(tok(LABEL)))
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
            .shadow(lift())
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
                .hover(|s| s.bg(tok(MENU_HOVER)).backdrop_blur(px(12.)).text_color(tok(LABEL)))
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
        if crate::local::path_of(&item.id).is_some() {
            for (n, entry) in super::local_files::local_menu(&item).into_iter().enumerate() {
                let Some((label, glyph, act)) = entry else {
                    list = list.child(rule());
                    continue;
                };
                let it = item.clone();
                list = list.child(row(label, Some(glyph), 30 + n).on_click(cx.listener(move |app, _, _, cx| {
                    app.menu = None;
                    app.local_act(&it, act, cx);
                })));
            }
        } else {
            // An artist or a station has no songs to queue or download; a station can still be played.
            let playable = ["song", "album", "playlist", "music-video"]
                .iter()
                .any(|k| item.kind.contains(k))
                || item.kind == "uploaded-videos";
            let play = !self.menu_bar && (playable || item.kind == "stations");
            if play {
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
            if play {
                list = list.child(rule());
            }
            // An entry other than "Add to Playlist" shuts its submenu.
            let plain = |label: &'static str, glyph: Option<&'static str>, n: usize, cx: &mut Context<Self>| {
                row(label, glyph, n).on_hover(cx.listener(|app, on: &bool, _, cx| {
                    if *on && app.menu_sub {
                        app.menu_sub = false;
                        cx.notify();
                    }
                }))
            };
            if super::library_actions::delete_target(&item).is_some() {
                // Asked twice: it cannot be taken back.
                let armed = self.delete_armed == Some(at);
                let it = item.clone();
                list = list.child(
                    plain(
                        if armed {
                            "Click again to delete"
                        } else {
                            "Delete from Library"
                        },
                        Some("trash"),
                        11,
                        cx,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if armed {
                            app.menu = None;
                            app.delete_armed = None;
                            app.delete_from_library(&it, cx);
                        } else {
                            app.delete_armed = Some(at);
                        }
                        cx.notify();
                    })),
                );
                list = list.child(rule());
            }
            let addable = ["song", "album", "music-video"].iter().any(|k| item.kind.contains(k));
            if addable && ADD_TO_PLAYLIST {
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
            let queue_rows = [("Play Next", "nextq", 13, true), ("Play Last", "lastq", 14, false)];
            for (label, glyph, n, next) in queue_rows.into_iter().filter(|_| playable) {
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
            if let Some((label, glyph)) = go_to_row(&item).filter(|_| self.menu_bar) {
                let it = item.clone();
                list = list.child(
                    row(label, Some(glyph), 19)
                        .on_hover(cx.listener(|app, on: &bool, _, cx| {
                            if *on && app.menu_sub {
                                app.menu_sub = false;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.menu = None;
                            app.go_to(&it, cx);
                        })),
                );
            }
            list = list.child(rule());
            if let Some((_, id)) = super::library_actions::rating_target(&item) {
                use super::library_actions::Mark;
                // As on the web: a favourite is not offered Suggest Less, nor the other way round.
                let loved = self.is_loved(&item);
                let less = self.disliked.contains(&id);
                let entries = [
                    (!less).then(|| {
                        let (label, mark) = if loved {
                            ("Unfavourite", Mark::Unfavourite)
                        } else {
                            ("Favourite", Mark::Favourite)
                        };
                        (label, "favourite", 15, mark)
                    }),
                    (!loved).then(|| {
                        let (label, mark) = if less {
                            ("Undo Suggest Less", Mark::UndoLess)
                        } else {
                            ("Suggest Less", Mark::Less)
                        };
                        (label, "thumbdown", 16, mark)
                    }),
                ];
                for (label, glyph, n, mark) in entries.into_iter().flatten() {
                    let it = item.clone();
                    list = list.child(
                        plain(label, Some(glyph), n, cx).on_click(cx.listener(move |app, _, _, cx| {
                            app.menu = None;
                            app.mark(&it, mark, cx);
                        })),
                    );
                }
            }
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
            if playable {
                let dl_item = item.clone();
                list = list.child(
                    row("Download", Some("download"), 17).on_click(cx.listener(move |app, _, _, cx| {
                        app.menu = None;
                        app.download_item(&dl_item, cx);
                        cx.notify();
                    })),
                );
            }
        }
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
    /// The shades of the album, artist, playlist or station on screen, from its artwork (Settings → Album art theming).
    pub(super) fn page_shades(&self) -> Option<crate::theme::Shades> {
        if !crate::prefs::get_bool("arttheme", true)
            || !matches!(
                self.source,
                Source::Album(_) | Source::LibraryAlbum(_) | Source::Artist(_) | Source::Playlist(..) | Source::Station(..)
            )
        {
            return None;
        }
        let State::Ready(l) = &self.state else { return None };
        let head = l.page.sections.iter().find(|s| s.id == "head")?;
        // An artist's page takes its colour from the picture in its header, which is not always the portrait.
        let artist = matches!(self.source, Source::Artist(_));
        let item = head.items.first()?;
        let art = item.hero_artwork.as_ref().filter(|_| artist).or(item.artwork.as_ref())?;
        let colour = art
            .bg_color
            .clone()
            .or_else(|| crate::theme::picture_colour(l.art.get(&art.url)?))?;
        let mut shades = crate::theme::deep_shades(&colour)?;
        if let Some(c) = crate::theme::var("--adam-art-page-bg") {
            shades.page = c;
        }
        Some(shades)
    }

    /// The colour the artist page stands on: opaque, so that the header fades into it without a seam.
    fn artist_ground(&self) -> Rgba {
        let c = self
            .page_shades()
            .map(|s| s.page)
            .or_else(|| crate::theme::var("--adam-fallback-bg"))
            .unwrap_or_else(crate::theme::ground_glass);
        Rgba { a: 1., ..c }
    }

    fn album_body(&mut self, l: &Loaded, cx: &mut Context<Self>, playlist: bool) -> Div {
        let head = l.page.sections.iter().find(|s| s.id == "head");
        let tracks = l.page.sections.iter().find(|s| s.id == "tracks");
        // A live station (Apple Music 1 and the others, ids `ra.*`) has no track list: it is a stream, played or paused.
        let live_station = matches!(&self.source, Source::Station(id, _) if id.starts_with("ra."));
        let mut col = div().relative().flex().flex_col().gap(px(24.)).w_full().pt(px(10.));
        if let Some(h) = head {
            let it = &h.items[0];
            let cover = div()
                .size(px(200.))
                .flex_none()
                .rounded(px(crate::theme::R_ART_L))
                .overflow_hidden()
                .bg(tok(FILL_ROW))
                .shadow_md();
            // Apple's animated cover plays live while the header is on screen.
            let live = live_of(self, it, false);
            let probe = live.as_ref().map(visibility_probe);
            let still: Option<gpui::ImageSource> = live
                .and_then(|l| l.frame)
                .map(Into::into)
                .or_else(|| art(l, it, false).map(Into::into));
            let cover = match still {
                Some(p) => cover.child(
                    img(p)
                        .size(px(200.))
                        .rounded(px(crate::theme::R_ART_L))
                        .object_fit(ObjectFit::Cover),
                ),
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
                        .text_color(ink(1.))
                        .child(it.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(white(0.6))
                        .child(if live_station {
                            String::new()
                        } else {
                            h.subtitle.clone().unwrap_or_default()
                        }),
                );
            if live_station && h.subtitle.as_deref() != Some(crate::load::EPISODE) {
                text = text.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(crate::theme::accent())
                        .child(div().size(px(8.)).rounded_full().bg(crate::theme::accent()))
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
                        .text_color(artist_link())
                        .child(it.subtitle.clone().unwrap_or_default())
                        .child(icon("chev", 14., artist_link())),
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
                                && it
                                    .as_ref()
                                    .is_some_and(|i| self.now.as_ref().is_some_and(|n| n.id == i.id && n.playing));
                            let main = div()
                                .id("album-play")
                                .debug_selector(|| "album-play".into())
                                .cursor_pointer()
                                .child(if live_station && on_air {
                                    play_pill("pause", "Pause")
                                } else {
                                    play_pill("play", "Play")
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let Some(it) = &it else { return };
                                    if live_station && app.now.as_ref().is_some_and(|n| n.id == it.id) {
                                        app.toggle_play(cx);
                                    } else {
                                        app.play_item(it, cx);
                                    }
                                }));
                            // Shuffle: one of the listed songs, with the rest in a random order after it.
                            let songs: Vec<Item> = tracks.map(|t| t.items.clone()).unwrap_or_default();
                            let shuffle = (!live_station).then(|| {
                                action_pill(&[("shuffle", None)], None, cx)
                                    .id("album-shuffle")
                                    .debug_selector(|| "album-shuffle".into())
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        let nanos = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map_or(0, |d| d.subsec_nanos() as usize);
                                        if let Some(it) = songs.get(nanos % songs.len().max(1)) {
                                            app.shuffle = true;
                                            app.shuffle_trail.clear();
                                            app.up_next.clear();
                                            app.play_item(it, cx);
                                        }
                                    }))
                            });
                            div().flex().gap(px(8.)).child(main).children(shuffle)
                        })
                        .child(action_pill(
                            &[("download", None), ("dots", None)],
                            head.and_then(|h| h.items.first()),
                            cx,
                        )),
                )
        );
        if let Some(t) = tracks.filter(|_| !live_station) {
            let mut list = div().relative().flex().flex_col().w_full();
            if playlist {
                let side = side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
                let cols = table_cols(self.view_w - if side { 213. } else { 0. } - 72.);
                list = list.child(table_head(cols));
                let covers = matches!(&self.source, Source::Playlist(id, _) if id.starts_with("p."));
                // As on the Songs page: a long playlist builds only the rows near the window.
                let offset = f32::from(self.page_scroll.offset().y) / scale();
                let near = rows_near(t.items.len(), SONG_ROW, 300., offset, self.view_h);
                let gap = |n: usize| div().w_full().flex_none().h(px(n as f32 * SONG_ROW));
                list = list.child(gap(near.start));
                for (n, i) in t.items.iter().enumerate().take(near.end).skip(near.start) {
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
                                (!covers).then_some(n),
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
                list = list.child(gap(t.items.len() - near.end));
            } else {
                for (n, i) in t.items.iter().enumerate() {
                    let loved = self
                        .loved
                        .get(&i.id)
                        .copied()
                        .unwrap_or_else(|| l.loved.contains(&i.id));
                    let row = menu_on(track_row(n, i, loved, cx), i, cx);
                    list = list.child(play_on(row, i, n + 5000, cx));
                }
            }
            col = col.child(list);
        }
        // The catalogue's shelves under an album (none for a playlist, a station or a library copy).
        if matches!(self.source, Source::Album(_)) {
            for (n, s) in l.page.sections.iter().filter(|s| s.id != "head" && s.id != "tracks").enumerate() {
                col = col.child(shelf(self, l, 200 + n, s, cx));
            }
        }
        col
    }

    /// Who is in the header picture at `path`; `None` until it has been looked at.
    fn header_faces(
        &self,
        path: &std::path::Path,
        picture: Option<String>,
        cx: &mut Context<Self>) -> Option<std::sync::Arc<super::framing::Faces>> {
        if let Some(known) = self.faces.borrow().get(path) {
            return known.clone();
        }
        let path = path.to_owned();
        self.faces.borrow_mut().insert(path.clone(), None);
        cx.spawn(async move |this, cx| {
            let asked = path.clone();
            let found = cx.background_executor().spawn(async move { super::framing::detect(&asked, picture.as_deref()) }).await;
            let _ = this.update(cx, |app, cx| {
                app.faces.borrow_mut().insert(path, Some(std::sync::Arc::new(found)));
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// The soft copy for a header of this shape, made off the interface thread; the last one stands in meanwhile.
    fn soft_head(&self, shape: super::soft_head::Shape, cx: &mut Context<Self>) -> super::HeadPictures {
        let mut held = self.soft_head.borrow_mut();
        if held.0.as_ref() != Some(&shape) {
            // Another artist's pictures must not stand in.
            if held.0.as_ref().is_some_and(|s| s.path != shape.path) {
                held.1 = Default::default();
            }
            held.0 = Some(shape.clone());
            cx.spawn(async move |this, cx| {
                let asked = shape.clone();
                let made = cx.background_executor().spawn(async move { super::soft_head::make(&asked) }).await;
                let _ = this.update(cx, |app, cx| {
                    let mut held = app.soft_head.borrow_mut();
                    if held.0.as_ref() != Some(&shape) {
                        return;
                    }
                    let drawn = |p| std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(p)]));
                    let new = made.map_or_else(Default::default, |h| super::HeadPictures {
                        sharp: h.sharp.map(drawn),
                        soft: Some(drawn(h.soft)),
                    });
                    let old = std::mem::replace(&mut held.1, new);
                    for old in [old.sharp, old.soft].into_iter().flatten() {
                        cx.drop_image(old, None);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        held.1.clone()
    }

    fn artist_body(&mut self, l: &Loaded, window: &Window, cx: &mut Context<Self>) -> Div {
        let section = |id: &str| l.page.sections.iter().find(|s| s.id == id);
        // What "Search Artist" leaves of a section: the items whose name, byline or album hold the words.
        let q = self.artist_q.trim().to_lowercase();
        let kept = |items: &[Item], most: usize| -> Vec<Item> {
            let has = |t: &str| t.to_lowercase().contains(&q);
            items
                .iter()
                .filter(|i| {
                    q.is_empty()
                        || has(&i.name)
                        || i.subtitle.as_deref().is_some_and(has)
                        || i.album.as_deref().is_some_and(has)
                })
                .take(most)
                .cloned()
                .collect()
        };
        let mut col = div().flex().flex_col().gap(px(26.)).w_full().pr(px(36.));
        // An artist whose header is a video has Apple's other layout: the name and a large play button centred on it,
        // and Latest Release before Top Songs.
        let video = section("head").is_some_and(|h| h.items[0].motion_wide.is_some() && h.items[0].hero_artwork.is_some());
        // Without a photograph of the artist there is no header picture: the name and its buttons stand alone.
        if let Some(h) = section("head").filter(|h| h.items[0].hero_artwork.is_none()) {
            let it = &h.items[0];
            let name = div()
                .text_size(px(28.))
                .font_weight(FontWeight::BOLD)
                .text_color(ink(1.))
                .text_center()
                .child(it.name.clone());
            let row = div()
                .flex()
                .flex_wrap()
                .justify_center()
                .items_center()
                .gap(px(12.))
                .child(self.artist_play(section("top-songs"), false, cx))
                .child(self.artist_marks(it, cx))
                .child(self.songs_search(window, cx));
            col = col.child(
                div()
                    .debug_selector(|| "artist-plain".into())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.))
                    .pt(px(64.))
                    .pb(px(6.))
                    .child(name)
                    .child(row),
            );
        } else if let Some(h) = section("head") {
            let it = &h.items[0];
            // The whole width of the window and up to its top: it runs on behind the sidebar, whose glass blurs it.
            let width = self.view_w;
            // (As tall as it would be beside the sidebar, so that the names below stay where they were.)
            let lead = lead_w(self);
            let usual = ((width - (lead - 36.)) * 0.46).clamp(380., 600.).min((self.view_h * 0.7).max(300.));
            // As on Apple's page, the video is as wide as what is beside the sidebar, shown from its top, and the header
            // is tall enough for most of it. It starts a little under the sidebar's right edge, so that the glass there
            // has it too; further left a second, wider copy lies under the glass.
            let video_left = if lead > 36. { (lead - 96.).max(0.) } else { 0. };
            let video_w = width - video_left;
            let video_h = video_w * 9. / 16.;
            let usual = if video { (self.view_h * 0.76).max(380.).min(video_h) } else { usual };
            // The copy and the frames are asked for at the size the video has on the screen: frames of the header's own
            // shape would be cut and enlarged a second time.
            let screen_w = video_w * f32::from(crate::theme::px(1.)) * window.scale_factor();
            let (proxy, rung) = if screen_w > 1960. { ((2560, 1440), "l") } else { ((1920, 1080), "m") };
            let motion = live_url(self, format!("w{rung}:{}", it.id), it.motion_wide.as_ref(), proxy);
            let probe = motion.as_ref().map(visibility_probe);
            let frame = motion.and_then(|l| l.frame);
            // (The picture under a video is its own first frame: it is drawn as the video is, not framed on faces.)
            let still = if video { None } else { art(l, it, true) };
            // A still picture with someone in it is framed on them, and the header's height may follow.
            let faces = still.as_ref().map(|path| {
                let from = it.hero_artwork.as_ref().and_then(|a| crate::load::artist_picture_url(a, path));
                self.header_faces(path, from, cx)
            });
            let framed = faces.as_ref().and_then(|f| f.as_deref()).filter(|f| !f.faces.is_empty()).map(|f| {
                let win = super::framing::Window { width, height: self.view_h, sidebar: lead - 36. };
                super::framing::choose(f, win, usual)
            });
            let height = framed.map_or(usual, |(h, _)| h);
            // Not yet looked at: the header stays plain for that moment, so the picture does not jump.
            let looking = matches!(faces, Some(None));
            let hero = div()
                .debug_selector(|| "artist-hero".into())
                .relative()
                .ml(px(-lead))
                .mr(px(-72.))
                .flex_none()
                .h(px(height))
                .overflow_hidden()
                .bg(tok(FILL_ROW));
            let aspect = match (&frame, it.hero_artwork.as_ref()) {
                (Some(_), _) => 16. / 9.,
                (None, Some(a)) if a.width > 0 && a.height > 0 => a.width as f32 / a.height as f32,
                _ => 1.,
            };
            let picture: Option<gpui::ImageSource> = frame.map(Into::into).or_else(|| art(l, it, true).map(Into::into));
            // Taller than the header, it is cut mostly from below: a portrait has its face in the upper part. A wide
            // picture is composed to be shown whole, and loses least from its head.
            let bias = if aspect > 1.5 { 0.1 } else { 0.28 };
            let tall = (width / aspect).max(height);
            // The lower edge: a blurred copy through Apple's mask, then faded into the page's own colour. (A moving
            // header only fades: a still copy would not match it.)
            let drawn = still.filter(|_| !looking).map(|path| {
                let part = framed.map(|(_, f)| {
                    let pixels = (width * scale() * window.scale_factor()).min(2200.) as u32;
                    ([f.x, f.y, f.w, f.h].map(|v| v.round() as i32), pixels)
                });
                self.soft_head(
                    super::soft_head::Shape {
                        path,
                        width: width as u32,
                        height: height as u32,
                        bias: (bias * 100.) as u32,
                        frame: part,
                    },
                    cx,
                )
            });
            let drawn = drawn.unwrap_or_default();
            // The framed picture replaces the plain one, which would show the wrong part while it is made.
            let sharp = drawn.sharp.clone().filter(|_| framed.is_some());
            let picture = picture.filter(|_| !looking && framed.is_none());
            let hero = hero.children(sharp.map(|p| {
                img(p).absolute().left_0().top_0().w(px(width)).h(px(height)).object_fit(ObjectFit::Cover)
            }));
            let under = picture.clone().filter(|_| video && video_left > 0.).map(|p| {
                img(p).absolute().left_0().top_0().w(px(width)).h(px(width * 9. / 16.)).object_fit(ObjectFit::Cover)
            });
            let hero = hero.children(under).children(picture.map(|p| {
                let (left, top, w, h) = if video {
                    (video_left, 0., video_w, video_h)
                } else {
                    (0., -(tall - height) * bias, width, tall)
                };
                img(p).absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover)
            }));
            let hero = match probe {
                Some(p) => hero.child(div().absolute().left(px(video_left)).top_0().w(px(video_w)).h(px(video_h)).child(p)),
                None => hero,
            };
            // A video has no blurred copy to mask: its lower edge is blurred where it plays, in deepening steps.
            // (Many light steps: each blurs what the ones before made, and no edge of one shows.)
            let hero = hero.children((0..if video { 8 } else { 0 }).map(|n| {
                let h = height * (0.24 - 0.028 * n as f32);
                div().absolute().left_0().right_0().bottom_0().h(px(h)).backdrop_blur(px(2.5 + 0.5 * n as f32))
            }));
            let soft = drawn.soft;
            let soft = soft.map(|i| img(i).absolute().left_0().top_0().w(px(width)).h(px(height)).object_fit(ObjectFit::Fill));
            let page = self.artist_ground();
            let fade = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(if video { height * 0.28 } else { 170. }))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(Rgba { a: 0., ..page }, 0.),
                    linear_color_stop(page, 1.),
                ));
            let title = |size: f32| {
                div().text_size(px(size)).font_weight(FontWeight::BOLD).text_color(ink(1.)).child(it.name.clone())
            };
            let round = |child| glass(40.).size(px(36.)).flex().items_center().justify_center().child(child);
            let below = div().absolute().left(px(lead)).right(px(36.)).bottom(px(16.)).flex();
            let name = if video {
                let row = div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(self.artist_play(section("top-songs"), true, cx))
                    .child(round(self.artist_star(it, cx)));
                below
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .child(title(42.))
                    .child(row)
                    .child(div().absolute().right_0().bottom_0().child(self.songs_search(window, cx)))
            } else {
                below
                    .items_center()
                    .gap(px(12.))
                    .child(title(28.))
                    .child(self.artist_play(section("top-songs"), false, cx))
                    .child(self.artist_marks(it, cx))
                    .child(div().flex_1())
                    .child(self.songs_search(window, cx))
            };
            let menu = video.then(|| round(dots_btn(it, 16., cx)).absolute().top(px(13.)).right(px(112.)));
            col = col.child(hero.children(soft).child(fade).child(name).children(menu));
        }
        // (Beside a video header the two never wrap: the songs take what the release leaves.)
        let mut cols = div().flex().when(!video, |d| d.flex_wrap()).gap(px(40.)).w_full();
        // Beside a video header: Latest Release, then as many columns of three songs as the width takes.
        let room = self.view_w - lead_w(self) - 36. - 290. - 40.;
        let columns = if video { ((room / 340.) as usize).clamp(1, 3) } else { 1 };
        let mut songs_block = None;
        if let Some(top) = section("top-songs") {
            let list = div().flex().flex_col();
            let mut list = if video { list.flex_1().min_w_0() } else { list.w(px(520.)).flex_none() };
            list = list.child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(ink(1.))
                    .pb(px(8.))
                    .child(crate::i18n::tr("Top Songs")),
            );
            let songs = kept(&top.items, if video { columns * 3 } else { 10 });
            let mut grid = div().flex().gap(px(20.)).w_full();
            for (c, chunk) in songs.chunks(if video { 3 } else { 10 }).enumerate() {
                let mut column = div().flex().flex_col().flex_1().min_w(px(0.));
                for (k, i) in chunk.iter().enumerate() {
                    let n = c * 3 + k;
                    let row = if video { album_song(l, i, cx) } else { top_song(l, i, self.is_loved(i), cx) };
                    let row = menu_on(row, i, cx);
                    column = column.child(play_on(row, i, n, cx).debug_selector(move || format!("top-song-{n}")));
                }
                grid = grid.child(column);
            }
            if !songs.is_empty() {
                songs_block = Some(list.child(grid));
            }
        }
        if !video {
            cols = cols.children(songs_block.take());
        }
        // Beside Top Songs where there is room, taking what is left of the line, so that the covers wrap within it.
        let mut side = div().flex().flex_col().gap(px(20.));
        side = if video { side.w(px(290.)).flex_none() } else { side.flex_1().min_w(px(340.)) };
        let mut after = div().flex().flex_col().gap(px(20.));
        for (id, title) in [
            ("latest-release", "Latest Release"),
            ("featured-release", "Featured"),
            ("featured-albums", "Essential Albums"),
        ] {
            let title = section(id).and_then(|s| s.title.clone()).unwrap_or_else(|| title.to_owned());
            // Every one Apple picked, not only as many as fit beside each other.
            let items = section(id).map(|s| kept(&s.items, 20)).unwrap_or_default();
            if !items.is_empty() {
                let mut row = div().flex().flex_wrap().gap(px(16.));
                for (k, i) in items.iter().enumerate() {
                    if video && id == "latest-release" {
                        // Picture on the left, then date, title and number of songs.
                        let words = |t: Option<String>, size: f32, c: gpui::Rgba| {
                            t.map(|t| div().text_size(px(size)).text_color(c).child(t))
                        };
                        let cover = div().size(px(140.)).flex_none().rounded(px(8.)).overflow_hidden().bg(tok(FILL_ROW));
                        let cover = cover.children(art(l, i, false).map(|p| {
                            img(p).size(px(140.)).rounded(px(8.)).object_fit(ObjectFit::Cover)
                        }));
                        let card = div()
                            .id((id, k))
                            .debug_selector(move || format!("open-{id}-{k}"))
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(cover)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .children(words(i.description.clone(), 11., white(0.5)))
                                    .children(words(Some(i.name.clone()), 14., tok(LABEL)))
                                    .children(words(i.subtitle.clone(), 13., white(0.5))),
                            );
                        let card = match opens(i) {
                            Some(target) => card
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx))),
                            None => card,
                        };
                        row = row.child(menu_on(div().child(card), i, cx));
                    } else {
                        row = row.child(open_tile(l, i, (id, k), cx));
                    }
                }
                let block = div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(ink(1.))
                                .child(crate::i18n::tr(&title)),
                        )
                        .child(row);
                if video && id != "latest-release" {
                    after = after.child(block);
                } else {
                    side = side.child(block);
                }
            }
        }
        cols = cols.child(side).children(songs_block);
        col = col.child(cols).child(after);
        for (n, id) in ["full-albums", "singles"].into_iter().enumerate() {
            let items = section(id).map(|s| kept(&s.items, 20)).unwrap_or_default();
            if let Some(sec) = section(id).filter(|_| !items.is_empty()) {
                let mut sh = div().flex().flex_col().gap(px(14.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(ink(1.))
                        .child(crate::i18n::tr(&sec.title.clone().unwrap_or_default())),
                );
                let mut row = div().flex().flex_row().gap(px(26.));
                for (k, i) in items.iter().enumerate() {
                    row = row.child(open_tile(l, i, (["full", "single"][n], k), cx));
                }
                let count = items.len();
                sh = sh.child(hrow(self, format!("art-shelf{n}"), count, 160., 160., 26., row, cx));
                col = col.child(sh);
            }
        }
        // Everything Apple lists after the singles, drawn as the shelves of the other pages are.
        let at = l.page.sections.iter().position(|s| s.id == "featured-albums" || s.id == "singles");
        let listed = ["head", "top-songs", "latest-release", "featured-release", "full-albums", "singles", "featured-albums"];
        for (n, sec) in l.page.sections.iter().enumerate().skip(at.map_or(0, |a| a + 1)) {
            if listed.contains(&sec.id.as_str()) {
                continue;
            }
            let mut sec = sec.clone();
            sec.items = kept(&sec.items, 20);
            if !sec.items.is_empty() {
                col = col.child(shelf(self, l, 100 + n, &sec, cx));
            }
        }
        col
    }

    /// Play and shuffle of an artist's page: the top songs, from the first or in a random order.
    fn artist_play(&self, top: Option<&Section>, large: bool, cx: &mut Context<Self>) -> Div {
        let songs: Vec<Item> = top.map(|s| s.items.clone()).unwrap_or_default();
        let first = songs.first().cloned();
        let play = div()
            .id("artist-play")
            .debug_selector(|| "artist-play".into())
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.))
            .map(|d| {
                if large {
                    // Apple's round white button.
                    return d.size(px(56.)).justify_center().rounded_full().bg(rgb(0xffffff)).child(icon("play", 22., rgb(0x111111).into()));
                }
                d.child(icon("play", 14., tok(LABEL))).child(
                    div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(tok(LABEL)).child(crate::i18n::tr("Play")),
                )
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(it) = &first {
                    app.shuffle = false;
                    app.play_item(it, cx);
                }
            }));
        let shuffle = div()
            .id("artist-shuffle")
            .debug_selector(|| "artist-shuffle".into())
            .cursor_pointer()
            .child(icon("shuffle", 14., tok(LABEL)))
            .on_click(cx.listener(move |app, _, _, cx| {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_nanos() as usize);
                if let Some(it) = songs.get(nanos % songs.len().max(1)) {
                    app.shuffle = true;
                    app.shuffle_trail.clear();
                    app.up_next.clear();
                    app.play_item(it, cx);
                }
            }));
        if large {
            let shuffle = glass(40.).size(px(36.)).flex().items_center().justify_center().child(shuffle);
            return div().flex().items_center().gap(px(16.)).child(shuffle).child(play);
        }
        glass(40.)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(play)
            .child(div().w(px(1.)).h(px(14.)).bg(white(0.2)))
            .child(shuffle)
    }

    /// The artist's star (a favourite).
    fn artist_star(&self, artist: &Item, cx: &mut Context<Self>) -> Stateful<Div> {
        let loved = self.is_loved(artist);
        let item = artist.clone();
        let star = div()
            .id("artist-star")
            .debug_selector(|| "artist-star".into())
            .cursor_pointer()
            .child(icon(
                if loved { "star_fill" } else { "star" },
                14.,
                if loved { crate::theme::accent().into() } else { tok(LABEL) },
            ))
            .on_click(cx.listener(move |app, _, _, cx| {
                use super::library_actions::Mark;
                let mark = if loved { Mark::Unfavourite } else { Mark::Favourite };
                app.mark(&item, mark, cx);
            }));
        star
    }

    /// The artist's star and menu.
    fn artist_marks(&self, artist: &Item, cx: &mut Context<Self>) -> Div {
        let star = self.artist_star(artist, cx);
        glass(40.)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(star)
            .child(dots_btn(artist, 14., cx))
    }
}

/// A cover that opens its album when clicked.
fn open_tile(l: &Loaded, i: &Item, id: (&'static str, usize), cx: &mut Context<App>) -> AnyElement {
    let t = tile(l, i, None, cx);
    match opens(i) {
        Some(target) => t
            .id(id)
            .debug_selector(move || format!("open-{}-{}", id.0, id.1))
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
            .into_any_element(),
        None => t.into_any_element(),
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
                .child(sk(34., 34., crate::theme::R_THUMB))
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
    /// The width of the page's content: from after the sidebar to the right margin.
    pub(super) fn content_w(&self) -> f32 {
        (self.view_w - lead_w(self) - 36.).max(300.)
    }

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
                        .child(sk(
                            cw,
                            (cw * ratio).round(),
                            if round { cw / 2. } else { crate::theme::R_ART },
                        ))
                        .child(sk(cw * 0.7, 10., 5.)),
                );
            }
            g
        };
        let title = || sk(130., 30., 8.);
        let body = match &self.source {
            // A music video's page: its picture with the title beside it, then shelves of other videos.
            Source::MusicVideo(..) => {
                let content = self.content_w();
                let wide = super::mv::head_is_wide(content);
                let w = shelf_item_w(content, 20., false);
                let h = (w * 9. / 16.).round();
                let (card_w, card_h) = super::mv::head_card(content);
                let text = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(sk(180., 26., 7.))
                    .child(sk(220., 24., 7.))
                    .child(sk(100., 11., 5.));
                let head = div()
                    .flex()
                    .gap(px(super::mv::HEAD_GAP))
                    .pb(px(6.))
                    .map(|d| if wide { d.items_center() } else { d.flex_col() })
                    .child(sk(card_w, card_h, 7.).debug_selector(|| "sk-mv-card".into()))
                    .child(text.debug_selector(|| "sk-mv-text".into()));
                let mut col = div().flex().flex_col().gap(px(26.)).pt(px(16.)).child(head);
                for _ in 0..2 {
                    col = col.child(sk_shelf(shelf_cols(content), w, h, 10., true));
                }
                col
            }
            Source::Library("songs") | Source::Local => div().flex().flex_col().pt(px(40.)).child(sk_rows(12, 58.)),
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
            Source::Album(_) | Source::LibraryAlbum(_) | Source::Playlist(..) | Source::Station(..) => div()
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
/// The height of a queued song in the panel.
const QUEUE_ROW: f32 = 55.;
/// How many songs the panel's History tab lists.
const HISTORY_SHOWN: usize = 30;

impl App {
    /// A row's slide to another section: half a second, eased in and out like a browser's smooth scroll, timed rather
    /// than counted so that it takes as long on any display.
    fn slide_row(
        &mut self,
        key: String,
        (from, to): (f32, f32),
        start: std::time::Instant,
        gen_: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.on_next_frame(window, move |app, window, cx| {
            if app.row_gen != gen_ {
                return;
            }
            let t = (start.elapsed().as_secs_f32() / 0.5).min(1.);
            let ease = if t < 0.5 { 4. * t * t * t } else { 1. - (-2. * t + 2.).powi(3) / 2. };
            app.rows.insert(key.clone(), from + (to - from) * ease);
            cx.notify();
            if t >= 1. {
                app.row_to = None;
            } else {
                app.slide_row(key, (from, to), start, gen_, window, cx);
            }
        });
    }

    /// The right-hand panel: Up next (the rest of the queue) or the lyrics of the song playing.
    fn side_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .id(("panel-body", self.panel as usize))
            .debug_selector(|| "panel-body".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            // The player bar lies over the panel's foot: the last rows scroll up clear of it.
            .pb(px(48.));
        let tabbed = self.panel == 1 && crate::prefs::get_bool("history", false);
        let history = tabbed && self.queue_history_tab;
        let mut covers = Vec::new();
        if history {
            body = self.smooth(body, "queue-history", self.scroller("queue-history"), cx);
            let now = self.now.as_ref().map(|n| n.id.clone());
            let recent: Vec<Item> = super::history::recent()
                .iter()
                .filter(|i| Some(&i.id) != now.as_ref())
                .take(HISTORY_SHOWN)
                .cloned()
                .collect();
            if recent.is_empty() {
                body = body.child(panel_note("No recently played songs."));
            }
            for (i, it) in recent.into_iter().enumerate() {
                let row = queue_row(&it, self.panel_cover(&it, &mut covers))
                    .id(("history", i))
                    .debug_selector(move || format!("history-{i}"))
                    .on_click(cx.listener(move |app, _, _, cx| app.play_again(&it, cx)));
                body = body.child(row);
            }
        } else if self.panel == 1 {
            body = self.smooth(body, "up-next", self.scroller("up-next"), cx);
            let from = (self.queue_pos + 1).min(self.queue.len());
            let waiting = if self.now.is_some() { self.queue.len() - from } else { 0 };
            let offset = f32::from(self.scroller("up-next").offset().y) / scale();
            let near = rows_near(waiting, QUEUE_ROW, 0., offset, self.view_h);
            let upcoming: Vec<(usize, Item)> =
                (from + near.start..from + near.end).map(|i| (i, self.queue[i].clone())).collect();
            if waiting == 0 {
                body = body.child(panel_note("No upcoming songs"));
            }
            let gap = |n: usize| div().w_full().flex_none().h(px(n as f32 * QUEUE_ROW));
            body = body.child(gap(near.start));
            for (i, it) in upcoming {
                let row = queue_row(&it, self.panel_cover(&it, &mut covers))
                    .id(("up-next", i))
                    .debug_selector(move || format!("queue-{i}"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.jump_to(i);
                        app.start_track(&it, cx);
                    }));
                body = body.child(row);
            }
            body = body.child(gap(waiting - near.end));
                } else {
            // Lyrics never stop scrolling, so room at their end would not do: the list itself ends above the player bar.
            body = self.lyrics_body(body, LyricLook::PANEL, cx).mb(px(40.));
        }
        self.fetch_covers(covers, cx);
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
                    .bg(surface(0x30303066))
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
                    // The queue needs no heading: its tabs and rows say what it is.
                    .children((self.panel != 1).then(|| {
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(ink(1.))
                            .child(crate::i18n::tr("Lyrics"))
                    }))
                    .children((self.panel == 1).then(|| self.queue_bar(tabbed, cx)))
                    .child(body),
            )
    }

    /// The top of the Up next panel: its two lists, when the history is kept, and the autoplay button.
    fn queue_bar(&self, tabbed: bool, cx: &mut Context<Self>) -> Div {
        let on = super::autoplay::autoplay_on();
        let button = div()
            .id("autoplay")
            .debug_selector(|| "autoplay".into())
            .size(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            // As in the web player: no fill, the sign alone takes the accent when autoplay is on.
            .child(icon("infinity", 20., if on { crate::theme::accent() } else { white(0.6) }))
            .on_click(cx.listener(|app, _, _, cx| app.toggle_autoplay(cx)));
        let lists = if tabbed { self.queue_tabs(cx) } else { div() };
        div().flex().flex_none().items_center().gap(px(8.)).child(lists.flex_1()).child(button)
    }

    /// The two lists of the Up next panel, offered when the play history is kept.
    fn queue_tabs(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div().flex().flex_none().gap(px(4.));
        for (history, name, tag) in [(false, "Playing Next", "queue-tab-next"), (true, "History", "queue-tab-history")] {
            let on = self.queue_history_tab == history;
            bar = bar.child(
                div()
                    .id(tag)
                    .debug_selector(move || tag.into())
                    .flex_1()
                    .flex()
                    .justify_center()
                    .py(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(tok(LABEL))
                    .when(on, |d| d.bg(white(0.1)))
                    .when(!on, |d| d.hover(|s| s.bg(tok(FILL_HOVER))))
                    .child(crate::i18n::tr(name))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.queue_history_tab = history;
                        cx.notify();
                    })),
            );
        }
        bar
    }

    /// The cover of a song listed in the panel. One not seen yet is noted in `missing`, for [`Self::fetch_covers`].
    fn panel_cover(&self, item: &Item, missing: &mut Vec<String>) -> Option<std::path::PathBuf> {
        let url = &item.artwork.as_ref()?.url;
        match self.panel_art.get(url) {
            Some(file) => file.clone(),
            None => {
                missing.push(url.clone());
                None
            }
        }
    }

    /// Downloads the panel's missing covers, one at a time. Each is asked for once in a run.
    fn fetch_covers(&mut self, missing: Vec<String>, cx: &mut Context<Self>) {
        if missing.is_empty() {
            return;
        }
        for url in &missing {
            self.panel_art.insert(url.clone(), None);
        }
        cx.spawn(async move |this, cx| {
            for url in missing {
                let asked = url.clone();
                let file = cx.background_executor().spawn(async move { crate::load::art_file(&asked) }).await;
                let alive = this.update(cx, |app, cx| {
                    app.panel_art.insert(url, file);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}

/// The menu's row that leads to a song or video in the catalog; none for what has no page there (a file on this
/// computer, an upload).
fn go_to_row(item: &Item) -> Option<(&'static str, &'static str)> {
    let digits = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    let catalog = item.catalog_id.as_deref().filter(|c| digits(c)).or_else(|| Some(item.id.as_str()).filter(|i| digits(i)));
    match item.kind.as_str() {
        "songs" | "library-songs" if catalog.is_some() || item.url.is_some() => Some(("Go to Song", "gotopage")),
        "music-videos" | "library-music-videos" if catalog.is_some() => Some(("Go to Music Video", "gotopage")),
        _ => None,
    }
}

/// A line said in place of an empty list of the panel.
fn panel_note(text: &str) -> Div {
    div().pt(px(24.)).w_full().flex().justify_center().text_size(px(13.)).text_color(white(0.5)).child(crate::i18n::tr(text))
}

/// A song in the panel: cover, name over artist, length.
fn queue_row(item: &Item, cover: Option<std::path::PathBuf>) -> Div {
    let thumb = div().size(px(40.)).flex_none().rounded(px(crate::theme::R_THUMB)).overflow_hidden().bg(tok(FILL_ROW));
    let thumb = match cover {
        Some(file) => {
            thumb.child(img(file).size(px(40.)).rounded(px(crate::theme::R_THUMB)).object_fit(ObjectFit::Cover))
        }
        None => thumb,
    };
    div()
        .h(px(QUEUE_ROW))
        .flex_none()
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(tok(FILL_HOVER)))
        .child(thumb)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tok(LABEL))
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(white(0.5))
                        .truncate()
                        .child(item.subtitle.clone().unwrap_or_default()),
                ),
        )
        .child(div().text_size(px(11.)).text_color(white(0.5)).child(item.duration_ms.map(clock).unwrap_or_default()))
}

/// A row of the lyrics list: a line, or a silent stretch drawn as three breathing dots.
enum LyricRow {
    Line(usize),
    Gap(i64, i64),
}

/// How long the lyrics stay where the listener scrolled them before they follow the song again.
const LYRIC_HOLD: std::time::Duration = std::time::Duration::from_secs(4);

impl App {
    /// The lyrics, drawn like the web player: big bold lines, the line being sung lit word by word (each syllable
    /// fills as it is sung), the others dimmed and blurred by distance, three dots in the silent stretches.
    pub(super) fn lyrics_body(
        &mut self,
        body: Stateful<Div>,
        look: LyricLook,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tone = look.tone;
        let now_ms = self.now.as_ref().map_or(0, |n| n.live_pos());
        self.lyric_moving = false;
        if self.lyrics.is_empty() {
            self.lyric_held = None;
            let msg = match (self.now.is_some(), self.lyrics_state) {
                (false, _) => "Nothing is playing",
                (_, 1) => "Loading lyrics…",
                _ => "No lyrics for this song",
            };
            return body.child(
                div()
                    .pt(px(24.))
                    .text_size(px(13.))
                    .text_color(tone(0.5))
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

        // Glide so that the current row sits near the top, like the web player, unless the listener is reading
        // elsewhere.
        let reading = self.lyric_held.is_some_and(|at| at.elapsed() < LYRIC_HOLD);
        if let Some(cr) = cur_row {
            if !reading && let Some(rb) = self.lyric_scroll.bounds_for_item(cr) {
                // Row bounds are the layout positions, without the scroll offset, so the offset that puts this row
                // 18% down the view is absolute; ease towards it and stop once there.
                let view = self.lyric_scroll.bounds();
                let view_h = f32::from(view.size.height);
                let row_top = f32::from(rb.origin.y) - f32::from(view.origin.y);
                let content_h = (0..rows.len())
                    .filter_map(|i| self.lyric_scroll.bounds_for_item(i))
                    .map(|b| f32::from(b.bottom_right().y) - f32::from(view.origin.y))
                    .fold(0., f32::max);
                // The full view lets the last lines come up to the reading height; the panel stops at its end.
                let keep = if look.full { look.anchor * view_h + 80. } else { view_h };
                let max_scroll = (content_h - keep).max(0.);
                let target = -(row_top - look.anchor * view_h).clamp(0., max_scroll);
                let mut off = self.lyric_scroll.offset();
                let have = f32::from(off.y);
                if (target - have).abs() > 0.5 {
                    let dt = self.lyric_scrolled.elapsed().as_secs_f32().min(0.1);
                    off.y = px(have + (target - have) * (1. - 0.86_f32.powf(dt * 60.)));
                    self.lyric_scroll.set_offset(off);
                    self.lyric_moving = true;
                }
            }
            self.lyric_cur = cr;
        }
        self.lyric_scrolled = std::time::Instant::now();
        // With a second singer every line keeps to its own 60% of the width.
        let duet = self.lyrics.iter().any(|l| l.right);

        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0., |d| d.as_secs_f32());
        let mut body = body
            .track_scroll(&self.lyric_scroll)
            .on_scroll(cx.listener(|app, _, _, cx| {
                app.lyric_held = Some(std::time::Instant::now());
                cx.notify();
            }))
            .pt(px(look.pad_top))
            .pb(px(look.pad_bottom));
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
                                    .bg(tone((0.28 + 0.62 * fill) * open)),
                            );
                        }
                    }
                    body = body.child(div().id(("lyric-gap", ri)).child(dots));
                }
                LyricRow::Line(li) => {
                    let li = *li;
                    let line = &self.lyrics[li];
                    let active = synced && Some(li) == cur_line && now_ms <= line.end + 600;
                    let mut el = div()
                        .id(("lyric", ri))
                        .w_full()
                        .py(px(look.size * match (look.full, active) {
                            (true, true) => 0.78,
                            (true, false) => 0.54,
                            (false, true) => 0.55,
                            (false, false) => 0.41,
                        }))
                        .flex()
                        .flex_col()
                        .cursor_pointer();
                    let rtl = right_to_left(&line.words);
                    // The sung line is 5% larger in the full view. The others keep that much narrower, so none of
                    // them wraps differently when its turn comes.
                    let size = look.size * if look.full && active { 1.05 } else { 1. };
                    let room = if look.full && !active { 1. / 1.05 } else { 1. };
                    el = el.w(relative(room * if duet { 0.6 } else { 1. }));
                    if line.right {
                        // A second singer is on the right, as on the web; the left in writing read from the right.
                        if !rtl {
                            el = el.ml_auto().items_end();
                        }
                    }
                    let main = lyric_words(&line.words, now_ms, synced && !line.whole, active, size, line.right, tone, look.full);
                    el = el.child(main);
                    // The web shows background vocals only while their line is sung.
                    if !line.bg.is_empty() && (!look.full || active || !synced) {
                        el = el.child(div().pt(px(2.)).child(lyric_words(
                            &line.bg,
                            now_ms,
                            synced,
                            active,
                            size * 0.73,
                            line.right,
                            tone,
                            look.full,
                        )));
                    }
                    for (extra, share) in [
                        (line.pronunciation.clone().filter(|_| look.pronounce), if look.full { 0.5 } else { 0.46 }),
                        (line.translation.clone().filter(|_| look.translate), if look.full { 0.42 } else { 0.46 }),
                    ]
                    .into_iter()
                    .filter_map(|(text, share)| text.map(|t| (t, share)))
                    {
                        el = el.child(
                            div()
                                .pt(px(look.size * 0.12))
                                .when(rtl != line.right, |d| d.text_right())
                                .text_size(px(look.size * share))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tone(if active || !synced { 0.82 } else { 0.7 }))
                                .child(extra),
                        );
                    }
                    let start = line.start;
                    let mut el = el.on_click(cx.listener(move |app, _, _, cx| {
                        if start >= 0 {
                            app.lyric_held = None;
                            app.seek_to(start, cx);
                        }
                    }));
                    if let Some(writers) = &line.writers {
                        el = el.child(
                            div()
                                .pt(px(look.size * 0.8))
                                .flex()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .text_color(tone(0.64))
                                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(crate::i18n::tr("Written by:")))
                                .child(writers.clone()),
                        );
                    }
                    let wrapped = if look.full {
                        // As the web: idle lines at 40% white (64% under the pointer) with one small blur, and the
                        // whole list fading out at the top 80 px and over the lower half.
                        let fade = self.lyric_scroll.bounds_for_item(ri).map_or(1., |b| {
                            let view = self.lyric_scroll.bounds();
                            let high = f32::from(view.size.height).max(1.);
                            let top = f32::from(b.origin.y) - f32::from(view.origin.y)
                                + f32::from(self.lyric_scroll.offset().y);
                            // By its top edge above, so a line is gone before the edge cuts it; by its middle below.
                            let middle = top + f32::from(b.size.height) / 2.;
                            (top / (80. * scale())).min((high - middle) / (high / 2.)).clamp(0., 1.)
                        });
                        if !synced || active {
                            div().opacity(fade).child(el)
                        } else {
                            div().child(
                                div()
                                    .id(("lyric-idle", ri))
                                    .opacity(fade * 0.625)
                                    .hover(move |s| s.opacity(fade))
                                    .child(div().blur(px(2.)).child(el)),
                            )
                        }
                    } else if !synced || active {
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
fn lyric_words(
    words: &[crate::load::Word],
    now_ms: i64,
    synced: bool,
    active: bool,
    size: f32,
    right: bool,
    lit: fn(f32) -> Rgba,
    full: bool,
) -> Div {
    // (not yet sung, the soft edge of the sweep, sung, a line waiting its turn), and the line height.
    let (unsung, edge, sung, idle) = if full { (0.5, 0.7, 0.92, 0.64) } else { (0.38, 0.66, 1., 0.9) };
    let tall = if full { 1.2 } else { 1.25 };
    let mut line = div().flex().flex_wrap().gap_x(px(size * 0.26));
    let rtl = right_to_left(words);
    let words = breakable(words);
    let words = if rtl {
        std::borrow::Cow::Owned(right_to_left_order(&words))
    } else {
        words
    };
    // A row from the right starts at the right, so its "end", where a second singer's words go, is the left.
    line = if rtl { line.flex_row_reverse() } else { line.flex_row() };
    if right {
        line = line.justify_end();
    }
    let grow = (size / LyricLook::PANEL.size).max(1.);
    for word in words.iter() {
        // A "word" wider than the line (Japanese and Chinese are written without spaces) breaks between syllables.
        let mut w = div().flex().flex_wrap().flex_none().max_w_full();
        w = if rtl { w.flex_row_reverse() } else { w.flex_row() };
        // The lit part of a syllable grows from the side it is read from.
        let lit_part = |share: f32, text: Div| {
            let part = div().absolute().top_0().h_full().w(relative(share)).overflow_hidden().flex();
            if rtl { part.right_0().justify_end() } else { part.left_0() }.child(text.flex_none())
        };
        for syl in word {
            let text = |c: Rgba| {
                div()
                    .text_size(px(size))
                    .font_weight(FontWeight::BOLD)
                    .line_height(px(size * tall))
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
                lit(unsung)
            } else if synced {
                lit(idle)
            } else {
                lit(0.92)
            };
            // A long held syllable ripples letter by letter: each letter fills in its own slot and flares up and
            // back over a second, so the glow travels through the word and trails a few letters behind the fill.
            let letters: Vec<char> = syl.text.chars().collect();
            let held = synced
                && active
                && syl.end - syl.start >= 1000
                && (2..=12).contains(&letters.len())
                && letters_stand_alone(&syl.text);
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
                            .line_height(px(size * tall))
                            .text_color(c)
                            .child(ch.to_string())
                    };
                    let mut cell = div()
                        .relative()
                        .flex_none()
                        .top(px((-2. * (lp * 2.).min(1.) - 0.6 * flare) * grow))
                        .child(glyph(lit(unsung)));
                    if flare > 0.02 {
                        cell = cell.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .opacity(0.85 * flare)
                                .blur(px((3. + 4. * flare) * grow))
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
            let lift = if synced && active {
                -2. * grow * (p * 3.).min(1.)
            } else {
                0.
            };
            let mut cell = div().relative().flex_none().top(px(lift)).child(text(base));
            if synced && active && p > 0. && p < 1. {
                // The soft leading edge of the sweep.
                cell = cell.child(lit_part((p + 0.22).min(1.), text(lit(edge))));
            }
            if synced && active && p > 0. {
                // The lit copy, clipped to how much of the syllable has been sung.
                cell = cell.child(lit_part(p, text(lit(sung))));
            }
            w = w.child(cell);
        }
        line = line.child(w);
    }
    line
}

/// How the lyrics are drawn: in the side panel, or in the full Now Playing view.
#[derive(Clone, Copy)]
pub(super) struct LyricLook {
    pub size: f32,
    /// How far down the view the line being sung sits.
    pub anchor: f32,
    pub pad_top: f32,
    pub pad_bottom: f32,
    pub full: bool,
    pub translate: bool,
    pub pronounce: bool,
    /// White at a strength; the panel follows the look (light or dark), the full view is always dark.
    pub tone: fn(f32) -> Rgba,
}

impl LyricLook {
    pub(super) const PANEL: LyricLook = LyricLook {
        size: 22.,
        anchor: 0.18,
        pad_top: 8.,
        pad_bottom: 220.,
        full: false,
        translate: false,
        pronounce: false,
        tone: white,
    };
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

/// The background of the `n`th row of a list that shades every other one, from the first.
fn row_shade(n: usize) -> gpui::Rgba {
    if n % 2 == 0 { tok(FILL_ROW) } else { rgba(0x00000000) }
}

/// One row of the mixed "Top Results" list: cover, name, "Kind · detail", opens what it is.
fn result_row(loaded: &Loaded, n: usize, item: &Item, cx: &mut Context<App>) -> Stateful<Div> {
    // Library results are the same kinds under "library-".
    let plain = item.kind.trim_start_matches("library-");
    let kind = match plain {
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
    let round = plain == "artists";
    let target = opens(item);
    let play = (plain == "songs").then(|| item.clone());
    let row = div()
        .id(("topres", n))
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(60.))
        .px(px(ROW_INSET))
        .rounded(px(8.))
        .bg(row_shade(n))
        .hover(|s| s.bg(tok(FILL_HOVER)))
        .cursor_pointer()
        .child(super::picture(
            loaded,
            item,
            44.,
            44.,
            false,
            if round { 22. } else { crate::theme::R_THUMB },
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(ink(1.))
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(div().text_size(px(12.)).text_color(white(0.55)).truncate().child(sub)),
        )
        .debug_selector(move || format!("top-row-{n}"))
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(i) = &play {
                app.play_item(i, cx);
            } else if let Some(t) = target.clone() {
                app.open(t, cx);
            }
        }));
    menu_on(row, item, cx)
}

/// The phone app's layout: a tab per kind of result (Top Results, Artists, Albums, Songs, ...), one list at a time.
fn search_tabs(app: &mut App, loaded: &Loaded, cx: &mut Context<App>) -> Div {
    let secs = &loaded.page.sections;
    let sel = app.search_tab.min(secs.len().saturating_sub(1));
    let mut bar = div()
        .flex()
        .flex_row()
        .gap(px(24.))
        .border_b_1()
        .border_color(white(0.1))
        .mb(px(12.));
    for (i, s) in secs.iter().enumerate() {
        let on = i == sel;
        bar = bar.child(
            div()
                .id(("stab", i))
                .pb(px(8.))
                .cursor_pointer()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if on { crate::theme::accent() } else { white(0.6).into() })
                .border_b_2()
                .border_color(if on {
                    gpui::Hsla::from(crate::theme::accent())
                } else {
                    gpui::transparent_black()
                })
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
