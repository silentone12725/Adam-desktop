//! `library_test.go`, `coverage_test.go` and `fetch_test.go`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use bad_apple_core::context::Context;
use bad_apple_http::{HttpGet, HttpResponse};
use time::OffsetDateTime;

use crate::fetch::{MAX_PLAYLIST_PAGES, fetch_playlist_tracks};
use crate::*;

fn song(id: &str, cid: &str, album: &str, disc: i64, track: i64) -> AmItem {
    let mut it = AmItem {
        id: id.into(),
        ..Default::default()
    };
    it.attributes.name = format!("Song {id}");
    it.attributes.play_params.catalog_id = cid.into();
    it.attributes.track_number = track;
    it.attributes.disc_number = disc;
    it.relationships
        .albums
        .data
        .push(crate::ingest::IdRef { id: album.into() });
    it
}

fn item(id: &str, cid: &str) -> AmItem {
    let mut it = AmItem {
        id: id.into(),
        ..Default::default()
    };
    it.attributes.play_params.catalog_id = cid.into();
    it
}

fn full_payload() -> IngestPayload {
    let s1 = song("l.1", "100", "al.A", 1, 2);
    let s2 = song("l.2", "200", "al.A", 1, 1);
    let s3 = song("l.3", "300", "al.A", 2, 1);
    let mut s4 = song("l.4", "", "al.B", 1, 1);
    s4.attributes.play_params.id = "444".into(); // catalogId missing: falls back to playParams.id
    let mut s5 = AmItem {
        id: "l.5".into(),
        ..Default::default()
    };
    s5.relationships
        .catalog
        .data
        .push(crate::ingest::IdRef { id: "555".into() }); // and then to the catalog relationship
    let mut alb = item("al.A", "9001");
    alb.attributes.name = "Album A".into();
    alb.attributes.track_count = 3;
    let mut pl = AmItem {
        id: "p.1".into(),
        ..Default::default()
    };
    pl.attributes.name = "Mix".into();
    pl.attributes.track_count = 2;
    IngestPayload {
        songs: vec![s1, s2, s3, s4, s5],
        albums: vec![alb],
        playlists: vec![pl],
        playlist_tracks: [("p.1".to_owned(), vec![item("l.2", "200"), item("l.1", "100")])].into(),
        revision: "rev-1".into(),
    }
}

fn pt(l: &str, c: &str) -> PlaylistTrack {
    PlaylistTrack {
        library_id: l.into(),
        catalog_id: c.into(),
    }
}

/// A store on a private folder. Ingest saves in the background, so the saves are waited for before the folder goes.
struct Temp {
    store: Store,
    _dir: tempfile::TempDir,
}

impl std::ops::Deref for Temp {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.store
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        self.store.wait_background();
    }
}

fn temp_store() -> Temp {
    let dir = tempfile::tempdir().unwrap();
    Temp {
        store: Store::new(dir.path()),
        _dir: dir,
    }
}

fn meta_value(s: &Store, key: &str) -> String {
    s.conn()
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
        .unwrap_or_default()
}

// ── library_test.go ──

/// Album ordering, the albums table and the sync revision must survive a save and load, which is an engine restart.
#[test]
fn the_cache_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::new(dir.path());
    let mut album = item("l.album1", "");
    album.attributes.name = "Album".into();
    album.attributes.track_count = 3;
    let mut pl = item("p.1", "");
    pl.attributes.name = "Mix".into();
    // Items from Apple arrive with everything it sent; a cache without that is read again.
    let sent = |mut i: AmItem| {
        i.raw = serde_json::json!({ "id": i.id });
        i
    };
    s.ingest(&IngestPayload {
        songs: vec![
            sent(song("i.3", "103", "l.album1", 2, 1)),
            sent(song("i.1", "101", "l.album1", 1, 1)),
            sent(song("i.2", "102", "l.album1", 1, 2)),
            sent(song("i.2", "102", "l.album1", 1, 2)), // a duplicate ID must not abort the ingest
        ],
        albums: vec![album],
        playlists: vec![pl],
        playlist_tracks: [("p.1".to_owned(), vec![song("i.2", "102", "", 0, 0)])].into(),
        revision: "rev-42".into(),
    });
    s.save(); // ingest saves in the background; save here too
    s.wait_background();

    let r = Store::new(dir.path());
    let got: Vec<String> = r
        .songs_by_album("l.album1")
        .unwrap()
        .into_iter()
        .map(|t| t.library_id)
        .collect();
    assert_eq!(got, ["i.1", "i.2", "i.3"]);
    let (songs, albums, playlists, synced) = r.stats();
    assert_eq!((songs, albums, playlists), (3, 1, 1));
    assert!(synced.is_some());
    assert_eq!(meta_value(&r, "revision"), "rev-42");
    let tr = r.playlist_tracks("p.1").unwrap();
    assert!(tr.len() == 1 && tr[0].catalog_id == "102", "{tr:?}");
    assert!(
        !dir.path().join("library.enc.tmp").exists(),
        "temp file left behind after save"
    );
}

