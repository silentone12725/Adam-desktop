//! `api_hooks_test.go`, `reuse_test.go`, `integration_test.go` and the post-processing and conversion parts of
//! `coverage_test.go`: the export pipeline against fake catalog, provider and cache.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_ampapi::{AlbumResp, LibraryPlaylistTrackResp, MusicVideoResp, PlaylistResp, SongResp};
use bad_apple_core::context::Context;
use bad_apple_core::media::{OpenRequest as MediaOpen, Provider, Session as MediaSession, Track};
use bad_apple_core::pipeline::{Codec, SeekableSource, Source, Stream, StreamKind};
use bad_apple_diskcache::Cache;
use bad_apple_playback::{Manager as Playback, OpenRequest};

use crate::api::ExportApi;
use crate::ffmpeg::{FFmpegUnavailable, find_vlc_in};
use crate::ffmpeg_tests::{art_server, write_file};
#[cfg(unix)]
use crate::ffmpeg_tests::{fake_tool, read_log};
use crate::job::*;
use crate::manager::*;
use crate::pipeline::{Song, export_audio_qualifier};
use crate::tagger::TrackMeta;

fn bg() -> Context {
    Context::background()
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn gone(p: impl AsRef<Path>) -> bool {
    !p.as_ref().exists()
}

fn content(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap()
}

// ── a fake catalog ──

const SONG_JSON: &str = r#"{"data":[{"id":"s1","type":"songs","attributes":{
	"name":"Song","artistName":"Artist","albumName":"Album","durationInMillis":123000,
	"artwork":{"url":"http://art/{w}x{h}.jpg"},"isrc":"ISRC1","trackNumber":3,"discNumber":1,
	"releaseDate":"2020-05-01","contentRating":"explicit","composerName":"Comp","hasLyrics":true,
	"genreNames":["Pop","Rock"],"audioTraits":["lossless"],"isAppleDigitalMaster":true},
	"relationships":{"albums":{"data":[{"attributes":{"trackCount":12,"copyright":"(c) X","recordLabel":"Lbl","upc":"UPC1"}}]}}}]}"#;

const VIDEO_JSON: &str = r#"{"data":[{"id":"v1","type":"music-videos","attributes":{
	"name":"Clip","artistName":"VArtist","albumName":"VAlbum","durationInMillis":200000,
	"artwork":{"url":"http://art/v.jpg"},"isrc":"VI","trackNumber":2,"discNumber":1,
	"releaseDate":"2021-01-01","contentRating":"clean","genreNames":["Dance"]},
	"relationships":{"albums":{"data":[{"attributes":{"trackCount":9,"copyright":"vc","recordLabel":"vl","upc":"vu"}}]}}}]}"#;

const ALBUM_JSON: &str = r#"{"data":[{"id":"a1","relationships":{"tracks":{"data":[
	{"id":"t1","type":"songs"},{"id":"t2","type":"music-videos"},{"id":"t3","type":"stations"}]}}}]}"#;

const TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Line"><body><div><p begin="00:00:01.000" end="00:00:03.000">Hello world</p><p begin="00:00:04.000" end="00:00:06.000">Second line</p></div></body></tt>"#;

/// One scripted answer: JSON to decode, an error, or a panic.
#[derive(Clone)]
enum Say {
    Json(String),
    Err(String),
    Panic(&'static str),
}

impl Default for Say {
    fn default() -> Self {
        Say::Err("not scripted".into())
    }
}

#[derive(Default)]
struct FakeApi {
    song: Mutex<Say>,
    video: Mutex<Say>,
    album: Mutex<Say>,
    library: Mutex<Say>,
    playlist: Mutex<Say>,
    /// What lyrics returns; the format it was asked for is recorded.
    lyrics: Mutex<Say>,
    lyrics_format: Mutex<String>,
}

impl FakeApi {
    fn decode<T: serde::de::DeserializeOwned>(say: &Mutex<Say>) -> Result<T> {
        match say.lock().unwrap().clone() {
            Say::Json(j) => Ok(serde_json::from_str(&j).expect("fixture")),
            Say::Err(e) => Err(anyhow!("{e}")),
            Say::Panic(m) => panic!("{m}"),
        }
    }

    fn set(slot: &Mutex<Say>, json: &str) {
        *slot.lock().unwrap() = Say::Json(json.to_owned());
    }

