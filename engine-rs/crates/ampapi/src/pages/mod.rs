//! Pages for a native client, assembled from Apple's responses the way the web player assembles its own: Home
//! (Listen Now, `/v1/me/recommendations`), New (the `music` editorial grouping), Search (results, suggestions and the
//! landing page, which is a list of recommendation shelves too), the charts, and the user's library and history.
//!
//! Everything here is a pure function from Apple's JSON to a [`Page`], so it is tested against recorded responses. The
//! shelf kinds are the ones the web player draws: `display.kind` of a personal recommendation, and the numeric
//! `editorialElementKind` of the editorial tree. A kind this module does not know is left out, as the web player does.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A picture: Apple's URL holds `{w}` and `{h}` for the size wanted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Artwork {
    pub url: String,
    pub width: i64,
    pub height: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg_color: Option<String>,
}

/// One thing in a section: an album, song, playlist, artist, station, video, curator or editorial item.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    pub id: String,
    /// Apple's resource type: `albums`, `songs`, `playlists`, `library-albums`, ...
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork: Option<Artwork>,
    /// The small caps line above a card on the New page ("NEW ALBUM", "UPDATED PLAYLIST").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// A short editorial description, when Apple sends one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The card's own picture already spells its name (a personal mix such as Heavy Rotation).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub art_has_name: bool,
    /// The portrait picture Apple draws on "Top Picks" style shelves (the still of the animated tall card).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tall_artwork: Option<Artwork>,
    /// The HLS playlist of the short portrait loop Apple animates this card with, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion: Option<String>,
    /// The HLS playlist of the square loop Apple animates playlist and album covers with, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion_square: Option<String>,
    /// The HLS playlist of the 21:9 loop Apple animates a page-wide feature banner with, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion_wide: Option<String>,
    /// The wide picture of a hero banner, when Apple sends one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_artwork: Option<Artwork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub explicit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    /// What to play: Apple's `playParams`, as sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play: Option<Value>,
    /// For a library item, the id of its catalog counterpart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    /// This engine's route for the item's own page (albums, playlists and artists).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For a song: its album, first genre (other than "Music") and release year, for table views.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    /// For a song: its disc and track numbers on its album.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<(i64, i64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SectionKind {
    /// A banner: a big picture and a headline.
    Hero,
    /// A row to scroll sideways.
    Shelf,
    /// The same items laid out as a grid.
    Grid,
    /// Large named tiles (categories, genres).
    Bricks,
    /// A numbered or plain list (songs, charts).
    List,
    /// Text links.
    Links,
    /// An upsell or announcement.
    Banner,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    pub id: String,
    pub kind: SectionKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// What Apple calls the shelf (`MusicCoverShelf`, editorial kind `326`, ...), for a client that wants to tell more apart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// What the shelf is about, when Apple says (`recently-played`, `music-recommendations`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub items: Vec<Item>,
    /// Whether the full contents are a request of their own (`see all`).
    pub has_more: bool,
    /// Where the next page of this section starts, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub kind: String,
    pub title: String,
    pub sections: Vec<Section>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
}

impl Page {
    fn new(kind: &str, title: &str, sections: Vec<Section>) -> Page {
        Page {
            kind: kind.to_owned(),
            title: title.to_owned(),
            sections,
            next_offset: None,
            total: None,
        }
    }
}

/// The text suggestions and the best matches for a term being typed.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestions {
    pub terms: Vec<SuggestedTerm>,
    pub top: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedTerm {
    pub term: String,
    pub display: String,
}

// ── reading Apple's JSON ────────────────────────────────────────────────────

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for p in path {
        cur = cur.get(*p)?;
    }
    cur.as_str().filter(|s| !s.is_empty())
}

fn owned(v: &Value, path: &[&str]) -> Option<String> {
    str_at(v, path).map(str::to_owned)
}

fn arr<'a>(v: &'a Value, path: &[&str]) -> &'a [Value] {
    let mut cur = v;
    for p in path {
        match cur.get(*p) {
            Some(n) => cur = n,
            None => return &[],
        }
    }
    cur.as_array().map_or(&[], Vec::as_slice)
}

/// The resource map of a response (`resources`: type, then id), which is absent when the contents come inline.
struct Resources<'a>(Option<&'a Value>);