#[test]
fn a_tampered_cache_is_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::new(dir.path());
    // A direct insert: ingest's background save could rewrite the file after the tampering.
    s.conn()
        .unwrap()
        .execute(
            "INSERT INTO songs(lid,cid,name,artist,album,ms) VALUES('i.1','1','n','a','b',1)",
            [],
        )
        .unwrap();
    s.save();
    let enc = dir.path().join("library.enc");
    let mut b = fs::read(&enc).unwrap();
    *b.last_mut().unwrap() ^= 0xff;
    fs::write(&enc, b).unwrap();
    assert_eq!(Store::new(dir.path()).stats().0, 0, "a tampered cache loaded songs");
}

/// A key file that cannot be read for any reason but "absent" must not be replaced: minting a new key would overwrite the
/// real one and orphan the encrypted cache.
#[cfg(unix)]
#[test]
fn an_unreadable_key_is_never_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let s = Store::new(dir.path());
    let first = s.enc_key().unwrap();
    let key_path = dir.path().join("library.key");
    assert_eq!(fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);

    fs::set_permissions(&key_path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&key_path).is_ok() {
        return; // permissions are not enforced here (running as root)
    }
    let s2 = Store::new(dir.path()); // a fresh process: no cached key
    assert!(
        s2.enc_key().is_err(),
        "an unreadable key file must be an error, not a reason to make a new key"
    );
    fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(&key_path).unwrap(), first, "the original key was overwritten");
}

#[test]
fn concurrent_starts_end_up_with_one_key() {
    let dir = tempfile::tempdir().unwrap();
    let keys: Vec<Result<Vec<u8>>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..8).map(|_| sc.spawn(|| Store::new(dir.path()).enc_key())).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let first = keys[0].as_ref().expect("a key");
    for k in &keys {
        assert_eq!(
            k.as_ref().expect("a key"),
            first,
            "concurrent starts ended up with different keys"
        );
    }
}

/// A store whose database failed to open must degrade to empty, never panic.
#[test]
fn a_store_without_a_database_is_empty_and_never_panics() {
    let s = Store::without_database();
    assert!(s.playlists().is_none() && s.playlist_tracks("x").is_none() && s.songs_by_album("x").is_none());
    s.set_playlist_tracks("x", &[]);
    s.ingest(&IngestPayload::default());
    assert!(s.needs_sync(), "a store without a database always needs a sync");
    assert_eq!(s.stats().0, 0);
    s.ingest(&full_payload());
    s.set_playlist_tracks("p", &[pt("a", "1")]);
    assert!(s.playlist_tracks("p").is_none() && s.songs_by_album("a").is_none());
}

/// A dump written by a newer layout is ignored instead of half loaded.
#[test]
fn a_newer_cache_format_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::new(dir.path());
    let enc = s
        .encrypt(br#"{"version":99,"songs":[{"libraryId":"x","name":"n"}]}"#)
        .unwrap();
    fs::write(dir.path().join("library.enc"), enc).unwrap();
    assert_eq!(Store::new(dir.path()).stats().0, 0, "loaded songs from a newer format");
}

// ── coverage_test.go ──

