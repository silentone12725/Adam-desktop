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
    assert_eq!(card.url.as_deref(), Some("https://music.apple.com/us/album/x/1234567890"));
    let linked = serde_json::json!({"id":"9","attributes":{"designTag":"T","link":{"url":"https://music.apple.com/us/playlist/p/pl.1"},
        "artwork":{"url":"https://x/{w}x{h}.jpg","width":100,"height":50}},
        "relationships":{"contents":{"data":[{"id":"1","type":"albums"}]}}});
    assert_eq!(hero_card(&linked).unwrap().url.as_deref(), Some("https://music.apple.com/us/playlist/p/pl.1"));
    let odd = serde_json::json!({"id":"9","attributes":{"designTag":"T","artwork":{"url":"https://x/{w}x{h}.jpg","width":100,"height":50}},
        "relationships":{"contents":{"data":[{"id":"1","type":"curators"}]}}});
    assert!(hero_card(&odd).unwrap().url.is_none());
}
