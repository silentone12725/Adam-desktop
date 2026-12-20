//! The window: a tab bar over a scrolling page of sections.

use std::sync::Arc;

use bad_apple_ampapi::pages::{Item, Section, SectionKind};
use gpui::{
    Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, rgb,
};

use crate::load::{self, Loaded, Source};

const BG: u32 = 0x000000;
const PANEL: u32 = 0x1c1c1e;
const TEXT: u32 = 0xffffff;
const MUTED: u32 = 0x8e8e93;
const ACCENT: u32 = 0xfc3c44;
const CARD: f32 = 160.0;

pub struct App {
    source: Source,
    state: State,
    signed_in: bool,
    /// What is typed in the search box, and whether the box has the keyboard.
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
        let mut app = App {
            source: source.clone(),
            state: State::Loading,
            signed_in: load::signed_in(),
            query: match &source {
                Source::Search(t) => t.clone(),
                _ => String::new(),
            },
            focus: cx.focus_handle(),
        };
        app.open(source, cx);
        app
    }

    fn open(&mut self, source: Source, cx: &mut Context<Self>) {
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

    fn tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_6()
            .pt_3()
            .pb_2()
            .bg(rgb(BG));
        bar = bar.child(
            div()
                .text_color(rgb(ACCENT))
                .font_weight(FontWeight::BOLD)
                .text_xl()
                .mr_4()
                .child("Adam"),
        );
        for (i, (label, source, needs_user)) in Source::tabs().into_iter().enumerate() {
            if needs_user && !self.signed_in {
                continue;
            }
            let active = self.source.is_under(&source);
            bar = bar.child(
                div()
                    .id(("tab", i))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if active { PANEL } else { BG }))
                    .text_color(rgb(if active { TEXT } else { MUTED }))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child(label)
                    .on_click(cx.listener(move |app, _, _, cx| app.open(source.clone(), cx))),
            );
        }
        bar.child(div().flex_1()).child(self.search_box(window, cx))
    }

    /// The Library's own tabs.
    fn library_tabs(&self, cx: &mut Context<Self>) -> Option<Div> {
        let Source::Library(current) = &self.source else {
            return None;
        };
        let mut bar = div().flex().flex_row().gap_2().px_6().pb_2();
        for (i, (kind, label)) in load::LIBRARY.iter().enumerate() {
            let active = current == kind;
            let kind: &'static str = kind;
            bar = bar.child(
                div()
                    .id(("lib", i))
                    .px_3()
                    .py_0p5()
                    .rounded_full()
                    .cursor_pointer()
                    .text_sm()
                    .bg(rgb(if active { ACCENT } else { PANEL }))
                    .text_color(rgb(TEXT))
                    .child(*label)
                    .on_click(cx.listener(move |app, _, _, cx| app.open(Source::Library(kind), cx))),
            );
        }
        Some(bar)
    }

    /// A text box: click it, type, press Enter.
    fn search_box(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let shown: SharedString = if self.query.is_empty() && !focused {
            "Search".into()
        } else if focused {
            format!("{}|", self.query).into()
        } else {
            self.query.clone().into()
        };
        div()
            .id("search")
            .track_focus(&self.focus)
            .w(px(260.))
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { PANEL }))
            .text_color(rgb(if self.query.is_empty() && !focused { MUTED } else { TEXT }))
            .truncate()
            .cursor_text()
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
}

fn art(loaded: &Loaded, item: &Item, hero: bool) -> Option<std::path::PathBuf> {
    let a = if hero {
        item.hero_artwork.as_ref().or(item.artwork.as_ref())
    } else {
        item.artwork.as_ref()
    };
    a.and_then(|a| loaded.art.get(&a.url)).cloned()
}