#[test]
fn ingest_stores_everything_and_resolves_catalog_ids() {
    let s = temp_store();
    s.ingest(&full_payload());
    let (songs, albums, playlists, at) = s.stats();
    assert_eq!((songs, albums, playlists), (5, 1, 1));
    assert!(at.is_some());
    // Disc, then track number, across discs.
    let ids: Vec<String> = s
        .songs_by_album("al.A")
        .unwrap()
        .into_iter()
        .map(|t| t.library_id)
        .collect();
    assert_eq!(ids, ["l.2", "l.1", "l.3"], "album order");
    let b = s.songs_by_album("al.B").unwrap();
    assert!(
        b.len() == 1 && b[0].catalog_id == "444",
        "playParams.id fallback = {b:?}"
    );
    let cid: String = s
        .conn()
        .unwrap()
        .query_row("SELECT cid FROM songs WHERE lid='l.5'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cid, "555", "catalog relationship fallback");
    let p = s.playlist_tracks("p.1").unwrap();
    assert_eq!(
        p.iter().map(|t| t.library_id.as_str()).collect::<Vec<_>>(),
        ["l.2", "l.1"],
        "playlist order must follow position"
    );
    let pls = s.playlists().unwrap();
    assert!(
        pls.len() == 1 && pls[0].name == "Mix" && pls[0].track_count == 2,
        "{pls:?}"
    );
}

#[test]
fn a_new_payload_replaces_the_old_one() {
    let s = temp_store();
    s.ingest(&full_payload());
    s.ingest(&IngestPayload {
        songs: vec![song("l.9", "900", "al.Z", 1, 1)],
        ..Default::default()
    });
    let (songs, albums, playlists, _) = s.stats();
    assert_eq!((songs, albums, playlists), (1, 0, 0));
    assert!(
        s.playlist_tracks("p.1").is_none(),
        "playlist tracks of the old payload must be gone"
    );
}

#[test]
fn an_empty_payload_keeps_a_populated_library() {
    let s = temp_store();
    s.ingest(&full_payload());
    s.ingest(&IngestPayload::default());
    assert_eq!(s.stats().0, 5, "an empty payload must not wipe the library");
}

#[test]
fn an_empty_payload_into_an_empty_store_marks_it_synced() {
    let s = temp_store();
    assert!(s.needs_sync(), "a never-synced store needs a sync");
    s.ingest(&IngestPayload::default());
    assert!(!s.needs_sync(), "a genuinely empty library must not retry for ever");
}

#[test]
fn a_sync_goes_stale_after_the_window() {
    let s = temp_store();
    s.ingest(&full_payload());
    assert!(!s.needs_sync(), "a fresh sync is current");
    let stale = OffsetDateTime::now_utc() - SYNC_MAX_AGE - Duration::from_secs(3600);
    let set = |v: &str| {
        s.conn()
            .unwrap()
            .execute("INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at',?)", [v])
            .unwrap();
    };
    set(&format_rfc3339(stale));
    assert!(s.needs_sync(), "a sync older than the window needs repeating");
    set("not a time");
    assert!(s.needs_sync(), "an unreadable timestamp counts as never synced");
}

#[test]
fn setting_playlist_tracks_replaces_and_clears() {
    let s = temp_store();
    s.set_playlist_tracks("p.9", &[pt("a", "1"), pt("b", "2"), pt("c", "3")]);
    let got = s.playlist_tracks("p.9").unwrap();
    assert!(
        got.len() == 3 && got[0].library_id == "a" && got[2].catalog_id == "3",
        "{got:?}"
    );
    s.set_playlist_tracks("p.9", &[pt("z", "26")]);
    let got = s.playlist_tracks("p.9").unwrap();
    assert!(
        got.len() == 1 && got[0].library_id == "z",
        "a second set replaces the first, got {got:?}"
    );
    s.set_playlist_tracks("p.9", &[]);
    assert!(s.playlist_tracks("p.9").is_none(), "an empty list clears the playlist");
    s.set_playlist_tracks("other", &[pt("q", "1")]);
    s.set_playlist_tracks("p.9", &[]);
    assert_eq!(
        s.playlist_tracks("other").unwrap().len(),
        1,
        "clearing one playlist must not touch another"
    );
}

#[test]
fn unknown_ids_give_nothing() {
    let s = temp_store();
    assert!(
        s.playlist_tracks("nope").is_none() && s.songs_by_album("nope").is_none() && s.songs_by_album("").is_none()
    );
}

#[test]
fn ingest_persists_across_a_restart_and_tolerates_concurrent_reads() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::new(dir.path());
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        for _ in 0..3 {
            sc.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    s.songs_by_album("al.A");
                    s.playlist_tracks("p.1");
                    s.stats();
                }
            });
        }
        for _ in 0..20 {
            s.ingest(&full_payload());
        }
        stop.store(true, Ordering::SeqCst);
    });
    s.wait_background();
    s.save();
    let again = Store::new(dir.path());
    assert_eq!(again.stats().0, 5, "after a restart");
    assert_eq!(again.songs_by_album("al.A").unwrap().len(), 3);
}