impl<'a> Resources<'a> {
    fn of(body: &'a Value) -> Resources<'a> {
        Resources(body.get("resources"))
    }

    /// An identifier `{id, type}` resolved to the resource, or an object that already carries its attributes.
    fn resolve(&self, v: &'a Value) -> Option<&'a Value> {
        if v.get("attributes").is_some() {
            return Some(v);
        }
        let (ty, id) = (v.get("type")?.as_str()?, v.get("id")?.as_str()?);
        self.0?.get(ty)?.get(id)
    }
}

/// The names Apple gives a wide loop: albums and shelves one way, artists another.
const MOTION_WIDE: [&str; 3] = [
    "motionWideVideo21x9",
    "motionArtistWide16x9",
    "motionArtistFullscreen16x9",
];

/// "2026-12-27" as "27 Dec 2026".
fn day(date: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = date.split('-').map(|p| p.parse::<usize>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    Some(format!("{day} {} {year}", MONTHS.get(month.checked_sub(1)?)?))
}

fn artwork(v: &Value) -> Option<Artwork> {
    let url = v.get("url")?.as_str().filter(|u| !u.is_empty())?;
    Some(Artwork {
        url: url.to_owned(),
        width: v.get("width").and_then(Value::as_i64).unwrap_or(0),
        height: v.get("height").and_then(Value::as_i64).unwrap_or(0),
        bg_color: owned(v, &["bgColor"]),
    })
}

/// An album cover standing in for an artist: from a `Music…` store and asked for as a card (`…ac.jpg`). Artists'
/// photographs come from other stores, and those kept in a `Music…` one (`pr_source.png`) are asked for as `…bb.jpg`.
fn is_album_cover(url: &str) -> bool {
    url.contains("/image/thumb/Music") && url.ends_with("ac.jpg")
}

/// The wide pictures Apple attaches to editorial items, best first.
const HERO_ART: [&str; 6] = [
    "subscriptionHero",
    "superHeroWide",
    "bannerUber",
    "storeFlowcase",
    "staticDetailTall",
    "backgroundStatic1x1",
];

fn detail_route(kind: &str, id: &str) -> Option<String> {
    match kind {
        "albums" | "playlists" | "artists" => Some(format!("/api/v1/catalog/{kind}/{id}")),
        "genres" => Some(format!("/api/v1/pages/charts?genre={id}")),
        _ => None,
    }
}

/// An item from a resource. `None` when it has no name: nothing to show.
fn item(res: &Value) -> Option<Item> {
    let attrs = res.get("attributes")?;
    let kind = res.get("type")?.as_str()?.to_owned();
    let id = res.get("id")?.as_str()?.to_owned();
    let name = owned(attrs, &["name"])
        .or_else(|| owned(attrs, &["title", "stringForDisplay"]))
        .or_else(|| owned(attrs, &["designTag"]))
        // A promo card such as "Replay 2026" carries its name only in the plain notes.
        .or_else(|| owned(attrs, &["plainEditorialNotes", "name"]))
        // The editorial items of the search landing (Charts, Concerts, ...) carry only their name in the notes.
        .or_else(|| owned(attrs, &["editorialNotes", "name"]))?;
    let subtitle = owned(attrs, &["artistName"])
        .or_else(|| owned(attrs, &["curatorName"]))
        .or_else(|| owned(attrs, &["plainEditorialNotes", "short"]))
        .or_else(|| owned(attrs, &["description", "short"]));
    let hero_artwork = HERO_ART
        .iter()
        .find_map(|k| attrs.get("editorialArtwork").and_then(|e| e.get(*k)).and_then(artwork));
    let catalog_id = res
        .get("relationships")
        .and_then(|r| r.get("catalog"))
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get(0))
        .and_then(|c| owned(c, &["id"]))
        .or_else(|| owned(attrs, &["playParams", "catalogId"]));
    let detail = detail_route(
        &kind,
        catalog_id
            .as_deref()
            .filter(|_| kind.starts_with("library-"))
            .unwrap_or(&id),
    )
    .filter(|_| !kind.starts_with("library-"));
    let genre = arr(attrs, &["genreNames"])
        .iter()
        .filter_map(Value::as_str)
        .find(|g| *g != "Music")
        .map(str::to_owned);
    let year = owned(attrs, &["releaseDate"])
        .map(|r| r.chars().take(4).collect::<String>())
        .filter(|y| !y.is_empty());
    let editorial = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| attrs.get("editorialArtwork").and_then(|e| e.get(*k)).and_then(artwork))
    };
    let tall_artwork = editorial(&["superHeroTall", "staticDetailTall", "subscriptionCover"]);
    let motion = ["motionTallVideo3x4", "motionDetailTall"]
        .iter()
        .find_map(|k| owned(attrs, &["editorialVideo", k, "video"]));
    let motion_wide = MOTION_WIDE
        .iter()
        .find_map(|k| owned(attrs, &["editorialVideo", k, "video"]));
    let motion_square = ["motionSquareVideo1x1", "motionDetailSquare"]
        .iter()
        .find_map(|k| owned(attrs, &["editorialVideo", k, "video"]));
    let description = owned(attrs, &["plainEditorialNotes", "short"])
        .or_else(|| owned(attrs, &["editorialNotes", "short"]))
        .map(|t| strip_tags(&t));
    Some(Item {
        badge: None,
        art_has_name: false,
        description,
        motion,
        motion_square,
        motion_wide,
        tall_artwork,
        album: owned(attrs, &["albumName"]),
        genre,
        year,
        track: attrs
            .get("trackNumber")
            .and_then(Value::as_i64)
            .map(|n| (attrs.get("discNumber").and_then(Value::as_i64).unwrap_or(1), n)),
        explicit: str_at(attrs, &["contentRating"]) == Some("explicit"),
        duration_ms: attrs.get("durationInMillis").and_then(Value::as_i64),
        play: attrs.get("playParams").cloned(),
        url: owned(attrs, &["url"]),
        // Library artists carry no picture of their own: use the catalog artist's.
        artwork: attrs.get("artwork").and_then(artwork).or_else(|| {
            res.pointer("/relationships/catalog/data/0/attributes/artwork")
                .and_then(artwork)
        }),
        hero_artwork,
        subtitle,
        catalog_id,
        detail,
        id,
        kind,
        name,
    })
}

