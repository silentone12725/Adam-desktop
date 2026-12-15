//! `ffmpeg_probe_test.go` and the tool, artwork and tagger parts of `coverage_test.go`.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use adam_core::context::Context;

use crate::ffmpeg::*;
use crate::tagger::*;

const SAMPLE_ENCODERS: &str = "Encoders:
 V..... = Video
 A..... = Audio
 S..... = Subtitle
 .F.... = Frame-level multithreading
 ------
 A....D aac                  AAC (Advanced Audio Coding)
 A....D flac                 FLAC (Free Lossless Audio Codec)
 A....D pcm_s16le            PCM signed 16-bit little-endian
";

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn bg() -> Context {
    Context::background()
}

#[test]
fn ffmpeg_version_is_read_from_the_first_line() {
    for (i, w) in [
        (
            "ffmpeg version 9.0.2 Copyright (c) 2000-2026 the FFmpeg developers\nbuilt with gcc",
            "9.0.2",
        ),
        (
            "ffmpeg version n7.1-4-gabc123 Copyright (c) 2000-2025",
            "n7.1-4-gabc123",
        ),
        ("not ffmpeg at all", ""),
        ("", ""),
    ] {
        assert_eq!(ffmpeg_version(i), w, "ffmpegVersion({i:?})");
    }
}

#[test]
fn ffmpeg_encoders_are_read_after_the_separator() {
    let got = ffmpeg_encoders(SAMPLE_ENCODERS);
    assert!(got["aac"] && got["flac"] && !got["libx264"], "minimal build: {got:?}");
    let got = ffmpeg_encoders(&format!(
        "{SAMPLE_ENCODERS} V....D libx264              libx264 H.264 / AVC\n"
    ));
    assert!(got["libx264"], "libx264 line not recognised: {got:?}");
    let got = ffmpeg_encoders(" A..... = Audio\n V..... = Video\n");
    assert!(
        !got["aac"] && !got["flac"] && !got["libx264"],
        "no listing should find no encoders: {got:?}"
    );
}

/// Writes an executable test script. A script that was just written can fail to start with ETXTBSY ("Text file
/// busy") when another test thread forks while the write handle is open: the child holds a copy of it until it execs.
/// So the script answers a warm-up run (`ADAM_WARMUP`) without doing anything, and this waits until it starts.
#[cfg(unix)]
pub(crate) fn install_script(p: &Path, text: impl AsRef<str>) -> std::io::Result<()> {
    let text = text.as_ref();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    fs::write(p, format!("{first}\n[ -n \"$ADAM_WARMUP\" ] && exit 0\n{rest}"))?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o755))?;
    for _ in 0..200 {
        match std::process::Command::new(p).env("ADAM_WARMUP", "1").output() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => break,
        }
    }
    Ok(())
}

/// A script called `name` in a new directory. It logs its arguments, exits 1 when `fail`, and otherwise copies the first
/// `-i` input to the last argument (`fakeTool`; the log path and the failure are baked in, not read from the environment,
/// so tests can run side by side).
#[cfg(unix)]
pub(crate) fn fake_tool(dir: &Path, name: &str, fail: bool) -> (String, PathBuf) {
    let log = dir.join(format!("{name}.calls.log"));
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{}src=\"\"; prev=\"\"\nfor a; do\n  if [ \"$prev\" = \"-i\" ] && [ -z \"$src\" ]; then src=\"$a\"; fi\n  prev=\"$a\"; last=\"$a\"\ndone\nif [ -n \"$src\" ]; then /bin/cp \"$src\" \"$last\"; fi\n",
        log.display(),
        if fail { "exit 1\n" } else { "" }
    );
    let p = dir.join(name);
    install_script(&p, script).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    (s(&p), log)
}

#[cfg(unix)]
pub(crate) fn read_log(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_default()
}

