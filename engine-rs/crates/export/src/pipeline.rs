//! `manager_resolve.go`, `manager_execute.go` and `manager_postprocess.go`: one export job from catalog lookup to the
//! finished file.

use std::any::Any;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use anyhow::{Error, Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::StreamKind;
use bad_apple_playback::{Class, OpenRequest, with_class};

use crate::ffmpeg::*;
use crate::fs::{ensure_dir, go_clean, move_no_clobber, overwrite_path};
use crate::job::*;
use crate::manager::{Manager, ProgressWriter, WorkItem};
use crate::resolve::{bitrate_for_capabilities, derive_codec_ext, derive_quality};
use crate::tagger::*;
use crate::template::{TemplateVar, render_template, slugify, year_from_date};

/// `resolvedAttrs`: track metadata normalised from the music-video or the song response.
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedAttrs {
    pub track_name: String,
    pub artist_name: String,
    pub album_name: String,
    pub artwork_url: String,
    pub genre_str: String,
    pub release_date: String,
    pub content_rating: String,
    pub composer_name: String,
    pub isrc: String,
    pub audio_traits: Vec<String>,
    pub duration_ms: i64,
    pub track_number: i64,
    pub disc_number: i64,
    pub track_total: i64,
    pub copyright: String,
    pub record_label: String,
    pub upc: String,
    pub has_lyrics: bool,
    pub is_mastered: bool,
}

/// `notFoundErr`: names what could not be loaded. The API answers an unknown id with an empty list and no error.
pub(crate) fn not_found_err(what: &str, err: Option<&Error>) -> String {
    match err {
        None => format!("{what} not found or has no tracks"),
        Some(e) => format!("{what}: {e}"),
    }
}

fn panic_text(p: &(dyn Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".into()
    }
}

fn or_default<'a>(s: &'a str, d: &'a str) -> &'a str {
    if s.is_empty() { d } else { s }
}

fn create_0644(p: &Path, truncate: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true).write(true).truncate(truncate);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o644);
    o.open(p)
}

/// What queueing the tracks of an album or playlist came to. The container job goes away when its tracks are queued; when
/// none could be, it fails instead, so the user sees why nothing was exported rather than a job that vanished.
#[derive(Default)]
struct Children {
    queued: usize,
    first_err: Option<String>,
}

impl Children {
    fn add(&mut self, r: Result<ExportJob>) {
        match r {
            Ok(_) => self.queued += 1,
            Err(e) => {
                eprintln!("[export] could not queue a track: {e}");
                self.first_err.get_or_insert_with(|| e.to_string());
            }
        }
    }

    fn finish(self, m: &Manager, id: &str) {
        match self.first_err {
            Some(e) if self.queued == 0 => m.fail(id, &format!("no track could be queued: {e}")),
            _ => m.forget(id),
        }
    }
}

/// The extension a lyrics sidecar may take. Anything else (an audio extension, a path) would let a request name a file the
/// sidecar then overwrites.
fn sidecar_ext(format: &str) -> &'static str {
    match format {
        "ttml" => "ttml",
        "srt" => "srt",
        "vtt" => "vtt",
        _ => "lrc",
    }
}

/// Writes `<track>.<ext>` beside the exported file at `dest`. An existing file stays unless the policy is to overwrite, and a
/// link in the way is replaced rather than followed.
pub(crate) fn write_lyrics_sidecar(dest: &str, format: &str, text: &str, policy: &str) {
    let stem = dest.strip_suffix(ext_of(dest)).unwrap_or(dest);
    let path = std::path::PathBuf::from(format!("{stem}.{}", sidecar_ext(format)));
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o644);
    if policy == "overwrite" {
        let _ = fs::remove_file(&path);
    }
    if let Ok(mut f) = o.open(&path) {
        use std::io::Write;
        let _ = f.write_all(text.as_bytes());
    }
}