fn items_of<'a>(ids: &'a [Value], res: &Resources<'a>) -> Vec<Item> {
    ids.iter().filter_map(|i| res.resolve(i)).filter_map(item).collect()
}

/// The `offset` of an Apple "next" link.
pub fn offset_of_next(next: &str) -> Option<i64> {
    let q = next.split_once('?')?.1;
    q.split('&')
        .find_map(|kv| kv.strip_prefix("offset="))
        .and_then(|v| v.parse().ok())
}

fn section(id: &str, kind: SectionKind, title: Option<String>, items: Vec<Item>) -> Section {
    Section {
        id: id.to_owned(),
        kind,
        title,
        subtitle: None,
        display: None,
        role: None,
        items,
        has_more: false,
        next_offset: None,
    }
}

// ── Home (Listen Now) and the search landing ────────────────────────────────

/// The shelf a recommendation is drawn as, or `None` for a kind this client does not draw (the web player drops it too).
fn recommendation_kind(display: &str) -> Option<SectionKind> {
    Some(match display {
        "MusicSuperHeroShelf" | "MusicNotesHeroShelf" => SectionKind::Hero,
        "MusicCoverShelf" | "MusicCardShelf" | "MusicCircleCoverShelf" => SectionKind::Shelf,
        "MusicCoverGrid" | "MusicHorizontalLockupGrid" | "MusicCircleCoverGrid" => SectionKind::Grid,
        "MusicNamedBrickShelf" => SectionKind::Bricks,
        _ => return None,
    })
}

/// How deep a recommendation may nest recommendations (Apple groups them: "Because you listened to ...").
const MAX_NEST: u8 = 4;

/// A recommendation's title: its own, else the lead-in plus the name of its primary content, else its reason.
fn recommendation_title(rec: &Value) -> Option<String> {
    owned(rec, &["attributes", "title", "stringForDisplay"])
        .or_else(|| {
            let prefix = owned(rec, &["attributes", "titleWithoutName", "stringForDisplay"])?;
            let name = rec
                .pointer("/relationships/primary-content/data/0/attributes/name")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty());
            Some(match name {
                Some(n) if !prefix.to_lowercase().contains(&n.to_lowercase()) => format!("{prefix} {n}"),
                _ => prefix,
            })
        })
        .or_else(|| owned(rec, &["attributes", "reason", "stringForDisplay"]))
}