/// The plaintext of `library.enc` is the Go dump: the same names in the same order, `null` for an empty list that Go
/// holds as a nil slice, `{}` for the empty track map, and the zero time as Go writes it.
#[test]
fn the_dump_has_the_shape_go_writes() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::new(dir.path());
    s.save();
    let plain = |s: &Store| {
        s.inner
            .decrypt(&fs::read(dir.path().join("library.enc")).unwrap())
            .unwrap()
    };
    assert_eq!(
        String::from_utf8(plain(&s)).unwrap(),
        r#"{"version":1,"songs":null,"albums":null,"playlists":null,"playlistTracks":{},"syncedAt":"0001-01-01T00:00:00Z"}"#
    );
    {
        let c = s.conn().unwrap();
        c.execute(
            "INSERT INTO songs(lid,cid,name,artist,album,album_id,ms,track_number,disc_number) VALUES('l.1','c1','A & B <x>','Ar','Al','al.1',1000,2,1)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO playlists(lid,name,track_count) VALUES('p.1','Mix',1)", [])
            .unwrap();
        c.execute(
            "INSERT INTO playlist_tracks(playlist_id,position,lid,cid) VALUES('p.1',0,'l.1','')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO meta(key,value) VALUES('synced_at','2026-01-02T03:04:05Z'),('revision','r7')",
            [],
        )
        .unwrap();
    }
    s.save();
    assert_eq!(
        String::from_utf8(plain(&s)).unwrap(),
        concat!(
            r#"{"version":1,"songs":[{"lid":"l.1","cid":"c1","name":"A \u0026 B \u003cx\u003e","artist":"Ar","album":"Al","#,
            r#""albumId":"al.1","ms":1000,"track":2,"disc":1}],"albums":null,"playlists":[{"lid":"p.1","name":"Mix","trackCount":1}],"#,
            r#""playlistTracks":{"p.1":[{"lid":"l.1"}]},"syncedAt":"2026-01-02T03:04:05Z","revision":"r7"}"#
        )
    );
}

// ── the fetch ──

struct Req {
    path: String,
    query: String,
    headers: HashMap<String, String>,
}

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn json(body: &str) -> Resp {
    Resp {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.into(),
    }
}

fn redirect(to: &str) -> Resp {
    Resp {
        status: 302,
        headers: vec![("Location".into(), to.into())],
        body: String::new(),
    }
}

/// A small HTTP/1.1 server on a loopback port, one connection per request.
fn serve(handler: impl Fn(&Req) -> Resp + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { continue };
            let h = handler.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&buf).into_owned();
                let mut lines = text.split("\r\n");
                let target = lines.next().unwrap_or("").split(' ').nth(1).unwrap_or("/").to_owned();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let headers = lines
                    .take_while(|l| !l.is_empty())
                    .filter_map(|l| l.split_once(": "))
                    .map(|(k, v)| (k.to_ascii_lowercase(), v.to_owned()))
                    .collect();
                let r = h(&Req {
                    path: path.to_owned(),
                    query: query.to_owned(),
                    headers,
                });
                let mut out = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    r.status,
                    r.body.len()
                );
                for (k, v) in &r.headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                out.push_str("\r\n");
                let _ = c.write_all(out.as_bytes());
                let _ = c.write_all(r.body.as_bytes());
            });
        }
    });
    port
}

/// The fetch reads the API base from a process-wide setting: the tests that change it take turns.
static API: Mutex<()> = Mutex::new(());

struct Api {
    _g: std::sync::MutexGuard<'static, ()>,
}

