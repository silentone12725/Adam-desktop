//! Opening files from disk: the chooser, drag and drop, and what a file says of itself once it plays.

use std::path::PathBuf;
use std::sync::Arc;

use crate::load::{Loaded, Source};
use crate::theme::*;
use gpui::AppContext;
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, Div, FontWeight, InteractiveElement, ObjectFit, ParentElement, PathPromptOptions, Stateful,
    StatefulInteractiveElement, Styled, StyledImage, Window, IntoElement, div, img, px, rgb, rgba,
};

use super::figma::{SONG_ROW, glass, icon, rows_near, table_cols, table_head_with, table_row, white};
use super::{App, clock, scale};
use bad_apple_ampapi::pages::{Artwork, Item, Page, Section};

impl App {
    /// Queues `paths` (one brings its folder along) and starts.
    pub(super) fn open_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.open_files_at(paths, None, cx);
    }

    /// As `open_files`, starting at `start` when it is one of them.
    fn open_files_at(&mut self, paths: Vec<PathBuf>, start: Option<String>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (songs, at, left_out) = cx
                .background_executor()
                .spawn(async move { crate::local::queue_for(&paths) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if left_out {
                    app.show_toast(crate::i18n::tr("Only sound and video files can be played"), cx);
                }
                let at = start.and_then(|id| songs.iter().position(|s| s.id == id)).unwrap_or(at);
                let Some(first) = songs.get(at).cloned() else { return };
                app.open_list(songs, at, None);
                app.start_track(&first, cx);
            });
        })
        .detach();
    }

    pub(super) fn choose_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |app, cx| app.open_files(paths, cx));
            }
        })
        .detach();
    }

    /// Fills in a local song's tags, length and cover, in the player and in the queue.
    pub(super) fn describe_local(&mut self, item: &Item, cx: &mut Context<Self>) {
        let Some(path) = crate::local::path_of(&item.id).map(PathBuf::from) else { return };
        let id = item.id.clone();
        cx.spawn(async move |this, cx| {
            let d = cx.background_executor().spawn(async move { crate::local::details(&path) }).await;
            let _ = this.update(cx, |app, cx| {
                for q in app.queue.iter_mut().filter(|q| q.id == id) {
                    q.name = d.name.clone().unwrap_or_else(|| q.name.clone());
                    q.subtitle = d.subtitle.clone().or_else(|| q.subtitle.take());
                    q.album = d.album.clone().or_else(|| q.album.take());
                    q.duration_ms = Some(d.duration_ms).filter(|&v| v > 0).or(q.duration_ms);
                }
                let Some(n) = app.now.as_mut().filter(|n| n.id == id) else { return };
                if let Some(name) = d.name {
                    n.name = name;
                }
                if let Some(subtitle) = d.subtitle {
                    n.subtitle = subtitle;
                }
                if n.len_ms <= 0 {
                    n.len_ms = d.duration_ms;
                }
                if let Some(art) = d.art {
                    n.art = Some(art);
                    // The full view's large cover is fetched once per song: again, now that there is one.
                    app.np.of.clear();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_folders(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |app, cx| {
                    crate::local::add_folders(paths);
                    app.rescan_local(cx);
                });
            }
        })
        .detach();
    }

    /// Looks through the folders again, keeping what is on screen until the answer is in.
    fn rescan_local(&mut self, cx: &mut Context<Self>) {
        if self.source == Source::Local {
            self.live = true;
            self.local_tags.clear();
            self.local_page = None;
            self.fetch(Source::Local, cx);
        }
    }

    /// The Local Files page, as cards to step through or as the folder tree beside a table of a folder's files; while
    /// something is typed in its search box, what is found in all of them.
    pub(super) fn local_body(&mut self, loaded: &Loaded, window: &Window, cx: &mut Context<Self>) -> Div {
        let sections = &loaded.page.sections;
        let at = self
            .local_at
            .as_deref()
            .and_then(|id| sections.iter().position(|s| s.id == id));
        self.local_fill_index(&loaded.page, cx);
        if self.local_searching() {
            self.local_results(sections, window, cx)
        } else if cards_view() {
            self.local_cards(sections, at, window, cx)
        } else {
            // Until one is chosen, the first folder that has files in it.
            let at = at.or_else(|| sections.iter().position(|s| !s.items.is_empty())).or((!sections.is_empty()).then_some(0));
            self.local_table(sections, at, window, cx)
        }
    }

    /// The folders looked in as cards; a folder opens into cards of what is in it, with the way back above. The cards are
    /// the library's: a square cover (16:9 for a video, as music videos are drawn) with its name under it.
    fn local_cards(&mut self, sections: &[Section], at: Option<usize>, window: &Window, cx: &mut Context<Self>) -> Div {
        // The way here, outermost first.
        let mut way = Vec::new();
        if let Some(mut s) = at {
            way.push(s);
            while depth(sections, s) > 0 {
                let Some(up) = (0..s).rev().find(|&p| depth(sections, p) < depth(sections, s)) else { break };
                way.push(up);
                s = up;
            }
            way.reverse();
        }
        let mut crumbs = div().flex().flex_row().flex_wrap().items_center().gap(px(6.)).pb(px(14.)).text_size(px(13.));
        let steps = std::iter::once((None, crate::i18n::tr("Local Files").to_string())).chain(
            way.iter().map(|&s| (Some(sections[s].id.clone()), sections[s].title.clone().unwrap_or_default())),
        );
        for (n, (to, name)) in steps.enumerate() {
            if n > 0 {
                crumbs = crumbs.child(icon("right", 10., white(0.45)));
            }
            crumbs = crumbs.child(
                div()
                    .id(("local-crumb", n))
                    .debug_selector(move || format!("local-crumb-{n}"))
                    .cursor_pointer()
                    .font_weight(if n == way.len() { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(if n == way.len() { tok(LABEL) } else { white(0.6) })
                    .child(name)
                    .on_click(cx.listener(move |app, _, _, cx| app.local_go(to.clone(), cx))),
            );
        }

        let folders: Vec<usize> = match at {
            None => (0..sections.len()).filter(|&s| depth(sections, s) == 0).collect(),
            Some(s) => (s + 1..sections.len())
                .take_while(|&c| depth(sections, c) > depth(sections, s))
                .filter(|&c| depth(sections, c) == depth(sections, s) + 1)
                .collect(),
        };
        let files = at.map_or(&[][..], |s| &sections[s].items);
        self.local_read_tags(files, cx);
        let (videos, others): (Vec<&Item>, Vec<&Item>) = files.iter().partition(|i| i.kind == "localvideo");
        // Folders, then songs and pictures, and at the top one more to add a folder.
        let squares = folders.len() + others.len() + usize::from(at.is_none());

        let side = super::figma::side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
        let room = self.view_w - if side { 213. } else { 0. } - 72.;
        let offset = f32::from(self.page_scroll.offset().y) / scale();
        let seen = f32::from(window.viewport_size().height) / scale();
        let mut body = div().flex().flex_col().w_full();
        let mut above = 110.;
        let mut n = 0;
        // The least a card may be wide, and its height for each unit of width; the cards then widen to fill the row.
        for (count, least, shape, video) in [(squares, 200., 1., false), (videos.len(), 300., 9. / 16., true)] {
            if count == 0 {
                continue;
            }
            const SPACE: f32 = 20.;
            let per_row = (((room + SPACE) / (least + SPACE)) as usize).max(1);
            // Rounded down, so that the last card of a row is never pushed past the edge.
            let wide = ((room - (per_row - 1) as f32 * SPACE) / per_row as f32).floor().max(1.);
            let high = (wide * shape).round();
            let row_high = high + 40. + SPACE;
            let total = count.div_ceil(per_row);
            // Only the rows of cards near the window are built; the others are gaps of the same height.
            let rows = rows_near(total, row_high, above, offset, seen);
            let gap = |n: usize| div().w_full().flex_none().h(px(n as f32 * row_high));
            body = body.child(gap(rows.start));
            for row in rows.clone() {
                let mut line = div().flex().flex_row().gap(px(SPACE)).h(px(row_high)).flex_none();
                for i in (0..count).skip(row * per_row).take(per_row) {
                    let number = n + i;
                    line = line.child(if video {
                        self.local_file_card(videos[i], number, wide, high, files, cx)
                    } else if let Some(&f) = folders.get(i) {
                        let id = sections[f].id.clone();
                        super::figma::menu_on(card(number, wide, high), &folder_item(&sections[f]), cx)
                            .child(
                                cover(wide, high)
                                    .child(icon("folder", 56., crate::theme::accent()))
                                    .child(blur_button(f, i, sections, "cover", cx).absolute().top(px(8.)).left(px(8.)).bg(tok(FILL_ROW)))
                                    .child(hide_button(f, i, sections, "cover", cx).absolute().top(px(8.)).left(px(34.)).bg(tok(FILL_ROW)))
                                    .children(at.is_none().then(|| {
                                        remove_cross(f, i, sections, cx)
                                            .absolute()
                                            .top(px(8.))
                                            .right(px(8.))
                                            .bg(tok(FILL_ROW))
                                    })),
                            )
                            .child(words(sections[f].title.clone().unwrap_or_default(), inside(sections, f)))
                            .on_click(cx.listener(move |app, _, _, cx| app.local_go(Some(id.clone()), cx)))
                    } else if let Some(item) = others.get(i - folders.len()) {
                        self.local_file_card(item, number, wide, high, files, cx)
                    } else {
                        card(number, wide, high)
                            .debug_selector(|| "local-add".into())
                            .child(cover(wide, high).child(icon("plus", 34., white(0.6))))
                            .child(words(crate::i18n::tr("Add Folder").to_string(), String::new()))
                            .on_click(cx.listener(|app, _, _, cx| app.choose_folders(cx)))
                    });
                }
                body = body.child(line);
            }
            body = body.child(gap(total - rows.end));
            above += total as f32 * row_high;
            n += count;
        }
        // At the top the page's title says where this is.
        let hidden = at.is_none().then(|| hidden_list(self.local_hidden_open, cx)).flatten().map(|l| l.max_w(px(320.)));
        div().flex().flex_col().w_full().children(at.map(|_| crumbs)).child(body).children(hidden)
    }

    /// One file as a card: its cover or thumbnail, its name, and who made it.
    fn local_file_card(
        &self,
        item: &Item,
        n: usize,
        wide: f32,
        high: f32,
        files: &[Item],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tags = self.local_tags.get(&item.id).and_then(Option::as_ref);
        let name = tags.and_then(|t| t.name.clone()).unwrap_or_else(|| item.name.clone());
        let note = tags
            .and_then(|t| t.artist.clone().or_else(|| (t.duration_ms > 0 && item.kind == "localvideo").then(|| clock(t.duration_ms))))
            .unwrap_or_default();
        let art = tags.and_then(|t| shown(&item.id, t));
        let sound = item.kind == crate::local::KIND;
        let cover = cover(wide, high).map(|c| match art {
            Some(path) => c.child(
                img(path).w(px(wide)).h(px(high)).rounded(px(crate::theme::R_ART)).object_fit(ObjectFit::Cover),
            ),
            None => c.child(icon(glyph(item), 44., white(0.18))),
        });
        // The library's play mark, shown while the pointer is on the card.
        let cover = cover.child(
            div()
                .absolute()
                .left(px(10.))
                .bottom(px(10.))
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
                .child(icon("play", 14., rgb(0xffffff))),
        );
        let (id, all) = (item.id.clone(), sounds(files.iter()));
        super::figma::menu_on(card(n, wide, high), item, cx)
            .child(cover)
            .child(words(name, note))
            .on_click(cx.listener(move |app, _, _, cx| app.local_open_file(&id, sound, all.clone(), cx)))
    }

    /// The folder tree at the left and the chosen folder's files at the right, laid out as the Songs page.
    fn local_table(&mut self, sections: &[Section], at: Option<usize>, window: &Window, cx: &mut Context<Self>) -> Div {
        const ROW: f32 = 30.;
        let tree_w = tree_width(self.local_tree_w, self.view_w);
        // The folders shown: those inside an open one. The chosen folders start open, those inside closed.
        let open = |s: usize| (depth(sections, s) == 0) != self.local_toggled.contains(&sections[s].id);
        let mut shown = Vec::new();
        let mut hidden_below = None;
        for s in 0..sections.len() {
            if hidden_below.is_some_and(|d| depth(sections, s) > d) {
                continue;
            }
            hidden_below = (!open(s)).then(|| depth(sections, s));
            shown.push(s);
        }

        // Only the rows near the window are built; the others are gaps of the same height.
        let offset = f32::from(self.page_scroll.offset().y) / scale();
        let seen = f32::from(window.viewport_size().height) / scale();
        let gap = |n: usize, row: f32| div().w_full().flex_none().h(px(n as f32 * row));
        let line = |id: (&'static str, usize)| {
            div()
                .id(id)
                .debug_selector(move || format!("{}-{}", id.0, id.1))
                .h(px(ROW))
                .flex_none()
                .w_full()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(R_CONTROL))
                .text_size(px(13.))
                .text_color(tok(LABEL))
                .cursor_pointer()
                .hover(|s| s.bg(tok(FILL_HOVER)))
        };

        let near = rows_near(shown.len(), ROW, 70., offset, seen);
        let mut tree = div()
            .w(px(tree_w))
            .flex_none()
            .flex()
            .flex_col()
            .pr(px(8.))
            .child(
                line(("local-add", 0))
                    .debug_selector(|| "local-add".into())
                    .h(px(52.))
                    .text_color(white(0.6))
                    .child(icon("plus", 12., white(0.6)))
                    .child(crate::i18n::tr("Add Folder").to_string())
                    .on_click(cx.listener(|app, _, _, cx| app.choose_folders(cx))),
            )
            .child(gap(near.start, ROW));
        for (n, &s) in shown.iter().enumerate().take(near.end).skip(near.start) {
            let id = sections[s].id.clone();
            let toggled = id.clone();
            let inner = sections.get(s + 1).is_some_and(|_| depth(sections, s + 1) > depth(sections, s));
            let chevron = div()
                .id(("local-fold", n))
                .debug_selector(move || format!("local-fold-{n}"))
                .w(px(14.))
                .flex_none()
                .children(inner.then(|| icon(if open(s) { "chevdown" } else { "right" }, 11., white(0.6))))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    if !app.local_toggled.remove(&toggled) {
                        app.local_toggled.insert(toggled.clone());
                    }
                    cx.notify();
                }));
            tree = tree.child(
                super::figma::menu_on(line(("local-row", n)), &folder_item(&sections[s]), cx)
                    .pl(px(4. + 14. * depth(sections, s).min(8) as f32))
                    .when(at == Some(s), |d| d.bg(tok(FILL_HOVER)))
                    .child(chevron)
                    .child(icon("folder", 15., crate::theme::accent()))
                    .child(div().flex_1().min_w_0().truncate().child(sections[s].title.clone().unwrap_or_default()))
                    .group("folder")
                    .child(blur_button(s, n, sections, "folder", cx))
                    .child(hide_button(s, n, sections, "folder", cx))
                    .children((depth(sections, s) == 0).then(|| remove_cross(s, n, sections, cx)))
                    .on_click(cx.listener(move |app, _, _, cx| app.local_go(Some(id.clone()), cx))),
            );
        }
        tree = tree.child(gap(shown.len() - near.end, ROW)).children(hidden_list(self.local_hidden_open, cx));

        let found = at.map(|s| {
            let loaded = self.local_songs(sections, s);
            // The Songs page's own order.
            let order = self.songs_order(&loaded.page);
            (loaded, order)
        });
        // Tags and pictures are read for the rows near the window only: a folder may hold thousands below it.
        if let Some((loaded, order)) = &found {
            let items = loaded.page.sections.first().map_or(&[][..], |s| &s.items);
            let near = rows_near(order.len(), SONG_ROW, 120., offset, seen);
            let near: Vec<Item> = order[near].iter().map(|&i| items[i as usize].clone()).collect();
            self.local_read_tags(&near, cx);
        }
        let table = self.local_list(found, tree_w + DIVIDER, window, cx);
        // The line between the two, with room to either side to take hold of it by.
        let divider = div()
            .id("local-divider")
            .debug_selector(|| "local-divider".into())
            .w(px(DIVIDER))
            .flex_none()
            .self_stretch()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .group("divider")
            .child(div().w(px(1.)).h_full().bg(tok(SEPARATOR)).group_hover("divider", |s| s.bg(crate::theme::accent())))
            .on_drag(TreeDrag, |_, _, _, cx| cx.new(|_| TreeDrag));
        div()
            .flex()
            .flex_row()
            .items_start()
            .w_full()
            // Followed wherever the pointer goes, once the divider is held.
            .on_drag_move(cx.listener(|app, e: &gpui::DragMoveEvent<TreeDrag>, _, cx| {
                let at = f32::from(e.event.position.x - e.bounds.left()) / scale() - DIVIDER / 2.;
                app.local_tree_w = tree_width(at, app.view_w);
                cx.notify();
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|app, _, _, _| app.keep_tree_width()))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|app, _, _, _| app.keep_tree_width()))
            .child(tree)
            .child(divider)
            .child(table)
    }

    /// Saves the folder tree's width, when a drag has changed it.
    fn keep_tree_width(&self) {
        let w = f64::from(self.local_tree_w.round());
        if crate::prefs::get_f64(TREE_PREF).unwrap_or(f64::from(TREE_WIDTH)) != w {
            crate::prefs::set(TREE_PREF, serde_json::json!(w));
        }
    }

    /// The Songs table of local files: its headings, and `found`'s rows in the order given. `beside` is the width taken
    /// by what stands at its left.
    fn local_list(
        &mut self,
        found: Option<(Arc<Loaded>, Arc<Vec<u32>>)>,
        beside: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let offset = f32::from(self.page_scroll.offset().y) / scale();
        let seen = f32::from(window.viewport_size().height) / scale();
        let gap = |n: usize| div().w_full().flex_none().h(px(n as f32 * SONG_ROW));
        let side = super::figma::side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
        let cols = table_cols(self.view_w - if side { 213. } else { 0. } - 72. - beside);
        // A click on a column's heading sorts by it, a second one the other way round (Finder's lists).
        let (by, rising) = self.songs_sort;
        let head = table_head_with(cols, |col, cell| {
            cell.id(("local-sort", usize::from(col)))
                .debug_selector(move || format!("local-sort-{col}"))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(4.))
                .when(by == col, |d| {
                    d.text_color(tok(LABEL)).child(div().text_size(px(8.)).child(if rising { "▲" } else { "▼" }))
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.songs_sort = (col, by != col || !rising);
                    cx.notify();
                }))
                .into_any_element()
        });
        let mut table = div().flex_1().min_w_0().flex().flex_col().child(head);
        if let Some((loaded, order)) = found {
            let items = loaded.page.sections.first().map_or(&[][..], |s| &s.items);
            let all = sounds(order.iter().map(|&i| &items[i as usize]));
            let near = rows_near(order.len(), SONG_ROW, 120., offset, seen);
            table = table.child(gap(near.start));
            for (n, item) in order
                .iter()
                .enumerate()
                .take(near.end)
                .skip(near.start)
                .map(|(n, &i)| (n, &items[i as usize]))
            {
                let (id, sound, all) = (item.id.clone(), item.kind == crate::local::KIND, all.clone());
                table = table.child(
                    super::figma::menu_on(table_row(&loaded, item, n % 2 == 0, cols, false, None, cx), item, cx)
                        .id(("local-file", n))
                        .debug_selector(move || format!("local-file-{n}"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.local_open_file(&id, sound, all.clone(), cx))),
                );
            }
            table = table.child(gap(order.len() - near.end));
        }
        table
    }

    /// Whether the Local Files page is showing search results.
    pub(super) fn local_searching(&self) -> bool {
        self.source == Source::Local && !self.songs_q.trim().is_empty()
    }

    /// The files of every listed folder that the search box's words find, as a table of songs.
    fn local_results(&mut self, sections: &[Section], window: &Window, cx: &mut Context<Self>) -> Div {
        let q = self.songs_q.trim().to_lowercase();
        let (col, rising) = self.songs_sort;
        // No folder's path holds a NUL, so this is no folder's id.
        let key = format!("\0{col} {rising} {q}");
        let loaded = match &self.local_page {
            Some((id, loaded)) if *id == key => loaded.clone(),
            _ => {
                // A folder chosen twice over (itself, and one it is in) lists its files twice.
                let mut had = std::collections::HashSet::new();
                let found = sections
                    .iter()
                    .flat_map(|s| &s.items)
                    .filter(|i| {
                        crate::local::path_of(&i.id).is_some_and(|p| {
                            crate::local::matches(p, p.to_str().and_then(|p| self.local_index.get(p)), &q)
                        }) && had.insert(i.id.as_str())
                    })
                    .cloned()
                    .collect();
                let section = Section {
                    id: key.clone(),
                    items: found,
                    ..sections.first().cloned().unwrap_or_else(no_section)
                };
                let loaded = self.local_page_of(&section, true);
                self.local_page = Some((key, loaded.clone()));
                loaded
            }
        };
        let items = loaded.page.sections.first().map_or(&[][..], |s| &s.items);
        let order = Arc::new((0..items.len() as u32).collect::<Vec<_>>());
        // Thumbnails are made for the rows near the window only.
        let offset = f32::from(self.page_scroll.offset().y) / scale();
        let seen = f32::from(window.viewport_size().height) / scale();
        let near = rows_near(items.len(), SONG_ROW, 120., offset, seen);
        self.local_read_tags(&items[near], cx);
        let none = items.is_empty();
        let table = self.local_list(Some((loaded, order)), 0., window, cx);
        div().flex().flex_col().w_full().child(table).children(none.then(|| {
            div()
                .debug_selector(|| "local-no-matches".into())
                .py(px(24.))
                .text_size(px(13.))
                .text_color(white(0.6))
                .child(crate::i18n::tr("No matches"))
        }))
    }

    /// Reads into the search index the tags of the listed files it lacks, in the background, saving as it goes.
    fn local_fill_index(&mut self, page: &Arc<Page>, cx: &mut Context<Self>) {
        if self
            .local_indexing
            .as_ref()
            .is_some_and(|(of, _)| Arc::ptr_eq(of, page))
        {
            return;
        }
        self.local_page = None;
        let listing = page.clone();
        // Held in the app: a new listing drops this task and starts another.
        let task = cx.spawn(async move |this, cx| {
            let (mut index, mut wanted, mut unsaved) = cx
                .background_executor()
                .spawn(async move {
                    let mut index = crate::local::load_index();
                    let pruned = crate::local::prune_index(&mut index);
                    let wanted: Vec<String> = listing
                        .sections
                        .iter()
                        .flat_map(|s| &s.items)
                        .filter_map(|i| crate::local::path_of(&i.id)?.to_str())
                        .filter(|p| crate::local::is_stale(&index, p))
                        .map(str::to_owned)
                        .collect();
                    (index, wanted, usize::from(pruned))
                })
                .await;
            let kept = index.clone();
            let _ = this.update(cx, |app, cx| {
                app.local_index = kept;
                app.local_page = None;
                cx.notify();
            });
            while !wanted.is_empty() {
                let few: Vec<String> = wanted.drain(..wanted.len().min(8)).collect();
                let read = cx
                    .background_executor()
                    .spawn(async move {
                        few.into_iter()
                            .filter_map(|p| crate::local::read_entry(&p).map(|e| (p, e)))
                            .collect::<Vec<_>>()
                    })
                    .await;
                unsaved += read.len();
                index.extend(read.iter().cloned());
                let shown = this.update(cx, |app, cx| {
                    app.local_index.extend(read);
                    if app.local_searching() {
                        app.local_page = None;
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    break;
                }
                if unsaved >= 200 && !wanted.is_empty() {
                    let now = index.clone();
                    cx.background_executor()
                        .spawn(async move { crate::local::save_index(&now) })
                        .await;
                    unsaved = 0;
                }
            }
            if unsaved > 0 {
                cx.background_executor()
                    .spawn(async move { crate::local::save_index(&index) })
                    .await;
            }
        });
        self.local_indexing = Some((page.clone(), task));
    }

    /// A folder's files, with those of the folders inside it, as the Songs table takes them, with what their tags say
    /// so far.
    fn local_songs(&mut self, sections: &[Section], s: usize) -> Arc<Loaded> {
        let section = &sections[s];
        if let Some((id, loaded)) = &self.local_page
            && *id == section.id
        {
            return loaded.clone();
        }
        let below = sections[s + 1..].iter().take_while(|c| level(c) > depth(sections, s));
        let items = std::iter::once(section).chain(below).flat_map(|c| c.items.iter().cloned()).collect();
        let loaded = self.local_page_of(&Section { items, ..section.clone() }, false);
        self.local_page = Some((section.id.clone(), loaded.clone()));
        loaded
    }

    /// `section`'s files as a page of songs. With `sort`, in the order of the column the table is sorted by.
    fn local_page_of(&self, section: &Section, sort: bool) -> Arc<Loaded> {
        let mut art = std::collections::HashMap::new();
        let mut items: Vec<Item> = section
            .items
            .iter()
            .map(|item| {
                let Some(t) = self.local_tags.get(&item.id).and_then(Option::as_ref) else {
                    // Not looked at yet: what the index has of it, without a picture.
                    let entry = crate::local::path_of(&item.id).and_then(|p| self.local_index.get(p.to_str()?));
                    let Some(e) = entry else { return item.clone() };
                    return Item {
                        name: e.title.clone().unwrap_or_else(|| item.name.clone()),
                        subtitle: e.artist.clone(),
                        album: e.album.clone(),
                        genre: e.genre.clone(),
                        year: e.year.clone(),
                        duration_ms: Some(e.duration_ms).filter(|&d| d > 0),
                        ..item.clone()
                    };
                };
                let picture = shown(&item.id, t);
                if let Some(a) = &picture {
                    art.insert(item.id.clone(), a.clone());
                }
                Item {
                    name: t.name.clone().unwrap_or_else(|| item.name.clone()),
                    subtitle: t.artist.clone(),
                    album: t.album.clone(),
                    genre: t.genre.clone(),
                    year: t.year.clone(),
                    duration_ms: Some(t.duration_ms).filter(|&d| d > 0),
                    // The picture is looked up under this name, never fetched.
                    artwork: picture.is_some().then(|| Artwork { url: item.id.clone(), width: 0, height: 0, bg_color: None }),
                    ..item.clone()
                }
            })
            .collect();
        if sort {
            // The Songs page's own order, with nothing filtered out: a file may have been found by its name.
            items = super::figma::songs_view(&items, "", self.songs_sort)
                .into_iter()
                .cloned()
                .collect();
        }
        Arc::new(Loaded {
            page: Arc::new(Page {
                kind: "local".into(),
                title: "Local Files".into(),
                sections: vec![Section { items, ..section.clone() }],
                next_offset: None,
                total: None,
            }),
            art,
            loved: Default::default(),
        })
    }

    /// Reads the tags and pictures of the files among `files` that have not been asked for, a few at a time.
    fn local_read_tags(&mut self, files: &[Item], cx: &mut Context<Self>) {
        let wanted: Vec<(String, PathBuf)> = files
            .iter()
            .filter(|i| !self.local_tags.contains_key(&i.id))
            .filter_map(|i| Some((i.id.clone(), PathBuf::from(crate::local::path_of(&i.id)?))))
            .collect();
        if wanted.is_empty() {
            return;
        }
        for (id, _) in &wanted {
            self.local_tags.insert(id.clone(), None);
        }
        cx.spawn(async move |this, cx| {
            for few in wanted.chunks(4) {
                let few = few.to_vec();
                let read = cx
                    .background_executor()
                    .spawn(async move {
                        few.into_iter().map(|(id, path)| (id, crate::local::details(&path))).collect::<Vec<_>>()
                    })
                    .await;
                let gone = this.update(cx, |app, cx| {
                    app.local_tags.extend(read.into_iter().map(|(id, d)| (id, Some(d))));
                    app.local_page = None;
                    cx.notify();
                });
                if gone.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn local_go(&mut self, to: Option<String>, cx: &mut Context<Self>) {
        self.local_at = to;
        self.local_page = None;
        self.page_to_top();
        cx.notify();
    }

    /// A song plays followed by the rest of `sounds` as they are listed; a video plays by itself.
    fn local_open_file(&mut self, id: &str, sound: bool, sounds: Arc<Vec<PathBuf>>, cx: &mut Context<Self>) {
        let Some(path) = crate::local::path_of(id).map(PathBuf::from) else { return };
        if sound {
            self.open_files_at(sounds.to_vec(), Some(id.to_owned()), cx);
        } else {
            self.open_files(vec![path], cx);
        }
    }

    /// Blurs every thumbnail of the page, or shows them again.
    pub(super) fn local_blur_switch(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = crate::local::blur_all();
        glass(16.)
            .block_mouse_except_scroll()
            .id("local-blur-all")
            .debug_selector(|| "local-blur-all".into())
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon(if on { "eye-slash" } else { "eye" }, 15., if on { crate::theme::accent() } else { tok(LABEL) }))
            .on_click(cx.listener(move |app, _, _, cx| {
                crate::local::set_blur_all(!on);
                app.local_page = None;
                cx.notify();
            }))
    }

    /// The switch between the two looks of the page.
    pub(super) fn local_switch(&self, cx: &mut Context<Self>) -> Div {
        let chosen = cards_view();
        let half = |id: &'static str, glyph: &'static str, cards: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .w(px(34.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(13.))
                .cursor_pointer()
                .when(chosen == cards, |d| d.bg(tok(FILL_HOVER)))
                .child(icon(glyph, 14., tok(LABEL)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    crate::prefs::set(VIEW, serde_json::json!(if cards { "cards" } else { "table" }));
                    app.page_to_top();
                    cx.notify();
                }))
        };
        glass(16.)
            .block_mouse_except_scroll()
            .h(px(32.))
            .px(px(3.))
            .flex()
            .items_center()
            .gap(px(2.))
            .child(half("local-view-cards", "grid", true))
            .child(half("local-view-table", "rows", false))
    }
}

/// The saved choice of look: "cards", or the tree and table.
const VIEW: &str = "local_view";

pub(super) fn cards_view() -> bool {
    crate::prefs::get_str(VIEW).as_deref() == Some("cards")
}

/// A section with nothing in it, to build search results on when nothing is listed.
fn no_section() -> Section {
    Section {
        id: String::new(),
        kind: bad_apple_ampapi::pages::SectionKind::List,
        title: None,
        subtitle: None,
        display: None,
        role: None,
        items: Vec::new(),
        has_more: false,
        next_offset: None,
    }
}

/// How deep in the tree a folder is.
fn depth(sections: &[Section], s: usize) -> u32 {
    level(&sections[s])
}

/// How far inside a chosen folder a listed folder is.
fn level(section: &Section) -> u32 {
    section.subtitle.as_deref().and_then(|d| d.parse().ok()).unwrap_or(0)
}

/// How many files a folder holds, with those in the folders inside it.
fn inside(sections: &[Section], s: usize) -> String {
    let below = (s + 1..sections.len()).take_while(|&c| depth(sections, c) > depth(sections, s));
    let all = sections[s].items.len() + below.map(|c| sections[c].items.len()).sum::<usize>();
    let more = if depth(sections, s) == 0 && all >= crate::local::LISTED { "+" } else { "" };
    format!("{all}{more}")
}

/// The paths of the sound files among `items`, in their order.
fn sounds<'a>(items: impl Iterator<Item = &'a Item>) -> Arc<Vec<PathBuf>> {
    Arc::new(
        items
            .filter(|i| i.kind == crate::local::KIND)
            .filter_map(|i| crate::local::path_of(&i.id).map(PathBuf::from))
            .collect(),
    )
}

fn card(n: usize, wide: f32, high: f32) -> Stateful<Div> {
    div()
        .id(("local-card", n))
        .debug_selector(move || format!("local-card-{n}"))
        .group("cover")
        .w(px(wide))
        .h(px(high + 40.))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(6.))
        .cursor_pointer()
}

fn cover(wide: f32, high: f32) -> Div {
    div()
        .relative()
        .w(px(wide))
        .h(px(high))
        .flex_none()
        .overflow_hidden()
        .rounded(px(crate::theme::R_ART))
        .bg(tok(FILL_ROW))
        .flex()
        .items_center()
        .justify_center()
}

fn words(name: String, note: String) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .text_size(px(12.))
        .line_height(px(16.))
        .child(div().w_full().truncate().text_color(tok(LABEL)).child(name))
        .child(div().w_full().truncate().text_color(white(0.6)).child(note))
}