    fn fail(slot: &Mutex<Say>, e: &str) {
        *slot.lock().unwrap() = Say::Err(e.to_owned());
    }
}

impl ExportApi for FakeApi {
    fn music_video(&self, _: &Context, _: &str, _: &str, _: &str, _: &str) -> Result<MusicVideoResp> {
        Self::decode(&self.video)
    }
    fn song(&self, _: &Context, _: &str, _: &str, _: &str, _: &str) -> Result<SongResp> {
        Self::decode(&self.song)
    }
    fn album(&self, _: &Context, _: &str, _: &str, _: &str, _: &str) -> Result<AlbumResp> {
        Self::decode(&self.album)
    }
    fn library_playlist_tracks(
        &self,
        _: &Context,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<LibraryPlaylistTrackResp> {
        Self::decode(&self.library)
    }
    fn playlist(&self, _: &Context, _: &str, _: &str, _: &str, _: &str, _: &str) -> Result<PlaylistResp> {
        Self::decode(&self.playlist)
    }
    fn lyrics(
        &self,
        _: &Context,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        format: &str,
        _: &str,
        _: &str,
    ) -> Result<String> {
        *self.lyrics_format.lock().unwrap() = format.to_owned();
        match self.lyrics.lock().unwrap().clone() {
            Say::Json(t) => Ok(t),
            Say::Err(e) => Err(anyhow!("{e}")),
            Say::Panic(m) => panic!("{m}"),
        }
    }
}

// ── fixtures for managers and jobs ──

/// A job in the table with a cancellable context, as `enqueue` would make one.
fn insert_job(m: &Manager, id: &str, asset: &str, phase: Phase) -> (Arc<JobHandle>, Context) {
    let (ctx, canceller) = bg().with_cancel();
    let handle = Arc::new(JobHandle {
        id: id.into(),
        asset_id: asset.into(),
        ctx: ctx.clone(),
        canceller,
    });
    let mut job = ExportJob::new(id, asset);
    job.phase = phase;
    m.write().jobs.insert(
        id.into(),
        Entry {
            job,
            handle: handle.clone(),
        },
    );
    m.write().requests.insert(id.into(), ExportRequest::default());
    (handle, ctx)
}

/// `queueOnlyManager`: no worker, so `enqueue` stores jobs without running them.
fn queue_only(api: Arc<FakeApi>) -> Manager {
    Manager::bare(
        None,
        None,
        Options {
            api: Some(api),
            ..Default::default()
        },
    )
}

fn requests_of(m: &Manager) -> Vec<ExportRequest> {
    m.read().requests.values().cloned().collect()
}

fn out_dir() -> String {
    s(&tempfile::tempdir().unwrap().keep())
}

// ── fetchVideoAttrs ──

#[test]
fn fetch_video_attrs_reads_the_music_video() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(&api.video, VIDEO_JSON);
    let m = queue_only(api);
    let opts = ExportOptions {
        embed_lyrics: true,
        ..Default::default()
    };
    let ra = m.fetch_video_attrs(&bg(), "us", "v1", "en-US", "tok", &opts).unwrap();
    assert!(
        ra.track_name == "Clip"
            && ra.artist_name == "VArtist"
            && ra.album_name == "VAlbum"
            && ra.genre_str == "Dance"
            && ra.track_total == 9
            && ra.copyright == "vc"
            && ra.record_label == "vl"
            && ra.upc == "vu"
            && ra.duration_ms == 200_000
            && ra.content_rating == "clean"
            && ra.has_lyrics,
        "attrs: {ra:?}"
    );
    // Lyrics are only wanted when the options ask for them.
    let ra2 = m
        .fetch_video_attrs(&bg(), "us", "v1", "en-US", "tok", &ExportOptions::default())
        .unwrap();
    assert!(!ra2.has_lyrics, "has_lyrics without an option asking for lyrics");
}

#[test]
fn fetch_video_attrs_failures() {
    let api = Arc::new(FakeApi::default());
    let m = queue_only(api.clone());
    FakeApi::set(&api.video, r#"{"data":[]}"#);
    let e = m
        .fetch_video_attrs(&bg(), "us", "v1", "en", "t", &ExportOptions::default())
        .unwrap_err();
    assert!(e.contains("not found") && !e.contains("%!"), "empty list: {e}");
    FakeApi::fail(&api.video, "api down");
    let e = m
        .fetch_video_attrs(&bg(), "us", "v1", "en", "t", &ExportOptions::default())
        .unwrap_err();
    assert!(e.contains("api down"), "api error: {e}");
}

// ── fetchSongAttrsOrExpand ──

#[test]
fn fetch_song_attrs_reads_the_song() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(&api.song, SONG_JSON);
    let m = queue_only(api);
    insert_job(&m, "j", "s1", Phase::Resolving);
    let req = ExportRequest {
        asset_id: "s1".into(),
        ..Default::default()
    };
    let Ok(Song::Attrs(ra)) = m.fetch_song_attrs_or_expand(&bg(), "us", &req, "j", "en") else {
        panic!("expected attributes");
    };
    assert!(
        ra.track_name == "Song"
            && ra.composer_name == "Comp"
            && ra.genre_str == "Pop"
            && ra.has_lyrics
            && ra.is_mastered
            && ra.track_total == 12
            && ra.upc == "UPC1"
            && ra.audio_traits.len() == 1
            && ra.track_number == 3,
        "attrs: {ra:?}"
    );
}

#[test]
fn an_album_is_split_into_its_tracks() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(&api.song, r#"{"data":[]}"#);
    FakeApi::set(&api.album, ALBUM_JSON);
    let m = queue_only(api);
    insert_job(&m, "album-job", "a1", Phase::Resolving);
    let req = ExportRequest {
        asset_id: "a1".into(),
        output_dir: out_dir(),
        ..Default::default()
    };
    let r = m.fetch_song_attrs_or_expand(&bg(), "us", &req, "album-job", "en");
    assert!(matches!(r, Ok(Song::Expanded)));
    assert!(
        !m.read().jobs.contains_key("album-job"),
        "the album job itself must be removed once its tracks are queued"
    );
    let reqs = requests_of(&m);
    assert_eq!(reqs.len(), 2, "the station is skipped: {reqs:?}");
    let ids: Vec<_> = reqs.iter().map(|r| r.asset_id.as_str()).collect();
    assert!(ids.contains(&"t1") && ids.contains(&"t2"), "queued {ids:?}");
    assert!(reqs.iter().any(|r| r.capabilities.video));
}

#[test]
fn a_song_that_is_nowhere_is_not_found() {
    let api = Arc::new(FakeApi::default());
    let m = queue_only(api.clone());
    let req = ExportRequest {
        asset_id: "x".into(),
        ..Default::default()
    };
    FakeApi::fail(&api.song, "song 404");
    FakeApi::set(&api.album, r#"{"data":[]}"#);
    let Err(e) = m.fetch_song_attrs_or_expand(&bg(), "us", &req, "j", "en") else {
        panic!("expected an error");
    };
    assert!(e.contains("song 404"), "{e}");
    FakeApi::set(&api.song, r#"{"data":[]}"#);
    FakeApi::fail(&api.album, "album 404");
    let Err(e) = m.fetch_song_attrs_or_expand(&bg(), "us", &req, "j", "en") else {
        panic!("expected an error");
    };
    assert!(
        !e.contains("%!") && e.contains("not found"),
        "empty song and album errors: {e}"
    );
}

// ── expandCollection ──

#[test]
fn a_library_playlist_is_split_into_catalog_tracks() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(
        &api.library,
        r#"{"data":[
		{"type":"library-songs","attributes":{"playParams":{"catalogId":"c1"}}},
		{"type":"library-music-videos","attributes":{"playParams":{"catalogId":"c2"}}},
		{"type":"library-songs","attributes":{"playParams":{}}}]}"#,
    );
    let m = queue_only(api);
    insert_job(&m, "pl", "p.1", Phase::Resolving);
    let req = ExportRequest {
        asset_id: "p.1".into(),
        output_dir: out_dir(),
        capabilities: ExportCapabilities {
            playlist: true,
            library_playlist: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        m.expand_collection(&bg(), &req, "pl", "us", "en"),
        "a playlist must be handled"
    );
    let reqs = requests_of(&m);
    assert_eq!(reqs.len(), 2, "a track with no catalog id is skipped");
    for r in &reqs {
        assert!(
            !r.capabilities.playlist && !r.capabilities.library_playlist,
            "a queued track must not expand again"
        );
        assert_eq!(
            r.asset_id == "c2",
            r.capabilities.video,
            "video flag wrong for {}",
            r.asset_id
        );
    }
    assert!(!m.read().jobs.contains_key("pl"), "the playlist job must be removed");
}

#[test]
fn library_playlist_failures_fail_the_job() {
    for (name, say) in [
        ("error", Say::Err("boom".into())),
        ("empty", Say::Json(r#"{"data":[]}"#.into())),
    ] {
        let api = Arc::new(FakeApi::default());
        *api.library.lock().unwrap() = say;
        let m = queue_only(api);
        insert_job(&m, "j", "p", Phase::Resolving);
        let req = ExportRequest {
            asset_id: "p".into(),
            capabilities: ExportCapabilities {
                playlist: true,
                library_playlist: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(
            m.expand_collection(&bg(), &req, "j", "us", "en"),
            "{name}: must report handled"
        );
        let j = m.get("j").unwrap();
        assert!(
            j.phase == Phase::Failed && j.error.contains("library playlist"),
            "{name}: {:?} {}",
            j.phase,
            j.error
        );
    }
}

#[test]
fn a_catalog_playlist_is_split_into_its_tracks() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(
        &api.playlist,
        r#"{"data":[{"relationships":{"tracks":{"data":[
		{"id":"a","type":"songs"},{"id":"b","type":"music-videos"},{"id":"c","type":"albums"}]}}}]}"#,
    );
    let m = queue_only(api);
    insert_job(&m, "pl", "pl.1", Phase::Resolving);
    let req = ExportRequest {
        asset_id: "pl.1".into(),
        output_dir: out_dir(),
        capabilities: ExportCapabilities {
            playlist: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(m.expand_collection(&bg(), &req, "pl", "us", "en"));
    assert_eq!(requests_of(&m).len(), 2);
}

#[test]
fn catalog_playlist_failures_fail_the_job() {
    for (name, say) in [
        ("error", Say::Err("boom".into())),
        ("no data", Say::Json(r#"{"data":[]}"#.into())),
        (
            "no tracks",
            Say::Json(r#"{"data":[{"relationships":{"tracks":{"data":[]}}}]}"#.into()),
        ),
    ] {
        let api = Arc::new(FakeApi::default());
        *api.playlist.lock().unwrap() = say;
        let m = queue_only(api);
        insert_job(&m, "j", "p", Phase::Resolving);
        let req = ExportRequest {
            asset_id: "p".into(),
            capabilities: ExportCapabilities {
                playlist: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(m.expand_collection(&bg(), &req, "j", "us", "en"), "{name}");
        let j = m.get("j").unwrap();
        assert!(
            j.phase == Phase::Failed && j.error.contains("playlist"),
            "{name}: {:?} {}",
            j.phase,
            j.error
        );
    }
}

#[test]
fn a_single_track_is_not_a_collection() {
    let m = Manager::new(None, None, Options::default());
    insert_job(&m, "j", "1", Phase::Resolving);
    assert!(!m.expand_collection(&bg(), &ExportRequest::default(), "j", "us", "en-US"));
    assert_eq!(
        m.get("j").unwrap().phase,
        Phase::Resolving,
        "the job must be left alone"
    );
    m.stop();
}

// ── fetchMVLyrics ──

#[cfg(unix)]
#[test]
fn mv_lyrics_are_formatted_and_embedded() {
    let d = tempfile::tempdir().unwrap();
    let (ff, log) = fake_tool(d.path(), "ffmpeg", false);
    let tmp = d.path().join("mv.mp4");
    write_file(&tmp, "MV");
    let api = Arc::new(FakeApi::default());
    *api.lyrics.lock().unwrap() = Say::Json(TTML.into());
    let m = queue_only(api);
    let get = |fmt: &str| {
        let opts = ExportOptions {
            lrc_format: fmt.into(),
            ffmpeg_path: ff.clone(),
            ..Default::default()
        };
        m.fetch_mv_lyrics(&bg(), "us", "v1", "en", "t", "m", &s(&tmp), &opts)
    };
    assert_eq!(get("ttml"), TTML);
    assert!(
        read_log(&log).contains(".srt"),
        "the subtitle track was not muxed: {}",
        read_log(&log)
    );
    let srt = get("srt");
    assert!(srt.contains("Hello world") && srt.contains("-->"), "srt: {srt}");
    assert!(get("vtt").starts_with("WEBVTT"));
    let lrc = get("");
    assert!(lrc.contains("[00:01") && lrc.contains("Hello world"), "lrc: {lrc}");
    assert!(gone(format!("{}.srt", s(&tmp))), "the temporary .srt must be removed");
}

#[cfg(unix)]
#[test]
fn mv_lyrics_tolerate_failures() {
    let d = tempfile::tempdir().unwrap();
    let tmp = d.path().join("mv.mp4");
    write_file(&tmp, "MV");
    let api = Arc::new(FakeApi::default());
    let m = queue_only(api.clone());
    let get = |opts: &ExportOptions| m.fetch_mv_lyrics(&bg(), "us", "v", "en", "t", "m", &s(&tmp), opts);
    FakeApi::fail(&api.lyrics, "no lyrics");
    assert_eq!(get(&ExportOptions::default()), "");
    *api.lyrics.lock().unwrap() = Say::Json(String::new());
    assert_eq!(get(&ExportOptions::default()), "");
    // A failing ffmpeg only warns: the lyrics are still returned.
    let (ff, _) = fake_tool(d.path(), "ffmpeg", true);
    *api.lyrics.lock().unwrap() = Say::Json(TTML.into());
    let opts = ExportOptions {
        lrc_format: "ttml".into(),
        ffmpeg_path: ff,
        ..Default::default()
    };
    assert_eq!(get(&opts), TTML, "a failed embed must not drop the lyrics");
}

#[test]
fn mv_lyrics_without_lyrics_return_nothing_with_the_real_api() {
    // The real client refuses a short Media-User-Token before any request is made.
    let m = Manager::bare(None, None, Options::default());
    let d = tempfile::tempdir().unwrap();
    let got = m.fetch_mv_lyrics(
        &bg(),
        "us",
        "1",
        "en-US",
        "tok",
        "mut",
        &s(&d.path().join("x.mp4")),
        &ExportOptions::default(),
    );
    assert_eq!(got, "");
}

// ── post-processing ──

struct Pp {
    m: Arc<Manager>,
    root: PathBuf,
    ctx: Context,
    handle: Arc<JobHandle>,
    _keep: tempfile::TempDir,
}

fn new_pp(api: Option<Arc<FakeApi>>) -> Pp {
    let keep = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(keep.path()).unwrap();
    let m = Manager::new(
        None,
        None,
        Options {
            output_roots: vec![s(&root)],
            api: api.map(|a| a as Arc<dyn ExportApi>),
            ..Default::default()
        },
    );
    let (handle, ctx) = insert_job(&m, "j", "1", Phase::Downloading);
    Pp {
        m,
        root,
        ctx,
        handle,
        _keep: keep,
    }
}

impl Pp {
    fn phase(&self) -> Phase {
        self.m.get("j").unwrap().phase
    }

    fn job(&self) -> ExportJob {
        self.m.get("j").unwrap()
    }

    fn run(&self, req: &ExportRequest, meta: &TrackMeta, tmp: &Path, fin: &Path) {
        self.m.run_post_process(&self.ctx, req, "j", meta, &s(tmp), &s(fin));
    }
}

impl Drop for Pp {
    fn drop(&mut self) {
        self.m.stop();
    }
}

#[test]
fn post_process_moves_the_file_and_finishes_the_job() {
    let h = new_pp(None);
    let (tmp, fin) = (h.root.join("work/x.tmp"), h.root.join("out/Song.m4a"));
    write_file(&tmp, "audio");
    fs::create_dir_all(fin.parent().unwrap()).unwrap();
    let req = ExportRequest {
        asset_id: "1".into(),
        ..Default::default()
    };
    h.run(
        &req,
        &TrackMeta {
            title: "Song".into(),
            ..Default::default()
        },
        &tmp,
        &fin,
    );
    let j = h.job();
    assert!(
        j.phase == Phase::Done && j.percent == 100 && j.output == s(&fin),
        "{:?} {} {} {}",
        j.phase,
        j.percent,
        j.output,
        j.error
    );
    assert!(
        content(&fin) == "audio" && gone(&tmp),
        "the file must end at the final path with no temp left"
    );
}

#[test]
fn post_process_overwrite_policies() {
    for (policy, want_path, bodies) in [
        ("skip", "Song.m4a", vec![("Song.m4a", "existing")]),
        ("", "Song.m4a", vec![("Song.m4a", "existing")]),
        ("overwrite", "Song.m4a", vec![("Song.m4a", "new")]),
        (
            "rename",
            "Song (1).m4a",
            vec![("Song.m4a", "existing"), ("Song (1).m4a", "new")],
        ),
    ] {
        let h = new_pp(None);
        let out = h.root.join("out");
        let fin = out.join("Song.m4a");
        write_file(&fin, "existing");
        let tmp = h.root.join("work/x.tmp");
        write_file(&tmp, "new");
        let mut req = ExportRequest::default();
        req.options.overwrite_policy = policy.into();
        h.run(&req, &TrackMeta::default(), &tmp, &fin);
        let j = h.job();
        assert!(
            j.phase == Phase::Done && j.output == s(&out.join(want_path)),
            "policy {policy:?}: {:?} {} {}",
            j.phase,
            j.output,
            j.error
        );
        for (name, body) in bodies {
            assert_eq!(content(out.join(name)), body, "policy {policy:?}: {name}");
        }
        assert!(
            gone(&tmp),
            "policy {policy:?}: the temp file must be consumed or removed"
        );
    }
}

#[test]
fn a_cancelled_post_process_leaves_nothing_behind() {
    let h = new_pp(None);
    let (tmp, fin) = (h.root.join("x.tmp"), h.root.join("out/Song.m4a"));
    write_file(&tmp, "audio");
    h.handle.cancel();
    h.run(&ExportRequest::default(), &TrackMeta::default(), &tmp, &fin);
    assert_eq!(h.phase(), Phase::Cancelled);
    assert!(gone(&tmp) && gone(&fin), "a cancelled export must leave no file");
}

#[test]
fn post_process_refuses_a_folder_outside_the_allowed_roots() {
    let h = new_pp(None);
    let outside = tempfile::tempdir().unwrap();
    let (tmp, fin) = (h.root.join("x.tmp"), outside.path().join("Song.m4a"));
    write_file(&tmp, "audio");
    h.run(&ExportRequest::default(), &TrackMeta::default(), &tmp, &fin);
    let j = h.job();
    assert!(
        j.phase == Phase::Failed && j.error.contains("allowed export directories"),
        "{:?} {}",
        j.phase,
        j.error
    );
    assert!(
        gone(&fin) && gone(&tmp),
        "nothing may land outside the roots and the temp file must go"
    );
}

#[test]
fn a_failed_move_fails_the_job() {
    let h = new_pp(None);
    let tmp = h.root.join("x.tmp");
    write_file(&tmp, "audio");
    h.run(
        &ExportRequest::default(),
        &TrackMeta::default(),
        &tmp,
        &h.root.join("no-such-dir/Song.m4a"),
    );
    let j = h.job();
    assert!(
        j.phase == Phase::Failed && j.error.contains("move to"),
        "{:?} {}",
        j.phase,
        j.error
    );
    assert!(gone(&tmp), "the temp file is removed after a failed move");
}

#[test]
fn lyrics_are_skipped_when_the_track_has_none() {
    let h = new_pp(None);
    let out = h.root.join("out");
    fs::create_dir_all(&out).unwrap();
    let (tmp, fin) = (h.root.join("x.tmp"), out.join("Song.m4a"));
    write_file(&tmp, "audio");
    let mut req = ExportRequest::default();
    req.options.embed_lyrics = true;
    req.options.save_lrc_sidecar = true;
    h.run(&req, &TrackMeta::default(), &tmp, &fin); // no lyrics: no network call
    assert_eq!(h.phase(), Phase::Done, "{}", h.job().error);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1, "no sidecar may be written");
}

#[test]
fn a_lyrics_sidecar_is_written_next_to_the_file() {
    let api = Arc::new(FakeApi::default());
    *api.lyrics.lock().unwrap() = Say::Json("[00:01.00]hi".into());
    let h = new_pp(Some(api.clone()));
    let tmp = h.root.join(".j.tmp");
    write_file(&tmp, "AUDIO");
    let fin = h.root.join("song.m4a");
    let mut req = ExportRequest {
        asset_id: "1".into(),
        output_dir: s(&h.root),
        ..Default::default()
    };
    req.options.save_lrc_sidecar = true;
    req.options.lrc_format = "lrc".into();
    h.run(
        &req,
        &TrackMeta {
            has_lyrics: true,
            ..Default::default()
        },
        &tmp,
        &fin,
    );
    assert_eq!(*api.lyrics_format.lock().unwrap(), "lrc");
    assert_eq!(content(h.root.join("song.lrc")), "[00:01.00]hi");
    assert_eq!(h.phase(), Phase::Done, "{}", h.job().error);
}

#[cfg(unix)]
#[test]
fn post_process_converts_to_flac_or_keeps_the_m4a() {
    let d = tempfile::tempdir().unwrap();
    let (ff, _) = fake_tool(d.path(), "ffmpeg", false);
    let empty = tempfile::tempdir().unwrap();
    let h = new_pp(None);
    let m = &h.m;
    // No VLC anywhere: the manager looks nowhere.
    let m2 = Manager::new(
        None,
        None,
        Options {
            output_roots: vec![s(&h.root)],
            ..Default::default()
        },
    );
    m2.stop();
    drop(m2);
    let _ = (m, &empty);
    let out = h.root.join("out");
    fs::create_dir_all(&out).unwrap();
    let (tmp, fin) = (h.root.join("x.tmp"), out.join("Song.flac"));
    write_file(&tmp, "alac");
    let mut req = flac_req(&ff, "");
    req.options.convert_to_flac = true;
    // Run through a manager whose VLC search path is empty.
    let bare = {
        let mut b = Manager::bare(
            None,
            None,
            Options {
                output_roots: vec![s(&h.root)],
                ..Default::default()
            },
        );
        b.vlc_search_path = Some(empty.path().into());
        Arc::new(b)
    };
    let (_, ctx) = insert_job(&bare, "j", "42", Phase::Downloading);
    bare.run_post_process(&ctx, &req, "j", &TrackMeta::default(), &s(&tmp), &s(&fin));
    let j = bare.get("j").unwrap();
    assert!(
        j.phase == Phase::Done && j.output == s(&fin) && content(&fin) == "alac",
        "{:?} {} {}",
        j.phase,
        j.output,
        j.error
    );

    // A conversion that cannot run still delivers the m4a, under the m4a name.
    let fd = tempfile::tempdir().unwrap();
    let (bad, _) = fake_tool(fd.path(), "ffmpeg", true);
    let mut req2 = flac_req(&bad, "");
    req2.options.convert_to_flac = true;
    let out2 = h.root.join("out2");
    fs::create_dir_all(&out2).unwrap();
    let (tmp2, fin2) = (h.root.join("y.tmp"), out2.join("Song.flac"));
    write_file(&tmp2, "alac");
    insert_job(&bare, "k", "42", Phase::Downloading);
    let (_, ctx2) = insert_job(&bare, "k", "42", Phase::Downloading);
    bare.run_post_process(&ctx2, &req2, "k", &TrackMeta::default(), &s(&tmp2), &s(&fin2));
    let j = bare.get("k").unwrap();
    assert!(
        j.phase == Phase::Done && j.output == s(&out2.join("Song.m4a")),
        "fallback: {:?} {} {}",
        j.phase,
        j.output,
        j.error
    );
}

fn flac_req(ff: &str, vlc: &str) -> ExportRequest {
    let mut r = ExportRequest {
        asset_id: "42".into(),
        ..Default::default()
    };
    r.options.ffmpeg_path = ff.into();
    r.options.vlc_path = vlc.into();
    r.capabilities.lossless = true;
    r
}

fn flac_manager(search: &Path) -> Manager {
    let mut m = Manager::bare(None, None, Options::default());
    m.vlc_search_path = Some(search.into());
    m
}

#[cfg(unix)]
#[test]
fn flac_conversion_with_ffmpeg_only() {
    let d = tempfile::tempdir().unwrap();
    let (ff, _) = fake_tool(d.path(), "ffmpeg", false);
    let empty = tempfile::tempdir().unwrap(); // no VLC anywhere
    let m = flac_manager(empty.path());
    let w = tempfile::tempdir().unwrap();
    let (tmp, fin) = (w.path().join("x.tmp"), w.path().join("x.flac"));
    write_file(&tmp, "alac");
    let (got_tmp, got_final) = m.convert_flac(&bg(), &flac_req(&ff, ""), &TrackMeta::default(), &s(&tmp), &s(&fin));
    assert!(
        got_tmp == format!("{}.flac", s(&tmp)) && got_final == s(&fin) && content(&got_tmp) == "alac",
        "{got_tmp} {got_final}"
    );
    assert!(gone(&tmp), "the original is removed once converted");

    write_file(&tmp, "alac");
    let mut req = flac_req(&ff, "");
    req.options.keep_original = true;
    let (got_tmp, _) = m.convert_flac(&bg(), &req, &TrackMeta::default(), &s(&tmp), &s(&fin));
    assert!(
        !gone(&tmp) && got_tmp == format!("{}.flac", s(&tmp)),
        "keep_original must keep the source"
    );
}

#[cfg(unix)]
#[test]
fn flac_conversion_falls_back_to_m4a_when_ffmpeg_fails() {
    let d = tempfile::tempdir().unwrap();
    let (ff, _) = fake_tool(d.path(), "ffmpeg", true);
    let empty = tempfile::tempdir().unwrap();
    let m = flac_manager(empty.path());
    let w = tempfile::tempdir().unwrap();
    let (tmp, fin) = (w.path().join("x.tmp"), w.path().join("x.flac"));
    write_file(&tmp, "alac");
    let (got_tmp, got_final) = m.convert_flac(&bg(), &flac_req(&ff, ""), &TrackMeta::default(), &s(&tmp), &s(&fin));
    assert!(
        got_tmp == s(&tmp) && got_final == s(&w.path().join("x.m4a")),
        "a failed conversion keeps the m4a: {got_tmp} {got_final}"
    );
    assert_eq!(content(&tmp), "alac", "the source must be untouched");
}

#[cfg(unix)]
#[test]
fn flac_conversion_through_vlc_then_tag() {
    let d = tempfile::tempdir().unwrap();
    let (ff, log) = fake_tool(d.path(), "ffmpeg", false);
    let vdir = tempfile::tempdir().unwrap();
    let vlc = vdir.path().join("vlc");
    crate::ffmpeg_tests::install_script(
        &vlc,
        "#!/bin/sh\nfor a; do\n  case \"$a\" in\n    '#transcode'*) d=\"${a##*dst=}\"; d=\"${d%\\}}\"; printf rawflac > \"$d\" ;;\n  esac\ndone\n",
    )
    .unwrap();
    std::os::unix::fs::PermissionsExt::set_mode(&mut fs::metadata(&vlc).unwrap().permissions(), 0o755);
    fs::set_permissions(&vlc, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let empty = tempfile::tempdir().unwrap();
    let m = flac_manager(empty.path());
    let w = tempfile::tempdir().unwrap();
    let (tmp, fin) = (w.path().join("x.tmp"), w.path().join("x.flac"));
    write_file(&tmp, "alac");
    let req = flac_req(&ff, &s(&vlc));
    let meta = TrackMeta {
        title: "T".into(),
        ..Default::default()
    };
    let (got_tmp, _) = m.convert_flac(&bg(), &req, &meta, &s(&tmp), &s(&fin));
    assert!(
        got_tmp == format!("{}.flac", s(&tmp)) && content(&got_tmp) == "rawflac",
        "VLC decode then ffmpeg tag: {got_tmp} {}",
        read_log(&log)
    );
    assert!(
        gone(&tmp) && gone(format!("{}.flac.raw.flac", s(&tmp))),
        "source and raw intermediate must be removed"
    );

    // ffmpeg tagging fails both with and without art: the raw VLC output is kept as the result.
    let fd = tempfile::tempdir().unwrap();
    let (bad, _) = fake_tool(fd.path(), "ffmpeg", true);
    write_file(&tmp, "alac");
    let (got_tmp, _) = m.convert_flac(
        &bg(),
        &flac_req(&bad, &s(&vlc)),
        &TrackMeta::default(),
        &s(&tmp),
        &s(&fin),
    );
    assert_eq!(
        content(&got_tmp),
        "rawflac",
        "with tagging unavailable the raw FLAC is kept"
    );
}

#[test]
fn flac_artwork_is_downloaded_next_to_the_raw_file() {
    let m = Manager::bare(None, None, Options::default());
    let d = tempfile::tempdir().unwrap();
    let raw = s(&d.path().join("raw.flac"));
    let (u, _) = art_server(200, "image/jpeg", b"JPEG".to_vec());
    let meta = TrackMeta {
        artwork_url: u,
        ..Default::default()
    };
    let mut req = ExportRequest::default();
    assert_eq!(
        m.download_artwork_to_temp(&bg(), &req, &meta, &raw),
        "",
        "artwork not requested"
    );
    req.options.embed_artwork = true;
    assert_eq!(
        m.download_artwork_to_temp(&bg(), &req, &TrackMeta::default(), &raw),
        "",
        "no artwork URL"
    );
    let got = m.download_artwork_to_temp(&bg(), &req, &meta, &raw);
    assert!(got == format!("{raw}.art.jpg") && content(&got) == "JPEG", "{got}");
    let (ctx, c) = bg().with_cancel();
    c.cancel();
    let (bad, _) = art_server(500, "text/plain", vec![]);
    let meta = TrackMeta {
        artwork_url: bad,
        ..Default::default()
    };
    assert_eq!(
        m.download_artwork_to_temp(&ctx, &req, &meta, &raw),
        "",
        "a failed download gives no file"
    );
}

#[test]
fn flac_conversion_helpers_find_vlc_only_on_the_search_path() {
    let empty = tempfile::tempdir().unwrap();
    assert!(find_vlc_in("", Some(empty.path().as_os_str())).is_none());
    let _ = FFmpegUnavailable;
}

// ── execute, end to end with a fake provider ──

type SourceFn = Box<dyn Fn(&Context, &mut dyn Write) -> Result<()> + Send + Sync>;

struct FnSource(SourceFn);

impl Source for FnSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        (self.0)(ctx, w)
    }
}

fn payload_source(b: &[u8]) -> Arc<dyn Source> {
    let b = b.to_vec();
    Arc::new(FnSource(Box::new(move |_, w| {
        w.write_all(&b)?;
        Ok(())
    })))
}

fn track_of(kind: StreamKind, source: Arc<dyn Source>) -> Track {
    Track {
        kind,
        codec: Codec::Aac,
        codec_string: String::new(),
        sample_rate: 0,
        bit_depth: 0,
        bit_rate: 0,
        channel_count: 0,
        codec_mime_type: String::new(),
        spatial_audio: String::new(),
        open: Arc::new(move |_| {
            Ok(Stream {
                kind,
                codec: Codec::Aac,
                ..Stream::new(source.clone())
            })
        }),
    }
}

/// `scriptedProvider`: serves a song, or a music video with separate video and audio tracks.
#[derive(Default)]
struct Scripted {
    opens: AtomicI32,
    open_err: Option<&'static str>,
    video: bool,
    audio_err: Option<&'static str>,
    video_err: Option<&'static str>,
}

impl Provider for Scripted {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        if let Some(e) = self.open_err {
            return Err(anyhow!("{e}"));
        }
        let src = |payload: &'static str, err: Option<&'static str>| -> Arc<dyn Source> {
            Arc::new(FnSource(Box::new(move |_, w| {
                if let Some(e) = err {
                    return Err(anyhow!("{e}"));
                }
                w.write_all(payload.as_bytes())?;
                Ok(())
            })))
        };
        let mut sess = MediaSession {
            kind: "song".into(),
            tracks: vec![track_of(StreamKind::Audio, src("AUDIO-PAYLOAD", self.audio_err))],
            ..Default::default()
        };
        if self.video {
            sess.kind = "mv".into();
            sess.tracks
                .push(track_of(StreamKind::Video, src("VIDEO-PAYLOAD", self.video_err)));
        }
        Ok(sess)
    }
}

struct Exec {
    m: Arc<Manager>,
    p: Arc<Scripted>,
    api: Arc<FakeApi>,
    out: PathBuf,
    req: ExportRequest,
    handle: Arc<JobHandle>,
    ctx: Context,
    pm: Arc<Playback>,
    _keep: tempfile::TempDir,
}

fn new_exec(p: Scripted) -> Exec {
    let p = Arc::new(p);
    let pm = Playback::new_with_provider(p.clone());
    let api = Arc::new(FakeApi::default());
    let m = Arc::new(Manager::bare(
        Some(pm.clone()),
        None,
        Options {
            api: Some(api.clone()),
            ..Default::default()
        },
    ));
    let (handle, ctx) = insert_job(&m, "job1", "s1", Phase::Queued);
    let keep = tempfile::tempdir().unwrap();
    let out = fs::canonicalize(keep.path()).unwrap();
    Exec {
        m,
        p,
        api,
        req: ExportRequest {
            asset_id: "s1".into(),
            output_dir: s(&out),
            filename_template: FilenameTemplate("{album_artist}/{title}".into()),
            token: "tok".into(),
            ..Default::default()
        },
        out,
        handle,
        ctx,
        pm,
        _keep: keep,
    }
}

impl Exec {
    fn run(&self) {
        self.m.write().requests.insert("job1".into(), self.req.clone());
        let item = WorkItem {
            job: self.handle.clone(),
            req: self.req.clone(),
            ctx: self.ctx.clone(),
        };
        self.m.execute(&item);
        assert!(
            self.m.active.wait_timeout(Duration::from_secs(10)),
            "post-processing did not finish"
        );
    }

    fn state(&self) -> (Phase, String, String) {
        let j = self.m.get("job1").unwrap_or_else(|| panic!("job vanished"));
        (j.phase, j.error, j.output)
    }

    fn opens(&self) -> i32 {
        self.p.opens.load(Ordering::SeqCst)
    }

    fn leftovers(&self, pat: &str) -> Vec<String> {
        let mut v = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.out) {
            for d in rd.flatten() {
                if d.path().is_dir() {
                    for f in fs::read_dir(d.path()).unwrap().flatten() {
                        let n = f.file_name().to_string_lossy().into_owned();
                        if (pat == ".*" && n.starts_with('.')) || (pat != ".*" && n.ends_with(pat)) {
                            v.push(n);
                        }
                    }
                }
            }
        }
        v
    }
}

impl Drop for Exec {
    fn drop(&mut self) {
        self.pm.close();
    }
}

#[test]
fn execute_exports_a_song() {
    let h = new_exec(Scripted::default());
    FakeApi::set(&h.api.song, SONG_JSON);
    h.run();
    let (phase, err, out) = h.state();
    assert_eq!(phase, Phase::Done, "{err}");
    assert_eq!(fs::read(&out).unwrap(), b"AUDIO-PAYLOAD", "output {out}");
    assert!(
        out.starts_with(&s(&h.out.join("Artist"))) && out.ends_with(".m4a"),
        "output path {out}"
    );
    let j = h.m.get("job1").unwrap();
    assert!(
        j.title == "Song" && j.artist_name == "Artist" && j.source == SOURCE_NETWORK,
        "{j:?}"
    );
    assert!(j.bytes_total > 0, "the estimated size should be set from the duration");
    assert!(h.leftovers(".*").is_empty(), "temp files left: {:?}", h.leftovers(".*"));
}

#[test]
fn execute_writes_a_lyrics_sidecar_for_a_song() {
    let h = new_exec(Scripted::default());
    FakeApi::set(&h.api.song, SONG_JSON);
    *h.api.lyrics.lock().unwrap() = Say::Json("[00:00.50]la la".into());
    let mut h = h;
    h.req.options.save_lrc_sidecar = true;
    h.req.options.lrc_format = "lrc".into();
    h.run();
    let (phase, err, out) = h.state();
    assert_eq!(phase, Phase::Done, "{err}");
    let side = format!("{}.lrc", out.strip_suffix(".m4a").unwrap());
    assert_eq!(content(side), "[00:00.50]la la");
}

#[cfg(unix)]
#[test]
fn execute_exports_a_music_video() {
    let d = tempfile::tempdir().unwrap();
    let (ff, log) = fake_tool(d.path(), "ffmpeg", false);
    let mut h = new_exec(Scripted {
        video: true,
        ..Default::default()
    });
    FakeApi::set(&h.api.video, VIDEO_JSON);
    h.req.asset_id = "v1".into();
    h.req.capabilities.video = true;
    h.req.options.ffmpeg_path = ff;
    h.run();
    let (phase, err, out) = h.state();
    assert_eq!(phase, Phase::Done, "{err}");
    assert_eq!(
        fs::read(&out).unwrap(),
        b"VIDEO-PAYLOAD",
        "the fake ffmpeg copies the first input"
    );
    let l = read_log(&log);
    assert!(l.contains(".video") && l.contains(".audio"), "ffmpeg inputs: {l}");
    assert!(h.leftovers(".video").is_empty() && h.leftovers(".audio").is_empty());
}

#[cfg(unix)]
#[test]
fn a_music_video_with_lyrics_embeds_them_and_writes_a_sidecar() {
    let d = tempfile::tempdir().unwrap();
    let (ff, log) = fake_tool(d.path(), "ffmpeg", false);
    let mut h = new_exec(Scripted {
        video: true,
        ..Default::default()
    });
    FakeApi::set(&h.api.video, VIDEO_JSON);
    *h.api.lyrics.lock().unwrap() = Say::Json(TTML.into());
    h.req.asset_id = "v1".into();
    h.req.capabilities.video = true;
    h.req.options.ffmpeg_path = ff;
    h.req.options.embed_lyrics = true;
    h.req.options.save_lrc_sidecar = true;
    h.req.options.lrc_format = "srt".into();
    h.run();
    let (phase, err, out) = h.state();
    assert_eq!(phase, Phase::Done, "{err}");
    let side = format!("{}.srt", out.strip_suffix(".mp4").unwrap());
    assert!(content(side).contains("Hello world"));
    assert!(read_log(&log).contains(".srt"), "no subtitle embed");
}

#[test]
fn execute_failures() {
    // catalog lookup fails
    let h = new_exec(Scripted::default());
    FakeApi::fail(&h.api.song, "api down");
    FakeApi::fail(&h.api.album, "api down");
    h.run();
    let (phase, e, _) = h.state();
    assert!(phase == Phase::Failed && e.contains("api down"), "{phase:?} {e}");
    assert_eq!(h.opens(), 0, "no session may be opened when the lookup failed");

    // video lookup fails
    let mut h = new_exec(Scripted {
        video: true,
        ..Default::default()
    });
    FakeApi::set(&h.api.video, r#"{"data":[]}"#);
    h.req.capabilities.video = true;
    h.run();
    let (phase, e, _) = h.state();
    assert!(phase == Phase::Failed && e.contains("music video"), "{phase:?} {e}");

    // template escapes the output folder
    let mut h = new_exec(Scripted::default());
    FakeApi::set(&h.api.song, SONG_JSON);
    h.req.filename_template = FilenameTemplate("../../escape/{title}".into());
    h.run();
    let (phase, e, _) = h.state();
    assert!(phase == Phase::Failed && e.contains("escapes"), "{phase:?} {e}");
    assert_eq!(h.opens(), 0, "must fail before downloading");

    // cancelled before it starts
    let h = new_exec(Scripted::default());
    FakeApi::set(&h.api.song, SONG_JSON);
    h.handle.cancel();
    h.run();
    assert_eq!(h.state().0, Phase::Cancelled);
    assert_eq!(h.opens(), 0, "a cancelled job must not open a session");

    // session cannot be opened
    let h = new_exec(Scripted {
        open_err: Some("no licence"),
        ..Default::default()
    });
    FakeApi::set(&h.api.song, SONG_JSON);
    h.run();
    let (phase, e, _) = h.state();
    assert!(
        phase == Phase::Failed && e.contains("open session") && e.contains("no licence"),
        "{phase:?} {e}"
    );

    // audio stream fails and leaves no temp file
    let h = new_exec(Scripted {
        audio_err: Some("cdn reset"),
        ..Default::default()
    });
    FakeApi::set(&h.api.song, SONG_JSON);
    h.run();
    let (phase, e, _) = h.state();
    assert!(
        phase == Phase::Failed && e.contains("stream") && e.contains("cdn reset"),
        "{phase:?} {e}"
    );
    assert!(h.leftovers(".*").is_empty(), "temp left: {:?}", h.leftovers(".*"));

    // output folder cannot be created
    let h = new_exec(Scripted::default());
    FakeApi::set(&h.api.song, SONG_JSON);
    write_file(&h.out.join("Artist"), "a file where the artist folder should be");
    h.run();
    let (phase, e, _) = h.state();
    assert!(phase == Phase::Failed && e.contains("mkdir"), "{phase:?} {e}");
}

#[test]
fn execute_skips_an_existing_file_with_the_skip_policy() {
    let mut h = new_exec(Scripted::default());
    FakeApi::set(&h.api.song, SONG_JSON);
    h.req.options.overwrite_policy = "skip".into();
    let existing = h.out.join("Artist/Song.m4a");
    write_file(&existing, "OLD");
    h.run();
    let (phase, e, out) = h.state();
    assert_eq!(phase, Phase::Done, "{e}");
    assert_eq!(out, s(&existing), "output must be the existing file");
    assert_eq!(content(&existing), "OLD", "the existing file was overwritten");
    assert_eq!(h.opens(), 0, "a skipped export must not download");
}

#[test]
fn execute_expands_a_collection() {
    let mut h = new_exec(Scripted::default());
    FakeApi::set(
        &h.api.playlist,
        r#"{"data":[{"relationships":{"tracks":{"data":[{"id":"a","type":"songs"}]}}}]}"#,
    );
    h.req.capabilities.playlist = true;
    h.run();
    assert!(
        !h.m.read().jobs.contains_key("job1"),
        "the playlist job must be replaced by its tracks"
    );
    assert_eq!(h.opens(), 0, "the collection itself is never downloaded");
    h.m.stop();
}

#[test]
fn execute_recovers_from_a_panic() {
    let h = new_exec(Scripted::default());
    *h.api.song.lock().unwrap() = Say::Panic("decoder blew up");
    h.run();
    let (phase, e, _) = h.state();
    assert!(
        phase == Phase::Failed && e.contains("panic") && e.contains("decoder blew up"),
        "{phase:?} {e}"
    );
}

#[cfg(unix)]
#[test]
fn video_audio_streaming_failures() {
    for (name, p, fail, wants) in [
        (
            "video stream",
            Scripted {
                video: true,
                video_err: Some("v boom"),
                ..Default::default()
            },
            false,
            "stream video",
        ),
        (
            "audio stream",
            Scripted {
                video: true,
                audio_err: Some("a boom"),
                ..Default::default()
            },
            false,
            "stream audio",
        ),
        (
            "mux",
            Scripted {
                video: true,
                ..Default::default()
            },
            true,
            "mux video+audio",
        ),
    ] {
        let d = tempfile::tempdir().unwrap();
        let (ff, _) = fake_tool(d.path(), "ffmpeg", fail);
        let mut h = new_exec(p);
        FakeApi::set(&h.api.video, VIDEO_JSON);
        h.req.asset_id = "v1".into();
        h.req.capabilities.video = true;
        h.req.options.ffmpeg_path = ff;
        h.run();
        let (phase, e, _) = h.state();
        assert!(
            phase == Phase::Failed && e.contains(wants),
            "{name}: {phase:?} {e}, want {wants:?}"
        );
        assert!(
            h.leftovers(".*").is_empty(),
            "{name}: temp files left: {:?}",
            h.leftovers(".*")
        );
    }
}

// ── reuse_test.go ──

const NETWORK_PAYLOAD: &[u8] = b"NETWORK-AUDIO-BYTES";

/// `countingProvider`: a fixed song (and optionally a video track), counting opens.
#[derive(Default)]
struct Counting {
    opens: AtomicI32,
    video: bool,
}

impl Provider for Counting {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let mut sess = MediaSession {
            kind: "song".into(),
            tracks: vec![track_of(StreamKind::Audio, payload_source(NETWORK_PAYLOAD))],
            ..Default::default()
        };
        if self.video {
            sess.kind = "mv".into();
            sess.tracks.push(track_of(StreamKind::Video, payload_source(b"VIDEO")));
        }
        Ok(sess)
    }
}

#[derive(Default)]
struct FakeCache {
    path: Option<String>,
    tail: Option<Box<dyn Fn() -> Box<dyn Read + Send> + Send + Sync>>,
    calls: AtomicI32,
    qualifier: Mutex<String>,
}

impl AudioCache for FakeCache {
    fn path(&self, _: &str, q: &str) -> Option<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.qualifier.lock().unwrap() = q.to_owned();
        self.path.clone()
    }

    fn tail_reader(&self, _: &str, _: &str) -> Option<Box<dyn Read + Send>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.tail.as_ref().map(|t| t())
    }
}