fn point_api_at(base: &str) -> Api {
    let g = API.lock().unwrap_or_else(|e| e.into_inner());
    set_api_base(base);
    Api { _g: g }
}

impl Drop for Api {
    fn drop(&mut self) {
        set_api_base("");
    }
}

fn ctx() -> Context {
    Context::background()
}

#[test]
fn the_fetch_sends_both_tokens_and_follows_the_pages() {
    type Seen = (String, String, String, String);
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let s2 = seen.clone();
    let port = serve(move |r| {
        s2.lock().unwrap().push((
            r.path.clone(),
            r.query.clone(),
            r.headers.get("authorization").cloned().unwrap_or_default(),
            r.headers.get("music-user-token").cloned().unwrap_or_default(),
        ));
        if r.query.contains("offset=100") {
            return json(r#"{"data":[{"id":"l3","attributes":{"playParams":{"id":"fallback3"}}}]}"#);
        }
        json(
            r#"{"data":[
            {"id":"l1","attributes":{"playParams":{"catalogId":"c1","id":"x"}}},
            {"id":"l2","attributes":{"playParams":{"id":"c2"}}}],
            "next":"/v1/me/library/playlists/p.1/tracks?offset=100"}"#,
        )
    });
    let _api = point_api_at(&format!("http://127.0.0.1:{port}"));
    let got = fetch_playlist_tracks_once(&ctx(), "tok", "mut", "p.1").unwrap();
    assert_eq!(got, [pt("l1", "c1"), pt("l2", "c2"), pt("l3", "fallback3")]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[0].0 == "/v1/me/library/playlists/p.1/tracks" && seen[0].1.contains("limit=100"),
        "{:?}",
        seen[0]
    );
    // Apple's next link omits the limit; it is put back.
    assert!(
        seen[1].1.contains("offset=100") && seen[1].1.contains("limit=100"),
        "second request lost the limit: {:?}",
        seen[1]
    );
    for s in seen.iter() {
        assert!(s.2 == "Bearer tok" && s.3 == "mut", "tokens not sent: {s:?}");
    }
}

