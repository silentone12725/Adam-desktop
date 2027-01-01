use serde_json::{Value, json};

use super::*;

fn fixture(name: &str) -> Value {
    let path = format!("{}/../../testdata/pages/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn the_search_landing_is_a_shelf_of_bricks() {
    let page = recommendations_page("search.landing", "Search", &fixture("landing"));
    assert_eq!(page.sections.len(), 2);
    let s = &page.sections[0];
    assert_eq!(s.kind, SectionKind::Bricks);
    assert_eq!(s.title.as_deref(), Some("Browse Categories"));
    assert_eq!(s.display.as_deref(), Some("MusicNamedBrickShelf"));
    assert!(
        s.items
            .iter()
            .any(|i| i.name == "Holiday" && i.kind == "apple-curators")
    );
    assert!(s.items.iter().all(|i| i.artwork.is_some()));
}

#[test]
fn browse_keeps_the_sections_the_web_draws() {
    let page = browse_page("New", &fixture("browse"));
    assert_eq!(page.kind, "new");
    assert!(!page.sections.is_empty());
    // The hero list (316) and the swooshes (326) are both drawn; the link list is a list of links.
    assert!(page.sections.iter().any(|s| s.kind == SectionKind::Hero));
    assert!(
        page.sections
            .iter()
            .any(|s| s.title.as_deref() == Some("New This Week"))
    );
    assert!(page.sections.iter().all(|s| !s.items.is_empty()));
}

#[test]
fn search_orders_the_sections_as_apple_reports() {
    let page = search_page("search.results", "khat", &fixture("search"));
    let ids: Vec<&str> = page.sections.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["songs", "albums", "artists", "music-videos"]);
    assert_eq!(page.sections[0].kind, SectionKind::List);
    assert_eq!(page.sections[0].title.as_deref(), Some("Songs"));
    // `next` links carry the offset to ask for.
    assert_eq!(page.sections[0].next_offset, Some(21));
    assert_eq!(page.sections[2].next_offset, None);
    let song = &page.sections[0].items[0];
    assert!(song.duration_ms.is_some());
    assert!(song.play.is_some());
}

#[test]
fn suggestions_split_terms_from_top_results() {
    let s = suggestions(&fixture("suggest"));
    assert!(s.terms.iter().any(|t| t.term == "khalid"));
    assert!(!s.top.is_empty());
    assert!(s.top.iter().all(|i| !i.name.is_empty()));
}

#[test]
fn charts_are_a_list_per_chart() {
    let page = charts_page("Charts", &fixture("charts"));
    let titles: Vec<_> = page.sections.iter().filter_map(|s| s.title.as_deref()).collect();
    assert_eq!(titles, ["Top Songs", "Top Albums", "Top Playlists", "Top Videos"]);
    assert_eq!(page.sections[0].kind, SectionKind::List);
    assert_eq!(page.sections[0].id, "songs:most-played");
}