/// What a recommendation holds, with the recommendations nested in it (in `contents` or `recommendations`) flattened in.
fn recommendation_items<'a>(rec: &'a Value, res: &Resources<'a>, depth: u8, short: bool, out: &mut Vec<Item>) {
    if depth > MAX_NEST {
        return;
    }
    for raw in arr(rec, &["relationships", "contents", "data"]) {
        let entry = res.resolve(raw).unwrap_or(raw);
        if entry.get("type").and_then(Value::as_str) == Some("personal-recommendation") {
            recommendation_items(entry, res, depth + 1, short, out);
        } else if let Some(mut i) = item(entry) {
            // A category brick carries the short name ("Bollywood"), as the web player draws it.
            if short && let Some(n) = owned(entry, &["attributes", "shortName"]) {
                i.name = n;
            }
            // "Made for You", "We Recommend", "New Release": the line over a Top Picks card.
            i.badge = owned(raw, &["meta", "reason", "stringForDisplay"])
                .or_else(|| owned(entry, &["meta", "reason", "stringForDisplay"]));
            // A personal mix carries its name in its artwork: the web writes who is in it instead.
            if owned(entry, &["attributes", "playlistType"]).as_deref() == Some("personal-mix")
                && let Some(who) = owned(entry, &["attributes", "artistNames"])
            {
                i.art_has_name = true;
                i.description = Some(who);
            }
            out.push(i);
        }
    }
    for child in arr(rec, &["relationships", "recommendations", "data"]) {
        let child = res.resolve(child).unwrap_or(child);
        recommendation_items(child, res, depth + 1, short, out);
    }
}

fn dedupe(items: &mut Vec<Item>) {
    let mut seen = std::collections::HashSet::new();
    items.retain(|i| seen.insert((i.kind.clone(), i.id.clone())));
}

/// `/v1/me/recommendations` (Home) and `/v1/recommendations/{storefront}` (the search landing): `data` lists
/// personal recommendations and marketing items; the contents of each come inline or from `resources`. A recommendation
/// that only groups others shows what they hold, as the web player does.
pub fn recommendations_page(kind: &str, title: &str, body: &Value) -> Page {
    let res = Resources::of(body);
    let mut sections: Vec<Section> = Vec::new();
    for rec in body
        .get("data")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        let Some(rec) = res.resolve(rec) else { continue };
        let id = str_at(rec, &["id"]).unwrap_or_default();
        if sections.iter().any(|s| s.id == id) {
            continue;
        }
        match str_at(rec, &["type"]) {
            Some("personal-recommendation") => {
                let display = str_at(rec, &["attributes", "display", "kind"]).unwrap_or_default();
                let Some(sk) = recommendation_kind(display) else {
                    continue;
                };
                let mut items = Vec::new();
                recommendation_items(rec, &res, 0, sk == SectionKind::Bricks, &mut items);
                dedupe(&mut items);
                if items.is_empty() {
                    continue;
                }
                let mut s = section(id, sk, recommendation_title(rec), items);
                s.display = Some(display.to_owned());
                s.role = owned(rec, &["attributes", "kind"]);
                s.has_more = rec["attributes"]["hasSeeAll"].as_bool().unwrap_or(false);
                sections.push(s);
            }
            Some("marketing-items") => {
                if let Some(title) = owned(rec, &["attributes", "title"]) {
                    let mut s = section(id, SectionKind::Banner, Some(title), Vec::new());
                    s.subtitle = owned(rec, &["attributes", "subtitle"]);
                    sections.push(s);
                }
            }
            _ => {}
        }
    }
    Page::new(kind, title, sections)
}

/// The full contents of one recommendation (`/v1/me/recommendations/{id}/view/see-all`), as one grid.
pub fn see_all_page(body: &Value) -> Page {
    let mut page = recommendations_page("home.seeAll", "", body);
    if let Some(first) = page.sections.first() {
        page.title = first.title.clone().unwrap_or_default();
    }
    page
}

// ── New (the `music` editorial grouping) ────────────────────────────────────

/// The editorial element kinds the web player draws, as shelves of what they hold.
fn editorial_kind(code: &str) -> Option<SectionKind> {
    Some(match code {
        "316" | "317" | "320" | "383" => SectionKind::Hero,
        "326" | "327" | "345" | "385" | "387" | "488" => SectionKind::Shelf,
        "386" | "394" => SectionKind::Bricks,
        "391" => SectionKind::Links,
        _ => return None,
    })
}

/// A hero element of the New page (`designBadge` over `designTag`, with its own wide picture).
fn hero_card(el: &Value) -> Option<Item> {
    let attrs = el.get("attributes")?;
    let name = owned(attrs, &["designTag"])?;
    let art = attrs
        .get("artwork")
        .and_then(artwork)
        .or_else(|| attrs.get("editorialArtwork")?.get("subscriptionHero").and_then(artwork))?;
    Some(Item {
        id: str_at(el, &["id"])?.to_owned(),
        kind: "editorial-elements".to_owned(),
        name,
        badge: owned(attrs, &["designBadge"]),
        artwork: Some(art),
        url: owned(attrs, &["link", "url"]).or_else(|| contents_url(el)),
        ..Item::default()
    })
}

