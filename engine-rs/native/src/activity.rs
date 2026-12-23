//! Play activity: tells Apple what was played, so Home, Recently Played and the recommendations learn from this client.
//!
//! The format is the web player's (MusicKit's `PlayActivitySender`): a JSON `POST` to
//! `https://universal-activity-service.itunes.apple.com/play`, authorised with the developer token (`Authorization:
//! Bearer`) and the `media-user-token` header, carrying `{client_id, event_type, data: [event, ...]}`. The Windows and
//! Android apps send the same events as a plist to the store bag's `play-activity-feed-request-post-url`; the web form is
//! the one a bearer token can use. A song gets a play start (event 1) when it begins and a play end (event 0) when it
//! stops, with where it stopped and why.

use serde_json::{Value, json};

const URL: &str = "https://universal-activity-service.itunes.apple.com/play";

/// `PlayActivityEndReasonType`, the numbers Apple uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    Paused = 3,
    ChangedItem = 5,
    NaturalEnd = 7,
    Skipped = 2,
    Previous = 14,
    Exited = 17,
}

/// What is playing, as the activity service wants to know it.
#[derive(Clone, Debug)]
pub struct Play {
    /// The catalog id (a library id, `i.…`, is not reported).
    pub id: String,
    pub duration_ms: i64,
}

/// A catalog song id is all digits; library songs (`i.`), uploads and stations are not reported.
pub fn reportable(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn persistent_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// One event. `end` is `Some((position_ms, reason))` for a play end and `None` for a play start.
pub fn event(p: &Play, start_ms: i64, end: Option<(i64, EndReason)>, storefront: &str, utc_offset_s: i64) -> Value {
    let mut e = json!({
        "event-type": if end.is_some() { 0 } else { 1 },
        "type": 4,
        "media-type": 0,
        "subscription-adam-id": p.id,
        "container-type": 0,
        "feature-name": "other",
        "media-duration-in-milliseconds": p.duration_ms,
        "start-position-in-milliseconds": start_ms,
        "offline": false,
        "persistent-id": persistent_id(),
        "play-mode": { "auto-play-mode": 0, "repeat-play-mode": 0, "shuffle-play-mode": 0 },
        "private-enabled": false,
        "sb-enabled": true,
        "internal-build": false,
        "utc-offset-in-seconds": utc_offset_s,
        "milliseconds-since-play": 0,
    });
    if !storefront.is_empty() {
        e["store-front"] = json!(storefront);
    }
    match end {
        Some((pos, why)) => {
            e["end-position-in-milliseconds"] = json!(pos);
            e["end-reason-type"] = json!(why as i32);
        }
        None => e["event-reason-hint-type"] = json!(0),
    }
    e
}

/// The request body for `events`.
pub fn body(events: Vec<Value>) -> Value {
    json!({ "client_id": "JSCLIENT", "event_type": "JSPLAY", "data": events })
}

fn send(events: Vec<Value>) {
    if events.is_empty() || cfg!(test) || !crate::prefs::get_bool("play_activity", true) {
        return;
    }
    std::thread::spawn(move || {
        let Some((dev, user)) = crate::load::tokens() else { return };
        let body = body(events).to_string();
        let mut c = std::process::Command::new("curl");
        c.args(["-s", "-m", "20", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST", "-H"])
            .arg(format!("Authorization: Bearer {dev}"))
            .arg("-H")
            .arg(format!("media-user-token: {user}"))
            .args([
                "-H",
                "Origin: https://music.apple.com",
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                &body,
                URL,
            ]);
        match c.output() {
            Ok(o) => {
                let code = String::from_utf8_lossy(&o.stdout);
                if !code.starts_with('2') {
                    log::warn!("play activity refused: HTTP {code}");
                }
            }
            Err(e) => log::warn!("play activity not sent: {e}"),
        }
    });
}

fn offset() -> i64 {
    // Seconds east of UTC is what Apple wants only as an absolute-signed value; the web player sends `-1` when unknown.
    -1
}

fn storefront_id() -> String {
    crate::load::storefront_numeric().unwrap_or_default()
}

/// A song began.
pub fn started(p: &Play, from_ms: i64) {
    if reportable(&p.id) {
        send(vec![event(p, from_ms, None, &storefront_id(), offset())]);
    }
}

/// A song stopped at `position_ms`.
pub fn ended(p: &Play, from_ms: i64, position_ms: i64, why: EndReason) {
    if reportable(&p.id) {
        send(vec![event(p, from_ms, Some((position_ms, why)), &storefront_id(), offset())]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play() -> Play {
        Play { id: "1440857781".into(), duration_ms: 215_000 }
    }

    #[test]
    fn only_catalog_songs_are_reported() {
        assert!(reportable("1440857781"));
        assert!(!reportable("i.abc123"));
        assert!(!reportable("ra.978194965"));
        assert!(!reportable(""));
    }

    #[test]
    fn a_play_start_has_the_web_players_fields() {
        let e = event(&play(), 0, None, "143441", -1);
        assert_eq!(e["event-type"], 1);
        assert_eq!(e["subscription-adam-id"], "1440857781");
        assert_eq!(e["media-duration-in-milliseconds"], 215_000);
        assert_eq!(e["store-front"], "143441");
        assert!(e.get("end-reason-type").is_none());
        assert_eq!(e["persistent-id"].as_str().unwrap().len(), 36);
    }

    #[test]
    fn a_play_end_says_where_and_why() {
        let e = event(&play(), 0, Some((180_000, EndReason::NaturalEnd)), "", -1);
        assert_eq!(e["event-type"], 0);
        assert_eq!(e["end-position-in-milliseconds"], 180_000);
        assert_eq!(e["end-reason-type"], 7);
        assert!(e.get("store-front").is_none());
        assert!(e.get("event-reason-hint-type").is_none());
    }

    #[test]
    fn the_body_wraps_events_like_musickit() {
        let b = body(vec![event(&play(), 0, None, "", -1)]);
        assert_eq!(b["client_id"], "JSCLIENT");
        assert_eq!(b["event_type"], "JSPLAY");
        assert_eq!(b["data"].as_array().unwrap().len(), 1);
    }
}