#[test]
fn home_draws_known_shelves_and_drops_unknown_or_empty_ones() {
    let body = json!({
        "data": [
            {"id": "a", "type": "personal-recommendation", "attributes": {
                "display": {"kind": "MusicSuperHeroShelf"}, "kind": "music-recommendations",
                "title": {"stringForDisplay": "Made for You"}, "hasSeeAll": true},
             "relationships": {"contents": {"data": [{"id": "1", "type": "playlists"}]}}},
            {"id": "b", "type": "personal-recommendation", "attributes": {
                "display": {"kind": "MusicSomethingNew"}, "title": {"stringForDisplay": "Unknown"}},
             "relationships": {"contents": {"data": [{"id": "1", "type": "playlists"}]}}},
            {"id": "c", "type": "personal-recommendation", "attributes": {
                "display": {"kind": "MusicCoverShelf"}, "title": {"stringForDisplay": "Empty"}},
             "relationships": {"contents": {"data": []}}},
            {"id": "d", "type": "personal-recommendation", "attributes": {
                "display": {"kind": "MusicCoverShelf"}, "kind": "recently-played",
                "title": {"stringForDisplay": "Recently Played"}},
             "relationships": {"contents": {"data": [
                {"id": "9", "type": "albums", "attributes": {"name": "Inline", "artistName": "Me", "contentRating": "explicit"}}]}}}
        ],
        "resources": {"playlists": {"1": {"id": "1", "type": "playlists", "attributes": {
            "name": "Mix", "curatorName": "Apple Music", "url": "https://music.apple.com/x"}}}}
    });
    let page = recommendations_page("home", "Home", &body);
    assert_eq!(page.sections.len(), 2);
    let hero = &page.sections[0];
    assert_eq!((hero.kind, hero.has_more), (SectionKind::Hero, true));
    assert_eq!(hero.items[0].name, "Mix");
    assert_eq!(hero.items[0].subtitle.as_deref(), Some("Apple Music"));
    assert_eq!(hero.items[0].detail.as_deref(), Some("/api/v1/catalog/playlists/1"));
    let recent = &page.sections[1];
    assert_eq!(recent.role.as_deref(), Some("recently-played"));
    assert!(recent.items[0].explicit);
}

#[test]
fn library_items_carry_their_catalog_id_and_no_detail_route() {
    let body = json!({
        "data": [{"id": "l.abc", "type": "library-albums",
            "attributes": {"name": "Kept", "artistName": "A", "playParams": {"id": "l.abc", "kind": "album", "isLibrary": true}},
            "relationships": {"catalog": {"data": [{"id": "123", "type": "albums"}]}}}],
        "next": "/v1/me/library/albums?offset=25",
        "meta": {"total": 90}
    });
    let page = list_page("library.albums", "Albums", SectionKind::Grid, &body);
    assert_eq!((page.next_offset, page.total), (Some(25), Some(90)));
    let it = &page.sections[0].items[0];
    assert_eq!(it.catalog_id.as_deref(), Some("123"));
    assert!(it.detail.is_none());
}

#[test]
fn an_empty_answer_is_an_empty_page() {
    let page = list_page("library.songs", "Songs", SectionKind::List, &json!({"data": []}));
    assert!(page.sections.is_empty());
    assert!(browse_page("New", &json!({})).sections.is_empty());
    assert!(suggestions(&json!({})).terms.is_empty());
}

#[test]
fn the_offset_is_read_from_a_next_link() {
    assert_eq!(
        offset_of_next("/v1/catalog/us/search?l=en-US&offset=21&term=x"),
        Some(21)
    );
    assert_eq!(offset_of_next("/v1/x"), None);
}

#[test]
fn genres_are_the_children_of_music() {
    let body = json!({"data": [
        {"id": "34", "type": "genres", "attributes": {"name": "Music"}},
        {"id": "14", "type": "genres", "attributes": {"name": "Pop", "parentId": "34", "parentName": "Music"}},
        {"id": "99", "type": "genres", "attributes": {"name": "Sub", "parentId": "14"}}
    ]});
    let page = genres_page("Genres", &body);
    let names: Vec<_> = page.sections[0].items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["Pop"]);
    assert_eq!(
        page.sections[0].items[0].detail.as_deref(),
        Some("/api/v1/pages/charts?genre=14")
    );
}

#[test]
fn repeated_suggestions_are_listed_once() {
    let body = json!({"results": {"suggestions": [
        {"kind": "terms", "searchTerm": "a", "displayTerm": "a"},
        {"kind": "terms", "searchTerm": "a", "displayTerm": "a"}
    ]}});
    assert_eq!(suggestions(&body).terms.len(), 1);
}