fn glyph(item: &Item) -> &'static str {
    match item.kind.as_str() {
        "localvideo" => "videos",
        _ => "songs",
    }
}

/// The eye that blurs a folder's thumbnails, and those of the folders inside it.
fn blur_button(s: usize, n: usize, sections: &[Section], group: &'static str, cx: &mut Context<App>) -> Stateful<Div> {
    let folder = PathBuf::from(&sections[s].id);
    let on = crate::local::in_blurred_folder(&folder);
    // Blurred by the folder it is in: the eye only says so, and is changed there.
    let from_above = folder.parent().is_some_and(crate::local::in_blurred_folder);
    div()
        .id(("local-blur", n))
        .debug_selector(move || format!("local-blur-{n}"))
        .size(px(20.))
        .flex_none()
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(tok(FILL_HOVER)))
        .when(!on, |d| d.invisible().group_hover(group, |s| s.visible()))
        .child(icon(if on { "eye-slash" } else { "eye" }, 12., if from_above { white(0.3) } else { tok(LABEL) }))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            if from_above {
                return;
            }
            crate::local::toggle_blur_folder(&folder);
            app.local_page = None;
            cx.notify();
        }))
}

/// Takes a folder, and all inside it, off the page until it is shown again from the list of hidden folders.
fn hide_button(s: usize, n: usize, sections: &[Section], group: &'static str, cx: &mut Context<App>) -> Stateful<Div> {
    let folder = PathBuf::from(&sections[s].id);
    div()
        .id(("local-hide", n))
        .debug_selector(move || format!("local-hide-{n}"))
        .size(px(20.))
        .flex_none()
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(tok(FILL_HOVER)))
        .invisible()
        .group_hover(group, |s| s.visible())
        .child(icon("folder-hide", 13., tok(LABEL)))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            crate::local::set_folder_hidden(&folder, true);
            app.rescan_local(cx);
        }))
}

