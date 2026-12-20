//! The window, laid out like the web player: a 260 px sidebar, the page, and the floating player bar.
//! Sizes, colours and spacing are read from the running web app (see `SHELL.md`).

use std::sync::Arc;

use bad_apple_ampapi::pages::{Item, Section, SectionKind};
use gpui::{
    Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement,
    Render, Rgba, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, rgb,
    rgba, svg,
};

use crate::load::{self, Loaded, Source};

const BLACK: u32 = 0x000000;
const SIDEBAR: u32 = 0x181818;
const SIDEBAR_BORDER: u32 = 0x3b3b3b;
const ACTIVE: u32 = 0x552325;
const PINK: u32 = 0xfb5c74;
const ACCENT: u32 = 0xfc3c44;
const PANEL: u32 = 0x1d1d1f;
const FONT: &str = "SF Pro";

fn text() -> Rgba {
    rgba(0xffffffeb)
}

fn muted() -> Rgba {
    rgba(0xffffffa3)
}

pub struct App {
    source: Source,
    state: State,
    /// Where Back goes.
    trail: Vec<Source>,
    signed_in: bool,
    playlists: Vec<(String, String)>,
    account: String,
    query: String,
    focus: FocusHandle,
}

enum State {
    Loading,
    Ready(Arc<Loaded>),
    Failed(SharedString),
}

impl App {
    pub fn new(source: Source, cx: &mut Context<Self>) -> App {
        let signed_in = load::signed_in();
        let mut app = App {
            source: source.clone(),
            state: State::Loading,
            trail: Vec::new(),
            signed_in,
            playlists: Vec::new(),
            account: load::account_name(),
            query: match &source {
                Source::Search(t) => t.clone(),
                _ => String::new(),
            },
            focus: cx.focus_handle(),
        };
        app.fetch(source, cx);
        if signed_in {
            cx.spawn(async move |this, cx| {
                let list = cx.background_executor().spawn(async { load::playlists() }).await;
                let _ = this.update(cx, |app, cx| {
                    app.playlists = list;
                    cx.notify();
                });
            })
            .detach();
        }
        app
    }

