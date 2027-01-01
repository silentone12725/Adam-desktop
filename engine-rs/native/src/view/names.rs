//! Settings → Downloads: the track filename and album folder built from parts you tap, with a live sample path.

use gpui::prelude::FluentBuilder;
use gpui::{AppContext, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Render, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px};
use serde_json::json;

use super::App;
use super::figma::white;
use crate::downloads::{self as dl, Settings};

/// The fields a name can hold: the template variable and its chip label.
pub(super) const FIELDS: [(&str, &str); 18] = [
    ("title", "Title"),
    ("artist", "Artist"),
    ("album_artist", "Album artist"),
    ("album", "Album"),
    ("track_number:02d", "Track #"),
    ("disc_number", "Disc #"),
    ("year", "Year"),
    ("release_date", "Release date"),
    ("genre", "Genre"),
    ("quality", "Quality"),
    ("codec", "Codec"),
    ("tag", "Explicit tag"),
    ("record_label", "Label"),
    ("copyright", "Copyright"),
    ("upc", "UPC"),
    ("isrc", "ISRC"),
    ("song_id", "Song ID"),
    ("url_artist", "artist-slug"),
];

const SEPARATORS: [&str; 5] = [" - ", ". ", " ", "_", "/"];

/// One field of a name, the text before it, and how it is bracketed (0 bare, 1 round, 2 square).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Part {
    pub sep: String,
    pub var: String,
    pub wrap: u8,
}

/// A template as parts. Text the builder does not know stays where it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Name {
    pub parts: Vec<Part>,
    pub tail: String,
}

impl Name {
    pub fn parse(template: &str) -> Name {
        let (mut parts, mut rest) = (Vec::new(), template);
        while let Some(open) = rest.find('{') {
            let Some(len) = rest[open..].find('}') else { break };
            let mut sep = rest[..open].to_owned();
            let var = rest[open + 1..open + len].to_owned();
            rest = &rest[open + len + 1..];
            let mut wrap = 0;
            for (n, (a, b)) in [('(', ')'), ('[', ']')].into_iter().enumerate() {
                if sep.ends_with(a) && rest.starts_with(b) {
                    sep.pop();
                    rest = &rest[1..];
                    wrap = n as u8 + 1;
                    break;
                }
            }
            parts.push(Part { sep, var, wrap });
        }
        Name { parts, tail: rest.to_owned() }
    }

    pub fn template(&self) -> String {
        let mut out = String::new();
        for p in &self.parts {
            let (a, b) = [("", ""), ("(", ")"), ("[", "]")][usize::from(p.wrap.min(2))];
            out = format!("{out}{}{a}{{{}}}{b}", p.sep, p.var);
        }
        out + &self.tail
    }

    pub fn add(&mut self, var: &str) {
        self.insert(self.parts.len(), var);
    }

    /// A new field before the part at `i`.
    pub fn insert(&mut self, i: usize, var: &str) {
        let i = i.min(self.parts.len());
        if i == 0 && let Some(first) = self.parts.first_mut() {
            first.sep = " - ".into();
        }
        let sep = if i == 0 { "" } else { " - " };
        self.parts.insert(i, Part { sep: sep.into(), var: var.into(), wrap: 0 });
    }

    /// Moves a field (with its brackets) to the place of another. The separators stay where they are.
    pub fn move_part(&mut self, from: usize, to: usize) {
        if from >= self.parts.len() {
            return;
        }
        let mut fields: Vec<(String, u8)> = self.parts.iter().map(|p| (p.var.clone(), p.wrap)).collect();
        let field = fields.remove(from);
        fields.insert(to.min(fields.len()), field);
        for (p, (var, wrap)) in self.parts.iter_mut().zip(fields) {
            (p.var, p.wrap) = (var, wrap);
        }
    }

    /// Takes a part out. `keep_one` holds on to the last one.
    pub fn remove(&mut self, i: usize, keep_one: bool) {
        if i >= self.parts.len() || (keep_one && self.parts.len() == 1) {
            return;
        }
        self.parts.remove(i);
        if i == 0 && let Some(first) = self.parts.first_mut() {
            first.sep.clear();
        }
    }

    /// A tap on a part: bare, round brackets, square brackets, gone. `keep_one` holds on to the last part.
    pub fn tap(&mut self, i: usize, keep_one: bool) {
        let only = self.parts.len() == 1;
        let Some(p) = self.parts.get_mut(i) else { return };
        if p.wrap < 2 {
            p.wrap += 1;
        } else if only && keep_one {
            p.wrap = 0;
        } else {
            self.remove(i, false);
        }
    }

