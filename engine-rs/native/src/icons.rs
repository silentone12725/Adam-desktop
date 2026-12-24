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
    // The Dolby double-D mark.
    if name == "atmos" {
        return Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12.6 8.9" fill="black"><path d="M0 0h1.3a4.43 4.43 0 0 1 0 8.83H0z"/><path d="M12.58 0h-1.3a4.43 4.43 0 0 0 0 8.83h1.3z"/></svg>"#
                .to_owned(),
        );
    }
    // The lossless badge (the wave in a pill), 69 x 44, from Apple's own control.
    if name == "lossless" {
        return Some(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 69 44" fill="black"><path fill-rule="nonzero" d="M36.8269026,4 C42.3794214,4 45.7184513,10.5183153 48.20334,17.4261699 L48.4450486,18.1066712 L48.6815356,18.788389 L48.9130884,19.4700271 C49.6770268,21.7405814 50.36352,23.9882073 51.0204784,25.9968947 C52.5296562,19.7123189 51.7381954,18.3629096 53.3551269,18.3629096 C53.9565751,18.3629096 54.5652965,18.7717786 54.5652965,19.5168498 C54.5652965,19.8184059 54.0740356,23.0143253 53.391361,26.2165815 L53.2651959,26.7982368 L53.1352128,27.3761743 C52.9156151,28.3341623 52.6817778,29.2605867 52.4420448,30.075084 C59.3914285,48.2833991 64.5514879,24.299737 65.134561,19.3973484 C65.2196627,18.6903693 65.7520794,18.3629223 66.2903224,18.3629223 C67.0092304,18.3629223 67.5985395,18.9043683 67.4862017,19.7191497 C66.2419581,27.647702 64.3284002,40 56.4607867,40 C52.1189889,40 49.6781873,36.6024859 47.7506208,32.7092263 C46.4116896,30.0790205 45.2734117,26.952661 44.2263394,23.8087368 L43.9767371,23.0541028 C43.8940827,22.8026091 43.811956,22.5512479 43.7303009,22.3002645 L43.4866946,21.5486922 C41.1040436,14.1741911 39.0830717,7.34159293 35.9851696,7.34159293 C34.4711899,7.34159293 33.3487598,8.92234593 33.2709954,8.92234593 C33.128169,8.92234593 33.0160746,8.27828447 31.602332,6.51365955 C32.9478242,4.97723054 34.8023002,4 36.8269026,4 Z M11.0614865,4.01937104 C23.4500006,4.01937104 24.5519172,36.7070003 31.5633281,36.7070003 C32.3865195,36.7070003 33.2738509,36.2079668 34.2437613,35.0776923 C34.7806086,35.9871115 35.3308882,36.7945268 35.9004521,37.5054184 C34.500923,39.1028534 32.7595403,39.9988275 30.578884,39.9988275 C22.7448451,39.9977315 19.3788608,26.8790797 16.4819088,18.0220558 C15.7996486,20.8631751 15.4455023,23.434387 15.3068631,24.5887478 C15.2208267,25.3223111 14.6831215,25.6566526 14.1414468,25.6566526 C13.5407541,25.6566526 12.9351571,25.2454896 12.9351571,24.5116332 C12.9351571,24.4569356 12.9385248,24.4004537 12.9455035,24.3422131 C13.346708,21.4307464 14.1551865,17.0196557 15.0604448,13.9441978 C13.8554484,10.7869356 12.3503425,7.33621492 10.1329104,7.33621492 C5.65625092,7.33621492 3.09261157,18.5867088 2.37169324,24.5887478 C2.28565683,25.3223111 1.74795163,25.6566526 1.20627691,25.6566526 C0.605597004,25.6566526 0,25.2454896 0,24.5116332 C0,24.4569356 0.00336770017,24.4004537 0.0103463944,24.3422131 C0.114233957,23.5883333 0.225608359,22.8207923 0.346678477,22.046953 L0.452878843,21.3822914 C0.470991821,21.2713147 0.48931555,21.1602523 0.50785647,21.0491258 L0.621759807,20.3817689 C2.0405473,12.2570738 4.68538356,4.01937104 11.0614865,4.01937104 Z M23.9155499,4.00146557 C26.1404345,4.00146557 28.5270839,5.15921632 30.5844926,7.87545613 C30.6994554,8.00734485 31.8526558,9.79953527 32.2166235,10.4208612 C33.474197,12.6992201 34.5694223,15.4837436 35.5796467,18.378952 L35.8413062,19.1364745 C38.7427747,27.6177062 40.980016,36.7463669 44.4650259,36.7463669 C45.2911112,36.7463669 46.1873164,36.2334422 47.1790849,35.0773864 C47.7158553,35.9867291 48.2660581,36.794068 48.835558,37.5049086 C47.4394606,39.099438 45.6989231,39.9988275 43.5140667,39.9988275 C31.1995909,39.9969924 29.8609621,7.32900175 23.0764932,7.32900175 C21.5454317,7.32900175 20.4138588,8.92244789 20.3357358,8.92244789 C20.1928455,8.92244789 20.0806102,8.27846289 18.6670468,6.51397816 C20.048649,4.9358122 21.9168263,4.00146557 23.9155499,4.00146557 Z"/></svg>"#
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
        "translate" => icon(
            r#"<path d="M4 5h10a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-5l-3 3v-3H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"/><path d="M17 10h3a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-1v2.5L16.500 18H12a1 1 0 0 1-1-1v-1.500"/><path d="M6 8h6M9 7v1M11 8c-.6 2-2.500 3-4.500 3.500M7.500 8.500c.8 1.6 2 2.500 3.500 3"/>"#,
        ),
        "close" => icon(r#"<path d="M6 6l12 12M18 6L6 18"/>"#),
        "queue" => icon(r#"<path d="M5 7h14M5 12h14M5 17h9"/>"#),
        "volume" => {
            icon(r#"<path d="M4 9.5h3.5L12 6v12l-4.5-3.5H4z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a8 8 0 0 1 0 11"/>"#)
        }
        "download" => icon(r#"<path d="M12 4v11M7.5 11l4.5 4.5 4.5-4.5M5 20h14"/>"#),
        "settings" => icon(
            r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"/>"#,
        ),
        "mini" => icon(
            r#"<path d="M9.5 19H5.5a2.5 2.5 0 0 1-2.5-2.5v-9A2.5 2.5 0 0 1 5.5 5h13A2.5 2.5 0 0 1 21 7.5V10"/><rect x="12" y="12.5" width="9.5" height="7" rx="1.6" fill="black"/><path d="M6.5 8.5l4 4M10.8 9.2v3.6H7.2"/>"#,
        ),
        "flame" => icon(
            r#"<path d="M12 3c1 3.5 5 5.5 5 10a5 5 0 0 1-10 0c0-2 1-3 2-4 .3 1.2 1 1.8 1.8 2C11 8.5 11 5.5 12 3z"/>"#,
        ),
        "sparkle" => icon(
            r#"<path d="M12 4l1.8 5.2L19 11l-5.2 1.8L12 18l-1.8-5.2L5 11l5.2-1.8z"/><path d="M18.5 17v3M17 18.5h3"/>"#,
        ),
        "folder" => icon(r#"<path d="M4 7.5a2 2 0 0 1 2-2h3.6l2 2.2H18a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z"/>"#),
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
        "stationwave" => icon(r#"<circle cx="12" cy="12" r="1.8"/><path d="M8 8a5.7 5.7 0 0 0 0 8M16 8a5.7 5.7 0 0 1 0 8M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14"/>"#),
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
        "spinner-ring" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44"><circle cx="22" cy="22" r="19" fill="none" stroke="black" stroke-width="3"/></svg>"#.into()
        }
        "spinner-arc" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44"><circle cx="22" cy="22" r="19" fill="none" stroke="black" stroke-width="3" stroke-dasharray="24 96" stroke-linecap="round"/></svg>"#.into()
        }
        "eye" => r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3"><path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2.2"/></svg>"#.into(),
        "eye-slash" => r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3"><path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2.2"/><path d="M2.5 2.5l11 11"/></svg>"#.into(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn names_in(text: &str, prefix: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(i) = rest.find(prefix) {
            rest = &rest[i + prefix.len()..];
            if let Some(end) = rest.find('"') {
                let n = &rest[..end];
                if !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
                    out.push(n.to_owned());
                }
            }
        }
        out
    }

    #[test]
    fn every_drawn_icon_is_an_svg() {
        let own = include_str!("icons.rs");
        let mut n = 0;
        for line in own.lines() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix('"')
                && let Some(end) = rest.find("\" =>")
            {
                let name = &rest[..end];
                if name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
                    let svg = source(name).unwrap_or_else(|| panic!("{name} draws nothing"));
                    assert!(svg.starts_with("<svg"), "{name}");
                    n += 1;
                }
            }
        }
        assert!(n > 40, "{n} icons drawn");
        assert!(source("shelf-l").is_some());
    }

    #[test]
    fn every_icon_the_shell_asks_for_exists_and_is_an_svg() {
        let mut asked: Vec<String> = Vec::new();
        for src in [
            include_str!("view.rs"),
            include_str!("view/figma.rs"),
            include_str!("view/mini.rs"),
            include_str!("view/mv.rs"),
            include_str!("view/downloads.rs"),
            include_str!("view/settings.rs"),
            include_str!("view/shell.rs"),
            include_str!("view/signin.rs"),
        ] {
            asked.extend(names_in(src, "icon(\""));
            asked.extend(names_in(src, "download_icon(\""));
        }
        assert!(asked.len() > 20, "found the icon names ({})", asked.len());
        for n in asked.iter().chain(["logo".to_owned(), "lossless".to_owned(), "atmos".to_owned()].iter()) {
            let bytes = Assets
                .load(&format!("icons/{n}.svg"))
                .unwrap()
                .unwrap_or_else(|| panic!("icon {n} is missing"));
            assert!(std::str::from_utf8(&bytes).unwrap().starts_with("<svg"), "{n}");
        }
    }

    #[test]
    fn an_unknown_icon_and_a_foreign_path_load_nothing() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert!(Assets.load("other/play.svg").unwrap().is_none());
        assert!(Assets.load("icons/play.png").unwrap().is_none());
        assert!(Assets.list("icons").unwrap().is_empty());
    }

    #[test]
    fn all_the_declared_icons_load() {
        for n in names_in(include_str!("icons.rs"), "        \"") {
            let _ = Assets.load(&format!("icons/{n}.svg")).unwrap();
        }
    }

    #[test]
    fn every_named_icon_has_a_drawing_and_an_unknown_name_none() {
        let names = "search home new recent albums foryou grid star playlist left right chev shuffle prev next play repeat lyrics queue close volume download settings mini flame sparkle folder panel dots airplay chevdown sort filter list open trash addpl nextq lastq thumbdown link favourite pause check plus rows xmark fs-enter fs-exit back10 fwd10 spinner-ring spinner-arc eye eye-slash logo";
        let mut seen = std::collections::HashSet::new();
        for n in names.split(' ') {
            let svg = source(n).unwrap_or_else(|| panic!("no icon {n}"));
            assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"), "{n}");
            seen.insert(svg);
        }
        assert!(seen.len() > 40, "names draw different pictures");
        assert_eq!(source("no-such-icon"), None);
    }
}