/// Yields some bytes, then fails like a discarded producer.
struct FailingTail {
    data: Vec<u8>,
    sent: bool,
}

impl Read for FailingTail {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        if !self.sent {
            self.sent = true;
            let n = self.data.len().min(p.len());
            p[..n].copy_from_slice(&self.data[..n]);
            return Ok(n);
        }
        Err(io::Error::other("streaming cache download failed or was abandoned"))
    }
}

/// Never delivers, like a producer that stalls, until released.
struct BlockingTail(Receiver<()>);

impl Read for BlockingTail {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        let _ = self.0.recv();
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    }
}

fn reuse_manager(p: Arc<Counting>, c: Option<Arc<dyn AudioCache>>) -> (Arc<Manager>, Arc<Playback>) {
    let pm = Playback::new_with_provider(p);
    let m = Arc::new(Manager::bare(
        Some(pm.clone()),
        None,
        Options {
            cache: c,
            ..Default::default()
        },
    ));
    (m, pm)
}

fn run_download(m: &Arc<Manager>, ctx: &Context, req: &ExportRequest) -> (ExportJob, Option<Vec<u8>>) {
    insert_job(m, "job1", &req.asset_id, Phase::Downloading);
    let dir = tempfile::tempdir().unwrap().keep();
    let fin = dir.join("out/track.m4a");
    let tmp = m.download_to_temp(ctx, req, "job1", "us", "en-US", &s(&fin), 0);
    let job = m.get("job1").unwrap();
    (job, tmp.map(|t| fs::read(t).unwrap()))
}