/// The page of what a hero element holds (an album, a DJ mix, a playlist...) when it has no link of its own: the
/// first of its `contents`, named the way the web player's links are.
fn contents_url(el: &Value) -> Option<String> {
    let first = arr(el, &["relationships", "contents", "data"]).first()?;
    let (kind, id) = (str_at(first, &["type"])?, str_at(first, &["id"])?);
    let dir = match kind {
        "albums" => "album",
        "playlists" => "playlist",
        "stations" => "station",
        "artists" => "artist",
        "music-videos" => "music-video",
        _ => return None,
    };
    Some(format!("https://music.apple.com/us/{dir}/x/{id}"))
}

/// `/v1/editorial/{storefront}/groupings?name=music`: the grouping holds a tab, the tab holds sections, each section
/// holds its contents directly or through one more level of elements (the hero list).
pub fn browse_page(title: &str, body: &Value) -> Page {
    let res = Resources::of(body);
    let tab = body["data"]
        .get(0)
        .and_then(|g| g["relationships"]["tabs"]["data"].get(0))
        .unwrap_or(&Value::Null);
    let mut sections = Vec::new();
    for el in arr(tab, &["relationships", "children", "data"]) {
        let Some(code) = str_at(el, &["attributes", "editorialElementKind"]) else {
            continue;
        };
        let Some(sk) = editorial_kind(code) else { continue };
        let mut items = items_of(arr(el, &["relationships", "contents", "data"]), &res);
        for child in arr(el, &["relationships", "children", "data"]) {
            // A hero card is the element itself: its badge, its line and its wide picture.
            if let Some(card) = hero_card(child) {
                items.push(card);
            } else {
                let badge = owned(child, &["attributes", "designBadge"]);
                for mut it in items_of(arr(child, &["relationships", "contents", "data"]), &res) {
                    it.badge = badge.clone();
                    items.push(it);
                }
            }
        }
        // "More to Explore": plain labelled links, no contents.
        if code == "391" {
            for l in arr(el, &["attributes", "links"]) {
                let (Some(label), Some(url)) = (owned(l, &["label"]), owned(l, &["url"])) else {
                    continue;
                };
                items.push(Item {
                    id: label.clone(),
                    kind: "links".into(),
                    name: label,
                    url: Some(url),
                    ..Item::default()
                });
            }
        }
        if items.is_empty() {
            continue;
        }
        let mut s = section(
            str_at(el, &["id"]).unwrap_or_default(),
            sk,
            owned(el, &["attributes", "name"]),
            items,
        );
        s.display = Some(code.to_owned());
        // The shelf's own element is a room whose contents are the full list.
        s.has_more = matches!(code, "326" | "327") && s.title.is_some() && s.id.bytes().all(|b| b.is_ascii_digit());
        sections.push(s);
    }
    Page::new("new", title, sections)
}

// ── Charts ──────────────────────────────────────────────────────────────────

/// `/v1/catalog/{storefront}/charts`: one list per chart, in the order of the types asked for.
pub fn charts_page(title: &str, body: &Value) -> Page {
    let mut sections = Vec::new();
    for ty in ["songs", "albums", "playlists", "music-videos"] {
        for chart in arr(body, &["results", ty]) {
            let items: Vec<Item> = arr(chart, &["data"]).iter().filter_map(item).collect();
            if items.is_empty() {
                continue;
            }
            let id = format!("{ty}:{}", str_at(chart, &["chart"]).unwrap_or("chart"));
            let kind = if ty == "songs" {
                SectionKind::List
            } else {
                SectionKind::Shelf
            };
            let mut s = section(&id, kind, owned(chart, &["name"]), items);
            s.role = owned(chart, &["chart"]);
            s.next_offset = chart["next"].as_str().and_then(offset_of_next);
            sections.push(s);
        }
    }
    Page::new("charts", title, sections)
}

/// `/v1/catalog/{storefront}/genres`: the category tiles, the children of Apple's "Music" genre (id 34) when it
/// lists them, otherwise every genre that has no parent.
pub fn genres_page(title: &str, body: &Value) -> Page {
    let all = arr(body, &["data"]);
    let parent = |g: &Value| owned(g, &["attributes", "parentId"]);
    let kids: Vec<&Value> = all.iter().filter(|g| parent(g).as_deref() == Some("34")).collect();
    let chosen: Vec<&Value> = if kids.is_empty() {
        all.iter()
            .filter(|g| parent(g).is_none() && str_at(g, &["id"]) != Some("34"))
            .collect()
    } else {
        kids
    };
    let items: Vec<Item> = chosen.into_iter().filter_map(item).collect();
    let mut sections = Vec::new();
    if !items.is_empty() {
        sections.push(section("genres", SectionKind::Bricks, None, items));
    }
    Page::new("genres", title, sections)
}