fn picture(loaded: &Loaded, item: &Item, w: f32, h: f32, hero: bool, round: bool) -> Div {
    let frame = div().w(px(w)).h(px(h)).flex_none().overflow_hidden().bg(rgb(PANEL));
    let frame = if round {
        frame.rounded_full()
    } else {
        frame.rounded_lg()
    };
    match art(loaded, item, hero) {
        Some(path) => frame.child(img(path).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover)),
        None => frame,
    }
}

fn card(loaded: &Loaded, item: &Item, w: f32, h: f32, hero: bool) -> Div {
    let round = item.kind == "artists";
    let mut text = div().flex().flex_col().w(px(w)).mt_2();
    text = text.child(
        div()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(TEXT))
            .truncate()
            .child(item.name.clone()),
    );
    if let Some(sub) = &item.subtitle {
        text = text.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(sub.clone()));
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(picture(loaded, item, w, h, hero, round))
        .child(text)
}

/// The genre a card opens, for the genre tiles.
fn genre_of(item: &Item) -> Option<String> {
    (item.kind == "genres").then(|| item.id.clone())
}

fn clock(ms: i64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn list_row(loaded: &Loaded, n: usize, item: &Item) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .px_2()
        .py_1()
        .rounded_md()
        .hover(|s| s.bg(rgb(PANEL)))
        .child(div().w(px(24.)).text_color(rgb(MUTED)).child(format!("{}", n + 1)))
        .child(picture(loaded, item, 44.0, 44.0, false, false))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_color(rgb(TEXT)).truncate().child(item.name.clone()))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(item.subtitle.clone().unwrap_or_default()),
                ),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(MUTED))
                .child(item.duration_ms.map(clock).unwrap_or_default()),
        )
}

fn section(loaded: &Loaded, index: usize, s: &Section, cx: &mut Context<App>) -> Div {
    let mut block = div().flex().flex_col().gap_3().px_6().py_3();
    if let Some(title) = &s.title {
        block = block.child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(TEXT))
                .child(title.clone()),
        );
    }
    let items = s.items.iter().take(30);
    match s.kind {
        SectionKind::List => {
            let mut col = div().flex().flex_col();
            for (n, i) in items.take(10).enumerate() {
                col = col.child(list_row(loaded, n, i));
            }
            block.child(col)
        }
        SectionKind::Banner => block.child(
            div()
                .text_color(rgb(MUTED))
                .child(s.subtitle.clone().unwrap_or_default()),
        ),
        SectionKind::Links => {
            let mut col = div().flex().flex_col().gap_1();
            for i in items {
                col = col.child(div().text_color(rgb(ACCENT)).child(i.name.clone()));
            }
            block.child(col)
        }
        kind => {
            let (w, h, hero) = match kind {
                SectionKind::Hero => (420.0, 236.0, true),
                SectionKind::Bricks => (CARD * 1.4, CARD * 0.9, false),
                _ => (CARD, CARD, false),
            };
            let mut row = div()
                .flex()
                .flex_row()
                .gap_4()
                .pb_2()
                .id(("row", index))
                .overflow_x_scroll();
            for (n, i) in items.enumerate() {
                let c = card(loaded, i, w, h, hero);
                row = row.child(match genre_of(i) {
                    Some(id) => c
                        .id(("card", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(Source::Genre(id.clone()), cx)))
                        .into_any_element(),
                    None => c.into_any_element(),
                });
            }
            block.child(row)
        }
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.state {
            State::Loading => div().p_6().text_color(rgb(MUTED)).child("Loading…").into_any_element(),
            State::Failed(e) => div().p_6().text_color(rgb(ACCENT)).child(e.clone()).into_any_element(),
            State::Ready(l) => {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .id("page")
                    .size_full()
                    .overflow_y_scroll()
                    .pb_8();
                if l.page.sections.is_empty() {
                    col = col.child(div().p_6().text_color(rgb(MUTED)).child("Nothing here."));
                }
                for (i, s) in l.page.sections.iter().enumerate() {
                    col = col.child(section(l, i, s, cx));
                }
                col.into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.tabs(window, cx))
            .children(self.library_tabs(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}