/// The hidden folders of the chosen ones, each with the button that shows it again.
fn hidden_list(open: bool, cx: &mut Context<App>) -> Option<Div> {
    let chosen = crate::local::folders();
    let hidden: Vec<PathBuf> =
        crate::local::hidden_folders().into_iter().filter(|h| chosen.iter().any(|f| h.starts_with(f))).collect();
    if hidden.is_empty() {
        return None;
    }
    let mut list = div().flex().flex_col().flex_none().pt(px(16.)).text_size(px(13.)).child(
        div()
            .id("local-hidden")
            .debug_selector(|| "local-hidden".into())
            .h(px(26.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(R_CONTROL))
            .cursor_pointer()
            .hover(|s| s.bg(tok(FILL_HOVER)))
            .text_size(px(11.))
            .text_color(white(0.45))
            .child(icon(if open { "chevdown" } else { "right" }, 10., white(0.45)))
            .child(crate::i18n::tr("Hidden"))
            .child(hidden.len().to_string())
            .on_click(cx.listener(|app, _, _, cx| {
                app.local_hidden_open = !app.local_hidden_open;
                cx.notify();
            })),
    );
    for (n, folder) in hidden.into_iter().enumerate().filter(|_| open) {
        let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        list = list.child(
            div()
                .h(px(30.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(white(0.45))
                .child(icon("folder", 15., white(0.45)))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    div()
                        .id(("local-unhide", n))
                        .debug_selector(move || format!("local-unhide-{n}"))
                        .px(px(8.))
                        .rounded(px(R_CONTROL))
                        .cursor_pointer()
                        .text_color(crate::theme::accent())
                        .hover(|s| s.bg(tok(FILL_HOVER)))
                        .child(crate::i18n::tr("Show"))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            crate::local::set_folder_hidden(&folder, false);
                            app.rescan_local(cx);
                        })),
                ),
        );
    }
    Some(list)
}

