//! The icons the shell draws, as embedded SVG (stroke icons on a 24 px grid, tinted by the text colour).

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

const S: &str = r#"fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round""#;

fn icon(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" {S}>{body}</svg>"#)
}

fn solid(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="black">{body}</svg>"#)
}

fn source(name: &str) -> Option<String> {
    if let Some(d) = crate::sf_paths::path(name) {
        return Some(solid(&format!(r#"<path fill-rule="nonzero" d="{d}"/>"#)));
    }
    Some(match name {
        "search" => icon(r#"<circle cx="10.5" cy="10.5" r="6"/><path d="M15 15l5 5"/>"#),
        "home" => icon(r#"<path d="M4 11l8-7 8 7v8a1 1 0 0 1-1 1h-4v-6H9v6H5a1 1 0 0 1-1-1z"/>"#),
        "new" => icon(
            r#"<rect x="4" y="4" width="6.5" height="6.5" rx="1.5"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.5"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.5"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.5"/>"#,
        ),
        "recent" => icon(r#"<circle cx="12" cy="12" r="8"/><path d="M12 7.5V12l3 2"/>"#),
        "artists" => {
            icon(r#"<path d="M14 4l6 6-8.5 8.5a2.1 2.1 0 0 1-3 0l-3-3a2.1 2.1 0 0 1 0-3z"/><path d="M4 20l3.5-3.5"/>"#)
        }
        "albums" => icon(r#"<rect x="5" y="7" width="14" height="13" rx="2"/><path d="M8 4h8"/>"#),
        "songs" => {
            icon(r#"<path d="M9 18V6l10-2v12"/><circle cx="7" cy="18" r="2.2"/><circle cx="17" cy="16" r="2.2"/>"#)
        }
        "videos" => {
            icon(r#"<rect x="3.5" y="5" width="17" height="12" rx="2"/><path d="M10 9l4 2-4 2z"/><path d="M8 20h8"/>"#)
        }
        "foryou" => icon(
            r#"<rect x="4" y="4" width="16" height="16" rx="3"/><circle cx="12" cy="10" r="3"/><path d="M6.5 19c1-3 3-4.5 5.5-4.5s4.5 1.5 5.5 4.5"/>"#,
        ),
        "grid" => icon(
            r#"<circle cx="6" cy="6" r="1.2"/><circle cx="12" cy="6" r="1.2"/><circle cx="18" cy="6" r="1.2"/><circle cx="6" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="18" cy="12" r="1.2"/><circle cx="6" cy="18" r="1.2"/><circle cx="12" cy="18" r="1.2"/><circle cx="18" cy="18" r="1.2"/>"#,
        ),
        "star" => icon(
            r#"<rect x="4" y="4" width="16" height="16" rx="3"/><path d="M12 8l1.2 2.8 3 .3-2.3 2 .7 3-2.6-1.6-2.6 1.6.7-3-2.3-2 3-.3z"/>"#,
        ),
        "playlist" => icon(r#"<path d="M4 7h11M4 12h11M4 17h6"/><path d="M19 6v9.5"/><circle cx="17" cy="16" r="2"/>"#),
        "left" => icon(r#"<path d="M14.5 6l-6 6 6 6"/>"#),
        "right" => icon(r#"<path d="M9.5 6l6 6-6 6"/>"#),
        "chev" => icon(r#"<path d="M9.5 6l6 6-6 6"/>"#),
        "shuffle" => icon(
            r#"<path d="M4 7h3c5 0 5 10 10 10h3M4 17h3c1.5 0 2.5-.8 3.4-2M14 8.5c.9-.9 1.8-1.5 3-1.5h3M18 4l3 3-3 3M18 14l3 3-3 3"/>"#,
        ),
        "prev" => solid(r#"<path d="M6 5h2v14H6zM20 5v14L9 12z"/>"#),
        "next" => solid(r#"<path d="M16 5h2v14h-2zM4 5l11 7L4 19z"/>"#),
        "play" => solid(r#"<path d="M7 4.5v15l13-7.5z"/>"#),
        "repeat" => icon(r#"<path d="M5 11V9a2 2 0 0 1 2-2h12M16 4l3 3-3 3M19 13v2a2 2 0 0 1-2 2H5M8 20l-3-3 3-3"/>"#),
        "lyrics" => icon(
            r#"<path d="M5 5h14a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-7l-4 4v-4H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"/><path d="M8 9.5h8M8 12.5h5"/>"#,
        ),
        "queue" => icon(r#"<path d="M5 7h14M5 12h14M5 17h9"/>"#),
        "volume" => {
            icon(r#"<path d="M4 9.5h3.5L12 6v12l-4.5-3.5H4z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a8 8 0 0 1 0 11"/>"#)
        }
        "download" => icon(r#"<path d="M12 4v11M7.5 11l4.5 4.5 4.5-4.5M5 20h14"/>"#),
        "settings" => icon(
            r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"/>"#,
        ),
        "mini" => icon(
            r#"<rect x="3.5" y="5" width="17" height="14" rx="2.5"/><rect x="12" y="11" width="6.5" height="5" rx="1"/>"#,
        ),
        "flame" => icon(
            r#"<path d="M12 3c1 3.5 5 5.5 5 10a5 5 0 0 1-10 0c0-2 1-3 2-4 .3 1.2 1 1.8 1.8 2C11 8.5 11 5.5 12 3z"/>"#,
        ),
        "sparkle" => icon(
            r#"<path d="M12 4l1.8 5.2L19 11l-5.2 1.8L12 18l-1.8-5.2L5 11l5.2-1.8z"/><path d="M18.5 17v3M17 18.5h3"/>"#,
        ),
        "panel" => icon(r#"<rect x="3.5" y="5" width="17" height="14" rx="3"/><path d="M9.5 5v14"/>"#),
        "dots" => solid(
            r#"<circle cx="5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="19" cy="12" r="1.6"/>"#,
        ),
        "airplay" => icon(
            r#"<path d="M7 17H5.5A1.5 1.5 0 0 1 4 15.5v-9A1.5 1.5 0 0 1 5.5 5h13A1.5 1.5 0 0 1 20 6.5v9a1.5 1.5 0 0 1-1.5 1.5H17"/><path d="M12 14l4.5 6h-9z"/>"#,
        ),
        "pin" => icon(r#"<path d="M9 4h6l-1 6 3 3H7l3-3z"/><path d="M12 13v7"/>"#),
        "chevdown" => icon(r#"<path d="M6 9.5l6 6 6-6"/>"#),
        "sort" => icon(r#"<path d="M8 19V5M4.5 8.5L8 5l3.5 3.5M16 5v14M12.5 15.5L16 19l3.5-3.5"/>"#),
        "filter" => icon(r#"<path d="M4 8h16M7 12h10M10 16h4"/>"#),
        "list" => icon(
            r#"<circle cx="5" cy="7" r="1"/><circle cx="5" cy="12" r="1"/><circle cx="5" cy="17" r="1"/><path d="M9 7h11M9 12h11M9 17h11"/>"#,
        ),
        "open" => icon(r#"<path d="M14 5h5v5M19 5l-8 8M18 14v4a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h4"/>"#),
        "trash" => icon(r#"<path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12M10 11v5M14 11v5"/>"#),
        "addpl" => icon(r#"<path d="M4 7h10M4 12h7M4 17h7M17 12v7M13.5 15.5h7"/>"#),
        "nextq" => icon(r#"<path d="M4 6h10M4 11h7M4 16h16M4 20h16M16 8l4 3-4 3z"/>"#),
        "lastq" => icon(r#"<path d="M4 6h16M4 11h10M4 16h7M4 20h16M16 14l4 3-4 3z"/>"#),
        "thumbdown" => icon(r#"<path d="M9 14V5H5v9zM9 14l3 5a2 2 0 0 0 2-2v-3h5l-1-8H9"/>"#),
        "link" => icon(
            r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>"#,
        ),
        "favourite" => icon(r#"<path d="M12 4l2.5 5.2 5.7.8-4.1 4 1 5.7L12 17l-5.1 2.7 1-5.7-4.1-4 5.7-.8z"/>"#),
        "pause" => solid(
            r#"<rect x="6" y="5" width="4" height="14" rx="1"/><rect x="14" y="5" width="4" height="14" rx="1"/>"#,
        ),
        "check" => icon(r#"<path d="M5 12.5l4.5 4.5L19 7"/>"#),
        "plus" => icon(r#"<path d="M12 5v14M5 12h14"/>"#),
        "rows" => icon(r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#),
        _ => return None,
    })
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|n| n.strip_suffix(".svg"));
        Ok(name.and_then(source).map(|s| Cow::Owned(s.into_bytes())))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