#[test]
fn a_group_of_recommendations_shows_what_its_members_hold() {
    let body = json!({"data": [{
        "id": "g", "type": "personal-recommendation",
        "attributes": {"display": {"kind": "MusicCoverShelf"}, "isGroupRecommendation": true,
                       "titleWithoutName": {"stringForDisplay": "Because you listened to"}},
        "relationships": {
            "primary-content": {"data": [{"id": "p", "type": "artists", "attributes": {"name": "Khalid"}}]},
            "contents": {"data": [
                {"id": "r1", "type": "personal-recommendation", "relationships": {"contents": {"data": [
                    {"id": "1", "type": "albums", "attributes": {"name": "One"}},
                    {"id": "2", "type": "albums", "attributes": {"name": "Two"}}]}}},
                {"id": "r2", "type": "personal-recommendation", "relationships": {"contents": {"data": [
                    {"id": "2", "type": "albums", "attributes": {"name": "Two"}}]}}}
            ]}}
    }]});
    let page = recommendations_page("home", "Home", &body);
    assert_eq!(
        page.sections[0].title.as_deref(),
        Some("Because you listened to Khalid")
    );
    let names: Vec<_> = page.sections[0].items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["One", "Two"]);
}

#[test]
fn a_hero_without_a_link_points_at_what_it_holds() {
    let el = serde_json::json!({"id":"9","attributes":{"designTag":"Our 2026 Megamix","designBadge":"EXCLUSIVE DJ MIX",
        "artwork":{"url":"https://x/{w}x{h}.jpg","width":100,"height":50}},
        "relationships":{"contents":{"data":[{"id":"1234567890","type":"albums"}]}}});
    let card = hero_card(&el).unwrap();
    assert_eq!(
        card.url.as_deref(),
        Some("https://music.apple.com/us/album/x/1234567890")
    );
    let linked = serde_json::json!({"id":"9","attributes":{"designTag":"T","link":{"url":"https://music.apple.com/us/playlist/p/pl.1"},
        "artwork":{"url":"https://x/{w}x{h}.jpg","width":100,"height":50}},
        "relationships":{"contents":{"data":[{"id":"1","type":"albums"}]}}});
    assert_eq!(
        hero_card(&linked).unwrap().url.as_deref(),
        Some("https://music.apple.com/us/playlist/p/pl.1")
    );
    let odd = serde_json::json!({"id":"9","attributes":{"designTag":"T","artwork":{"url":"https://x/{w}x{h}.jpg","width":100,"height":50}},
        "relationships":{"contents":{"data":[{"id":"1","type":"curators"}]}}});
    assert!(hero_card(&odd).unwrap().url.is_none());
}

fn res(kind: &str, id: &str, attrs: Value) -> Value {
    json!({"id": id, "type": kind, "attributes": attrs})
}

#[test]
fn an_album_page_has_its_facts_over_its_tracks() {
    let body = json!({"data": [{
    "id": "1", "type": "albums",
    "attributes": {"name": "Blue", "genreNames": ["Music", "Jazz"], "releaseDate": "1959-08-17",
        "editorialNotes": {"short": "A <i>classic</i> record"}},
    "relationships": {"tracks": {"data": [
        res("songs", "2", json!({"name": "One", "durationInMillis": 90_000})),
        res("songs", "3", json!({"name": "Two", "durationInMillis": 90_000})),
        res("songs", "4", json!({})),
    ]}}}]});
    let p = album_page(&body);
    assert_eq!((p.kind.as_str(), p.title.as_str()), ("album", "Blue"));
    assert_eq!(
        p.sections[0].subtitle.as_deref(),
        Some("Jazz \u{2022} 1959 \u{2022} 2 Songs, 3 Minutes")
    );
    assert_eq!(p.sections[0].display.as_deref(), Some("A classic record"));
    assert_eq!(p.sections[1].items.len(), 2, "a track with no name is left out");
    let empty = album_page(&json!({}));
    assert!(empty.sections.is_empty());
}