    /// A tap on a separator: the next one. Only a folder name may hold `/`.
    pub fn next_separator(&mut self, i: usize, folders: bool) {
        let Some(p) = self.parts.get_mut(i) else { return };
        let list = &SEPARATORS[..if folders { 5 } else { 4 }];
        let at = list.iter().position(|s| *s == p.sep).map_or(0, |at| (at + 1) % list.len());
        p.sep = list[at].into();
    }
}

/// The path a made-up track would be saved at, drawn by the exporter's own renderer.
pub(super) fn sample_path(s: &Settings) -> String {
    let lossless = s.quality == "lossless";
    let vars = bad_apple_export::template::TemplateVar {
        title: "Title".into(),
        artist: "Artist".into(),
        album_artist: "Artist".into(),
        album: "Album".into(),
        track_number: 1,
        disc_number: 1,
        year: 2024,
        genre: "Pop".into(),
        codec: if lossless { "alac" } else { "aac" }.into(),
        ext: if s.convert && lossless { "flac" } else { "m4a" }.into(),
        quality: if lossless { "Lossless" } else { "AAC" }.into(),
        tag: "[E]".into(),
        release_date: "2024-03-15".into(),
        isrc: "USABC2400001".into(),
        song_id: "1234567890".into(),
        url_artist: "artist".into(),
        record_label: "Label".into(),
        copyright: "\u{2117} 2024 Label".into(),
        upc: "0123456789012".into(),
    };
    let dir = s.dir.to_string_lossy();
    let file = bad_apple_export::template::render_template(&s.template().as_str().into(), &vars);
    format!("{}/{file}", dir.trim_end_matches('/'))
}

fn field_label(var: &str) -> String {
    FIELDS.iter().find(|(v, _)| *v == var).map_or_else(|| format!("{{{var}}}"), |(_, l)| crate::i18n::tr(l).to_string())
}

/// A field being dragged: from the name (`from`) or from the ones not in it yet.
#[derive(Clone)]
struct Dragged {
    folder: bool,
    from: Option<usize>,
    var: String,
    text: String,
}

/// What follows the pointer during a drag.
struct Ghost(String);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        chip("name-ghost", self.0.clone(), 0.3).bg(crate::theme::surface(0x3a3a3c99))
    }
}

fn draggable(chip: Stateful<Div>, what: Dragged) -> Stateful<Div> {
    chip.on_drag(what, |d, _, _, cx| {
        let text = d.text.clone();
        cx.new(|_| Ghost(text))
    })
}

fn chip(id: impl Into<ElementId>, text: String, fill: f32) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(9.))
        .py(px(3.))
        .rounded_full()
        .bg(white(fill))
        .border_1()
        .border_color(white(0.14))
        .text_size(px(12.))
        .cursor_pointer()
        .hover(|d| d.bg(white(0.22)))
        .child(text)
}

impl App {
    /// Changes one of the two names (`folder` picks the album folder) and saves it.
    pub(super) fn edit_name(&mut self, folder: bool, edit: impl FnOnce(&mut Name), cx: &mut Context<Self>) {
        let s = Settings::load();
        let mut name = Name::parse(if folder { &s.album_tpl } else { &s.track_tpl });
        edit(&mut name);
        let key = if folder { "dl-dirname-album" } else { "dl-filename-track" };
        crate::prefs::set(key, json!(name.template()));
        cx.notify();
    }

    /// A dragged field lands at part `to` of its own name.
    fn drop_field(&mut self, folder: bool, d: &Dragged, to: usize, cx: &mut Context<Self>) {
        if d.folder != folder {
            return;
        }
        self.edit_name(folder, |n| match d.from {
            Some(from) => n.move_part(from, to),
            None => n.insert(to, &d.var),
        }, cx);
    }