pub(crate) fn write_file(p: &Path, content: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

#[cfg(unix)]
#[test]
fn a_probe_runs_the_binary() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("ffmpeg");
    install_script(
        &p,
        format!(
            "#!/bin/sh\ncase \"$2\" in\n-version) echo \"ffmpeg version 9.0.2 Copyright (c) 2000-2026 the FFmpeg developers\" ;;\n-encoders) cat <<'EOF'\n{SAMPLE_ENCODERS}EOF\n;;\nesac\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    let info = probe_ffmpeg(&bg(), &s(&p));
    assert!(
        info.available && info.version == "9.0.2" && info.error.is_empty(),
        "working binary: {info:?}"
    );
    let enc = info.encoders.unwrap();
    assert!(enc["aac"] && enc["flac"] && !enc["libx264"], "encoders: {enc:?}");
}

#[cfg(unix)]
#[test]
fn a_probe_reports_a_broken_binary() {
    let script = |d: &Path, body: &str| {
        let p = d.join("ffmpeg");
        install_script(&p, format!("#!/bin/sh\n{body}")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        s(&p)
    };
    let d = tempfile::tempdir().unwrap();
    let info = probe_ffmpeg(
        &bg(),
        &script(d.path(), "echo 'error while loading shared libraries' >&2\nexit 127\n"),
    );
    assert!(!info.available && info.error.contains("would not run"), "{info:?}");
    assert!(info.error.contains("exit status 127"), "{info:?}");
    let d = tempfile::tempdir().unwrap();
    let info = probe_ffmpeg(&bg(), &script(d.path(), "echo 'some other tool'\n"));
    assert!(
        !info.available && info.error.contains("did not identify itself"),
        "{info:?}"
    );
}

// Unix paths: on Windows these are not absolute.
#[cfg(unix)]
#[test]
fn a_probe_refuses_what_exports_refuse() {
    assert_eq!(probe_ffmpeg(&bg(), "/nonexistent/dir/ffmpeg").error, "not found");
    for p in [
        "/bin/ls",
        "/usr/bin/../bin/ffmpeg",
        "bin/ffmpeg",
        "/nonexistent/dir/ffmpeg",
    ] {
        let info = probe_ffmpeg(&bg(), p);
        assert!(!info.available && !info.error.is_empty(), "{p:?}: {info:?}");
    }
}

#[test]
fn the_probe_serialises_as_go_does() {
    let info = FFmpegInfo {
        error: "not found".into(),
        ..Default::default()
    };
    assert_eq!(
        serde_json::to_string(&info).unwrap(),
        r#"{"available":false,"error":"not found"}"#
    );
    let info = FFmpegInfo {
        available: true,
        path: "/x/ffmpeg".into(),
        version: "9".into(),
        encoders: Some(ffmpeg_encoders(SAMPLE_ENCODERS)),
        ..Default::default()
    };
    assert_eq!(
        serde_json::to_string(&info).unwrap(),
        r#"{"available":true,"path":"/x/ffmpeg","version":"9","encoders":{"aac":true,"flac":true,"libx264":false}}"#
    );
}

#[test]
fn sanitize_meta_replaces_line_breaks_and_nul() {
    assert_eq!(sanitize_meta("a\nb\r\nc\0d"), "a b  c d");
    assert_eq!(sanitize_meta("plain ünïcode"), "plain ünïcode");
}

#[cfg(unix)]
#[test]
fn look_ffmpeg_and_find_vlc() {
    let d = tempfile::tempdir().unwrap();
    let e = look_ffmpeg(&s(&d.path().join("no-such-ffmpeg"))).unwrap_err();
    assert!(e.downcast_ref::<FFmpegUnavailable>().is_some(), "{e}");
    let (ff, _) = fake_tool(d.path(), "ffmpeg", false);
    look_ffmpeg(&ff).unwrap();

    let empty = tempfile::tempdir().unwrap();
    assert!(
        find_vlc_in("", Some(empty.path().as_os_str())).is_none(),
        "nothing on PATH"
    );
    let vdir = tempfile::tempdir().unwrap();
    let (vlc, _) = fake_tool(vdir.path(), "vlc", false);
    assert_eq!(
        find_vlc_in(&vlc, Some(empty.path().as_os_str())).as_deref(),
        Some(vlc.as_str()),
        "an explicit path wins"
    );
    assert_eq!(
        find_vlc_in("", Some(vdir.path().as_os_str())).as_deref(),
        Some("vlc"),
        "falls back to vlc on PATH"
    );
    fake_tool(vdir.path(), "cvlc", false);
    assert_eq!(
        find_vlc_in("", Some(vdir.path().as_os_str())).as_deref(),
        Some("cvlc"),
        "the headless cvlc is preferred"
    );
}

#[cfg(unix)]
#[test]
fn run_ffmpeg_builds_the_command_and_reports_failure() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let (ff, log) = fake_tool(dir, "ffmpeg", false);
    let (src, dst, art) = (dir.join("in.m4a"), dir.join("out.flac"), dir.join("art.jpg"));
    write_file(&src, "audio");
    write_file(&art, "jpg");
    let meta = TrackMeta {
        title: "T\nX".into(),
        artist_name: "A".into(),
        album_artist: "AA".into(),
        album_name: "Al".into(),
        track_number: 2,
        track_total: 9,
        disc_number: 1,
        disc_total: 2,
        release_date: "2024-01-02".into(),
        genre: "Pop".into(),
        composer: "C".into(),
        copyright: "(c)".into(),
        record_label: "L".into(),
        isrc: "ISRC1".into(),
        upc: "UPC1".into(),
        ..Default::default()
    };
    run_ffmpeg(&bg(), &ff, &s(&src), &s(&art), &s(&dst), &meta).unwrap();
    assert_eq!(
        fs::read_to_string(&dst).unwrap(),
        "audio",
        "the fake copies the input to the output"
    );
    let l = read_log(&log);
    for want in [
        "-map 1:v",
        "title=T X",
        "artist=A",
        "track=2/9",
        "disc=1/2",
        "date=2024-01-02",
        "publisher=L",
        "isrc=ISRC1",
        "barcode=UPC1",
        &format!("-y {}", s(&dst)),
    ] {
        assert!(l.contains(want), "command line lacks {want:?}:\n{l}");
    }
    fs::remove_file(&log).unwrap();
    run_ffmpeg(&bg(), &ff, &s(&src), "", &s(&dst), &TrackMeta::default()).unwrap();
    let l = read_log(&log);
    assert!(
        l.contains("0:v?") && !l.contains("-metadata"),
        "without art the source cover is copied optionally and empty meta adds no tags:\n{l}"
    );

    let fd = tempfile::tempdir().unwrap();
    let (bad, _) = fake_tool(fd.path(), "ffmpeg", true);
    let e = run_ffmpeg(&bg(), &bad, &s(&src), "", &s(&dst), &TrackMeta::default()).unwrap_err();
    assert_eq!(e.to_string(), "ffmpeg exited: exit status 1");
    let e = run_ffmpeg(
        &bg(),
        &s(&dir.join("absent")),
        &s(&src),
        "",
        &s(&dst),
        &TrackMeta::default(),
    )
    .unwrap_err();
    assert!(
        e.downcast_ref::<FFmpegUnavailable>().is_some(),
        "a missing binary = {e}"
    );
}

#[cfg(unix)]
#[test]
fn tag_flac_mux_and_subtitle_commands() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let (ff, log) = fake_tool(dir, "ffmpeg", false);
    let (raw, out) = (dir.join("raw.flac"), dir.join("out.flac"));
    write_file(&raw, "flacdata");
    let meta = TrackMeta {
        title: "Song".into(),
        track_number: 1,
        ..Default::default()
    };
    tag_flac(&bg(), &ff, &s(&raw), "", &s(&out), &meta).unwrap();
    assert!(read_log(&log).contains("-compression_level 8") && fs::read_to_string(&out).unwrap() == "flacdata");
    let art = dir.join("a.jpg");
    write_file(&art, "j");
    fs::remove_file(&log).unwrap();
    tag_flac(&bg(), &ff, &s(&raw), &s(&art), &s(&out), &TrackMeta::default()).unwrap();
    assert!(read_log(&log).contains("attached_pic"));

    let (video, audio, mp4) = (dir.join("v.mp4"), dir.join("a.m4a"), dir.join("mv.mp4"));
    write_file(&video, "video");
    write_file(&audio, "audio");
    mux_video_audio(&bg(), &ff, &s(&video), &s(&audio), &s(&mp4)).unwrap();
    assert_eq!(fs::read_to_string(&mp4).unwrap(), "video");
    let srt = dir.join("s.srt");
    write_file(&srt, "1\n");
    add_subtitle_track(&bg(), &ff, &s(&mp4), &s(&srt)).unwrap();
    assert!(
        !Path::new(&format!("{}.sub.mp4", s(&mp4))).exists(),
        "the intermediate subtitle file must be renamed away"
    );

    let fd = tempfile::tempdir().unwrap();
    let (bad, _) = fake_tool(fd.path(), "ffmpeg", true);
    write_file(&mp4, "keep");
    assert!(add_subtitle_track(&bg(), &bad, &s(&mp4), &s(&srt)).is_err());
    assert_eq!(fs::read_to_string(&mp4).unwrap(), "keep");
    assert!(
        !Path::new(&format!("{}.sub.mp4", s(&mp4))).exists(),
        "a failed subtitle pass must clean up"
    );
    assert!(mux_video_audio(&bg(), &bad, &s(&video), &s(&audio), &s(&mp4)).is_err());
    assert!(tag_flac(&bg(), &bad, &s(&raw), "", &s(&out), &TrackMeta::default()).is_err());
}

#[cfg(unix)]
#[test]
fn run_vlc_to_flac_escapes_the_destination() {
    let d = tempfile::tempdir().unwrap();
    let (vlc, log) = fake_tool(d.path(), "vlc", false);
    let dst = s(&d.path().join("a,b{1}.flac"));
    run_vlc_to_flac(&bg(), &vlc, "/src.m4a", &dst).unwrap();
    let l = read_log(&log);
    assert!(l.contains(r"a\,b\{1\}.flac"), "sout must escape , {{ }}:\n{l}");
    for want in ["--no-video", "--play-and-exit", "acodec=flac"] {
        assert!(l.contains(want), "missing {want:?}");
    }
    // The other characters sout treats specially, and the escape itself first.
    fs::remove_file(&log).unwrap();
    run_vlc_to_flac(&bg(), &vlc, "/src.m4a", r#"/a\b:c#d"e'f.flac"#).unwrap();
    assert!(
        read_log(&log).contains(r#"dst=/a\\b\:c\#d\"e\'f.flac"#),
        "{}",
        read_log(&log)
    );
    let fd = tempfile::tempdir().unwrap();
    let (bad, _) = fake_tool(fd.path(), "vlc", true);
    assert!(
        run_vlc_to_flac(&bg(), &bad, "/src.m4a", &dst).is_err(),
        "a failing vlc must be reported"
    );
}

// ── artwork ──

/// A local server that answers every request with one fixed response and counts them.
pub(crate) fn art_server(status: u16, ctype: &str, body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let (h, ctype) = (hits.clone(), ctype.to_owned());
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let (body, ctype) = (body.clone(), ctype.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&body);
            });
        }
    });
    (url, hits)
}