#[test]
fn a_playlist_page_says_when_it_was_updated_and_how_long_it_runs() {
    let head = json!({"data": [res("playlists", "p", json!({"name": "Mix", "lastModifiedDate": "2024-03-09T00:00:00Z",
        "description": {"standard": "For the road"}}))]});
    let tracks = json!({"data": [res("songs", "1", json!({"name": "A", "durationInMillis": 61_000}))]});
    let p = playlist_page(&head, &tracks);
    assert_eq!(
        p.sections[0].subtitle.as_deref(),
        Some("Last Updated Mar 2024 \u{2022} 1 Songs, 1 minutes")
    );
    assert_eq!(p.sections[0].display.as_deref(), Some("For the road"));
    assert_eq!(p.sections[1].items[0].name, "A");
    // A date that is not one is left out; a library playlist uses the day it was added.
    let head = json!({"data": [res("library-playlists", "p", json!({"name": "Mine", "dateAdded": "2024-99"}))]});
    let p = playlist_page(&head, &json!({"data": []}));
    assert_eq!(p.sections.len(), 1);
    assert_eq!(p.sections[0].subtitle.as_deref(), Some("0 Songs, 0 minutes"));
}

#[test]
fn an_artist_page_lists_its_views_in_order_and_uses_the_picture_as_the_banner() {
    let body = json!({"data": [{"id": "7", "type": "artists",
    "attributes": {"name": "Ann", "artwork": {"url": "u/{w}x{h}", "width": 10, "height": 10}},
    "views": {
        "singles": {"data": [res("albums", "3", json!({"name": "S"}))]},
        "top-songs": {"data": [res("songs", "2", json!({"name": "T"}))]},
        "full-albums": {"data": []}
    }}]});
    let p = artist_page(&body);
    let titles: Vec<_> = p.sections.iter().map(|s| s.title.as_deref()).collect();
    assert_eq!(titles, [None, Some("Top Songs"), Some("Singles & EPs")]);
    assert_eq!(p.sections[0].items[0].hero_artwork, p.sections[0].items[0].artwork);
    assert_eq!(p.sections[1].kind, SectionKind::List);
}

#[test]
fn a_see_all_page_takes_the_title_of_its_shelf_and_announcements_become_banners() {
    let shelf = json!({"id": "r1", "type": "personal-recommendation",
        "attributes": {"display": {"kind": "MusicCoverShelf"}, "reason": {"stringForDisplay": "Because"}},
        "relationships": {"contents": {"data": [res("albums", "1", json!({"name": "A"}))]}}});
    let p = see_all_page(&json!({"data": [shelf]}));
    assert_eq!(p.title, "Because");
    assert_eq!(see_all_page(&json!({"data": []})).title, "");
    let ad = json!({"id": "m", "type": "marketing-items", "attributes": {"title": "Try it", "subtitle": "Free"}});
    let other = json!({"id": "x", "type": "something-else", "attributes": {}});
    let p = recommendations_page("home", "Home", &json!({"data": [ad.clone(), ad, other]}));
    assert_eq!(p.sections.len(), 1, "a repeated id is drawn once");
    assert_eq!(
        (p.sections[0].kind, p.sections[0].subtitle.as_deref()),
        (SectionKind::Banner, Some("Free"))
    );
}

#[test]
fn nested_recommendations_are_flattened_but_not_without_end() {
    let leaf = |n: u32| res("albums", &n.to_string(), json!({"name": format!("A{n}")}));
    let mut rec = json!({"id": "deep", "type": "personal-recommendation", "attributes": {},
        "relationships": {"contents": {"data": [leaf(99)]}}});
    for n in 0..8 {
        rec = json!({"id": format!("g{n}"), "type": "personal-recommendation", "attributes": {},
            "relationships": {"contents": {"data": [leaf(n)]}, "recommendations": {"data": [rec]}}});
    }
    rec["attributes"] = json!({"display": {"kind": "MusicCoverGrid"}});
    let p = recommendations_page("home", "Home", &json!({"data": [rec]}));
    let names: Vec<_> = p.sections[0].items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["A7", "A6", "A5", "A4", "A3"]);
}