// ── Search ──────────────────────────────────────────────────────────────────

fn search_title(ty: &str) -> &str {
    match ty {
        "top" | "topResults" => "Top Results",
        "songs" => "Songs",
        "albums" => "Albums",
        "artists" => "Artists",
        "playlists" => "Playlists",
        "music-videos" => "Music Videos",
        "stations" => "Stations",
        "apple-curators" | "curators" => "Curators",
        "record-labels" => "Record Labels",
        "library-songs" => "Songs",
        "library-albums" => "Albums",
        "library-artists" => "Artists",
        "library-playlists" => "Playlists",
        "library-music-videos" => "Music Videos",
        _ => ty,
    }
}

/// `/v1/catalog/{storefront}/search` and `/v1/me/library/search`: a section per resource type, in the order Apple
/// reports (`meta.results.order`), then any type it did not list.
pub fn search_page(kind: &str, term: &str, body: &Value) -> Page {
    let results = body.get("results").and_then(Value::as_object);
    let mut order: Vec<String> = arr(body, &["meta", "results", "order"])
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if let Some(r) = results {
        for k in r.keys() {
            if !order.contains(k) {
                order.push(k.clone());
            }
        }
    }
    let mut sections = Vec::new();
    for ty in order {
        let Some(group) = results.and_then(|r| r.get(&ty)) else {
            continue;
        };
        let items: Vec<Item> = arr(group, &["data"]).iter().filter_map(item).collect();
        if items.is_empty() {
            continue;
        }
        let k = if ty.ends_with("songs") || ty == "topResults" {
            SectionKind::List
        } else {
            SectionKind::Shelf
        };
        let mut s = section(&ty, k, Some(search_title(&ty).to_owned()), items);
        s.next_offset = group["next"].as_str().and_then(offset_of_next);
        sections.push(s);
    }
    Page::new(kind, term, sections)
}

/// `/v1/catalog/{storefront}/search/suggestions`.
pub fn suggestions(body: &Value) -> Suggestions {
    let mut out = Suggestions::default();
    for s in arr(body, &["results", "suggestions"]) {
        match str_at(s, &["kind"]) {
            Some("terms") => {
                if let Some(term) = owned(s, &["searchTerm"]).filter(|t| !out.terms.iter().any(|h| &h.term == t)) {
                    out.terms.push(SuggestedTerm {
                        display: owned(s, &["displayTerm"]).unwrap_or_else(|| term.clone()),
                        term,
                    });
                }
            }
            Some("topResults") => {
                if let Some(hit) = s.get("content").and_then(item)
                    && !out.top.iter().any(|h| h.id == hit.id && h.kind == hit.kind)
                {
                    out.top.push(hit);
                }
            }
            _ => {}
        }
    }
    out
}

// ── The user's library and history ──────────────────────────────────────────

/// A flat list of library or history resources as one page.
pub fn list_page(kind: &str, title: &str, section_kind: SectionKind, body: &Value) -> Page {
    let res = Resources::of(body);
    let items = items_of(arr(body, &["data"]), &res);
    let mut page = Page::new(kind, title, Vec::new());
    page.next_offset = body["next"].as_str().and_then(offset_of_next);
    page.total = body["meta"]["total"].as_i64();
    if !items.is_empty() {
        page.sections.push(section(kind, section_kind, None, items));
    }
    page
}

/// One titled shelf from a history feed (`heavy-rotation`, `recent/played`), for a page that stacks several.
pub fn history_section(id: &str, title: &str, body: &Value) -> Option<Section> {
    let res = Resources::of(body);
    let items = items_of(arr(body, &["data"]), &res);
    (!items.is_empty()).then(|| section(id, SectionKind::Shelf, Some(title.to_owned()), items))
}

/// The page a library overview stacks: each shelf that has something in it.
pub fn stack_page(kind: &str, title: &str, sections: Vec<Section>) -> Page {
    Page::new(kind, title, sections)
}

/// The shelves under an album, in the web page's order.
pub const ALBUM_VIEWS: [&str; 7] = [
    "other-versions",
    "related-videos",
    "video-extras",
    "audio-extras",
    "more-by-artist",
    "appears-on",
    "you-might-also-like",
];

