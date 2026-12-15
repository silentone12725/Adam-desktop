//! `POST /api/v1/audio/local`: plays a regular ALAC `.m4a` file from disk through the direct-output player.
//! Rust engine only: the Go engine never gets this backend.
//!
//! The request comes from a web page, so the path is confined: the user's music folder (the local library), or a file or
//! folder the user chose in the app's native dialog, which the Electron main process writes, one absolute path per line, to the
//! file named by `ADAM_LOCAL_PICKED` (the page cannot write it, so it cannot widen the list). Paths are resolved (symlinks,
//! `..`) before they are compared. Only the direct player plays these: with it off or unsupported the route answers 409, and
//! libvlc is never involved. Pause, resume, seek, time, volume and stop are the existing `vlc/*` routes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::json;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

static NEXT: AtomicU64 = AtomicU64::new(1);

pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let g = e.clone();
    mux.handle("POST /api/v1/audio/local", Arc::new(move |r| load(&g, &r)));
}

/// The user's music folder: `XDG_MUSIC_DIR`, else `Music` in the home folder.
pub fn music_dir(get: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(d) = get("XDG_MUSIC_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let home = get(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Music"))
}

/// The files and folders the user picked (`ADAM_LOCAL_PICKED`): absolute paths only.
pub fn picked(file: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let Some(f) = file.filter(|f| !f.is_empty()) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(f) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && Path::new(l).is_absolute())
        .map(PathBuf::from)
        .collect()
}

/// The resolved regular file for `requested` when it lies under one of `roots` (a folder: anywhere inside; a file: itself).
/// The error is the status and message to answer with.
pub fn resolve(requested: &str, roots: &[PathBuf]) -> Result<PathBuf, (u16, &'static str)> {
    if requested.is_empty() {
        return Err((400, "path required"));
    }
    let p = Path::new(requested);
    if !p.is_absolute() {
        return Err((400, "path must be absolute"));
    }
    let real = std::fs::canonicalize(p).map_err(|_| (404, "file not found"))?;
    let inside = roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .any(|r| real.starts_with(&r));
    if !inside {
        return Err((403, "path is outside the music folder and the files you picked"));
    }
    if !real.is_file() {
        return Err((400, "not a file"));
    }
    Ok(real)
}

fn load(e: &Arc<Engine>, r: &Request) -> Response {
    let get = |k: &str| std::env::var_os(k);
    let mut roots: Vec<PathBuf> = music_dir(&get).into_iter().collect();
    roots.extend(picked(get("ADAM_LOCAL_PICKED")));
    load_in(e, r, &roots)
}