fn http() -> adam_http::Client {
    artwork_client()
}

#[test]
fn artwork_bytes_and_picture_types() {
    let (u, _) = art_server(200, "image/png", b"PNGDATA".to_vec());
    let (data, ct) = download_artwork_bytes(&http(), &bg(), &format!("{u}/{{w}}x{{h}}.png"), 100).unwrap();
    assert_eq!((data.as_slice(), ct.as_str()), (&b"PNGDATA"[..], "image/png"));
    let pic = fetch_artwork_picture(&http(), &bg(), &u, 100).unwrap();
    assert_eq!(pic.data, b"PNGDATA");
    let (jpg, _) = art_server(200, "image/jpeg", b"JPG".to_vec());
    let jp = fetch_artwork_picture(&http(), &bg(), &jpg, 0).unwrap();
    assert_ne!(jp.format, pic.format, "a JPEG and a PNG must be told apart");
}

#[test]
fn artwork_errors_stop_quickly() {
    let (ctx, c) = bg().with_cancel();
    c.cancel();
    let (u500, _) = art_server(500, "text/plain", vec![]);
    assert!(
        download_artwork_bytes(&http(), &ctx, &u500, 100).is_err(),
        "a cancelled context must stop the retries"
    );
    let (u404, _) = art_server(404, "text/plain", vec![]);
    let e = fetch_artwork_url(&http(), &bg(), &u404).unwrap_err();
    assert!(
        e.to_string().contains("404"),
        "a non-200 must report its status, got {e}"
    );
    assert!(
        fetch_artwork_url(&http(), &bg(), "http://127.0.0.1:1/x").is_err(),
        "a refused connection must fail"
    );
    assert!(
        fetch_artwork_url(&http(), &bg(), "::bad url::").is_err(),
        "a malformed URL must fail"
    );
}