pub(super) const TREE_PREF: &str = "local_tree_width";
pub(super) const TREE_WIDTH: f32 = 220.;
const DIVIDER: f32 = 13.;

/// The folder tree's width as asked for, kept usable: wide enough to read, and leaving the table most of the window.
fn tree_width(asked: f32, window: f32) -> f32 {
    asked.min((window * 0.4).max(160.)).max(160.)
}

/// The divider being dragged; it draws nothing under the pointer.
struct TreeDrag;

impl gpui::Render for TreeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
    }
}

/// What a folder's context menu is about.
fn folder_item(section: &Section) -> Item {
    Item {
        id: format!("local:{}", section.id),
        kind: "localfolder".into(),
        name: section.title.clone().unwrap_or_default(),
        ..Item::default()
    }
}

/// What the context menu of a local file or folder can do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LocalAct {
    Open,
    Play,
    Reveal,
    CopyPath,
    Blur,
    Hide,
    Remove,
}

/// The rows of that menu: label, symbol and action; `None` is a rule between groups.
pub(super) fn local_menu(item: &Item) -> Vec<Option<(&'static str, &'static str, LocalAct)>> {
    let Some(path) = crate::local::path_of(&item.id).map(PathBuf::from) else { return Vec::new() };
    let folder = item.kind == "localfolder";
    let mut rows = Vec::new();
    if folder {
        rows.push(Some(("Open", "folder", LocalAct::Open)));
        rows.push(Some(("Play", "play", LocalAct::Play)));
    } else {
        rows.push(Some(("Play", "play", LocalAct::Play)));
    }
    rows.push(None);
    rows.push(Some(("Show in Folder", "folder", LocalAct::Reveal)));
    rows.push(Some(("Copy Path", "link", LocalAct::CopyPath)));
    if folder {
        rows.push(None);
        // Blurred by a folder it is in: that is changed there.
        if !path.parent().is_some_and(crate::local::in_blurred_folder) {
            rows.push(Some(if crate::local::in_blurred_folder(&path) {
                ("Unblur Thumbnails", "eye", LocalAct::Blur)
            } else {
                ("Blur Thumbnails", "eye-slash", LocalAct::Blur)
            }));
        }
        rows.push(Some(("Hide Folder", "folder-hide", LocalAct::Hide)));
        if crate::local::folders().contains(&path) {
            rows.push(Some(("Remove Folder", "xmark", LocalAct::Remove)));
        }
    }
    rows
}