/// Removes the `.<id>.am-export.tmp` files of earlier exports that never finished (the process was killed) from the folder
/// being exported to. Only day-old ones: another export may be writing right now.
fn sweep_stale_tmp(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name.ends_with(".am-export.tmp") {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > std::time::Duration::from_secs(24 * 3600));
            if old {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

fn dir_of(p: &str) -> String {
    match Path::new(p).parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_string_lossy().into_owned(),
        _ => ".".into(),
    }
}

/// `filepath.Ext`.
fn ext_of(p: &str) -> &str {
    let base_start = p.rfind('/').map_or(0, |i| i + 1);
    match p[base_start..].rfind('.') {
        Some(i) => &p[base_start + i..],
        None => "",
    }
}

/// What the catalog lookup of a song gave.
pub(crate) enum Song {
    Attrs(Box<ResolvedAttrs>),
    /// An album or single: the job was split into one per track.
    Expanded,
}

impl Manager {
    /// `execute`: runs one export job through the full pipeline.
    pub(crate) fn execute(self: &Arc<Self>, item: &WorkItem) {
        let id = item.job.id.clone();
        if let Err(p) = catch_unwind(AssertUnwindSafe(|| self.execute_job(item))) {
            self.fail(&id, &format!("panic: {}", panic_text(p.as_ref())));
        }
    }

    fn execute_job(self: &Arc<Self>, item: &WorkItem) {
        let id = item.job.id.as_str();
        let req = &item.req;
        let ctx = &item.ctx;

        // Cancelled between the pop and here: end cleanly without doing any work.
        if let Some(e) = ctx.err() {
            self.fail(id, &e.to_string());
            return;
        }

        // ── Phase 1: resolve catalog metadata ──
        self.advance(id, Phase::Resolving, 0);
        let sf = or_default(&req.storefront, "us");
        let lang = or_default(&req.language, "en-US");

        if self.expand_collection(ctx, req, id, sf, lang) {
            return;
        }

        let ra = if req.capabilities.video && uploaded_id(&req.asset_id).is_some() {
            match self.fetch_uploaded_attrs(ctx, sf, &req.asset_id, lang, &req.token, &req.mut_) {
                Ok((ra, _)) => ra,
                Err(e) => {
                    self.fail(id, &e);
                    return;
                }
            }
        } else if req.capabilities.video {
            match self.fetch_video_attrs(ctx, sf, &req.asset_id, lang, &req.token, &req.options) {
                Ok(ra) => ra,
                Err(e) => {
                    self.fail(id, &e);
                    return;
                }
            }
        } else {
            match self.fetch_song_attrs_or_expand(ctx, sf, req, id, lang) {
                Ok(Song::Expanded) => return,
                Ok(Song::Attrs(ra)) => *ra,
                Err(e) => {
                    self.fail(id, &e);
                    return;
                }
            }
        };

        let (codec, ext) = derive_codec_ext(&req.capabilities, &req.options);

        self.with_job(id, |j| {
            j.title.clone_from(&ra.track_name);
            j.artist_name.clone_from(&ra.artist_name);
            j.artwork_url.clone_from(&ra.artwork_url);
        });

        let meta = TrackMeta {
            title: ra.track_name.clone(),
            artist_name: ra.artist_name.clone(),
            album_artist: ra.artist_name.clone(),
            album_name: ra.album_name.clone(),
            track_number: ra.track_number,
            track_total: ra.track_total,
            disc_number: ra.disc_number,
            release_date: ra.release_date.clone(),
            genre: ra.genre_str.clone(),
            composer: ra.composer_name.clone(),
            copyright: ra.copyright.clone(),
            record_label: ra.record_label.clone(),
            isrc: ra.isrc.clone(),
            upc: ra.upc.clone(),
            content_rating: ra.content_rating.clone(),
            duration_ms: ra.duration_ms,
            artwork_url: ra.artwork_url.clone(),
            has_lyrics: ra.has_lyrics,
            ..Default::default()
        };

        let quality = derive_quality(&req.capabilities, &ra.audio_traits);

        // {tag} comes from the content rating and the Apple Digital Master flag.
        let mut tag = match ra.content_rating.as_str() {
            "explicit" => req.options.explicit_choice.clone(),
            "clean" => req.options.clean_choice.clone(),
            _ => String::new(),
        };
        if ra.is_mastered {
            tag += &req.options.master_choice;
        }

        let vars = TemplateVar {
            title: ra.track_name.clone(),
            artist: ra.artist_name.clone(),
            album_artist: ra.artist_name.clone(),
            album: ra.album_name.clone(),
            track_number: ra.track_number,
            disc_number: ra.disc_number,
            year: year_from_date(&ra.release_date),
            genre: ra.genre_str.clone(),
            quality: quality.to_owned(),
            tag,
            release_date: ra.release_date.clone(),
            isrc: ra.isrc.clone(),
            song_id: req.asset_id.clone(),
            url_artist: slugify(&ra.artist_name),
            codec: codec.to_owned(),
            ext: ext.to_owned(),
        };

        let rel_path = render_template(&req.filename_template, &vars);
        let out_path = go_clean(&format!("{}/{rel_path}", req.output_dir));
        // Path traversal guard: the final path must be inside the output directory.
        let clean_dir = go_clean(&req.output_dir);
        if !out_path.starts_with(&format!("{clean_dir}{}", std::path::MAIN_SEPARATOR)) {
            self.fail(id, "filename template escapes output directory");
            return;
        }

        // ── Phase 2: overwrite check ──
        let (final_path, skip) = overwrite_path(&out_path, &req.options.overwrite_policy);
        if skip {
            self.set_output(id, &final_path);
            self.advance(id, Phase::Done, 100);
            return;
        }

        // ── Phase 3: download and decrypt through the engine ──
        self.advance(id, Phase::Downloading, 0);
        let Some(tmp_path) = self.download_to_temp(ctx, req, id, sf, lang, &final_path, ra.duration_ms) else {
            return;
        };

        // The job's own context (not an HTTP request's), so post-processing already survives client disconnects;
        // keeping it lets cancel and stop end it.
        self.active.add();
        let (m, ctx, req, id, meta) = (self.clone(), ctx.clone(), req.clone(), id.to_owned(), meta);
        std::thread::spawn(move || {
            m.run_post_process(&ctx, &req, &id, &meta, &tmp_path, &final_path);
            m.active.done();
        });
    }

    // ── resolve ──

    /// The record of an uploaded video: its metadata, and the address of the file that fits `req.mv_max_height`.
    pub(crate) fn fetch_uploaded_attrs(
        &self,
        ctx: &Context,
        sf: &str,
        asset_id: &str,
        lang: &str,
        token: &str,
        mut_: &str,
    ) -> std::result::Result<(ResolvedAttrs, serde_json::Value), String> {
        let n = uploaded_id(asset_id).ok_or("bad video id")?;
        if mut_.is_empty() {
            return Err("an uploaded video needs a signed-in account".into());
        }
        let body = self
            .api
            .uploaded_video(ctx, sf, n, lang, token, mut_)
            .map_err(|e| format!("uploaded video {n} in {sf}: {e}"))?;
        let v: serde_json::Value = serde_json::from_slice(&body).map_err(|e| format!("uploaded video {n}: {e}"))?;
        let d = v["data"][0].clone();
        let a = &d["attributes"];
        let s = |k: &str| a[k].as_str().unwrap_or_default().to_owned();
        if d.is_null() || s("name").is_empty() {
            return Err(format!("uploaded video {n} in {sf} not found"));
        }
        let date = s("uploadDate");
        let ra = ResolvedAttrs {
            track_name: s("name"),
            artist_name: s("artistName"),
            artwork_url: a["artwork"]["url"].as_str().unwrap_or_default().to_owned(),
            duration_ms: a["durationInMilliseconds"]
                .as_i64()
                .or_else(|| a["durationInMillis"].as_i64())
                .unwrap_or(0),
            release_date: date.chars().take(10).collect(),
            ..Default::default()
        };
        Ok((ra, a["assetTokens"].clone()))
    }

    /// Copies an uploaded video's file to `tmp_path`, with the progress of the download.
    fn download_uploaded(
        self: &Arc<Self>,
        ctx: &Context,
        req: &ExportRequest,
        id: &str,
        sf: &str,
        lang: &str,
        tmp_path: &str,
    ) -> Option<String> {
        use bad_apple_http::HttpStream;
        // Fetched now (the address carries a key that runs out), and the best file that fits the height asked for.
        let tokens = match self.fetch_uploaded_attrs(ctx, sf, &req.asset_id, lang, &req.token, &req.mut_) {
            Ok((_, t)) => t,
            Err(e) => {
                self.fail(id, &e);
                return None;
            }
        };
        let h = req.mv_max_height;
        let order: &[&str] = if h >= 1000 || h == 0 {
            &["1080pHdVideo", "sd480pVideo", "sdVideo"]
        } else if h >= 540 {
            &["sd480pVideo", "sdVideo", "1080pHdVideo"]
        } else {
            &["sdVideo", "sd480pVideo", "1080pHdVideo"]
        };
        let Some(url) = order
            .iter()
            .find_map(|k| tokens[*k].as_str())
            .filter(|u| u.starts_with("https://"))
        else {
            self.fail(id, "this video has no file to download");
            return None;
        };
        let resp = match bad_apple_http::Client::streaming().get_stream(ctx, url) {
            Ok(r) if r.status == 200 => r,
            Ok(r) => {
                self.fail(id, &format!("the video file answered {}", r.status));
                return None;
            }
            Err(e) => {
                self.fail(id, &format!("the video file: {e}"));
                return None;
            }
        };
        if let Some(n) = resp.content_length {
            self.with_job(id, |j| j.bytes_total = n as i64);
        }
        let f = match create_0644(Path::new(tmp_path), true) {
            Ok(f) => f,
            Err(e) => {
                self.fail(id, &format!("create temp {tmp_path}: {e}"));
                return None;
            }
        };
        let mut pw = self.bw.writer(
            ctx,
            ProgressWriter {
                w: f,
                m: self.clone(),
                id: id.to_owned(),
            },
        );
        let r = io::copy(&mut { resp.body }, &mut pw);
        drop(pw);
        if let Err(e) = r {
            let _ = fs::remove_file(tmp_path);
            self.fail(id, &format!("download: {e}"));
            return None;
        }
        Some(tmp_path.to_owned())
    }

    /// `fetchVideoAttrs`: track metadata from the music-video API.
    pub(crate) fn fetch_video_attrs(
        &self,
        ctx: &Context,
        sf: &str,
        asset_id: &str,
        lang: &str,
        token: &str,
        opts: &ExportOptions,
    ) -> std::result::Result<ResolvedAttrs, String> {
        let mv = self.api.music_video(ctx, sf, asset_id, lang, token);
        let first = match &mv {
            Ok(r) => r.data.as_ref().and_then(|d| d.first()),
            Err(_) => None,
        };
        let Some(d) = first else {
            return Err(not_found_err(
                &format!("music video {asset_id} in {sf}"),
                mv.as_ref().err(),
            ));
        };
        let a = &d.attributes;
        let mut ra = ResolvedAttrs {
            track_name: a.name.clone(),
            artist_name: a.artist_name.clone(),
            album_name: a.album_name.clone(),
            artwork_url: a.artwork.url.clone(),
            duration_ms: a.duration_in_millis,
            isrc: a.isrc.clone(),
            track_number: a.track_number,
            disc_number: a.disc_number,
            release_date: a.release_date.clone(),
            content_rating: a.content_rating.clone(),
            has_lyrics: opts.embed_lyrics || opts.save_lrc_sidecar,
            ..Default::default()
        };
        if let Some(g) = a.genre_names.as_ref().and_then(|g| g.first()) {
            ra.genre_str.clone_from(g);
        }
        if let Some(al) = d.relationships.albums.data.as_ref().and_then(|x| x.first()) {
            let al = &al.attributes;
            ra.track_total = al.track_count;
            ra.copyright.clone_from(&al.copyright);
            ra.record_label.clone_from(&al.record_label);
            ra.upc.clone_from(&al.upc);
        }
        Ok(ra)
    }

    /// `fetchSongAttrsOrExpand`: song metadata, or an album or single split into per-track jobs.
    pub(crate) fn fetch_song_attrs_or_expand(
        &self,
        ctx: &Context,
        sf: &str,
        req: &ExportRequest,
        id: &str,
        lang: &str,
    ) -> std::result::Result<Song, String> {
        let song = self.api.song(ctx, sf, &req.asset_id, lang, &req.token);
        let first = match &song {
            Ok(r) => r.data.as_ref().and_then(|d| d.first()),
            Err(_) => None,
        };
        let Some(d) = first else {
            if let Ok(album) = self.api.album(ctx, sf, &req.asset_id, lang, &req.token) {
                let tracks = album
                    .data
                    .as_ref()
                    .and_then(|d| d.first())
                    .and_then(|d| d.relationships.tracks.data.as_ref())
                    .filter(|t| !t.is_empty());
                if let Some(tracks) = tracks {
                    let mut children = Children::default();
                    for t in tracks {
                        if t.r#type != "songs" && t.r#type != "music-videos" {
                            continue;
                        }
                        let mut tr = req.clone();
                        tr.asset_id.clone_from(&t.id);
                        if t.r#type == "music-videos" {
                            tr.capabilities.video = true;
                        }
                        children.add(self.enqueue(tr));
                    }
                    children.finish(self, id);
                    return Ok(Song::Expanded);
                }
            }
            return Err(not_found_err(
                &format!("song {} in {sf}", req.asset_id),
                song.as_ref().err(),
            ));
        };
        let a = &d.attributes;
        let mut ra = ResolvedAttrs {
            track_name: a.name.clone(),
            artist_name: a.artist_name.clone(),
            album_name: a.album_name.clone(),
            artwork_url: a.artwork.url.clone(),
            duration_ms: a.duration_in_millis,
            isrc: a.isrc.clone(),
            track_number: a.track_number,
            disc_number: a.disc_number,
            release_date: a.release_date.clone(),
            content_rating: a.content_rating.clone(),
            composer_name: a.composer_name.clone(),
            has_lyrics: a.has_lyrics,
            audio_traits: a.audio_traits.clone().unwrap_or_default(),
            is_mastered: a.is_mastered_for_itunes || a.is_apple_digital_master,
            ..Default::default()
        };
        if let Some(g) = a.genre_names.as_ref().and_then(|g| g.first()) {
            ra.genre_str.clone_from(g);
        }
        if let Some(al) = d.relationships.albums.data.as_ref().and_then(|x| x.first()) {
            let al = &al.attributes;
            ra.track_total = al.track_count;
            ra.copyright.clone_from(&al.copyright);
            ra.record_label.clone_from(&al.record_label);
            ra.upc.clone_from(&al.upc);
        }
        Ok(Song::Attrs(Box::new(ra)))
    }

    /// Drops a job that was split into others from the tables.
    fn forget(&self, id: &str) {
        let mut st = self.write();
        st.jobs.remove(id);
        st.requests.remove(id);
    }

    /// `expandCollection`: playlist and library-playlist expansion. True when the job was only a router for its tracks.
    pub(crate) fn expand_collection(&self, ctx: &Context, req: &ExportRequest, id: &str, sf: &str, lang: &str) -> bool {
        if !req.capabilities.playlist {
            return false;
        }
        if req.capabilities.library_playlist {
            let r = self
                .api
                .library_playlist_tracks(ctx, &req.asset_id, lang, &req.token, &req.mut_);
            let tracks = r.as_ref().ok().and_then(|t| t.data.as_ref()).filter(|d| !d.is_empty());
            let Some(tracks) = tracks else {
                self.fail(
                    id,
                    &not_found_err(&format!("library playlist {}", req.asset_id), r.as_ref().err()),
                );
                return true;
            };
            let mut children = Children::default();
            for t in tracks {
                let catalog_id = &t.attributes.play_params.catalog_id;
                if catalog_id.is_empty() {
                    continue;
                }
                let mut tr = req.clone();
                tr.asset_id.clone_from(catalog_id);
                tr.capabilities.playlist = false;
                tr.capabilities.library_playlist = false;
                if t.r#type == "library-music-videos" {
                    tr.capabilities.video = true;
                }
                children.add(self.enqueue(tr));
            }
            children.finish(self, id);
        } else {
            let r = self.api.playlist(ctx, sf, &req.asset_id, lang, &req.token, &req.mut_);
            let tracks = r
                .as_ref()
                .ok()
                .and_then(|p| p.data.as_ref())
                .and_then(|d| d.first())
                .and_then(|d| d.relationships.tracks.data.as_ref())
                .filter(|t| !t.is_empty());
            let Some(tracks) = tracks else {
                self.fail(
                    id,
                    &not_found_err(&format!("playlist {}", req.asset_id), r.as_ref().err()),
                );
                return true;
            };
            let mut children = Children::default();
            for t in tracks {
                if t.r#type != "songs" && t.r#type != "music-videos" {
                    continue;
                }
                let mut tr = req.clone();
                tr.asset_id.clone_from(&t.id);
                tr.capabilities.playlist = false;
                if t.r#type == "music-videos" {
                    tr.capabilities.video = true;
                }
                children.add(self.enqueue(tr));
            }
            children.finish(self, id);
        }
        true
    }

    // ── download ──

    /// `downloadToTemp`: opens a playback session, streams to a temp file and returns that file's path. `None` on any
    /// error (the job has already been failed).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn download_to_temp(
        self: &Arc<Self>,
        ctx: &Context,
        req: &ExportRequest,
        id: &str,
        sf: &str,
        lang: &str,
        final_path: &str,
        duration_ms: i64,
    ) -> Option<String> {
        // Exports are background work: they must not count as playback, or the prefetcher would defer cache-warming
        // while a download runs.
        let ctx = &with_class(ctx, Class::Background);
        if duration_ms > 0 {
            let total = duration_ms * bitrate_for_capabilities(&req.capabilities);
            self.with_job(id, |j| j.bytes_total = total);
        }

        let dir = dir_of(final_path);
        if let Err(e) = ensure_dir(Path::new(&dir)) {
            self.fail(id, &format!("mkdir {dir}: {e}"));
            return None;
        }
        sweep_stale_tmp(Path::new(&dir));
        let tmp_path = Path::new(&dir)
            .join(format!(".{id}.am-export.tmp"))
            .to_string_lossy()
            .into_owned();

        // Prefer bytes playback already fetched: the committed cache, then the tail of an in-progress playback
        // download, and only then the network.
        if !req.capabilities.video && self.reuse_cached_audio(ctx, req, id, &tmp_path) {
            return Some(tmp_path);
        }
        if let Some(e) = ctx.err() {
            self.fail(id, &e.to_string());
            return None;
        }
        self.set_source(id, SOURCE_NETWORK);
        // Only the network path competes with playback, so only it is throttled.
        self.bw.start();
        let _stop = StopBw(self.clone());

        // An uploaded video is one plain file: no session, no licence, nothing to mux.
        if req.capabilities.video && uploaded_id(&req.asset_id).is_some() {
            return self.download_uploaded(ctx, req, id, sf, lang, &tmp_path);
        }
        let Some(pm) = self.playback.clone() else {
            self.fail(id, "open session: no playback manager");
            return None;
        };
        let sess = match pm.open(
            ctx,
            &OpenRequest {
                asset_id: req.asset_id.clone(),
                storefront: sf.to_owned(),
                token: req.token.clone(),
                mut_: req.mut_.clone(),
                language: lang.to_owned(),
                lossless: req.capabilities.lossless,
                hi_res: req.capabilities.lossless && req.capabilities.hi_res,
                atmos: req.capabilities.atmos,
                video: req.capabilities.video,
                mv_max_height: req.mv_max_height,
                // Our release must never delete a session playback is serving.
                private: true,
                ..Default::default()
            },
        ) {
            Ok(s) => s,
            Err(e) => {
                self.fail(id, &format!("open session: {e}"));
                return None;
            }
        };

        if req.capabilities.video {
            if !self.stream_video_audio(ctx, req, id, &sess.id, &tmp_path) {
                return None;
            }
        } else {
            // Stream straight to the temp file: buffering in memory held a whole track (~250 MB for hi-res ALAC) per
            // export.
            let f = match create_0644(Path::new(&tmp_path), true) {
                Ok(f) => f,
                Err(e) => {
                    pm.release(&sess.id);
                    self.fail(id, &format!("create temp {tmp_path}: {e}"));
                    return None;
                }
            };
            let mut pw = self.bw.writer(
                ctx,
                ProgressWriter {
                    w: f,
                    m: self.clone(),
                    id: id.to_owned(),
                },
            );
            let r = pm.stream(ctx, &sess.id, StreamKind::Audio, &mut pw);
            pm.release(&sess.id);
            drop(pw);
            if let Err(e) = r {
                let _ = fs::remove_file(&tmp_path);
                self.fail(id, &format!("stream: {e}"));
                return None;
            }
        }
        Some(tmp_path)
    }

    /// `streamVideoAudio`: streams the video and audio tracks to separate temp files, muxes them and leaves the result at
    /// `tmp_path`. False on failure (the job has already been failed).
    pub(crate) fn stream_video_audio(
        self: &Arc<Self>,
        ctx: &Context,
        req: &ExportRequest,
        id: &str,
        sess_id: &str,
        tmp_path: &str,
    ) -> bool {
        let pm = self.playback.clone().expect("checked by the caller");
        let (video_tmp, audio_tmp) = (format!("{tmp_path}.video"), format!("{tmp_path}.audio"));
        let vf = match File::create(&video_tmp) {
            Ok(f) => f,
            Err(e) => {
                pm.release(sess_id);
                self.fail(id, &format!("create video tmp: {e}"));
                return false;
            }
        };
        let mut vpw = self.bw.writer(
            ctx,
            ProgressWriter {
                w: vf,
                m: self.clone(),
                id: id.to_owned(),
            },
        );
        if let Err(e) = pm.stream(ctx, sess_id, StreamKind::Video, &mut vpw) {
            drop(vpw);
            let _ = fs::remove_file(&video_tmp);
            pm.release(sess_id);
            self.fail(id, &format!("stream video: {e}"));
            return false;
        }
        drop(vpw);

        let af = match File::create(&audio_tmp) {
            Ok(f) => f,
            Err(e) => {
                let _ = fs::remove_file(&video_tmp);
                pm.release(sess_id);
                self.fail(id, &format!("create audio tmp: {e}"));
                return false;
            }
        };
        let mut apw = self.bw.writer(ctx, af);
        if let Err(e) = pm.stream(ctx, sess_id, StreamKind::Audio, &mut apw) {
            drop(apw);
            let _ = fs::remove_file(&video_tmp);
            let _ = fs::remove_file(&audio_tmp);
            pm.release(sess_id);
            self.fail(id, &format!("stream audio: {e}"));
            return false;
        }
        drop(apw);
        pm.release(sess_id);

        let ff = or_default(&req.options.ffmpeg_path, "ffmpeg");
        let r = mux_video_audio(ctx, ff, &video_tmp, &audio_tmp, tmp_path);
        let _ = fs::remove_file(&video_tmp);
        let _ = fs::remove_file(&audio_tmp);
        if let Err(e) = r {
            let _ = fs::remove_file(tmp_path); // ffmpeg -y may have left a partial output
            self.fail(id, &format!("mux video+audio: {e} (ffmpeg required)"));
            return false;
        }
        true
    }

    // ── playback byte reuse ──

    /// `reuseCachedAudio`: tries to fill `tmp_path` from bytes playback already fetched, first the committed cache file,
    /// then the tail of an in-progress playback download. True only when `tmp_path` holds the complete track; on any
    /// failure the partial file is removed and the progress reset, so the fresh network stream never appends to a partial
    /// copy.
    pub(crate) fn reuse_cached_audio(
        self: &Arc<Self>,
        ctx: &Context,
        req: &ExportRequest,
        id: &str,
        tmp_path: &str,
    ) -> bool {
        let Some(cache) = &self.cache else { return false };
        let q = export_audio_qualifier(&req.capabilities);

        if let Some(path) = cache.path(&req.asset_id, &q) {
            let r = File::open(&path)
                .map_err(Error::from)
                .and_then(|f| self.copy_to_temp(ctx, id, tmp_path, Box::new(f)));
            match r {
                Ok(()) => {
                    self.set_source(id, SOURCE_CACHE);
                    return true;
                }
                Err(e) => eprintln!("[export] {id}: cache copy failed, falling back: {e}"),
            }
        }

        if let Some(r) = cache.tail_reader(&req.asset_id, &q) {
            self.set_source(id, SOURCE_PLAYBACK);
            match self.copy_to_temp(ctx, id, tmp_path, r) {
                Ok(()) => return true,
                Err(e) => eprintln!("[export] {id}: playback tail failed, falling back to network: {e}"),
            }
        }
        false
    }

    /// `copyToTemp`: copies `r` into a fresh `tmp_path`, counting progress. A playback tail read can block on its
    /// producer, so the copy runs on its own thread; on cancellation the caller stops waiting, and the thread ends at its
    /// next chunk. Any failure leaves no temp file behind. (A reader cannot be closed from outside here, as Go's is; a
    /// read already blocked ends when the producer commits or fails.)
    pub(crate) fn copy_to_temp(
        self: &Arc<Self>,
        ctx: &Context,
        id: &str,
        tmp_path: &str,
        mut r: Box<dyn Read + Send>,
    ) -> Result<()> {
        let f = create_0644(Path::new(tmp_path), true)?;
        self.reset_progress(id);
        let (tx, rx) = channel::<io::Result<()>>();
        let (m, tctx, tid, tpath) = (self.clone(), ctx.clone(), id.to_owned(), tmp_path.to_owned());
        std::thread::spawn(move || {
            let mut pw = ProgressWriter { w: f, m, id: tid };
            let mut buf = vec![0u8; 64 << 10];
            let res = loop {
                if let Some(e) = tctx.err() {
                    break Err(io::Error::other(e.to_string()));
                }
                match r.read(&mut buf) {
                    Ok(0) => break Ok(()),
                    Ok(n) => {
                        if let Err(e) = io::Write::write_all(&mut pw, &buf[..n]) {
                            break Err(e);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => break Err(e),
                }
            };
            // This thread owns the file: close it first, since Windows cannot delete a file that is still open.
            drop(pw);
            if res.is_err() || tctx.err().is_some() {
                let _ = fs::remove_file(&tpath);
            }
            let _ = tx.send(res);
        });
        let res = loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(r) => break r.map_err(Error::from),
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(e) = ctx.err() {
                        // Give the thread a moment to close the file, so it can be removed on Windows.
                        let _ = rx.recv_timeout(Duration::from_secs(1));
                        break Err(anyhow!("{e}"));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break Err(anyhow!("copy thread ended")),
            }
        };
        if res.is_err() {
            let _ = fs::remove_file(tmp_path);
            self.reset_progress(id);
        }
        res
    }

    // ── post-processing ──

    /// `runPostProcess`.
    pub(crate) fn run_post_process(
        self: &Arc<Self>,
        ctx: &Context,
        req: &ExportRequest,
        id: &str,
        meta: &TrackMeta,
        tmp_path: &str,
        final_path: &str,
    ) {
        let r = catch_unwind(AssertUnwindSafe(|| {
            self.post_process(ctx, req, id, meta, tmp_path, final_path)
        }));
        if let Err(p) = r {
            self.fail(id, &format!("post-process panic: {}", panic_text(p.as_ref())));
        }
    }

    fn post_process(
        self: &Arc<Self>,
        ctx: &Context,
        req: &ExportRequest,
        id: &str,
        meta: &TrackMeta,
        tmp_path: &str,
        final_path: &str,
    ) {
        let sf = or_default(&req.storefront, "us");
        let lang = or_default(&req.language, "en-US");
        let opts = &req.options;
        let (mut tmp_path, mut final_path) = (tmp_path.to_owned(), final_path.to_owned());
        self.advance(id, Phase::Tagging, 80);

        // ── lyrics, if requested ──
        let mut lrc = String::new();
        if (opts.embed_lyrics || opts.save_lrc_sidecar) && meta.has_lyrics && uploaded_id(&req.asset_id).is_none() {
            lrc = if req.capabilities.video {
                self.fetch_mv_lyrics(ctx, sf, &req.asset_id, lang, &req.token, &req.mut_, &tmp_path, opts)
            } else {
                self.api
                    .lyrics(
                        ctx,
                        sf,
                        &req.asset_id,
                        &opts.lrc_type,
                        lang,
                        &opts.lrc_format,
                        &req.token,
                        &req.mut_,
                    )
                    .unwrap_or_default()
            };
        }

        // ── tag: metadata, artwork, lyrics ──
        if !req.capabilities.video {
            let tag_opts = TagOptions {
                ctx: Some(ctx.clone()),
                embed_artwork: opts.embed_artwork,
                artwork_size: opts.artwork_size,
                lyrics: lrc.clone(),
            };
            if let Err(e) = tag_file_with(self.artwork.as_ref(), &tmp_path, meta, &tag_opts) {
                eprintln!("export {}: tag warning: {e}", req.asset_id);
            }
        }

        // ── format conversion (optional) ──
        if opts.convert_to_flac && req.capabilities.lossless && !req.capabilities.video {
            (tmp_path, final_path) = self.convert_flac(ctx, req, meta, &tmp_path, &final_path);
        }

        // ── move the temp file into place ──
        if let Some(e) = ctx.err() {
            // Cancelled during post-processing: leave nothing behind.
            let _ = fs::remove_file(&tmp_path);
            self.fail(id, &e.to_string());
            return;
        }
        self.advance(id, Phase::Moving, 96);
        // The folder was checked when the job was accepted, which may be long ago: a symlink put in its place since must
        // not carry the file outside the allowed folders.
        if let Err(e) = self.check_output_dir(&dir_of(&final_path)) {
            let _ = fs::remove_file(&tmp_path);
            self.fail(id, &e.to_string());
            return;
        }
        // The existence check ran long ago and another job may have produced the same file since, so the policy is
        // enforced atomically here.
        match move_no_clobber(Path::new(&tmp_path), &final_path, &opts.overwrite_policy) {
            Ok(dest) => {
                // The sidecar goes beside the file where it landed (not where it was meant to go: a rename policy moves it),
                // after the move, and never over something else.
                if opts.save_lrc_sidecar && !lrc.is_empty() {
                    write_lyrics_sidecar(&dest, &opts.lrc_format, &lrc, &opts.overwrite_policy);
                }
                self.set_output(id, &dest);
                self.advance(id, Phase::Done, 100);
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                self.fail(id, &format!("move to {final_path}: {e}"));
            }
        }
    }

    /// `fetchMVLyrics`: TTML lyrics for a music video, embedded as a subtitle track when possible, and the sidecar text in
    /// the requested format.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fetch_mv_lyrics(
        &self,
        ctx: &Context,
        sf: &str,
        asset_id: &str,
        lang: &str,
        token: &str,
        mut_token: &str,
        tmp_path: &str,
        opts: &ExportOptions,
    ) -> String {
        let ttml = match self
            .api
            .lyrics(ctx, sf, asset_id, &opts.lrc_type, lang, "ttml", token, mut_token)
        {
            Ok(t) if !t.is_empty() => t,
            _ => return String::new(),
        };
        let srt = bad_apple_lyrics::ttml_to_srt(&ttml).unwrap_or_default();
        if !srt.is_empty() {
            let srt_tmp = format!("{tmp_path}.srt");
            if fs::write(&srt_tmp, srt.as_bytes()).is_ok() {
                let ff = or_default(&opts.ffmpeg_path, "ffmpeg");
                if let Err(e) = add_subtitle_track(ctx, ff, tmp_path, &srt_tmp) {
                    eprintln!("export {asset_id}: subtitle embed warning: {e}");
                }
                let _ = fs::remove_file(&srt_tmp);
            }
        }
        match opts.lrc_format.as_str() {
            "ttml" => ttml,
            "srt" => srt,
            "vtt" => bad_apple_lyrics::ttml_to_vtt(&ttml).unwrap_or_default(),
            _ => bad_apple_lyrics::ttml_to_lrc(&ttml).unwrap_or_default(),
        }
    }

    /// `convertFLAC`: converts the ALAC fMP4 at `tmp_path` to FLAC and returns the updated temp and final paths. VLC
    /// decodes and FFmpeg tags when VLC is there; otherwise FFmpeg does both.
    pub(crate) fn convert_flac(
        &self,
        ctx: &Context,
        req: &ExportRequest,
        meta: &TrackMeta,
        tmp_path: &str,
        final_path: &str,
    ) -> (String, String) {
        let (mut tmp_path, mut final_path) = (tmp_path.to_owned(), final_path.to_owned());
        let flac_tmp = format!("{tmp_path}.flac");
        let ff = or_default(&req.options.ffmpeg_path, "ffmpeg");
        let asset = &req.asset_id;
        let rm = |p: &str| {
            let _ = fs::remove_file(p);
        };
        let mut converted = false;
        let env_path = std::env::var_os("PATH");
        let search = self.vlc_search_path.as_deref().or(env_path.as_deref());
        if let Some(vlc) = find_vlc_in(&req.options.vlc_path, search) {
            let raw = format!("{flac_tmp}.raw.flac");
            match run_vlc_to_flac(ctx, &vlc, &tmp_path, &raw) {
                Err(e) => {
                    eprintln!("export {asset}: vlc transcode failed: {e} — trying ffmpeg");
                    rm(&raw);
                }
                Ok(()) => {
                    let art = self.download_artwork_to_temp(ctx, req, meta, &raw);
                    match tag_flac(ctx, ff, &raw, &art, &flac_tmp, meta) {
                        Err(e) => {
                            eprintln!("export {asset}: flac tag failed: {e} — retrying without art");
                            rm(&flac_tmp);
                            match tag_flac(ctx, ff, &raw, "", &flac_tmp, meta) {
                                Err(e2) => {
                                    eprintln!("export {asset}: flac tag failed (no art): {e2} — keeping raw");
                                    if fs::rename(&raw, &flac_tmp).is_err() {
                                        rm(&raw);
                                    }
                                }
                                Ok(()) => rm(&raw),
                            }
                        }
                        Ok(()) => rm(&raw),
                    }
                    if !art.is_empty() {
                        rm(&art);
                    }
                    if !req.options.keep_original {
                        rm(&tmp_path);
                    }
                    tmp_path = flac_tmp.clone();
                    converted = true;
                }
            }
        }
        if !converted {
            match run_ffmpeg(ctx, ff, &tmp_path, "", &flac_tmp, meta) {
                Err(e) => {
                    eprintln!("export {asset}: flac conversion failed: {e} — keeping .m4a");
                    rm(&flac_tmp); // ffmpeg -y may have left a partial file
                    final_path = format!("{}.m4a", final_path.strip_suffix(".flac").unwrap_or(&final_path));
                }
                Ok(()) => {
                    if !req.options.keep_original {
                        rm(&tmp_path);
                    }
                    tmp_path = flac_tmp;
                }
            }
        }
        (tmp_path, final_path)
    }

    /// `downloadArtworkToTemp`: the artwork in a temp file next to `raw_flac`; empty when skipped or failed.
    pub(crate) fn download_artwork_to_temp(
        &self,
        ctx: &Context,
        req: &ExportRequest,
        meta: &TrackMeta,
        raw_flac: &str,
    ) -> String {
        if !req.options.embed_artwork || meta.artwork_url.is_empty() {
            return String::new();
        }
        let art_tmp = format!("{raw_flac}.art.jpg");
        let Ok((bytes, _)) =
            download_artwork_bytes(self.artwork.as_ref(), ctx, &meta.artwork_url, req.options.artwork_size)
        else {
            return String::new();
        };
        if fs::write(&art_tmp, bytes).is_err() {
            return String::new();
        }
        art_tmp
    }
}

/// Stops the bandwidth controller when the network download ends, however it ends.
struct StopBw(Arc<Manager>);

impl Drop for StopBw {
    fn drop(&mut self) {
        self.0.bw.stop();
    }
}

/// `exportAudioQualifier`: the disk-cache qualifier playback would use for this request. Playback keys its cache by the
/// session's codec, which the provider derives from the request flags and the track's traits (a lossless request for a
/// track without lossless audio yields AAC). The request-only mapping here can miss a reusable entry, but never match wrong
/// content: an "alac" or "atmos" entry exists only for tracks that carry that trait, so a miss falls back to the network.
pub(crate) fn export_audio_qualifier(c: &ExportCapabilities) -> String {
    if c.atmos {
        "atmos".into()
    } else if c.lossless && c.hi_res {
        // The Hi-Res tier caches apart from the capped one: a capped request must never be served a hi-res file, nor a
        // hi-res request a capped one.
        "alac-hires".into()
    } else if c.lossless {
        "alac".into()
    } else {
        "aac".into()
    }
}

/// The number of an uploaded video's id (`u` and digits), the form the native client gives it.
fn uploaded_id(asset_id: &str) -> Option<&str> {
    let n = asset_id.strip_prefix('u')?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(n)
}
