//! The page sources that need more than one answer: library albums and playlists, catalog playlists, videos, uploads
//! and stations, served by the local stand-in.

use super::nettest::{self, json};
use super::*;

fn song(id: &str, name: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"songs","attributes":{{"name":"{name}","artistName":"A","durationInMillis":1000}}}}"#
    )
}

fn list(items: &[String]) -> String {
    format!(r#"{{"data":[{}]}}"#, items.join(","))
}

fn names(l: &Loaded) -> Vec<String> {
    l.page
        .sections
        .iter()
        .flat_map(|s| s.items.iter().map(|i| i.name.clone()))
        .collect()
}

fn answers(path: &str) -> (u16, Vec<u8>) {
    let video = r#"{"id":"42","type":"music-videos","attributes":{"name":"Clip","artistName":"Band","releaseDate":"2020-01-01","uploadDate":"2021-02-02","durationInMillis":1000,"durationInMilliseconds":2000},
        "views":{"more-by-artist":{"data":[{"id":"43","type":"music-videos","attributes":{"name":"Other"}}]},"more-in-genre":{"data":[]}}}"#;
    if path.contains("/uploaded-videos/") || path.contains("/music-videos/42") {
        json(&format!(r#"{{"data":[{video}]}}"#))
    } else if path.contains("/me/library/albums/l.catalog/tracks")
        || path.contains("/me/library/albums/l.upload/tracks")
    {
        json(&list(&[song("i.1", "Mine")]))
    } else if path.contains("/me/library/albums/l.catalog") {
        json(
            r#"{"data":[{"id":"l.catalog","type":"library-albums","attributes":{"name":"Whole"},"relationships":{"catalog":{"data":[{"id":"77"}]}}}]}"#,
        )
    } else if path.contains("/me/library/albums/l.upload") {
        json(r#"{"data":[{"id":"l.upload","type":"library-albums","attributes":{"name":"Upload"}}]}"#)
    } else if path.contains("/catalog/us/albums/77/tracks") {
        json(&list(&[song("1", "Catalog one"), song("2", "Catalog two")]))
    } else if path.contains("/catalog/us/playlists/pl.x") {
        json(&format!(
            r#"{{"data":[{{"id":"pl.x","type":"playlists","attributes":{{"name":"Apple's"}},"relationships":{{"tracks":{}}}}}]}}"#,
            list(&[song("3", "Third")])
        ))
    } else if path.contains("/me/library/playlists/p.mine/tracks") {
        json(&list(&[song("i.9", "Own track")]))
    } else if path.contains("/me/library/playlists/p.mine") {
        json(r#"{"data":[{"id":"p.mine","type":"library-playlists","attributes":{"name":"Own"}}]}"#)
    } else if path.contains("/stations/ra.songs") {
        json(r#"{"data":[{"id":"ra.songs","type":"stations","attributes":{"name":"Mix"}}]}"#)
    } else if path.contains("/stations/ra.episode") {
        json(
            r#"{"data":[{"id":"ra.episode","type":"stations","attributes":{"name":"Show","isLive":false,"playParams":{"format":"stream"}}}]}"#,
        )
    } else if path.contains("/next-tracks/ra.songs") {
        json(&list(&[song("5", "Next up")]))
    } else if path.contains("/history/heavy-rotation") || path.contains("/recent/played") {
        json(r#"{"data":[{"id":"1","type":"albums","attributes":{"name":"Heard"}}]}"#)
    } else {
        (404, Vec::new())
    }
}

#[test]
fn each_kind_of_source_builds_its_page() {
    let _net = nettest::start(true, |_, p| answers(p));
    let page = |s: Source| load(&s, 0).unwrap_or_else(|e| panic!("{s:?}: {e:#}"));
    assert_eq!(
        names(&page(Source::Playlist("l.catalog".into(), "Whole".into())))
            .len()
            .min(2),
        2
    );
    assert!(names(&page(Source::Playlist("l.upload".into(), "Upload".into()))).contains(&"Mine".to_owned()));
    assert!(names(&page(Source::Playlist("pl.x".into(), "Apple's".into()))).contains(&"Third".to_owned()));
    assert!(names(&page(Source::Playlist("p.mine".into(), "Own".into()))).contains(&"Own track".to_owned()));
    let mv = page(Source::MusicVideo("42".into(), "Clip".into()));
    assert!(
        names(&mv).contains(&"Clip".to_owned()) && names(&mv).contains(&"Other".to_owned()),
        "{:?}",
        names(&mv)
    );
    assert!(names(&page(Source::MusicVideo("u42".into(), "Clip".into()))).contains(&"Clip".to_owned()));
    assert!(names(&page(Source::Station("ra.songs".into(), "Mix".into()))).contains(&"Next up".to_owned()));
    let show = page(Source::Station("ra.episode".into(), "Show".into()));
    assert!(
        show.page
            .sections
            .iter()
            .any(|s| s.subtitle.as_deref() == Some(EPISODE)),
        "a recording is an episode"
    );
    assert!(!page(Source::History).page.sections.is_empty());
}

#[test]
fn ids_that_could_leave_their_path_are_refused_before_any_request() {
    let net = nettest::start(true, |_, _| (404, Vec::new()));
    for s in [
        Source::Playlist("../x".into(), "n".into()),
        Source::MusicVideo("u".into(), "n".into()),
        Source::MusicVideo("u1/2".into(), "n".into()),
        Source::MusicVideo("a".into(), "n".into()),
        Source::Station("ra/1".into(), "n".into()),
    ] {
        assert!(load(&s, 0).is_err(), "{s:?}");
    }
    assert!(uploaded_video_url("x1", 1080).is_err());
    assert!(
        net.seen.lock().unwrap().iter().all(|r| !r.1.contains("..")),
        "no request carried a bad id"
    );
}

#[test]
fn an_uploaded_video_gives_the_file_that_fits_the_height() {
    let tokens =
        serde_json::json!({"1080pHdVideo":"https://h/1080","sd480pVideo":"https://h/480","sdVideo":"https://h/sd"});
    assert_eq!(pick_uploaded_url(&tokens, 1080).as_deref(), Some("https://h/1080"));
    assert_eq!(pick_uploaded_url(&tokens, 720).as_deref(), Some("https://h/480"));
    assert_eq!(pick_uploaded_url(&tokens, 360).as_deref(), Some("https://h/sd"));
    assert_eq!(
        pick_uploaded_url(&serde_json::json!({"sdVideo":"http://plain"}), 360),
        None,
        "only https"
    );
    let _net = nettest::start(true, |_, p| {
        if p.contains("/uploaded-videos/5") {
            json(r#"{"data":[{"attributes":{"assetTokens":{"sdVideo":"https://h/x.mp4"}}}]}"#)
        } else {
            json(r#"{"data":[]}"#)
        }
    });
    assert_eq!(uploaded_video_url("5", 360).unwrap(), "https://h/x.mp4");
    assert!(uploaded_video_url("6", 360).is_err());
}