#[test]
fn the_export_audio_qualifier_follows_the_request() {
    let cap = |l: bool, h: bool, a: bool| ExportCapabilities {
        lossless: l,
        hi_res: h,
        atmos: a,
        ..Default::default()
    };
    for (c, want) in [
        (cap(false, false, false), "aac"),
        (cap(true, false, false), "alac"),
        // The Hi-Res tier is a different cached file from the capped one.
        (cap(true, true, false), "alac-hires"),
        (cap(false, true, false), "aac"), // hi-res is a tier of lossless
        (cap(false, false, true), "atmos"),
        // Atmos wins over lossless, matching the provider's selection order.
        (cap(true, false, true), "atmos"),
    ] {
        assert_eq!(export_audio_qualifier(&c), want, "{c:?}");
    }
}

#[test]
fn a_cache_hit_skips_the_network() {
    let d = tempfile::tempdir().unwrap();
    let cached = d.path().join("cached.m4a");
    fs::write(&cached, b"CACHED-BYTES").unwrap();
    let p = Arc::new(Counting::default());
    let c = Arc::new(FakeCache {
        path: Some(s(&cached)),
        ..Default::default()
    });
    let (m, pm) = reuse_manager(p.clone(), Some(c.clone()));
    let req = ExportRequest {
        asset_id: "a".into(),
        capabilities: ExportCapabilities {
            lossless: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let (job, got) = run_download(&m, &bg(), &req);
    assert_eq!(got.as_deref(), Some(&b"CACHED-BYTES"[..]), "{}", job.error);
    assert_eq!(p.opens.load(Ordering::SeqCst), 0, "provider opened on a cache hit");
    assert_eq!(job.source, SOURCE_CACHE);
    assert_eq!(*c.qualifier.lock().unwrap(), "alac");
    pm.close();
}

#[test]
fn a_tail_hit_skips_the_network() {
    let p = Arc::new(Counting::default());
    let c = Arc::new(FakeCache {
        tail: Some(Box::new(|| Box::new(io::Cursor::new(b"PLAYBACK-TAIL-BYTES".to_vec())))),
        ..Default::default()
    });
    let (m, pm) = reuse_manager(p.clone(), Some(c));
    let req = ExportRequest {
        asset_id: "a".into(),
        ..Default::default()
    };
    let (job, got) = run_download(&m, &bg(), &req);
    assert_eq!(got.as_deref(), Some(&b"PLAYBACK-TAIL-BYTES"[..]), "{}", job.error);
    assert_eq!(p.opens.load(Ordering::SeqCst), 0, "provider opened on a tail hit");
    assert_eq!(job.source, SOURCE_PLAYBACK);
    pm.close();
}

/// A failed tail must not leave its partial bytes in front of the network copy.
#[test]
fn a_failed_tail_falls_back_cleanly() {
    let p = Arc::new(Counting::default());
    let c = Arc::new(FakeCache {
        tail: Some(Box::new(|| {
            Box::new(FailingTail {
                data: b"PARTIAL-".to_vec(),
                sent: false,
            })
        })),
        ..Default::default()
    });
    let (m, pm) = reuse_manager(p.clone(), Some(c));
    let (job, got) = run_download(
        &m,
        &bg(),
        &ExportRequest {
            asset_id: "a".into(),
            ..Default::default()
        },
    );
    assert_eq!(
        got.as_deref(),
        Some(NETWORK_PAYLOAD),
        "exactly the network payload: {}",
        job.error
    );
    assert_eq!(p.opens.load(Ordering::SeqCst), 1);
    assert_eq!(job.source, SOURCE_NETWORK);
    assert_eq!(
        job.bytes_done,
        NETWORK_PAYLOAD.len() as i64,
        "progress must reset after the failed tail"
    );
    pm.close();
}

#[test]
fn no_cache_uses_the_network() {
    let p = Arc::new(Counting::default());
    let (m, pm) = reuse_manager(p, None);
    let (job, got) = run_download(
        &m,
        &bg(),
        &ExportRequest {
            asset_id: "a".into(),
            ..Default::default()
        },
    );
    assert_eq!(got.as_deref(), Some(NETWORK_PAYLOAD), "{}", job.error);
    assert_eq!(job.source, SOURCE_NETWORK);
    pm.close();
}

#[test]
fn a_video_export_never_consults_the_audio_cache() {
    let p = Arc::new(Counting {
        video: true,
        ..Default::default()
    });
    let c = Arc::new(FakeCache {
        path: Some("/nonexistent-but-reported".into()),
        ..Default::default()
    });
    let (m, pm) = reuse_manager(p.clone(), Some(c.clone()));
    let mut req = ExportRequest {
        asset_id: "a".into(),
        ..Default::default()
    };
    req.capabilities.video = true;
    req.options.ffmpeg_path = "/nonexistent/ffmpeg".into();
    // The mux step needs ffmpeg and may fail here; only the source choice matters.
    run_download(&m, &bg(), &req);
    assert_eq!(
        c.calls.load(Ordering::SeqCst),
        0,
        "the audio cache was consulted for a video export"
    );
    assert_eq!(p.opens.load(Ordering::SeqCst), 1);
    pm.close();
}

/// A job cancelled while blocked on a stalled tail must return promptly and leave no temp file behind.
#[test]
fn a_cancel_while_the_tail_is_blocked_returns_promptly() {
    let (release, rx) = channel::<()>();
    let rx = Mutex::new(Some(rx));
    let p = Arc::new(Counting::default());
    let c = Arc::new(FakeCache {
        tail: Some(Box::new(move || {
            Box::new(BlockingTail(rx.lock().unwrap().take().expect("one tail")))
        })),
        ..Default::default()
    });
    let (m, pm) = reuse_manager(p.clone(), Some(c));
    insert_job(&m, "job1", "a", Phase::Downloading);
    let (ctx, canceller) = bg().with_cancel();
    let dir = tempfile::tempdir().unwrap();
    let fin = dir.path().join("track.m4a");
    let (tx, res) = channel();
    let (m2, fin2) = (m.clone(), s(&fin));
    std::thread::spawn(move || {
        let r = m2.download_to_temp(
            &ctx,
            &ExportRequest {
                asset_id: "a".into(),
                ..Default::default()
            },
            "job1",
            "us",
            "en-US",
            &fin2,
            0,
        );
        let _ = tx.send(r.is_some());
    });
    std::thread::sleep(Duration::from_millis(50));
    canceller.cancel();
    let ok = res
        .recv_timeout(Duration::from_secs(4))
        .expect("the download did not return after cancellation");
    assert!(!ok, "a cancelled download reported success");
    assert_eq!(
        p.opens.load(Ordering::SeqCst),
        0,
        "a cancelled job fell through to the network"
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "leftover files");
    drop(release);
    pm.close();
}

// ── integration_test.go: real playback and a real disk cache ──

/// Writes `head`, waits for the gate, then writes `tail`; seekable so a test can prove playback's session survives an
/// export.
struct Gated {
    head: Vec<u8>,
    tail: Vec<u8>,
    gate: Mutex<Option<Receiver<()>>>,
}

impl Source for Gated {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        w.write_all(&self.head)?;
        if let Some(gate) = self.gate.lock().unwrap().take() {
            loop {
                ctx.check()?;
                match gate.recv_timeout(Duration::from_millis(5)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(_) => {}
                }
            }
        }
        w.write_all(&self.tail)?;
        Ok(())
    }

    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        Some(self)
    }
}