    /// Opens a page and remembers the one left, for Back.
    fn open(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.source != source {
            let from = std::mem::replace(&mut self.source, source.clone());
            self.trail.push(from);
        }
        self.fetch(source, cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.trail.pop() {
            self.fetch(prev, cx);
        }
    }

    fn fetch(&mut self, source: Source, cx: &mut Context<Self>) {
        self.source = source.clone();
        self.state = State::Loading;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load::load(&source).map(Arc::new).map_err(|e| format!("{e:#}")) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.state = match result {
                    Ok(l) => State::Ready(l),
                    Err(e) => State::Failed(e.into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    // ── sidebar ─────────────────────────────────────────────────────────────

    fn nav_row(
        &self,
        id: impl Into<gpui::ElementId>,
        icon: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        target: Source,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .h(px(34.))
            .p(px(3.))
            .rounded(px(8.))
            .cursor_pointer()
            .bg(if active { rgb(ACTIVE) } else { rgb(SIDEBAR) })
            .hover(|s| s.bg(if active { rgb(ACTIVE) } else { rgb(0x242424) }))
            .child(
                svg()
                    .path(format!("icons/{icon}.svg"))
                    .size(px(24.))
                    .flex_none()
                    .ml(px(2.))
                    .text_color(rgb(PINK)),
            )
            .child(
                div()
                    .ml(px(7.))
                    .text_size(px(14.))
                    .text_color(text())
                    .truncate()
                    .child(label.into()),
            )
            .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
    }

    fn section_header(label: &'static str) -> Div {
        div()
            .h(px(36.))
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(muted())
            .child(label)
    }

    fn circle_button(icon: &'static str) -> Div {
        div()
            .size(px(28.))
            .rounded_full()
            .bg(rgb(0x303030))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(format!("icons/{icon}.svg"))
                    .size(px(16.))
                    .text_color(muted()),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.source;
        let mut list = div()
            .id("nav")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(8.));
        list = list
            .child(div().h(px(4.)))
            .child(self.nav_row(
                "n-search",
                "search",
                "Search",
                matches!(s, Source::Landing | Source::Search(_)),
                Source::Landing,
                cx,
            ))
            .child(div().h(px(6.)))
            .child(self.nav_row("n-home", "home", "Home", *s == Source::Home, Source::Home, cx))
            .child(div().h(px(6.)))
            .child(self.nav_row(
                "n-new",
                "new",
                "New",
                matches!(s, Source::New | Source::Charts | Source::Genres | Source::Genre(_)),
                Source::New,
                cx,
            ));
        if self.signed_in {
            list = list.child(Self::section_header("Library"));
            for (i, (kind, icon, label)) in [
                ("recent", "recent", "Recently Added"),
                ("artists", "artists", "Artists"),
                ("albums", "albums", "Albums"),
                ("songs", "songs", "Songs"),
                ("music-videos", "videos", "Music Videos"),
            ]
            .into_iter()
            .enumerate()
            {
                list = list
                    .child(self.nav_row(
                        ("n-lib", i),
                        icon,
                        label,
                        *s == Source::Library(kind),
                        Source::Library(kind),
                        cx,
                    ))
                    .child(div().h(px(6.)));
            }
            list = list
                .child(self.nav_row("n-mfy", "foryou", "Made for You", false, Source::History, cx))
                .child(Self::section_header("Playlists"))
                .child(self.nav_row(
                    "n-allpl",
                    "grid",
                    "All Playlists",
                    *s == Source::Library("playlists"),
                    Source::Library("playlists"),
                    cx,
                ));
            for (i, (id, name)) in self.playlists.iter().enumerate() {
                let active = matches!(s, Source::Playlist(p, _) if p == id);
                list = list.child(div().h(px(6.))).child(self.nav_row(
                    ("n-pl", i),
                    "playlist",
                    name.clone(),
                    active,
                    Source::Playlist(id.clone(), name.clone()),
                    cx,
                ));
            }
        }

        let account = div()
            .h(px(62.))
            .flex_none()
            .px(px(12.))
            .flex()
            .items_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .gap(px(8.))
                    .px(px(10.))
                    .child(div().size(px(24.)).rounded_full().bg(rgb(PINK)))
                    .child(div().text_size(px(14.)).text_color(text()).child(self.account.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(Self::circle_button("mini"))
                    .child(Self::circle_button("download"))
                    .child(Self::circle_button("settings")),
            );

        let nav_arrows = div()
            .flex()
            .gap(px(12.))
            .child(
                Self::circle_button("left")
                    .id("back")
                    .cursor_pointer()
                    .opacity(if self.trail.is_empty() { 0.4 } else { 1.0 })
                    .on_click(cx.listener(|app, _, _, cx| app.back(cx))),
            )
            .child(Self::circle_button("right").opacity(0.4));

        div()
            .w(px(260.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(SIDEBAR_BORDER))
            .child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .px(px(28.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(text())
                            .child("Music"),
                    )
                    .child(nav_arrows),
            )
            .child(list)
            .child(account)
    }

    // ── page ────────────────────────────────────────────────────────────────

    fn search_box(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let shown: SharedString = if focused {
            format!("{}|", self.query).into()
        } else if self.query.is_empty() {
            "Search".into()
        } else {
            self.query.clone().into()
        };
        div()
            .id("search")
            .track_focus(&self.focus)
            .w(px(420.))
            .h(px(36.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(px(10.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { PANEL }))
            .text_size(px(15.))
            .text_color(if self.query.is_empty() && !focused {
                muted()
            } else {
                text()
            })
            .truncate()
            .child(shown)
            .on_click(cx.listener(|app, _, window, cx| {
                window.focus(&app.focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "enter" => {
                        let term = app.query.trim().to_owned();
                        if !term.is_empty() {
                            app.open(Source::Search(term), cx);
                        }
                    }
                    "backspace" => {
                        app.query.pop();
                    }
                    "escape" => app.query.clear(),
                    _ if !k.modifiers.control && !k.modifiers.platform => {
                        if let Some(c) = &k.key_char {
                            app.query.push_str(c);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }))
    }

    fn player_bar(&self) -> Div {
        let icon = |name: &'static str, size: f32| {
            svg()
                .path(format!("icons/{name}.svg"))
                .size(px(size))
                .flex_none()
                .text_color(text())
        };
        div()
            .absolute()
            .bottom(px(20.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(668.))
                    .h(px(56.))
                    .px(px(16.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .bg(rgba(0x262628e6))
                    .border_1()
                    .border_color(rgba(0xffffff1f))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("shuffle", 24.))
                            .child(icon("prev", 24.))
                            .child(icon("play", 24.))
                            .child(icon("next", 24.))
                            .child(icon("repeat", 24.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(56.))
                            .mx(px(16.))
                            .rounded(px(6.))
                            .bg(rgba(0xffffff0d)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(icon("lyrics", 20.))
                            .child(icon("queue", 20.))
                            .child(icon("volume", 22.)),
                    ),
            )
    }
}

// ── drawing a page ──────────────────────────────────────────────────────────

fn art(loaded: &Loaded, item: &Item, hero: bool) -> Option<std::path::PathBuf> {
    let a = if hero {
        item.hero_artwork.as_ref().or(item.artwork.as_ref())
    } else {
        item.artwork.as_ref()
    };
    a.and_then(|a| loaded.art.get(&a.url)).cloned()
}

fn picture(loaded: &Loaded, item: &Item, w: f32, h: f32, hero: bool, radius: f32) -> Div {
    let frame = div().w(px(w)).h(px(h)).flex_none().overflow_hidden().bg(rgb(PANEL));
    let frame = if item.kind == "artists" {
        frame.rounded_full()
    } else {
        frame.rounded(px(radius))
    };
    match art(loaded, item, hero) {
        Some(path) => frame.child(img(path).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover)),
        None => frame,
    }
}

/// The 228 px lockup of the web player: square art, a title, a subtitle.
fn lockup(loaded: &Loaded, item: &Item) -> Div {
    let mut t = div().flex().flex_col().w(px(228.)).mt(px(3.));
    t = t.child(
        div()
            .text_size(px(12.))
            .line_height(px(15.))
            .text_color(text())
            .truncate()
            .child(item.name.clone()),
    );
    if let Some(sub) = &item.subtitle {
        t = t.child(
            div()
                .text_size(px(12.))
                .line_height(px(15.))
                .text_color(muted())
                .truncate()
                .child(sub.clone()),
        );
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(picture(loaded, item, 228., 228., false, 7.))
        .child(t)
}

/// The 277x370 "power swoosh" tile: tall art with its text over the bottom.
fn swoosh(loaded: &Loaded, item: &Item) -> Div {
    let mut texts = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .px(px(16.))
        .pb(px(14.))
        .pt(px(24.))
        .flex()
        .flex_col()
        .bg(rgba(0x00000059));
    texts = texts.child(
        div()
            .text_size(px(13.))
            .line_height(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xffffff))
            .truncate()
            .child(item.name.clone()),
    );
    if let Some(sub) = &item.subtitle {
        texts = texts.child(
            div()
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(rgba(0xffffffd9))
                .truncate()
                .child(sub.clone()),
        );
    }
    div()
        .relative()
        .flex_none()
        .w(px(277.))
        .h(px(370.))
        .child(picture(loaded, item, 277., 370., false, 10.))
        .child(texts)
}

fn clock(ms: i64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn song_row(loaded: &Loaded, n: usize, item: &Item) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(52.))
        .pr(px(40.))
        .child(
            div()
                .w(px(24.))
                .text_size(px(13.))
                .text_color(muted())
                .child(format!("{}", n + 1)),
        )
        .child(picture(loaded, item, 40., 40., false, 4.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(text())
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted())
                        .truncate()
                        .child(item.subtitle.clone().unwrap_or_default()),
                ),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(muted())
                .child(item.duration_ms.map(clock).unwrap_or_default()),
        )
}

/// What a tile opens, where there is a page for it.
fn opens(item: &Item) -> Option<Source> {
    match item.kind.as_str() {
        "genres" => Some(Source::Genre(item.id.clone())),
        "library-playlists" => Some(Source::Playlist(item.id.clone(), item.name.clone())),
        _ => None,
    }
}

fn shelf_title(title: &str, more: bool) -> Div {
    let mut t = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(22.))
        .text_size(px(17.))
        .line_height(px(22.))
        .font_weight(FontWeight::BOLD)
        .text_color(text())
        .child(title.to_owned());
    if more {
        t = t.child(svg().path("icons/chev.svg").size(px(16.)).text_color(muted()));
    }
    t
}

fn section(loaded: &Loaded, index: usize, s: &Section, cx: &mut Context<App>) -> Div {
    let mut block = div().flex().flex_col().pl(px(40.)).mb(px(34.));
    if let Some(title) = &s.title {
        block = block.child(shelf_title(title, s.has_more));
    }
    let gap = px(if s.kind == SectionKind::Hero { 9. } else { 13. });
    let items = s.items.iter().take(30);
    match s.kind {
        SectionKind::List => {
            let mut col = div().flex().flex_col().mt(gap);
            for (n, i) in items.take(25).enumerate() {
                col = col.child(song_row(loaded, n, i));
            }
            block.child(col)
        }
        SectionKind::Banner => block.child(
            div()
                .mt(gap)
                .text_color(muted())
                .child(s.subtitle.clone().unwrap_or_default()),
        ),
        SectionKind::Links => {
            let mut col = div().flex().flex_col().gap(px(4.)).mt(gap);
            for i in items {
                col = col.child(div().text_color(rgb(PINK)).child(i.name.clone()));
            }
            block.child(col)
        }
        kind => {
            let mut row = div()
                .id(("row", index))
                .flex()
                .flex_row()
                .gap(px(20.))
                .mt(gap)
                .pr(px(40.))
                .overflow_x_scroll();
            for (n, i) in items.enumerate() {
                let tile = match kind {
                    SectionKind::Hero => swoosh(loaded, i),
                    _ => lockup(loaded, i),
                };
                row = row.child(match opens(i) {
                    Some(target) => tile
                        .id(("tile", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                        .into_any_element(),
                    None => tile.into_any_element(),
                });
            }
            block.child(row)
        }
    }
}

fn page_title(source: &Source, page_title: &str) -> String {
    match source {
        Source::Landing | Source::Search(_) => "Search".into(),
        _ if !page_title.is_empty() => page_title.to_owned(),
        _ => String::new(),
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = matches!(self.source, Source::Landing | Source::Search(_));
        let mut page = div()
            .id("page")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .pb(px(100.));
        match &self.state {
            State::Loading => page = page.child(div().pl(px(40.)).pt(px(32.)).text_color(muted()).child("Loading…")),
            State::Failed(e) => {
                page = page.child(div().pl(px(40.)).pt(px(32.)).text_color(rgb(ACCENT)).child(e.clone()))
            }
            State::Ready(l) => {
                page = page.child(
                    div()
                        .pl(px(40.))
                        .pt(px(32.))
                        .mb(px(40.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(34.))
                                .line_height(px(40.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(text())
                                .child(page_title(&self.source, &l.page.title)),
                        ),
                );
                if l.page.sections.is_empty() {
                    page = page.child(div().pl(px(40.)).text_color(muted()).child("Nothing here."));
                }
                for (i, s) in l.page.sections.iter().enumerate() {
                    page = page.child(section(l, i, s, cx));
                }
            }
        }
        // The search page keeps its box at the top whatever is loading.
        let page = if searching {
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .pl(px(40.))
                        .pt(px(14.))
                        .pb(px(6.))
                        .flex_none()
                        .child(self.search_box(window, cx)),
                )
                .child(div().flex_1().min_h_0().child(page))
                .into_any_element()
        } else {
            page.into_any_element()
        };
        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(rgb(BLACK))
            .font_family(FONT)
            .text_size(px(13.))
            .text_color(text())
            .child(self.sidebar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(page)
                    .child(self.player_bar()),
            )
    }
}