#[test]
fn an_oversized_artwork_body_is_refused() {
    let (u, _) = art_server(200, "image/jpeg", vec![0u8; MAX_ARTWORK_BYTES + 10]);
    assert!(
        fetch_artwork_url(&http(), &bg(), &u).is_err(),
        "an artwork body over the cap must be refused"
    );
}

#[test]
fn artwork_url_substitutes_size_and_defaults() {
    assert_eq!(artwork_url("https://x/{w}x{h}bb.jpg", 600), "https://x/600x600bb.jpg");
    assert_eq!(artwork_url("https://x/{w}x{h}bb.jpg", 0), "https://x/3000x3000bb.jpg");
    assert_eq!(
        artwork_url("https://a.mzstatic.com/{w}x{h}bb.jpg", 3000),
        "https://a.mzstatic.com/3000x3000bb.jpg"
    );
}

#[test]
fn tagging_a_non_mp4_fails_and_leaves_the_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.m4a");
    write_file(&p, "this is not an mp4");
    let meta = TrackMeta {
        title: "T".into(),
        content_rating: "explicit".into(),
        genre: "Pop".into(),
        ..Default::default()
    };
    let e = tag_file(&s(&p), &meta, &TagOptions::default()).unwrap_err();
    assert!(e.to_string().starts_with("mp4tag open "), "{e}");
    assert_eq!(
        fs::read_to_string(&p).unwrap(),
        "this is not an mp4",
        "a failed tag must leave the file as it was"
    );
    let (art, _) = art_server(200, "image/png", b"P".to_vec());
    let meta = TrackMeta {
        content_rating: "clean".into(),
        artwork_url: art,
        ..Default::default()
    };
    let opts = TagOptions {
        embed_artwork: true,
        ..Default::default()
    };
    assert!(tag_file(&s(&p), &meta, &opts).is_err(), "still not an mp4");
    assert!(
        tag_file(
            &s(&d.path().join("absent.m4a")),
            &TrackMeta::default(),
            &TagOptions::default()
        )
        .is_err()
    );
}
