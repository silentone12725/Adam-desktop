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
    if name == "logo" {
        // The Apple Music wordmark, 144 x 27.
        return Some(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 27" fill="black"><path d="M54.855 26.375h6.786V15.117c0-4.754-2.793-7.68-7.703-7.68-3.38 0-6.055 1.489-7.266 4.192h.035c-.953-2.672-3.34-4.191-6.715-4.191-3.191 0-5.715 1.417-6.82 3.882h-.102V7.883h-6.785v18.492h6.785v-9.547c0-2.719 1.465-4.414 3.953-4.414 2.352 0 3.547 1.488 3.547 4.191v9.77h6.785v-9.547c0-2.719 1.465-4.414 3.958-4.414 2.351 0 3.542 1.488 3.542 4.191Zm16.93.445c3.684 0 6.324-1.508 7.586-4.02h.102v3.575h6.789V7.883h-6.79v9.238c0 2.942-1.925 4.719-4.824 4.719-2.828 0-4.312-1.606-4.312-4.5V7.883H63.55v10.894c0 5.133 3.086 8.043 8.234 8.043m27.418 0c6.715 0 10.738-2.379 10.738-6.312v-.035c0-3.047-2.027-4.723-7.007-5.305l-4.91-.582c-2.266-.274-2.965-.664-2.965-1.504v-.016c0-1.027 1.277-1.609 3.582-1.609 2.52 0 4.039.734 4.277 2.105h6.394c-.374-3.765-4.042-6.124-10.757-6.124-6.446 0-10.297 2.238-10.297 6.09v.015c0 3.113 2.25 4.96 6.902 5.543l4.637.582c2.457.309 3.137.652 3.137 1.523v.016c0 1.027-1.313 1.594-3.68 1.594-2.797 0-4.383-.582-4.793-2.106h-6.766c.34 3.867 4.48 6.125 11.508 6.125m15.7-20.425c2.113 0 3.562-1.352 3.562-3.114 0-1.746-1.45-3.097-3.563-3.097s-3.562 1.351-3.562 3.097c0 1.762 1.45 3.114 3.562 3.114m-3.39 1.488h6.785v18.492h-6.785Zm20.781 14.23c-3.426 0-5.457-1.828-5.457-4.976v-.016c0-3.117 2.062-4.98 5.457-4.98 2.574 0 4.586 1.043 5.012 3.011h6.527c-.594-4.84-4.941-7.714-11.727-7.714-7.656 0-12.242 3.695-12.242 9.664v.035c0 5.988 4.551 9.683 12.242 9.683 6.786 0 11.133-2.875 11.727-7.715h-6.527c-.446 1.965-2.438 3.008-5.012 3.008M16.078 6.56c-2.164-.16-4 1.214-5.027 1.214-1.04 0-2.645-1.18-4.344-1.148-2.23.035-4.289 1.305-5.441 3.309-2.317 4.039-.59 10.023 1.668 13.3 1.105 1.602 2.421 3.407 4.152 3.344 1.668-.066 2.297-1.082 4.312-1.082 2.012 0 2.579 1.082 4.34 1.047 1.793-.031 2.93-1.633 4.028-3.242 1.27-1.86 1.789-3.66 1.82-3.754-.04-.016-3.496-1.348-3.531-5.344-.032-3.34 2.718-4.945 2.843-5.023-1.558-2.305-3.968-2.559-4.82-2.621m-1.336-2.164c.922-1.114 1.54-2.668 1.371-4.215-1.324.054-2.925.886-3.875 2-.851.988-1.597 2.57-1.394 4.082 1.476.117 2.98-.75 3.898-1.867"/></svg>"#
        ));
    }
    // The web shelf's elongated paging arrows (9 x 31), pointing left; the right one is this turned half way round.
    const ARROW: &str = "M5.275 29.46a1.61 1.61 0 0 0 1.456 1.077c1.018 0 1.772-.737 1.772-1.737 0-.526-.277-1.186-.449-1.62l-4.68-11.912L8.05 3.363c.172-.442.45-1.116.45-1.625A1.7 1.7 0 0 0 6.728.002a1.6 1.6 0 0 0-1.456 1.09L.675 12.774c-.301.775-.677 1.744-.677 2.495 0 .754.376 1.705.677 2.498L5.272 29.46Z";
    if name == "shelf-l" {
        return Some(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 31" fill="black"><path d="{ARROW}"/></svg>"#
        ));
    }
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
        "xmark" => icon(r#"<path d="M7 7l10 10M17 7L7 17"/>"#),
        "fs-enter" => icon(r#"<path d="M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7"/>"#),
        "fs-exit" => icon(r#"<path d="M20 10h-6V4M14 10l7-7M4 14h6v6M10 14l-7 7"/>"#),
        "back10" => icon(
            r#"<path d="M5 12a7 7 0 1 0 2.3-5.2M5 4.5v3.8h3.8"/><path d="M9.6 10.2v4.6M12.4 10.2h1.4a.8.8 0 0 1 .8.8v3a.8.8 0 0 1-.8.8h-1.4a.8.8 0 0 1-.8-.8v-3a.8.8 0 0 1 .8-.8z" stroke-width="1.3"/>"#,
        ),
        "fwd10" => icon(
            r#"<path d="M19 12a7 7 0 1 1-2.3-5.2M19 4.5v3.8h-3.8"/><path d="M9.6 10.2v4.6M12.4 10.2h1.4a.8.8 0 0 1 .8.8v3a.8.8 0 0 1-.8.8h-1.4a.8.8 0 0 1-.8-.8v-3a.8.8 0 0 1 .8-.8z" stroke-width="1.3"/>"#,
        ),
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