impl SeekableSource for Gated {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        let all: Vec<u8> = self.head.iter().chain(self.tail.iter()).copied().collect();
        let off = (start_sec as usize) % all.len().max(1);
        (payload_source(&all[off..]), start_sec)
    }
}

struct It {
    sources: Mutex<std::collections::HashMap<String, Arc<Gated>>>,
    opens: Mutex<std::collections::HashMap<String, i32>>,
}

impl Provider for It {
    fn open(&self, _: &Context, req: &MediaOpen) -> Result<MediaSession> {
        *self.opens.lock().unwrap().entry(req.asset_id.clone()).or_default() += 1;
        let src = self.sources.lock().unwrap()[&req.asset_id].clone();
        Ok(MediaSession {
            kind: "song".into(),
            tracks: vec![track_of(StreamKind::Audio, src)],
            ..Default::default()
        })
    }
}

impl It {
    fn opens_of(&self, id: &str) -> i32 {
        self.opens.lock().unwrap().get(id).copied().unwrap_or(0)
    }
}

/// The server's adapter over a real cache.
struct DiskCache(Cache);

struct TailRead(bad_apple_diskcache::StreamingReader);

impl Read for TailRead {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        self.0.read(p)
    }
}

impl AudioCache for DiskCache {
    fn path(&self, a: &str, q: &str) -> Option<String> {
        self.0.path(a, q).map(|p| s(&p))
    }