#[test]
fn categories_come_from_the_music_genre_or_from_every_root() {
    let g = |id: &str, parent: Option<&str>| {
        res(
            "genres",
            id,
            parent.map_or(json!({"name": id}), |p| json!({"name": id, "parentId": p})),
        )
    };
    let ids = |v: Value| -> Vec<String> {
        genres_page("Browse", &v)
            .sections
            .iter()
            .flat_map(|s| s.items.iter().map(|i| i.id.clone()))
            .collect()
    };
    assert_eq!(
        ids(json!({"data": [g("34", None), g("20", Some("34")), g("99", Some("20"))]})),
        ["20"]
    );
    assert_eq!(
        ids(json!({"data": [g("34", None), g("21", None), g("99", Some("21"))]})),
        ["21"]
    );
    assert!(genres_page("Browse", &json!({"data": []})).sections.is_empty());
}

#[test]
fn every_resource_type_of_a_search_has_its_heading() {
    let types = [
        ("top", "Top Results"),
        ("songs", "Songs"),
        ("albums", "Albums"),
        ("artists", "Artists"),
        ("playlists", "Playlists"),
        ("music-videos", "Music Videos"),
        ("stations", "Stations"),
        ("curators", "Curators"),
        ("record-labels", "Record Labels"),
        ("library-songs", "Songs"),
        ("library-albums", "Albums"),
        ("library-artists", "Artists"),
        ("library-playlists", "Playlists"),
        ("library-music-videos", "Music Videos"),
        ("podcasts", "podcasts"),
    ];
    for (ty, title) in types {
        let body = json!({"results": {ty: {"data": [res(ty, "1", json!({"name": "n"}))]}, "none": {"data": []}}});
        let p = search_page("search", "x", &body);
        assert_eq!(p.sections.len(), 1, "{ty}");
        assert_eq!(p.sections[0].title.as_deref(), Some(title), "{ty}");
    }
}

#[test]
fn hero_cards_link_to_the_first_thing_they_hold() {
    let child = |kind: &str| {
        json!({"id": "e", "type": "editorial-elements",
            "attributes": {"designTag": "New", "artwork": {"url": "u"}},
            "relationships": {"contents": {"data": [{"type": kind, "id": "5"}]}}})
    };
    let page = |kind: &str| {
        let body = json!({"data": [{"relationships": {"tabs": {"data": [{"relationships": {"children": {"data": [
            {"id": "s", "attributes": {"editorialElementKind": "316"},
             "relationships": {"children": {"data": [child(kind)]}}},
            {"id": "l", "attributes": {"editorialElementKind": "391",
                "links": [{"label": "Charts", "url": "https://x"}, {"label": "no address"}]}},
            {"id": "unknown", "attributes": {"editorialElementKind": "999"}},
            {"id": "nokind", "attributes": {}}
        ]}}}]}}}]});
        browse_page("New", &body)
    };
    for (kind, dir) in [
        ("albums", "album"),
        ("playlists", "playlist"),
        ("stations", "station"),
        ("artists", "artist"),
        ("music-videos", "music-video"),
    ] {
        let p = page(kind);
        assert_eq!(
            p.sections[0].items[0].url.as_deref(),
            Some(format!("https://music.apple.com/us/{dir}/x/5").as_str())
        );
        assert_eq!(p.sections[1].items.len(), 1);
        assert_eq!(p.sections.len(), 2);
    }
    assert_eq!(page("songs").sections[0].items[0].url, None);
}

#[test]
fn an_artist_header_takes_the_wide_banner_and_otherwise_the_portrait() {
    let page = |editorial: Value| {
        artist_page(&serde_json::json!({"data":[{"id":"1","type":"artists","attributes":{
            "name":"Ann",
            "artwork":{"url":"portrait","width":2400,"height":2400},
            "editorialArtwork": editorial}}]}))
    };
    let hero = |p: Page| p.sections[0].items[0].hero_artwork.clone().unwrap().url;
    let logo = serde_json::json!({"url":"logo","width":4320,"height":1080});
    let banner = serde_json::json!({"url":"banner","width":4320,"height":1080});
    assert_eq!(
        hero(page(
            serde_json::json!({"subscriptionHero": logo, "bannerUber": banner})
        )),
        "banner"
    );
    assert_eq!(hero(page(serde_json::json!({"subscriptionHero": logo}))), "portrait");
    let full = serde_json::json!({"url":"full","width":4320,"height":2160});
    assert_eq!(
        hero(page(
            serde_json::json!({"bannerUber": banner, "centeredFullscreenBackground": full})
        )),
        "full"
    );
}