    fn name_row(&self, folder: bool, s: &Settings, cx: &mut Context<Self>) -> Div {
        let at = usize::from(folder) * 100;
        let name = Name::parse(if folder { &s.album_tpl } else { &s.track_tpl });
        let title = if folder { "Album folder" } else { "Track filename" };
        let mut built = div().flex().flex_wrap().items_center().gap(px(4.));
        for (i, p) in name.parts.iter().enumerate() {
            if i > 0 {
                let shown = match p.sep.as_str() {
                    " - " => "-".to_owned(),
                    ". " => ".".to_owned(),
                    " " => crate::i18n::tr("space"),
                    other => other.to_owned(),
                };
                built = built.child(
                    self.stop(
                        format!("name-sep-{}", at + i),
                        chip(("name-sep", at + i), shown, 0.02)
                            .text_color(white(0.55))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.edit_name(folder, |n| n.next_separator(i, folder), cx);
                            })),
                        cx,
                    ),
                );
            }
            let text = match p.wrap {
                1 => format!("({})", field_label(&p.var)),
                2 => format!("[{}]", field_label(&p.var)),
                _ => field_label(&p.var),
            };
            let what = Dragged { folder, from: Some(i), var: p.var.clone(), text: text.clone() };
            let part = chip(("name-part", at + i), text, 0.16)
                .debug_selector(move || format!("name-part-{}", at + i))
                .drag_over::<Dragged>(|s, _, _, _| s.border_color(crate::theme::accent()))
                .on_drop(cx.listener(move |app, d: &Dragged, _, cx| app.drop_field(folder, d, i, cx)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.edit_name(folder, |n| n.tap(i, !folder), cx);
                }));
            built = built.child(self.stop(format!("name-part-{}", at + i), draggable(part, what), cx));
        }
        if name.parts.is_empty() {
            built = built.child(div().text_size(px(12.)).text_color(white(0.5)).child(crate::i18n::tr(
                "No folder: tracks go straight into the download folder",
            )));
        }
        // Dropped on the row but on no part: to the end.
        let end = name.parts.len();
        let built = built
            .id(("name-built", at))
            .min_h(px(24.))
            .on_drop(cx.listener(move |app, d: &Dragged, _, cx| app.drop_field(folder, d, end, cx)));
        let mut add = div().flex().flex_wrap().gap(px(4.));
        for (k, (var, _)) in FIELDS.iter().enumerate() {
            if name.parts.iter().any(|p| p.var == *var) {
                continue;
            }
            let what = Dragged { folder, from: None, var: (*var).into(), text: field_label(var) };
            let spare = chip(("name-add", at + k), format!("+ {}", field_label(var)), 0.)
                .debug_selector(move || format!("name-add-{}", at + k))
                .text_color(white(0.6))
                .on_click(cx.listener(move |app, _, _, cx| app.edit_name(folder, |n| n.add(var), cx)));
            add = add.child(self.stop(format!("name-add-{var}-{at}"), draggable(spare, what), cx));
        }
        // A part dropped among the unused ones leaves the name.
        let add = add.id(("name-spare", at)).on_drop(cx.listener(move |app, d: &Dragged, _, cx| {
            if let (true, Some(i)) = (d.folder == folder, d.from) {
                app.edit_name(folder, |n| n.remove(i, !folder), cx);
            }
        }));
        let presets: &'static [(&str, &str)] = if folder { &dl::ALBUM_PRESETS } else { &dl::TRACK_PRESETS };
        let current = name.template();
        let mut start = div().flex().flex_wrap().gap(px(4.));
        for (k, (tpl, label)) in presets.iter().enumerate() {
            start = start.child(self.stop(
                format!("name-preset-{}", at + k),
                chip(("name-preset", at + k), crate::i18n::tr(label).to_string(), 0.04)
                    .when(current == *tpl, |d| d.border_color(crate::theme::accent()))
                    .on_click(cx.listener(move |app, _, _, cx| app.edit_name(folder, |n| *n = Name::parse(tpl), cx))),
                cx,
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(13.)).child(crate::i18n::tr(title)))
            .child(built)
            .child(add)
            .child(start)
    }

    pub(super) fn names_block(&self, cx: &mut Context<Self>) -> Div {
        let s = Settings::load();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(14.))
            .py(px(10.))
            .child(self.name_row(false, &s, cx))
            .child(self.name_row(true, &s, cx))
            .child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(white(0.06))
                    .text_size(px(12.))
                    .child(sample_path(&s)),
            )
            .child(div().text_size(px(11.)).text_color(white(0.5)).child(crate::i18n::tr(
                "Drag parts to reorder them. Tap a part to bracket or remove it, a separator to change it, + to add",
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::{FIELDS, Name, sample_path};
    use crate::downloads::{ALBUM_PRESETS, Settings, TRACK_PRESETS};

    #[test]
    fn a_template_survives_being_taken_apart() {
        for t in TRACK_PRESETS.iter().chain(&ALBUM_PRESETS).map(|p| p.0).chain([
            "",
            "{title} [{quality}]",
            "x {album} ({year})",
            "plain",
        ]) {
            assert_eq!(Name::parse(t).template(), t);
        }
    }

    #[test]
    fn taps_bracket_remove_and_change_separators() {
        let mut n = Name::parse("{title}");
        n.add("year");
        assert_eq!(n.template(), "{title} - {year}");
        n.tap(1, true);
        assert_eq!(n.template(), "{title} - ({year})");
        n.tap(1, true);
        n.next_separator(1, false);
        assert_eq!(n.template(), "{title}. [{year}]");
        n.tap(1, true);
        assert_eq!(n.template(), "{title}");
        for _ in 0..3 {
            n.tap(0, true);
        }
        assert_eq!(n.template(), "{title}", "a file keeps a name");
        for _ in 0..3 {
            n.tap(0, false);
        }
        assert_eq!(n.template(), "");
        let mut f = Name::parse("{artist}_{album}");
        f.next_separator(1, true);
        assert_eq!(f.template(), "{artist}/{album}");
        f.next_separator(1, false);
        assert_eq!(f.template(), "{artist} - {album}", "a file name holds no slash");
    }

    #[test]
    fn dragging_moves_fields_between_the_separators() {
        let mut n = Name::parse("{artist}/{year} - [{album}]");
        n.move_part(2, 0);
        assert_eq!(n.template(), "[{album}]/{artist} - {year}");
        n.move_part(0, 9);
        assert_eq!(n.template(), "{artist}/{year} - [{album}]");
        n.insert(0, "genre");
        assert_eq!(n.template(), "{genre} - {artist}/{year} - [{album}]");
        n.remove(0, false);
        assert_eq!(n.template(), "{artist}/{year} - [{album}]");
        let mut one = Name::parse("{title}");
        one.remove(0, true);
        assert_eq!(one.template(), "{title}", "a file keeps a name");
    }

    #[test]
    fn every_field_fills_the_sample_path() {
        let mut s = Settings::load();
        s.album_tpl = String::new();
        for (var, _) in FIELDS {
            s.track_tpl = format!("{{{var}}}");
            let p = sample_path(&s);
            assert!(!p.contains('{'), "{var}: {p}");
        }
        s.album_tpl = "{album_artist}/{year} - {album}".into();
        s.track_tpl = "{track_number:02d} - {title}".into();
        s.convert = false;
        assert!(sample_path(&s).ends_with("/Artist/2024 - Album/01 - Title.m4a"));
    }

    #[gpui::test]
    fn parts_are_tapped_added_and_dragged_on_the_downloads_page(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton};
        let _g = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "{}".into())));
        for k in ["dl-filename-track", "dl-dirname-album"] {
            crate::prefs::remove(k);
        }
        crate::prefs::set("dl-filename-track", "{artist} - {title}".into());
        let (app, cx) = cx.add_window_view(|_, cx| super::super::App::bare(crate::load::Source::New, true, "T".into(), cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2400.)));
        let track = || crate::prefs::get_str("dl-filename-track").unwrap_or_default();
        let mut page = 0;
        while page < 8 && cx.debug_bounds("name-part-0").is_none() {
            app.update_in(cx, |a, _, cx| {
                a.settings = Some(page);
                cx.notify();
            });
            cx.run_until_parked();
            page += 1;
        }
        let at = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is not drawn")).center()
        };
        let drag = |cx: &mut gpui::VisualTestContext, from: &'static str, to: &'static str| {
            let (a, b) = (at(cx, from), at(cx, to));
            cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(a + gpui::point(gpui::px(8.), gpui::px(0.)), Some(MouseButton::Left), Modifiers::none());
            cx.simulate_mouse_move(b, Some(MouseButton::Left), Modifiers::none());
            cx.run_until_parked();
            cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        };
        drag(cx, "name-part-0", "name-part-1");
        assert_eq!(track(), "{title} - {artist}");
        let p = at(cx, "name-part-1");
        cx.simulate_click(p, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(track(), "{title} - ({artist})");
        // The first unused field is the album artist (title and artist are in the name).
        let p = at(cx, "name-add-2");
        cx.simulate_click(p, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(track(), "{title} - ({artist}) - {album_artist}");
        drag(cx, "name-add-3", "name-part-0");
        assert!(track().starts_with("{album} - "), "{}", track());
        drag(cx, "name-part-0", "name-add-5");
        assert!(!track().contains("{album} "), "{}", track());
        for k in ["dl-filename-track", "dl-dirname-album"] {
            crate::prefs::remove(k);
        }
    }
}