/// An album's own page: a `head` section (the album, its facts in `subtitle`, its blurb in `display`) and its
/// `tracks`, then the shelves of the views asked for (Other Versions, More By and so on), as the web page has them.
/// `body` is `/v1/catalog/{sf}/albums/{id}?include=tracks&views=...`.
pub fn album_page(body: &Value) -> Page {
    let d = &body["data"][0];
    let attrs = &d["attributes"];
    let tracks: Vec<Item> = arr(d, &["relationships", "tracks", "data"])
        .iter()
        .filter_map(item)
        .collect();
    let minutes = tracks.iter().filter_map(|t| t.duration_ms).sum::<i64>() / 60_000;
    let genre = arr(attrs, &["genreNames"])
        .iter()
        .filter_map(Value::as_str)
        .find(|g| *g != "Music");
    let year = owned(attrs, &["releaseDate"]).map(|r| r.chars().take(4).collect::<String>());
    let mut facts: Vec<String> = Vec::new();
    facts.extend(genre.map(str::to_owned));
    facts.extend(year.filter(|y| !y.is_empty()));
    if !tracks.is_empty() {
        facts.push(format!("{} Songs, {} Minutes", tracks.len(), minutes));
    }
    let name = owned(attrs, &["name"]).unwrap_or_default();
    let mut sections = Vec::new();
    if let Some(mut head) = item(d) {
        dress(&mut head, d);
        let mut sec = section("head", SectionKind::Banner, None, vec![head]);
        sec.subtitle = Some(facts.join(" \u{2022} "));
        sec.display = owned(attrs, &["editorialNotes", "standard"])
            .or_else(|| owned(attrs, &["editorialNotes", "short"]))
            .map(|n| strip_tags(&n));
        sections.push(sec);
    }
    if !tracks.is_empty() {
        sections.push(section("tracks", SectionKind::List, None, tracks));
    }
    for view in ALBUM_VIEWS {
        let items: Vec<Item> = arr(&d["views"][view], &["data"]).iter().filter_map(item).collect();
        if !items.is_empty() {
            // Apple names the shelf, in the language asked for ("More By Curtain Blue").
            let title = owned(&d["views"][view], &["attributes", "title"]);
            sections.push(section(view, SectionKind::Shelf, title, items));
        }
    }
    Page::new("album", &name, sections)
}

/// A playlist's page: a `head` section (the playlist; its facts in `subtitle`, its description in `display`) and its
/// `tracks`. `head` is `/v1/me/library/playlists/{id}`, `tracks` its `/tracks`.
/// The square moving cover of a page's header, and the colour that goes with it: Apple colours such a page from the
/// video's first picture, not the still cover. A library playlist has both on its catalogue copy only.
fn dress(h: &mut Item, d: &Value) {
    let both = [d, &d["relationships"]["catalog"]["data"][0]];
    if h.motion_square.is_none() {
        h.motion_square = both.iter().find_map(|r| {
            ["motionSquareVideo1x1", "motionDetailSquare"]
                .iter()
                .find_map(|k| owned(&r["attributes"], &["editorialVideo", k, "video"]))
        });
    }
    let colour = both
        .iter()
        .find_map(|r| {
            ["motionSquareVideo1x1", "motionDetailSquare"]
                .iter()
                .find_map(|k| owned(&r["attributes"], &["editorialVideo", k, "previewFrame", "bgColor"]))
        })
        .or_else(|| {
            both.iter()
                .find_map(|r| owned(&r["attributes"], &["artwork", "bgColor"]))
        });
    if let (Some(a), Some(c)) = (h.artwork.as_mut(), colour) {
        a.bg_color = Some(c);
    }
}

pub fn playlist_page(head: &Value, tracks: &Value) -> Page {
    let d = &head["data"][0];
    let attrs = &d["attributes"];
    let items = items_of(arr(tracks, &["data"]), &Resources::of(tracks));
    let minutes = items.iter().filter_map(|t| t.duration_ms).sum::<i64>() / 60_000;
    let name = owned(attrs, &["name"]).unwrap_or_default();
    let mut facts: Vec<String> = Vec::new();
    if let Some(when) = owned(attrs, &["lastModifiedDate"]).or_else(|| owned(attrs, &["dateAdded"])) {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let month = when
            .get(5..7)
            .and_then(|m| m.parse::<usize>().ok())
            .filter(|m| (1..=12).contains(m));
        if let (Some(m), Some(y)) = (month, when.get(..4)) {
            facts.push(format!("Last Updated {} {}", MONTHS[m - 1], y));
        }
    }
    facts.push(format!("{} Songs, {} minutes", items.len(), minutes));
    let mut sections = Vec::new();
    if let Some(mut h) = item(d) {
        dress(&mut h, d);
        if h.name.is_empty() {
            h.name = name.clone();
        }
        let mut sec = section("head", SectionKind::Banner, None, vec![h]);
        sec.subtitle = Some(facts.join(" \u{2022} "));
        sec.display = owned(attrs, &["description", "standard"]);
        sections.push(sec);
    }
    if !items.is_empty() {
        sections.push(section("tracks", SectionKind::List, None, items));
    }
    Page::new("playlist", &name, sections)
}