fn load_in(e: &Arc<Engine>, r: &Request, roots: &[PathBuf]) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        path: String,
        #[serde(rename = "startMs")]
        start_ms: i64,
    }
    if r.body.len() > 8 << 10 {
        return Response::error(400, "invalid JSON: http: request body too large");
    }
    let req: Req = match crate::jsonin::from_slice(&r.body) {
        Ok(v) => v,
        Err(err) => return Response::error(400, &format!("invalid JSON: {err}")),
    };
    if req.start_ms < 0 {
        return Response::error(400, "startMs must not be negative");
    }
    if !e.direct.supported() || !e.direct.enabled() {
        return Response::error(409, "direct audio output is off; local files play only through it");
    }
    let path = match resolve(&req.path, roots) {
        Ok(p) => p,
        Err((code, msg)) => return Response::error(code, msg),
    };
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(_) => return Response::error(404, "file not found"),
    };
    let (track, length_ms) = match e.direct.prepare_file(file) {
        Ok(v) => v,
        Err((msg, true)) => return Response::error(415, &msg),
        Err((msg, false)) => return Response::error(500, &msg),
    };
    if length_ms > 0 && req.start_ms > length_ms {
        return Response::error(400, "startMs outside track duration");
    }
    let session_id = format!("local-{}", NEXT.fetch_add(1, Ordering::SeqCst));
    let load_seq = e.vlc_loads.begin();
    enum Skip {
        Abandoned,
        Failed(String),
    }
    let mut track = Some(track);
    let applied = e.vlc_loads.run_if_current(load_seq, || {
        if r.ctx.err().is_some() {
            return Err(Skip::Abandoned);
        }
        // One player at a time: libvlc lets go before the device is opened for the direct one.
        if let Some(v) = &e.vlc {
            e.vlc_gate.clear();
            v.stop();
        }
        let t = track.take().expect("applied once");
        e.direct
            .begin(&session_id, t, req.start_ms, length_ms)
            .map_err(Skip::Failed)
    });
    match applied {
        None => Response::error(409, "superseded by a newer load"),
        Some(Err(Skip::Abandoned)) => Response::new(200),
        Some(Err(Skip::Failed(reason))) => {
            Response::error(503, &format!("the audio device could not play it: {reason}"))
        }
        Some(Ok(())) => Response::json(200, &json!({"sessionId": session_id, "lengthMs": length_ms})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let music = d.path().join("Music");
        let other = d.path().join("Other");
        std::fs::create_dir_all(music.join("a")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(music.join("a/x.m4a"), b"x").unwrap();
        std::fs::write(other.join("y.m4a"), b"y").unwrap();
        std::fs::write(other.join("z.m4a"), b"z").unwrap();
        (d, music, other)
    }

    struct Fake(adam_sink::FakeSink);

    impl crate::direct::SinkFactory for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn devices(&self) -> Vec<(String, String)> {
            Vec::new()
        }

        fn make(&self, _: bool, _: Option<&str>) -> Result<Box<dyn adam_sink::AudioOutputSink>, String> {
            Ok(Box::new(self.0.clone()))
        }
    }

    fn engine(sink: &adam_sink::FakeSink, on: bool) -> Arc<Engine> {
        let mut e = Engine::bare(20025);
        let d = crate::direct::Direct::new(Some(Arc::new(Fake(sink.clone()))));
        d.set_enabled(on);
        e.direct = Arc::new(d);
        Arc::new(e)
    }

    fn post(e: &Arc<Engine>, roots: &[PathBuf], body: String) -> (u16, serde_json::Value) {
        let mut r = crate::app::test_request("POST", "/api/v1/audio/local", "127.0.0.1:20025");
        r.body = body.into_bytes();
        let resp = load_in(e, &r, roots);
        (
            resp.status,
            serde_json::from_slice(resp.bytes()).unwrap_or(serde_json::Value::Null),
        )
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../alac/testdata")
            .join(name)
    }

    #[test]
    fn a_regular_m4a_file_plays_through_the_direct_player() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("song.m4a");
        std::fs::copy(fixture("s16_44100_stereo.m4a"), &f).unwrap();
        let sink = adam_sink::FakeSink::new();
        let e = engine(&sink, true);
        let (s, v) = post(
            &e,
            &[d.path().to_path_buf()],
            format!(r#"{{"path":{:?}}}"#, f.to_str().unwrap()),
        );
        assert_eq!(s, 200, "{v}");
        let id = v["sessionId"].as_str().unwrap().to_owned();
        assert!(id.starts_with("local-"));
        assert!(v["lengthMs"].as_i64().unwrap() > 0);
        assert!(e.direct.owns(&id));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !e.direct.time().is_some_and(|t| t["eof"] == serde_json::json!(true)) {
            assert!(std::time::Instant::now() < end, "never reached the end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(sink.heard_frames() > 0);
    }

    #[test]
    fn the_route_refuses_what_it_should() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("song.m4a");
        std::fs::copy(fixture("s16_44100_stereo.m4a"), &f).unwrap();
        let text = d.path().join("notes.m4a");
        std::fs::write(&text, b"this is not audio at all").unwrap();
        let sink = adam_sink::FakeSink::new();
        let body = |p: &Path| format!(r#"{{"path":{:?}}}"#, p.to_str().unwrap());
        let roots = [d.path().to_path_buf()];
        // The switch is off: 409, nothing played.
        assert_eq!(post(&engine(&sink, false), &roots, body(&f)).0, 409);
        let e = engine(&sink, true);
        // Outside the roots.
        assert_eq!(post(&e, &[], body(&f)).0, 403);
        // Not ALAC.
        assert_eq!(post(&e, &roots, body(&text)).0, 415);
        // Bad bodies.
        assert_eq!(post(&e, &roots, "{".into()).0, 400);
        assert_eq!(post(&e, &roots, r#"{"path":"x","startMs":-1}"#.into()).0, 400);
        assert_eq!(
            post(
                &e,
                &roots,
                format!(r#"{{"path":{:?},"startMs":99999999}}"#, f.to_str().unwrap())
            )
            .0,
            400
        );
        assert!(!e.direct.is_active());
    }

    #[test]
    fn a_file_in_the_music_folder_resolves() {
        let (_d, music, _) = tree();
        let got = resolve(music.join("a/x.m4a").to_str().unwrap(), std::slice::from_ref(&music)).unwrap();
        assert!(got.ends_with("a/x.m4a"));
    }

    #[test]
    fn a_file_outside_every_root_is_refused() {
        let (_d, music, other) = tree();
        let e = resolve(other.join("y.m4a").to_str().unwrap(), &[music]).unwrap_err();
        assert_eq!(e.0, 403);
    }

    #[test]
    fn dot_dot_is_resolved_before_the_comparison() {
        let (_d, music, _) = tree();
        let sneaky = format!("{}/a/../../Other/y.m4a", music.display());
        assert_eq!(resolve(&sneaky, std::slice::from_ref(&music)).unwrap_err().0, 403);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_resolved_before_the_comparison() {
        let (_d, music, other) = tree();
        std::os::unix::fs::symlink(other.join("y.m4a"), music.join("link.m4a")).unwrap();
        let e = resolve(music.join("link.m4a").to_str().unwrap(), &[music]).unwrap_err();
        assert_eq!(e.0, 403, "a link out of the folder is not inside it");
    }

    #[test]
    fn a_picked_file_allows_only_itself_and_a_picked_folder_everything_in_it() {
        let (_d, music, other) = tree();
        let one = other.join("y.m4a");
        assert!(resolve(one.to_str().unwrap(), &[music.clone(), one.clone()]).is_ok());
        assert_eq!(
            resolve(other.join("z.m4a").to_str().unwrap(), &[music.clone(), one])
                .unwrap_err()
                .0,
            403
        );
        assert!(resolve(other.join("z.m4a").to_str().unwrap(), &[music, other]).is_ok());
    }

    #[test]
    fn bad_paths_are_told_apart() {
        let (_d, music, _) = tree();
        assert_eq!(resolve("", &[]).unwrap_err().0, 400);
        assert_eq!(resolve("rel/x.m4a", std::slice::from_ref(&music)).unwrap_err().0, 400);
        assert_eq!(
            resolve(music.join("none.m4a").to_str().unwrap(), std::slice::from_ref(&music))
                .unwrap_err()
                .0,
            404
        );
        assert_eq!(resolve(music.join("a").to_str().unwrap(), &[music]).unwrap_err().0, 400);
    }

    #[test]
    fn the_music_folder_comes_from_the_environment() {
        let env = |k: &str| match k {
            "XDG_MUSIC_DIR" => Some("/m".into()),
            "HOME" | "USERPROFILE" => Some("/h".into()),
            _ => None,
        };
        assert_eq!(music_dir(&env), Some(PathBuf::from("/m")));
        let no_xdg = |k: &str| if k == "XDG_MUSIC_DIR" { None } else { env(k) };
        assert_eq!(music_dir(&no_xdg), Some(PathBuf::from("/h").join("Music")));
    }

    #[test]
    fn picked_reads_absolute_lines_only() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("picked.txt");
        let a = d.path().join("a/b");
        let b = d.path().join("d");
        std::fs::write(&f, format!("{}\n\nrel/c\n  {}  \n", a.display(), b.display())).unwrap();
        assert_eq!(picked(Some(f.into())), vec![a, b]);
        assert!(picked(None).is_empty());
    }
}