#[test]
fn a_moving_header_stands_on_the_videos_first_picture() {
    let page = artist_page(&serde_json::json!({"data":[{"id":"1","type":"artists","attributes":{
        "name":"Ann",
        "editorialArtwork":{"bannerUber":{"url":"banner","width":4320,"height":1080}},
        "editorialVideo":{"motionArtistWide16x9":{"video":"v","previewFrame":{"url":"first","width":3840,"height":2160}}}
    }}]}));
    let head = &page.sections[0].items[0];
    assert_eq!(head.motion_wide.as_deref(), Some("v"));
    assert_eq!(head.hero_artwork.as_ref().map(|a| a.url.as_str()), Some("first"));
}

#[test]
fn an_album_cover_is_not_an_artists_header() {
    let page = |url: &str| {
        artist_page(&serde_json::json!({"data":[{"id":"1","type":"artists","attributes":{
            "name":"Ann","artwork":{"url":url,"width":3000,"height":3000}}}]}))
    };
    let head = |url: &str| page(url).sections[0].items[0].clone();
    let cover = head("https://is1-ssl.mzstatic.com/image/thumb/Music211/v4/a/{w}x{h}ac.jpg");
    assert!(cover.hero_artwork.is_none());
    assert!(cover.artwork.is_some());
    let photo = head("https://is1-ssl.mzstatic.com/image/thumb/AMCArtistImages221/v4/a/{w}x{h}bb.jpg");
    assert_eq!(photo.hero_artwork, photo.artwork);
    // A photograph kept in a music store is still a photograph.
    let promo = head("https://is1-ssl.mzstatic.com/image/thumb/Music126/v4/a/pr_source.png/{w}x{h}bb.jpg");
    assert_eq!(promo.hero_artwork, promo.artwork);
}

#[test]
fn a_library_playlist_takes_its_moving_cover_and_colour_from_the_catalogue_copy() {
    let head = serde_json::json!({ "data": [{
        "id": "p.1", "type": "library-playlists",
        "attributes": { "name": "Mix", "artwork": { "url": "u/{w}x{h}", "width": 1, "height": 1 } },
        "relationships": { "catalog": { "data": [{ "attributes": {
            "artwork": { "url": "c", "bgColor": "273a36" },
            "editorialVideo": { "motionDetailSquare": { "video": "v.m3u8", "previewFrame": { "bgColor": "17201b" } } }
        } }] } }
    }] });
    let page = playlist_page(&head, &serde_json::json!({ "data": [] }));
    let h = &page.sections[0].items[0];
    assert_eq!(h.motion_square.as_deref(), Some("v.m3u8"));
    assert_eq!(h.artwork.as_ref().and_then(|a| a.bg_color.as_deref()), Some("17201b"));
}

#[test]
fn an_album_page_has_the_shelves_apple_sends_under_its_tracks() {
    let album = |id: &str| serde_json::json!({ "id": id, "type": "albums", "attributes": { "name": "Other" } });
    let page = album_page(&serde_json::json!({ "data": [{
        "id": "1", "type": "albums", "attributes": { "name": "Mine" },
        "views": {
            "more-by-artist": { "attributes": { "title": "More By Someone" }, "data": [album("2")] },
            "other-versions": { "attributes": { "title": "Other Versions" }, "data": [album("3")] },
            "appears-on": { "attributes": { "title": "Featured On" }, "data": [] }
        }
    }] }));
    let shelves: Vec<_> = page.sections.iter().filter(|s| s.id != "head").map(|s| s.title.as_deref()).collect();
    assert_eq!(shelves, [Some("Other Versions"), Some("More By Someone")], "in the web page's order, none empty");
}