#[test]
fn the_fetch_fails_on_errors() {
    type Handler = Box<dyn Fn(&Req) -> Resp + Send + Sync>;
    let cases: Vec<(&str, Handler)> = vec![
        (
            "404",
            Box::new(|_| Resp {
                status: 404,
                headers: vec![],
                body: "404 page not found".into(),
            }),
        ),
        (
            "500",
            Box::new(|_| Resp {
                status: 500,
                headers: vec![],
                body: "boom".into(),
            }),
        ),
        ("bad json", Box::new(|_| json(r#"{"data":["#))),
        (
            "cursor loop",
            Box::new(|_| json(r#"{"data":[],"next":"/v1/me/library/playlists/p/tracks"}"#)),
        ),
    ];
    for (name, h) in cases {
        let port = serve(h);
        let _api = point_api_at(&format!("http://127.0.0.1:{port}"));
        let r = fetch_playlist_tracks_once(&ctx(), "t", "m", "p");
        assert!(r.is_err(), "{name}: expected an error, got {r:?}");
    }
}

#[test]
fn an_empty_playlist_is_an_empty_list() {
    let port = serve(|_| json(r#"{"data":[]}"#));
    let _api = point_api_at(&format!("http://127.0.0.1:{port}"));
    assert_eq!(fetch_playlist_tracks_once(&ctx(), "t", "m", "p").unwrap(), []);
}

#[test]
fn the_fetch_stops_at_the_deadline() {
    let release = Arc::new(AtomicBool::new(false));
    let r2 = release.clone();
    let port = serve(move |_| {
        while !r2.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        json("{}")
    });
    let _api = point_api_at(&format!("http://127.0.0.1:{port}"));
    let (c, _cancel) = ctx().with_timeout(Duration::from_millis(100));
    let start = Instant::now();
    assert!(fetch_playlist_tracks_once(&c, "t", "m", "p").is_err());
    assert!(start.elapsed() < Duration::from_secs(3), "did not stop at the deadline");
    release.store(true, Ordering::SeqCst);
}

/// A redirect to another host must not carry the user token, nor the bearer token, along.
#[test]
fn a_cross_host_redirect_drops_both_tokens() {
    let got: Arc<Mutex<(String, String)>> = Arc::default();
    let g2 = got.clone();
    let other = serve(move |r| {
        *g2.lock().unwrap() = (
            r.headers.get("music-user-token").cloned().unwrap_or_default(),
            r.headers.get("authorization").cloned().unwrap_or_default(),
        );
        json(r#"{"data":[{"id":"l1","attributes":{"playParams":{"id":"c1"}}}]}"#)
    });
    // "localhost" is another host name than the 127.0.0.1 the first server is reached on.
    let first = serve(move |r| redirect(&format!("http://localhost:{other}{}", r.path)));
    let _api = point_api_at(&format!("http://127.0.0.1:{first}"));
    let tracks = fetch_playlist_tracks_once(&ctx(), "secret-bearer", "secret-mut", "p").unwrap();
    assert_eq!(tracks.len(), 1);
    let (mut_, auth) = got.lock().unwrap().clone();
    assert!(
        mut_.is_empty() && auth.is_empty(),
        "tokens followed the redirect: Music-User-Token={mut_:?} Authorization={auth:?}"
    );
}

#[test]
fn a_same_host_redirect_keeps_the_token() {
    let got: Arc<Mutex<String>> = Arc::default();
    let g2 = got.clone();
    let port = serve(move |r| {
        if r.path == "/moved" {
            *g2.lock().unwrap() = r.headers.get("music-user-token").cloned().unwrap_or_default();
            json(r#"{"data":[]}"#)
        } else {
            redirect("/moved")
        }
    });
    let _api = point_api_at(&format!("http://127.0.0.1:{port}"));
    fetch_playlist_tracks_once(&ctx(), "t", "mut", "p").unwrap();
    assert_eq!(*got.lock().unwrap(), "mut", "a same-host redirect lost the token");
}

#[test]
fn an_endless_redirect_is_cut_off() {
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = n.clone();
    let port = serve(move |r| {
        n2.fetch_add(1, Ordering::SeqCst);
        redirect(&format!("{}x", r.path))
    });
    let _api = point_api_at(&format!("http://127.0.0.1:{port}"));
    assert!(fetch_playlist_tracks_once(&ctx(), "t", "m", "p").is_err());
    assert!(
        n.load(Ordering::SeqCst) <= 12,
        "followed {} redirects",
        n.load(Ordering::SeqCst)
    );
}

/// A canned reply: status, headers and body.
type Reply = Result<(u16, Vec<(String, String)>, String)>;

/// A fake client over a closure, for the pagination tests that need no socket.
struct Fake(Box<dyn Fn(&str) -> Reply + Send + Sync>);

impl HttpGet for Fake {
    fn get(&self, c: &Context, url: &str, h: &[(&str, &str)]) -> Result<HttpResponse> {
        self.get_with_headers(c, url, h).map(|(r, _)| r)
    }

    fn get_with_headers(
        &self,
        _: &Context,
        url: &str,
        _: &[(&str, &str)],
    ) -> Result<(HttpResponse, Vec<(String, String)>)> {
        let (status, headers, body) = (self.0)(url)?;
        Ok((
            HttpResponse {
                status,
                body: Box::new(std::io::Cursor::new(body.into_bytes())),
            },
            headers,
        ))
    }
}

fn json_ok(body: String) -> Reply {
    Ok((200, vec![("content-type".into(), "application/json".into())], body))
}

#[test]
fn a_repeated_cursor_ends_the_fetch_at_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let c = Fake(Box::new(move |_| {
        c2.fetch_add(1, Ordering::SeqCst);
        json_ok(r#"{"data":[{"id":"i.1"}],"next":"/v1/me/library/playlists/p.1/tracks?offset=100"}"#.into())
    }));
    assert!(fetch_playlist_tracks(&ctx(), &c, "http://x", "t", "m", "p.1").is_err());
    assert!(
        calls.load(Ordering::SeqCst) <= 5,
        "made {} requests",
        calls.load(Ordering::SeqCst)
    );
}

#[test]
fn the_fetch_follows_pages() {
    let c = Fake(Box::new(|url| {
        if !url.contains("offset=") {
            json_ok(r#"{"data":[{"id":"i.1"}],"next":"/v1/me/library/playlists/p.1/tracks?offset=100"}"#.into())
        } else {
            json_ok(r#"{"data":[{"id":"i.2"}]}"#.into())
        }
    }));
    assert_eq!(
        fetch_playlist_tracks(&ctx(), &c, "http://x", "t", "m", "p.1")
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn the_fetch_maps_ids_and_reattaches_the_limit() {
    let limits: Arc<Mutex<Vec<String>>> = Arc::default();
    let l2 = limits.clone();
    let c = Fake(Box::new(move |url| {
        let q = url.split_once('?').map_or("", |x| x.1);
        let limit = q
            .split('&')
            .find_map(|kv| kv.strip_prefix("limit="))
            .unwrap_or("")
            .to_owned();
        l2.lock().unwrap().push(limit);
        if !q.contains("offset=") {
            json_ok(
                r#"{"data":[{"id":"i.1","attributes":{"playParams":{"catalogId":"c1"}}},
                {"id":"i.2","attributes":{"playParams":{"id":"c2"}}}],"next":"/v1/me/library/playlists/p/tracks?offset=100"}"#
                    .into(),
            )
        } else {
            json_ok(r#"{"data":[{"id":"i.3"}]}"#.into())
        }
    }));
    let got = fetch_playlist_tracks(&ctx(), &c, "http://x", "t", "m", "p").unwrap();
    assert_eq!(
        got.iter().map(|t| t.catalog_id.as_str()).collect::<Vec<_>>(),
        ["c1", "c2", ""]
    );
    assert_eq!(
        *limits.lock().unwrap(),
        ["100", "100"],
        "the page limit must be sent on every page"
    );
}

#[test]
fn the_fetch_reports_http_errors_and_stops_when_cancelled() {
    let c = Fake(Box::new(|_| Ok((403, vec![], "nope".into()))));
    let e = fetch_playlist_tracks(&ctx(), &c, "http://x", "t", "m", "p").unwrap_err();
    assert!(
        e.to_string().contains("403"),
        "an API error must surface its status, got {e}"
    );
    // A client that honours its context, as the real one does.
    struct Honours;
    impl HttpGet for Honours {
        fn get(&self, c: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
            c.check()?;
            unreachable!("a cancelled context must stop the fetch first")
        }
    }
    let (cancelled, cancel) = ctx().with_cancel();
    cancel.cancel();
    assert!(fetch_playlist_tracks(&cancelled, &Honours, "http://x", "t", "m", "p").is_err());
}

#[test]
fn the_fetch_stops_at_the_page_cap() {
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = n.clone();
    let c = Fake(Box::new(move |_| {
        let i = n2.fetch_add(1, Ordering::SeqCst) + 1;
        json_ok(format!(
            r#"{{"data":[],"next":"/v1/me/library/playlists/p/tracks?offset={i}"}}"#
        ))
    }));
    assert!(fetch_playlist_tracks(&ctx(), &c, "http://x", "t", "m", "p").is_err());
    assert!(
        n.load(Ordering::SeqCst) <= MAX_PLAYLIST_PAGES + 1,
        "{} requests",
        n.load(Ordering::SeqCst)
    );
}

// ── cross-engine: the fixture the Go engine wrote (`TestCompatWrite`) ──

fn compat_payload() -> IngestPayload {
    let mut p = full_payload();
    // A name with the characters Go escapes in JSON, and a non-ASCII one.
    p.songs[0].attributes.name = "A & B <x> \u{2028} \u{fc}\u{65e5}\u{672c}".into();
    p
}

fn ids(ts: Option<Vec<PlaylistTrack>>) -> Vec<String> {
    ts.unwrap_or_default()
        .into_iter()
        .map(|t| format!("{}/{}", t.library_id, t.catalog_id))
        .collect()
}

/// The summary the Go side compares: counts, revision, orders and the decrypted dump with its sync time blanked and its
/// keys sorted.
fn summary(s: &Store, cache: &Path) -> serde_json::Value {
    let (songs, albums, playlists, _) = s.stats();
    let names: Vec<String> = {
        let c = s.conn().unwrap();
        let mut st = c.prepare("SELECT name FROM songs ORDER BY lid").unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let plain = s.inner.decrypt(&fs::read(cache.join("library.enc")).unwrap()).unwrap();
    let mut dump: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    dump["syncedAt"] = "".into();
    serde_json::json!({
        "songs": songs, "albums": albums, "playlists": playlists,
        "revision": meta_value(s, "revision"),
        "albumA": ids(s.songs_by_album("al.A")), "albumB": ids(s.songs_by_album("al.B")),
        "playlist": ids(s.playlist_tracks("p.1")),
        "names": names,
        "plaintext": String::from_utf8(bad_apple_core::gojson::marshal(&dump).unwrap()).unwrap(),
    })
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

fn fixture() -> (PathBuf, serde_json::Value) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/library");
    let m = serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    (dir, m)
}

#[test]
fn the_cache_the_go_engine_wrote_reads_the_same() {
    let (dir, want) = fixture();
    let tmp = tempfile::tempdir().unwrap();
    copy_dir(&dir.join("cache"), tmp.path());
    // The fixture was written with this public, test-only key; it is kept here so no `.key` file is tracked.
    fs::write(tmp.path().join("library.key"), b"public-test-only-library-key-001").unwrap();
    let s = Store::new(tmp.path());
    assert_eq!(summary(&s, tmp.path()), want);
}

/// What this engine writes for the same library has the same decrypted dump as Go's (every field, in a canonical key
/// order), and `ADAM_COMPAT_WRITE=<dir>` leaves it for the Go side to read with `go test ./core/library -run TestCompatRead`
/// under `ADAM_COMPAT_READ=<dir>`.
#[test]
fn the_cache_this_engine_writes_has_the_dump_go_writes() {
    let (_, want) = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    fs::create_dir_all(&cache).unwrap();
    let s = Store::new(&cache);
    s.ingest(&compat_payload());
    s.wait_background();
    s.save();
    let got = summary(&s, &cache);
    assert_eq!(got, want);
    if let Some(out) = std::env::var_os("ADAM_COMPAT_WRITE") {
        let out = PathBuf::from(out);
        copy_dir(&cache, &out.join("cache"));
        fs::write(out.join("manifest.json"), serde_json::to_vec_pretty(&got).unwrap()).unwrap();
    }
}

#[test]
fn a_damaged_key_or_cache_leaves_an_empty_library_and_never_replaces_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("library.key");
    fs::write(&key, b"too short").unwrap();
    let s = Store::new(dir.path());
    let err = s.enc_key().unwrap_err().to_string();
    assert!(err.contains("wrong length 9"), "{err}");
    assert!(s.encrypt(b"x").is_err());
    s.save();
    assert_eq!(fs::read(&key).unwrap(), b"too short");
    assert!(!dir.path().join("library.enc").exists());

    fs::remove_file(&key).unwrap();
    let s = Store::new(dir.path());
    assert!(s.inner.decrypt(b"short").unwrap_err().to_string().contains("too short"));
    let enc = dir.path().join("library.enc");
    for plain in [&b"not json"[..], br#"{"version":999999}"#] {
        fs::write(&enc, s.encrypt(plain).unwrap()).unwrap();
        assert_eq!(Store::new(dir.path()).stats().0, 0);
    }
    // A save that cannot take the cache's place leaves no half file behind.
    fs::remove_file(&enc).unwrap();
    fs::create_dir_all(enc.join("in-the-way")).unwrap();
    s.save();
    assert!(enc.is_dir() && !dir.path().join("library.enc.tmp").exists());
    // Nor one that cannot be written at all.
    fs::create_dir(dir.path().join("library.enc.tmp")).unwrap();
    s.save();
    assert!(enc.is_dir());

    let none = Store::without_database();
    none.save();
    none.wait_background();
    assert!(!none.has_db() && none.conn().is_none());
}

#[test]
fn a_next_link_that_names_another_host_is_not_followed_with_the_tokens() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = seen.clone();
    let c = Fake(Box::new(move |url| {
        s2.lock().unwrap().push(url.to_owned());
        json_ok(r#"{"data":[],"next":"@elsewhere.example/tracks?offset=1"}"#.into())
    }));
    assert!(fetch_playlist_tracks(&ctx(), &c, "https://amp-api.music.apple.com", "t", "m", "p").is_err());
    assert_eq!(seen.lock().unwrap().len(), 1, "{seen:?}");
}