    fn tail_reader(&self, a: &str, q: &str) -> Option<Box<dyn Read + Send>> {
        let sw = self.0.get_streaming(a, q)?;
        Some(Box::new(TailRead(sw.new_reader())))
    }
}

fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn gated(head: &[u8], tail: &[u8], with_gate: bool) -> (Arc<Gated>, Option<Sender<()>>) {
    let (tx, rx) = channel();
    (
        Arc::new(Gated {
            head: head.to_vec(),
            tail: tail.to_vec(),
            gate: Mutex::new(with_gate.then_some(rx)),
        }),
        with_gate.then_some(tx),
    )
}

struct Integration {
    m: Arc<Manager>,
    pm: Arc<Playback>,
    dc: Cache,
    prov: Arc<It>,
    _dir: tempfile::TempDir,
}

fn new_integration(sources: Vec<(&str, Arc<Gated>)>) -> Integration {
    let dir = tempfile::tempdir().unwrap();
    let dc = Cache::new(dir.path()).unwrap();
    let prov = Arc::new(It {
        sources: Mutex::new(sources.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
        opens: Mutex::default(),
    });
    let pm = Playback::new_with_provider(prov.clone());
    let m = Arc::new(Manager::bare(
        Some(pm.clone()),
        None,
        Options {
            cache: Some(Arc::new(DiskCache(dc.clone()))),
            ..Default::default()
        },
    ));
    Integration {
        m,
        pm,
        dc,
        prov,
        _dir: dir,
    }
}

struct SwWriter(Arc<bad_apple_diskcache::StreamingPutWriter>);

impl Write for SwWriter {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        self.0.write(p)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `startPlayback`: opens (shared, not private), then streams into a streaming cache entry keyed by the session's codec,
/// committing on success.
fn start_playback(it: &Integration, asset: &str) -> (Arc<bad_apple_playback::Session>, Receiver<Result<()>>) {
    let sess = it
        .pm
        .open(
            &bg(),
            &OpenRequest {
                asset_id: asset.into(),
                storefront: "us".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let spw = it
        .dc
        .begin_streaming_put(asset, &sess.codec)
        .unwrap()
        .expect("a streaming entry");
    let (tx, rx) = channel();
    let (pm, sid, spw2) = (it.pm.clone(), sess.id.clone(), spw.clone());
    std::thread::spawn(move || {
        let mut w = SwWriter(spw2.clone());
        let r = pm.stream(&bg(), &sid, StreamKind::Audio, &mut w);
        let r = match r {
            Err(e) => {
                spw2.discard();
                Err(e)
            }
            Ok(()) => spw2.commit().map_err(|e| anyhow!("{e:?}")),
        };
        let _ = tx.send(r);
    });
    (sess, rx)
}

/// Acceptance gate: the export of the track that is playing rides playback's tail, playback keeps going, and after the
/// export finishes playback can still seek on its original session.
#[test]
fn exporting_the_current_track_rides_the_playback_tail() {
    let head = vec![0xA1u8; 10 << 20];
    let tail = vec![0xB2u8; 1 << 20];
    let (src, gate) = gated(&head, &tail, true);
    let it = new_integration(vec![("A", src)]);
    let (play_sess, play_done) = start_playback(&it, "A");
    wait_for("playback to write 10 MB", || {
        it.dc
            .get_streaming("A", &play_sess.codec)
            .is_some_and(|sw| sw.written() >= head.len() as i64)
    });
    assert!(it.pm.is_streaming(), "playback not reported as streaming");

    insert_job(&it.m, "exportA", "A", Phase::Downloading);
    let fin = s(&tempfile::tempdir().unwrap().keep().join("A.m4a"));
    let (m2, tx_done) = (it.m.clone(), channel::<Option<String>>());
    let tx = tx_done.0.clone();
    std::thread::spawn(move || {
        let r = m2.download_to_temp(
            &bg(),
            &ExportRequest {
                asset_id: "A".into(),
                ..Default::default()
            },
            "exportA",
            "us",
            "en-US",
            &fin,
            0,
        );
        let _ = tx.send(r);
    });
    wait_for("the export to attach to the playback tail", || {
        let j = it.m.get("exportA").unwrap();
        j.source == SOURCE_PLAYBACK && j.bytes_done >= head.len() as i64
    });
    assert_eq!(
        it.prov.opens_of("A"),
        1,
        "the export must not open its own session on a tail hit"
    );

    drop(gate); // playback continues and finishes
    play_done
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .expect("playback stream");
    let tmp = tx_done
        .1
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap_or_else(|| panic!("export failed: {}", it.m.get("exportA").unwrap().error));
    let got = fs::read(&tmp).unwrap();
    let want: Vec<u8> = head.iter().chain(tail.iter()).copied().collect();
    assert!(
        got == want,
        "export bytes differ from playback bytes ({} vs {})",
        got.len(),
        want.len()
    );

    // Playback seeks backward on its original session: it must still work.
    let mut buf = Vec::new();
    it.pm
        .stream_from(&bg(), &play_sess.id, StreamKind::Audio, 3.0, &mut buf)
        .expect("playback seek after export");
    assert!(!buf.is_empty(), "seek returned no bytes");
    assert!(
        !it.pm.is_streaming(),
        "is_streaming stuck true after playback and the export finished"
    );
    it.pm.close();
}

/// Exporting a different track opens its own private session, streams as background under the throttle, releases it, and
/// playback of A is unaffected throughout.
#[test]
fn exporting_another_track_uses_a_private_session() {
    let (src_a, gate) = gated(b"A-HEAD", b"A-TAIL", true);
    let (src_b, _) = gated(b"B-BYTES", b"", false);
    let it = new_integration(vec![("A", src_a), ("B", src_b)]);
    let (play_sess, play_done) = start_playback(&it, "A");
    wait_for("playback of A mid-stream", || {
        it.dc
            .get_streaming("A", &play_sess.codec)
            .is_some_and(|sw| sw.written() >= 6)
    });
    insert_job(&it.m, "exportB", "B", Phase::Downloading);
    let fin = s(&tempfile::tempdir().unwrap().keep().join("B.m4a"));
    let tmp =
        it.m.download_to_temp(
            &bg(),
            &ExportRequest {
                asset_id: "B".into(),
                ..Default::default()
            },
            "exportB",
            "us",
            "en-US",
            &fin,
            0,
        )
        .unwrap_or_else(|| panic!("export B failed: {}", it.m.get("exportB").unwrap().error));
    assert_eq!(fs::read(tmp).unwrap(), b"B-BYTES");
    assert_eq!(it.m.get("exportB").unwrap().source, SOURCE_NETWORK);
    assert_eq!(it.prov.opens_of("B"), 1, "B must open one private session");
    // While A plays, only A is foreground.
    assert_eq!(
        it.pm.foreground_stats().0,
        1,
        "foreground streams during the export: A only"
    );
    assert!(
        it.m.bw.current_limit().is_none(),
        "the controller is still running after the export finished"
    );

    // Playback of A is intact: its session exists, and it can finish and seek.
    assert!(
        it.pm.get_session(&play_sess.id).is_some(),
        "playback session A was removed by the export"
    );
    drop(gate);
    play_done
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .expect("playback A");
    let mut buf = Vec::new();
    it.pm
        .stream_from(&bg(), &play_sess.id, StreamKind::Audio, 1.0, &mut buf)
        .expect("playback A seek");
    // A second open of A still reuses the playback session (the index is intact).
    let again = it
        .pm
        .open(
            &bg(),
            &OpenRequest {
                asset_id: "A".into(),
                storefront: "us".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        again.id, play_sess.id,
        "playback session A is no longer indexed for reuse"
    );
    assert!(!it.pm.is_streaming(), "is_streaming true after everything finished");
    it.pm.close();
}

/// The export's network stream is throttled while playback streams: the controller engages from the first byte.
#[test]
fn a_network_export_is_throttled_during_playback() {
    let (src_a, gate) = gated(b"A", b"A", true);
    // B is larger than the limiter burst, so the 1 MiB/s start rate has to pace it.
    let (src_b, _) = gated(&vec![1u8; 384 << 10], b"", false);
    let it = new_integration(vec![("A", src_a), ("B", src_b)]);
    let (play_sess, play_done) = start_playback(&it, "A");
    wait_for("playback of A mid-stream", || {
        it.dc
            .get_streaming("A", &play_sess.codec)
            .is_some_and(|sw| sw.written() >= 1)
    });
    insert_job(&it.m, "exportB", "B", Phase::Downloading);
    let fin = s(&tempfile::tempdir().unwrap().keep().join("B.m4a"));
    let saw = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (m2, saw2, stop2) = (it.m.clone(), saw.clone(), stop.clone());
    let sampler = std::thread::spawn(move || {
        while !stop2.load(Ordering::SeqCst) {
            if m2.bw.current_limit().is_some() {
                saw2.store(true, Ordering::SeqCst);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let start = Instant::now();
    let r = it.m.download_to_temp(
        &bg(),
        &ExportRequest {
            asset_id: "B".into(),
            ..Default::default()
        },
        "exportB",
        "us",
        "en-US",
        &fin,
        0,
    );
    stop.store(true, Ordering::SeqCst);
    sampler.join().unwrap();
    assert!(r.is_some(), "export B: {}", it.m.get("exportB").unwrap().error);
    assert!(
        start.elapsed() >= Duration::from_millis(100),
        "the export finished in {:?} during playback: not throttled",
        start.elapsed()
    );
    assert!(
        saw.load(Ordering::SeqCst),
        "the controller never applied a finite limit during playback"
    );
    drop(gate);
    let _ = play_done.recv_timeout(Duration::from_secs(10));
    it.pm.close();
}

#[test]
fn a_lyrics_sidecar_never_overwrites_another_file_and_takes_only_known_extensions() {
    let d = tempfile::tempdir().unwrap();
    let audio = d.path().join("Song (1).m4a");
    fs::write(&audio, "audio").unwrap();
    let dest = audio.to_string_lossy().into_owned();
    // An audio extension asked for as the lyrics format is not honoured: the file would be overwritten by text.
    crate::pipeline::write_lyrics_sidecar(&dest, "m4a", "lyrics", "rename");
    assert_eq!(fs::read_to_string(&audio).unwrap(), "audio");
    assert_eq!(fs::read_to_string(d.path().join("Song (1).lrc")).unwrap(), "lyrics");
    // An earlier sidecar stays unless the policy is to overwrite.
    crate::pipeline::write_lyrics_sidecar(&dest, "lrc", "new", "skip");
    assert_eq!(fs::read_to_string(d.path().join("Song (1).lrc")).unwrap(), "lyrics");
    crate::pipeline::write_lyrics_sidecar(&dest, "lrc", "new", "overwrite");
    assert_eq!(fs::read_to_string(d.path().join("Song (1).lrc")).unwrap(), "new");
    crate::pipeline::write_lyrics_sidecar(&dest, "vtt", "v", "skip");
    assert!(d.path().join("Song (1).vtt").exists());
}

// ── tracks that cannot be queued ──

/// A request whose tracks all fail to queue: the copy each track makes names a tool path that is not ffmpeg.
fn unqueueable(asset: &str, caps: ExportCapabilities) -> ExportRequest {
    let mut req = ExportRequest {
        asset_id: asset.into(),
        output_dir: out_dir(),
        capabilities: caps,
        ..Default::default()
    };
    req.options.ffmpeg_path = "/usr/bin/bash".into();
    req
}

fn failed_with_the_reason(m: &Manager, id: &str) {
    let job = m.read().jobs.get(id).map(|e| e.job.clone());
    let job = job.unwrap_or_else(|| panic!("job {id} vanished although none of its tracks was queued"));
    assert_eq!(job.phase, Phase::Failed, "{job:?}");
    assert!(
        job.error.contains("no track could be queued") && job.error.contains("ffmpegPath"),
        "the error must say why: {:?}",
        job.error
    );
}

#[test]
fn an_album_whose_tracks_cannot_be_queued_fails_instead_of_vanishing() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(&api.song, r#"{"data":[]}"#);
    FakeApi::set(&api.album, ALBUM_JSON);
    let m = queue_only(api);
    insert_job(&m, "album-job", "a1", Phase::Resolving);
    let req = unqueueable("a1", ExportCapabilities::default());
    let r = m.fetch_song_attrs_or_expand(&bg(), "us", &req, "album-job", "en");
    assert!(matches!(r, Ok(Song::Expanded)));
    failed_with_the_reason(&m, "album-job");
    assert!(
        requests_of(&m).iter().all(|r| r.asset_id != "t1" && r.asset_id != "t2"),
        "no track may have been queued"
    );
}

#[test]
fn a_library_playlist_whose_tracks_cannot_be_queued_fails_instead_of_vanishing() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(
        &api.library,
        r#"{"data":[{"type":"library-songs","attributes":{"playParams":{"catalogId":"c1"}}}]}"#,
    );
    let m = queue_only(api);
    insert_job(&m, "pl", "p.1", Phase::Resolving);
    let req = unqueueable(
        "p.1",
        ExportCapabilities {
            playlist: true,
            library_playlist: true,
            ..Default::default()
        },
    );
    assert!(m.expand_collection(&bg(), &req, "pl", "us", "en"));
    failed_with_the_reason(&m, "pl");
}

#[test]
fn a_catalog_playlist_whose_tracks_cannot_be_queued_fails_instead_of_vanishing() {
    let api = Arc::new(FakeApi::default());
    FakeApi::set(
        &api.playlist,
        r#"{"data":[{"relationships":{"tracks":{"data":[{"id":"s1","type":"songs"},{"id":"s2","type":"songs"}]}}}]}"#,
    );
    let m = queue_only(api);
    insert_job(&m, "pl", "pl.1", Phase::Resolving);
    let req = unqueueable(
        "pl.1",
        ExportCapabilities {
            playlist: true,
            ..Default::default()
        },
    );
    assert!(m.expand_collection(&bg(), &req, "pl", "us", "en"));
    failed_with_the_reason(&m, "pl");
}

#[test]
fn a_retry_says_why_it_cannot_queue_and_tells_unknown_from_unretryable() {
    let m = queue_only(Arc::new(FakeApi::default()));
    assert!(matches!(m.retry_checked("nope", "t", "m"), Ok(None)));
    insert_job(&m, "done", "x", Phase::Done);
    assert!(
        matches!(m.retry_checked("done", "t", "m"), Ok(None)),
        "a finished job is not retryable"
    );
    insert_job(&m, "bad", "x", Phase::Failed);
    let mut stored = unqueueable("x", ExportCapabilities::default());
    stored.token.clear();
    m.write().requests.insert("bad".into(), stored);
    let Err(e) = m.retry_checked("bad", "t", "m") else {
        panic!("a request that cannot be queued must be an error, not 'not retryable'")
    };
    assert!(e.to_string().contains("ffmpegPath"), "{e}");
}
