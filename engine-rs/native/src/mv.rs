//! The music-video page's facts: what Apple's catalog says about one video. The video itself (sound and picture) plays
//! through the engine (`crate::engine`), and the player follows the engine's clock.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;

/// The facts of one music video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MvInfo {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub genre: String,
    pub year: String,
    pub isrc: String,
    pub duration_ms: i64,
}

impl MvInfo {
    /// Reads a catalog `music-videos` resource.
    pub fn parse(res: &Value) -> Option<MvInfo> {
        let a = res.get("attributes")?;
        let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let genre = a["genreNames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|g| *g != "Music Videos" && *g != "Music")
            .unwrap_or_default()
            .to_owned();
        Some(MvInfo {
            id: res.get("id")?.as_str()?.to_owned(),
            name: s("name"),
            artist: s("artistName"),
            genre,
            year: s("releaseDate").chars().take(4).collect(),
            isrc: s("isrc"),
            duration_ms: a["durationInMillis"].as_i64().unwrap_or(0),
        })
    }

    /// Reads a catalog `uploaded-videos` resource (an interview, a show episode). Its id is kept as `u` and the number, which is
    /// how the page and the player tell it from a music video.
    pub fn parse_uploaded(res: &Value) -> Option<MvInfo> {
        let a = res.get("attributes")?;
        let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        Some(MvInfo {
            id: format!("u{}", res.get("id")?.as_str()?),
            name: s("name"),
            artist: s("artistName"),
            genre: String::new(),
            year: s("uploadDate").chars().take(4).collect(),
            isrc: String::new(),
            duration_ms: a["durationInMilliseconds"].as_i64().or_else(|| a["durationInMillis"].as_i64()).unwrap_or(0),
        })
    }

    /// Starts the video in the engine: a music video through its session, an uploaded one from its file.
    pub fn start(id: &str, token: &str, user_token: &str, max_height: i32) -> anyhow::Result<crate::engine::MvInfo> {
        if let Some(path) = crate::local::path_of(id) {
            return crate::engine::video_file_start(path);
        }
        if let Some(n) = id.strip_prefix('u') {
            let (url, known) = (crate::load::uploaded_video_url(n, max_height)?, info(id).map_or(0, |i| i.duration_ms));
            return crate::engine::uv_start(&url, known, max_height);
        }
        crate::engine::mv_start(id, &crate::load::storefront(), token, user_token, max_height)
    }

    /// "POP · 2022", the small line under the artist.
    pub fn meta(&self) -> String {
        [self.genre.as_str(), self.year.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_uppercase())
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    }
}

static INFO: Mutex<Option<HashMap<String, MvInfo>>> = Mutex::new(None);

/// Kept by the page loader, read by the view.
pub fn remember(info: MvInfo) {
    INFO.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(info.id.clone(), info);
}

pub fn info(id: &str) -> Option<MvInfo> {
    INFO.lock().unwrap().as_ref()?.get(id).cloned()
}

/// "0:03" / "-0:27".
pub fn clock_text(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_catalog_video() {
        let v: Value = serde_json::json!({"id":"1","attributes":{
            "name":"Anti-Hero","artistName":"Taylor Swift","genreNames":["Pop","Music Videos"],
            "releaseDate":"2022-10-21","isrc":"X","durationInMillis":309422}});
        let i = MvInfo::parse(&v).unwrap();
        assert_eq!(i.meta(), "POP \u{b7} 2022");
    }

    #[test]
    fn parses_an_uploaded_video() {
        let v: Value = serde_json::json!({"id":"68","attributes":{"name":"Rocket Hour","artistName":"Haute",
            "uploadDate":"2026-12-16T10:00:00Z","durationInMilliseconds":333323}});
        let i = MvInfo::parse_uploaded(&v).unwrap();
        assert_eq!((i.id.as_str(), i.duration_ms, i.year.as_str()), ("u68", 333323, "2026"));
    }

    #[test]
    fn clock_text_matches_the_web_player() {
        assert_eq!(clock_text(3_000), "0:03");
        assert_eq!(clock_text(27_000), "0:27");
    }
}