impl App {
    pub(super) fn local_act(&mut self, item: &Item, act: LocalAct, cx: &mut Context<Self>) {
        let Some(path) = crate::local::path_of(&item.id).map(PathBuf::from) else { return };
        match act {
            LocalAct::Open => self.local_go(path.to_str().map(str::to_owned), cx),
            LocalAct::Play if item.kind == "localfolder" => {
                // Everything under it, sound first: a folder of videos only starts its first video.
                let super::State::Ready(l) = &self.state else { return };
                let under: Vec<Item> = l
                    .page
                    .sections
                    .iter()
                    .filter(|s| std::path::Path::new(&s.id).starts_with(&path))
                    .flat_map(|s| s.items.iter().cloned())
                    .collect();
                let sound = under.iter().find(|i| i.kind == crate::local::KIND);
                if let Some(first) = sound.or_else(|| under.iter().find(|i| i.kind == "localvideo")) {
                    let (id, is_sound) = (first.id.clone(), first.kind == crate::local::KIND);
                    self.local_open_file(&id, is_sound, sounds(under.iter()), cx);
                }
            }
            LocalAct::Play => {
                // As a click does: a song is followed by the rest of its folder.
                let super::State::Ready(l) = &self.state else { return };
                let beside = l.page.sections.iter().find(|s| s.items.iter().any(|i| i.id == item.id));
                let all = sounds(beside.into_iter().flat_map(|s| &s.items));
                self.local_open_file(&item.id, item.kind == crate::local::KIND, all, cx);
            }
            LocalAct::Reveal => cx.reveal_path(&path),
            LocalAct::CopyPath => cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.display().to_string())),
            LocalAct::Blur => {
                crate::local::toggle_blur_folder(&path);
                self.local_page = None;
            }
            LocalAct::Hide => {
                crate::local::set_folder_hidden(&path, true);
                self.rescan_local(cx);
            }
            LocalAct::Remove => {
                crate::local::remove_folder(&path);
                self.rescan_local(cx);
            }
        }
        cx.notify();
    }
}

/// The picture to show for the file behind `id`.
fn shown(id: &str, d: &crate::local::Details) -> Option<PathBuf> {
    crate::local::shown_art(std::path::Path::new(crate::local::path_of(id)?), d)
}

/// The cross that takes a chosen folder off the list; the folder itself is left alone.
fn remove_cross(s: usize, n: usize, sections: &[Section], cx: &mut Context<App>) -> Stateful<Div> {
    let folder = PathBuf::from(&sections[s].id);
    div()
        .id(("local-remove", n))
        .debug_selector(move || format!("local-remove-{n}"))
        .size(px(20.))
        .flex_none()
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(tok(FILL_HOVER)))
        .child(icon("xmark", 11., tok(LABEL)))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            crate::local::remove_folder(&folder);
            app.rescan_local(cx);
        }))
}