/// The text of an editorial note without its HTML tags.
fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'")
}

/// An artist's page: a `head` section (the artist) and the shelves Apple's artist views give: `top-songs`,
/// `latest-release`, `full-albums`, `singles`. `body` is `/v1/catalog/{sf}/artists/{id}?views=...`.
pub fn artist_page(body: &Value) -> Page {
    let d = &body["data"][0];
    let name = owned(&d["attributes"], &["name"]).unwrap_or_default();
    let mut sections = Vec::new();
    if let Some(mut head) = item(d) {
        // An artist's header is a photograph: the one Apple's own player fills its header with, else the 4:1 banner
        // (often padded with a lot of empty background), else the portrait. The other editorial pictures of an artist
        // carry logos and lettering. For an artist without a photograph, the portrait is one of their album covers:
        // that is no header, and Apple's player shows the name alone. (The portrait itself stays, for the page's colour.)
        head.hero_artwork = ["centeredFullscreenBackground", "bannerUber"]
            .iter()
            .find_map(|k| d["attributes"]["editorialArtwork"].get(k).and_then(artwork))
            .or_else(|| head.artwork.clone().filter(|a| !is_album_cover(&a.url)));
        // Under a moving header lies the video's own first picture, so that nothing jumps when it starts.
        if head.motion_wide.is_some()
            && let Some(first) = MOTION_WIDE
                .iter()
                .map(|k| &d["attributes"]["editorialVideo"][*k])
                .find(|v| v["video"].is_string())
                .and_then(|v| artwork(&v["previewFrame"]))
        {
            head.hero_artwork = Some(first);
        }
        sections.push(section("head", SectionKind::Banner, None, vec![head]));
    }
    for (view, title_of, kind) in [
        ("top-songs", "Top Songs", SectionKind::List),
        ("latest-release", "Latest Release", SectionKind::Shelf),
        // An album or a playlist Apple puts forward; which of the two, its own title says.
        ("featured-release", "Featured", SectionKind::Shelf),
        ("full-albums", "Albums", SectionKind::Shelf),
        ("singles", "Singles & EPs", SectionKind::Shelf),
        ("featured-albums", "Essential Albums", SectionKind::Shelf),
        // The rest, in the order Apple's page has them.
        ("music-videos", "Music Videos", SectionKind::Shelf),
        ("playlists", "Artist Playlists", SectionKind::Shelf),
        ("radio-shows", "Radio Shows", SectionKind::Shelf),
        ("live-albums", "Live Albums", SectionKind::Shelf),
        ("compilation-albums", "Compilations", SectionKind::Shelf),
        ("appears-on-albums", "Appears On", SectionKind::Shelf),
        ("more-to-hear", "More To Hear", SectionKind::Shelf),
        ("more-to-see", "More To See", SectionKind::Shelf),
        ("similar-artists", "Similar Artists", SectionKind::Shelf),
    ] {
        let mut items: Vec<Item> = arr(&d["views"][view], &["data"]).iter().filter_map(item).collect();
        // Apple's card for the latest release says when it came out and how many songs it has.
        if view == "latest-release"
            && let Some(first) = items.first_mut()
        {
            let attrs = &d["views"][view]["data"][0]["attributes"];
            first.description = str_at(attrs, &["releaseDate"]).and_then(day);
            if let Some(n) = attrs["trackCount"].as_i64() {
                first.subtitle = Some(format!("{n} {}", if n == 1 { "song" } else { "songs" }));
            }
        }
        if !items.is_empty() {
            let title = owned(&d["views"][view], &["attributes", "title"]).filter(|_| view == "featured-release");
            sections.push(section(
                view,
                kind,
                Some(title.unwrap_or_else(|| title_of.to_owned())),
                items,
            ));
        }
    }
    Page::new("artist", &name, sections)
}

#[cfg(test)]
mod tests;
