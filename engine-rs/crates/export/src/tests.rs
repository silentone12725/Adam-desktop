//! `template_test.go`, `template_fuzz_test.go`, `export_test.go`, `job_fsm_test.go`, `move_test.go`, `hardening_test.go`,
//! `quality_test.go`, `queue_test.go`, `lifecycle_test.go` and `throttle_test.go`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bad_apple_core::context::Context;

use crate::fs::*;
use crate::job::*;
use crate::manager::*;
use crate::resolve::*;
use crate::template::*;
use crate::throttle::*;
#[cfg(unix)]
use crate::tools::*;

fn tmpl(s: &str) -> FilenameTemplate {
    FilenameTemplate(s.to_owned())
}

fn tv(f: impl FnOnce(&mut TemplateVar)) -> TemplateVar {
    let mut v = TemplateVar::default();
    f(&mut v);
    v
}

fn bare() -> Arc<Manager> {
    Arc::new(Manager::bare(None, None, Options::default()))
}

fn out_dir() -> String {
    std::env::temp_dir().to_string_lossy().into_owned()
}

// ── template_test.go and export_test.go ──

#[test]
fn the_extension_is_appended_when_the_title_contains_a_dot() {
    for title in ["Mr. Brightside", "St. Elmo's Fire", "Hello (feat. Adele)", "A.B.C."] {
        let got = render_template(
            &tmpl("{title}"),
            &tv(|v| {
                v.title = title.into();
                v.ext = "m4a".into();
            }),
        );
        assert!(
            got.ends_with(".m4a"),
            "title {title:?} rendered {got:?}: missing .m4a extension"
        );
    }
    // An explicit {ext} in the template is not doubled.
    let got = render_template(
        &tmpl("{title}.{ext}"),
        &tv(|v| {
            v.title = "Song".into();
            v.ext = "m4a".into();
        }),
    );
    assert_eq!(got, "Song.m4a");
}

#[test]
fn windows_names_are_made_safe() {
    for (i, w) in [
        ("Song", "Song"),
        ("Song...", "Song"),
        ("Song. ", "Song"),
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("Com1", "_Com1"),
        ("LPT9.m4a", "_LPT9.m4a"),
        ("COM0", "COM0"),
        ("Console", "Console"),
        ("Mr. Brightside", "Mr. Brightside"),
        ("...", "..."),
    ] {
        assert_eq!(windows_safe_name(i), w, "windowsSafeName({i:?})");
    }
}

#[test]
fn the_default_template_is_artist_album_track_title() {
    let v = tv(|v| {
        v.title = "Fearless".into();
        v.artist = "Taylor Swift".into();
        v.album_artist = "Taylor Swift".into();
        v.album = "Fearless (Platinum Edition)".into();
        v.track_number = 1;
        v.ext = "m4a".into();
    });
    let want = Path::new("Taylor Swift")
        .join("Fearless (Platinum Edition)")
        .join("01 - Fearless.m4a");
    assert_eq!(render_template(&tmpl(""), &v), want.to_string_lossy());
}

#[test]
fn every_variable_renders() {
    let v = tv(|v| {
        v.title = "Song".into();
        v.artist = "Artist".into();
        v.album_artist = "Album Artist".into();
        v.album = "Album".into();
        v.track_number = 3;
        v.disc_number = 2;
        v.year = 2024;
        v.genre = "Pop".into();
        v.codec = "alac".into();
        v.ext = "m4a".into();
    });
    for (t, want) in [
        ("{title}", "Song.m4a"),
        ("{artist}", "Artist.m4a"),
        ("{album_artist}", "Album Artist.m4a"),
        ("{album}", "Album.m4a"),
        ("{track_number}", "3.m4a"),
        ("{track_number:02d}", "03.m4a"),
        ("{disc_number}", "2.m4a"),
        ("{year}", "2024.m4a"),
        ("{genre}", "Pop.m4a"),
        ("{codec}", "alac.m4a"),
        ("{ext}", "m4a.m4a"), // ext in the body, and the ext appended
        ("{disc_number:02d} {track_number:02d} - {title}", "02 03 - Song.m4a"),
    ] {
        assert_eq!(render_template(&tmpl(t), &v), want, "template {t:?}");
    }
}

#[test]
fn the_album_artist_falls_back_to_the_artist() {
    let v = tv(|v| {
        v.title = "T".into();
        v.artist = "A".into();
        v.album = "AL".into();
        v.ext = "m4a".into();
    });
    let got = render_template(&tmpl("{album_artist}/{album}/{title}"), &v);
    assert!(got.starts_with(&format!("A{}", std::path::MAIN_SEPARATOR)), "{got:?}");
}

#[test]
fn an_unknown_variable_is_left_in_place() {
    let got = render_template(
        &tmpl("{unknown} {title}"),
        &tv(|v| {
            v.title = "T".into();
            v.ext = "m4a".into();
        }),
    );
    assert!(got.contains("{unknown}"), "{got:?}");
}

#[test]
fn an_extension_already_present_is_not_doubled() {
    let got = render_template(
        &tmpl("{title}.m4a"),
        &tv(|v| {
            v.title = "T".into();
            v.ext = "m4a".into();
        }),
    );
    assert!(!got.ends_with(".m4a.m4a"), "{got:?}");
}

#[test]
fn forbidden_characters_are_replaced() {
    for (i, bad) in [
        ("a:b", ":"),
        ("a/b", "/"),
        ("a\\b", "\\"),
        ("a?b", "?"),
        ("a*b", "*"),
        ("a\"b", "\""),
        ("a<b", "<"),
        ("a>b", ">"),
        ("a|b", "|"),
    ] {
        let got = sanitize_path_component(i);
        assert!(!got.contains(bad), "sanitize({i:?}) = {got:?} still contains {bad:?}");
        assert!(!got.is_empty());
    }
}

#[test]
fn safe_text_is_not_changed() {
    for s in ["hello world", "Taylor Swift", "Fearless", "2024", "Pop-Rock"] {
        assert_eq!(sanitize_path_component(s), s);
    }
    for s in ["こんにちは", "Ação", "Rammstein – Du Hast", "AC⚡DC", "Beyoncé"] {
        assert!(!sanitize_path_component(s).is_empty(), "{s}");
    }
}

#[test]
fn a_unicode_artist_survives_the_template() {
    let v = tv(|v| {
        v.title = "曲名".into();
        v.artist = "アーティスト".into();
        v.album_artist = "アーティスト".into();
        v.album = "アルバム".into();
        v.track_number = 1;
        v.ext = "m4a".into();
    });
    let got = render_template(&tmpl("{album_artist}/{album}/{track_number:02d} - {title}"), &v);
    assert!(got.contains("アーティスト"), "{got:?}");
}

#[test]
fn the_overwrite_policies() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.m4a").to_string_lossy().into_owned();
    assert_eq!(
        overwrite_path(&missing, "skip"),
        (missing.clone(), false),
        "a missing target"
    );
    let f = dir.path().join("a.m4a");
    fs::write(&f, "x").unwrap();
    let fs_ = f.to_string_lossy().into_owned();
    assert_eq!(overwrite_path(&fs_, "skip"), (fs_.clone(), true));
    assert_eq!(overwrite_path(&fs_, ""), (fs_.clone(), true), "no policy skips");
    assert_eq!(overwrite_path(&fs_, "overwrite"), (fs_.clone(), false));
    let (renamed, skip) = overwrite_path(&fs_, "rename");
    assert!(!skip && renamed != fs_ && renamed.ends_with(".m4a"), "{renamed:?}");
}

#[test]
fn the_year_comes_from_the_release_date() {
    for (i, w) in [
        ("2024-03-14", 2024),
        ("1989-10-27", 1989),
        ("2024", 2024),
        ("", 0),
        ("invalid", 0),
        ("99-01-01", 0),
    ] {
        assert_eq!(year_from_date(i), w, "{i:?}");
    }
}

/// Catalog metadata must never move the default template's output outside the export folder.
#[test]
fn the_default_template_never_escapes_the_export_folder() {
    let root = std::env::temp_dir().join("export");
    let rooted = root.to_string_lossy().into_owned();
    let mut cases: Vec<(String, String, String, i64)> = vec![
        ("Title".into(), "Artist".into(), "Album".into(), 3),
        ("..".into(), "..".into(), "..".into(), 1),
        ("a/../../b".into(), "x".into(), "y".into(), 0),
    ];
    // A deterministic spread over the characters that matter.
    let atoms = ["a", ".", "..", "/", "\\", " ", "é", ":", "\u{a789}", "~", "\0"];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..3000 {
        let mut s = |n: u64| {
            (0..next() % n)
                .map(|_| atoms[(next() % atoms.len() as u64) as usize])
                .collect::<String>()
        };
        cases.push((s(6), s(6), s(6), (next() % 100) as i64));
    }
    for (title, artist, album, track) in cases {
        let rel = render_template(
            &tmpl(""),
            &tv(|v| {
                v.title = title.clone();
                v.artist = artist.clone();
                v.album = album.clone();
                v.track_number = track;
                v.ext = "m4a".into();
            }),
        );
        let out = go_clean(&format!("{rooted}/{rel}"));
        assert!(
            out == rooted || out.starts_with(&format!("{rooted}{}", std::path::MAIN_SEPARATOR)),
            "escaped the export folder: rel={rel:?} out={out:?}"
        );
    }
}

// ── hardening_test.go ──

#[test]
fn number_formats_only_zero_pad() {
    for (format, want) in [
        ("d", "7"),
        ("2d", " 7"),
        ("02d", "07"),
        ("03d", "007"),
        ("999999999d", "7"),
        ("[9]d", "7"),
        ("s", "7"),
        ("x", "7"),
        ("+d", "7"),
        ("", "7"),
        ("02d ", "7"),
    ] {
        assert_eq!(format_number(format, 7), want, "formatNumber({format:?}, 7)");
    }
}

#[cfg(unix)]
#[test]
fn output_roots_confine_exports() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
    let m = Manager::bare(
        None,
        None,
        Options {
            output_roots: vec![root.path().to_string_lossy().into_owned()],
            ..Default::default()
        },
    );
    let r = root.path();
    let mut cases: Vec<(PathBuf, bool)> = vec![
        (r.to_path_buf(), true),
        (r.join("Music").join("New"), true), // not created yet
        (outside.path().to_path_buf(), false),
        (r.join("..").join("elsewhere"), false),
        (PathBuf::from(format!("{}-sibling", r.display())), false), // shares a prefix, not a path element
        (PathBuf::from("/etc"), false),
    ];
    #[cfg(unix)]
    cases.extend([(r.join("escape"), false), (r.join("escape").join("deeper"), false)]);
    for (dir, want) in cases {
        let got = m.check_output_dir(&dir.to_string_lossy()).is_ok();
        assert_eq!(got, want, "checkOutputDir({dir:?})");
    }
    assert!(
        bare().check_output_dir("/etc").is_ok(),
        "no roots configured must mean unrestricted"
    );
    let odd = Manager::bare(
        None,
        None,
        Options {
            output_roots: vec!["/definitely/not/a/dir/\0".into()],
            ..Default::default()
        },
    );
    assert!(
        odd.check_output_dir(&r.to_string_lossy()).is_err(),
        "roots were configured, so a path outside them must be refused even if no root resolved"
    );
}

#[cfg(unix)]
#[test]
fn enqueue_refuses_an_output_dir_outside_the_roots() {
    let m = Manager::bare(
        None,
        None,
        Options {
            output_roots: vec![tempfile::tempdir().unwrap().keep().to_string_lossy().into_owned()],
            ..Default::default()
        },
    );
    let e = m
        .enqueue(ExportRequest {
            asset_id: "1".into(),
            output_dir: "/etc".into(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(e.to_string().contains("allowed export directories"), "{e}");
}

#[test]
fn an_output_dir_is_always_absolute() {
    for i in ["-y", "-i/evil", "relative/dir", "../up", ".", "/already/abs", "/a/../b"] {
        let got = normalize_output_dir(i).unwrap_or_else(|e| panic!("{i:?}: {e}"));
        assert!(Path::new(&got).is_absolute(), "normalizeOutputDir({i:?}) = {got:?}");
    }
    assert!(
        normalize_output_dir("a\0b").is_err(),
        "a path containing a NUL byte must be refused"
    );
}

#[test]
fn more_roots_extend_the_confinement() {
    let (root, extra, other) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let picked: Arc<Mutex<Vec<String>>> = Arc::default();
    let p2 = picked.clone();
    let m = Manager::bare(
        None,
        None,
        Options {
            output_roots: vec![root.path().to_string_lossy().into_owned()],
            more_roots: Some(Arc::new(move || p2.lock().unwrap().clone())),
            ..Default::default()
        },
    );
    let s = |p: &tempfile::TempDir| p.path().to_string_lossy().into_owned();
    assert!(
        m.check_output_dir(&s(&extra)).is_err(),
        "a folder outside the roots was accepted before it was picked"
    );
    *picked.lock().unwrap() = vec![s(&extra)];
    assert!(m.check_output_dir(&s(&extra)).is_ok(), "a picked folder was rejected");
    assert!(
        m.check_output_dir(&s(&other)).is_err(),
        "an unrelated folder was accepted"
    );
}

// ── quality_test.go ──

#[test]
fn quality_follows_the_requested_tier() {
    let hi: Vec<String> = ["lossless", "hi-res-lossless"].iter().map(|s| s.to_string()).collect();
    let cap = |f: fn(&mut ExportCapabilities)| {
        let mut c = ExportCapabilities::default();
        f(&mut c);
        c
    };
    let plain: Vec<String> = vec!["lossless".into()];
    for (name, c, traits, want) in [
        (
            "hi-res track, cap on (hiRes off)",
            cap(|c| c.lossless = true),
            &hi,
            "Lossless",
        ),
        (
            "hi-res track, hi-res requested",
            cap(|c| {
                c.lossless = true;
                c.hi_res = true;
            }),
            &hi,
            "Hi-Res Lossless",
        ),
        (
            "plain lossless track, hi-res requested",
            cap(|c| {
                c.lossless = true;
                c.hi_res = true;
            }),
            &plain,
            "Lossless",
        ),
        ("hiRes without lossless is AAC", cap(|c| c.hi_res = true), &hi, "AAC"),
        (
            "atmos wins",
            cap(|c| {
                c.atmos = true;
                c.lossless = true;
                c.hi_res = true;
            }),
            &hi,
            "Atmos",
        ),
        (
            "video wins",
            cap(|c| {
                c.video = true;
                c.lossless = true;
            }),
            &hi,
            "MV",
        ),
    ] {
        assert_eq!(derive_quality(&c, traits), want, "{name}");
    }
}

// ── job_fsm_test.go ──

#[test]
fn the_transition_table() {
    for from in Phase::ALL {
        for to in Phase::ALL {
            let want = if from.is_terminal() {
                false // terminal states are absorbing
            } else if to.is_terminal() {
                true // anything can end
            } else {
                to.rank() >= from.rank() // forward or in place only
            };
            assert_eq!(can_transition(from, to), want, "canTransition({from:?} -> {to:?})");
        }
    }
}

fn insert_job(m: &Manager, id: &str, phase: Phase) -> Arc<JobHandle> {
    let (ctx, canceller) = Context::background().with_cancel();
    let handle = Arc::new(JobHandle {
        id: id.into(),
        asset_id: "a".into(),
        ctx,
        canceller,
    });
    let mut job = ExportJob::new(id, "a");
    job.phase = phase;
    m.write().jobs.insert(
        id.into(),
        Entry {
            job,
            handle: handle.clone(),
        },
    );
    handle
}

fn phase_of(m: &Manager, id: &str) -> Phase {
    m.read().jobs[id].job.phase
}

#[test]
fn terminal_states_are_absorbing() {
    let m = bare();
    for fin in [Phase::Done, Phase::Failed, Phase::Cancelled] {
        let id = format!("j-{fin:?}");
        let h = insert_job(&m, &id, Phase::Downloading);
        match fin {
            Phase::Done => m.advance(&id, Phase::Done, 100),
            Phase::Failed => m.fail(&id, "boom"),
            _ => {
                h.cancel();
                m.fail(&id, "cancelled");
            }
        }
        assert_eq!(phase_of(&m, &id), fin, "setup");
        m.advance(&id, Phase::Downloading, 10);
        m.advance(&id, Phase::Done, 100);
        m.fail(&id, "late error");
        assert_eq!(phase_of(&m, &id), fin, "{fin:?} was left");
    }
}

/// Whatever order racing threads call advance and fail in, the phase sequence a job passes through must be a path in the
/// transition relation, and a terminal state, once reached, must be the last one.
#[test]
fn random_event_sequences_only_follow_the_relation() {
    let m = bare();
    let mut seed = 1u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for run in 0..2000 {
        let id = format!("r{run}");
        insert_job(&m, &id, Phase::Queued);
        let mut prev = Phase::Queued;
        for _ in 0..12 {
            if rnd(5) == 0 {
                m.fail(&id, "x");
            } else {
                m.advance(&id, Phase::ALL[rnd(8) as usize], rnd(101) as i64);
            }
            let now = phase_of(&m, &id);
            assert!(
                now == prev || can_transition(prev, now),
                "run {run}: illegal move {prev:?} -> {now:?}"
            );
            assert!(
                !prev.is_terminal() || now == prev,
                "run {run}: left terminal state {prev:?} for {now:?}"
            );
            prev = now;
        }
    }
}

// ── move_test.go ──

fn write_tmp(dir: &Path, name: &str, content: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, content).unwrap();
    p
}

fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap()
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn skip_keeps_the_existing_file() {
    let d = tempfile::tempdir().unwrap();
    let fin = write_tmp(d.path(), "a.m4a", "old");
    let tmp = write_tmp(d.path(), ".tmp", "new");
    let got = move_no_clobber(&tmp, &s(&fin), "skip").unwrap();
    assert_eq!(got, s(&fin));
    assert_eq!(read(&fin), "old", "skip policy overwrote an existing file");
    assert!(!tmp.exists(), "temp file left behind");
}

#[test]
fn rename_picks_a_free_name() {
    let d = tempfile::tempdir().unwrap();
    let fin = write_tmp(d.path(), "a.m4a", "one");
    write_tmp(d.path(), "a (1).m4a", "two");
    let tmp = write_tmp(d.path(), ".tmp", "three");
    let got = move_no_clobber(&tmp, &s(&fin), "rename").unwrap();
    assert_eq!(Path::new(&got).file_name().unwrap(), "a (2).m4a");
    assert_eq!(read(&got), "three");
    assert_eq!(read(&fin), "one", "existing file clobbered");
}

#[test]
fn overwrite_replaces() {
    let d = tempfile::tempdir().unwrap();
    let fin = write_tmp(d.path(), "a.m4a", "old");
    let tmp = write_tmp(d.path(), ".tmp", "new");
    move_no_clobber(&tmp, &s(&fin), "overwrite").unwrap();
    assert_eq!(read(&fin), "new");
}

#[test]
fn a_new_file_is_moved_into_place() {
    let d = tempfile::tempdir().unwrap();
    let tmp = write_tmp(d.path(), ".tmp", "x");
    let fin = s(&d.path().join("fresh.m4a"));
    assert_eq!(move_no_clobber(&tmp, &fin, "").unwrap(), fin);
    assert_eq!(read(&fin), "x");
}

#[test]
fn a_failed_copy_leaves_the_destination_intact() {
    let d = tempfile::tempdir().unwrap();
    let dst = write_tmp(d.path(), "keep.m4a", "precious");
    assert!(copy_file(&d.path().join("does-not-exist"), &dst).is_err());
    assert_eq!(read(&dst), "precious", "failed copy damaged the destination");
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "leftover files");
}

#[test]
fn rename_gives_up_after_the_attempt_bound() {
    use std::sync::atomic::Ordering;
    let old = MAX_RENAME_ATTEMPTS.swap(3, Ordering::SeqCst);
    let d = tempfile::tempdir().unwrap();
    let fin = write_tmp(d.path(), "a.m4a", "0");
    write_tmp(d.path(), "a (1).m4a", "1");
    write_tmp(d.path(), "a (2).m4a", "2");
    let tmp = write_tmp(d.path(), ".tmp", "new");
    let r = move_no_clobber(&tmp, &s(&fin), "rename");
    MAX_RENAME_ATTEMPTS.store(old, Ordering::SeqCst);
    assert!(r.is_err(), "expected an error once every candidate name is taken");
    assert!(!tmp.exists(), "the temp file must not be left behind on failure");
    for (name, want) in [("a.m4a", "0"), ("a (1).m4a", "1"), ("a (2).m4a", "2")] {
        assert_eq!(read(d.path().join(name)), want, "{name} was modified");
    }
}

#[test]
fn a_move_with_no_replace_never_replaces() {
    let d = tempfile::tempdir().unwrap();
    let dst = write_tmp(d.path(), "a.m4a", "existing");
    let src = write_tmp(d.path(), ".tmp", "new");
    let e = move_no_replace(&src, &dst).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(read(&dst), "existing", "existing file replaced");
    let free = d.path().join("b.m4a");
    move_no_replace(&src, &free).unwrap();
    assert_eq!(read(&free), "new");
    assert!(!src.exists(), "source must be gone after the move");
}

/// The copy fallback (no atomic rename on this file system) claims the name too.
#[test]
fn the_copy_fallback_never_replaces() {
    let d = tempfile::tempdir().unwrap();
    let dst = write_tmp(d.path(), "a.m4a", "existing");
    let src = write_tmp(d.path(), ".tmp", "new");
    let e = copy_into_new(&src, &dst).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(read(&dst), "existing", "existing file replaced");
    assert!(src.exists(), "source must be kept when the name is taken");
}

// ── tool paths and trust (hardening, ffmpeg tests) ──

#[cfg(unix)]
#[test]
fn tool_paths_are_names_not_commands() {
    for (p, want) in [
        ("", true),
        ("ffmpeg", true),
        ("/usr/bin/ffmpeg", true),
        ("/opt/ffmpeg-7/bin/ffmpeg", true),
        ("/usr/local/bin/ffmpeg-7.1", true),
        ("/bin/sh", false),
        ("/usr/bin/python3", false),
        ("/tmp/ffmpegx", false),
        ("/usr/bin/ffmpeg/../sh", false),
        ("/tmp/ffmpeg.m4a", false),
        ("bin/ffmpeg", false),
        ("../ffmpeg", false),
        ("ffmpeg\0", false),
    ] {
        assert_eq!(valid_tool_path(p, &["ffmpeg"]), want, "validToolPath({p:?})");
    }
    assert!(valid_tool_path("/usr/bin/cvlc", &["vlc", "cvlc"]) && !valid_tool_path("/usr/bin/bash", &["vlc", "cvlc"]));
}

#[cfg(unix)]
#[cfg(unix)]
#[test]
fn a_tool_file_must_be_an_ordinary_private_executable() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let write = |name: &str, mode: u32| {
        let p = dir.path().join(name);
        fs::write(&p, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        s(&p)
    };
    assert!(
        check_tool_executable(&write("ffmpeg", 0o755), &["ffmpeg"]).is_ok(),
        "an ordinary executable ffmpeg was refused"
    );
    assert!(
        check_tool_executable("ffmpeg", &["ffmpeg"]).is_ok(),
        "a bare name is left to PATH"
    );
    assert!(
        check_tool_executable(&write("ffmpeg-plain", 0o644), &["ffmpeg"]).is_err(),
        "a non-executable file"
    );
    assert!(
        check_tool_executable(&write("ffmpeg-open", 0o757), &["ffmpeg"]).is_err(),
        "a world-writable file"
    );
    assert!(
        check_tool_executable(&s(&dir.path().join("ffmpeg-missing")), &["ffmpeg"]).is_err(),
        "a missing file"
    );
    let link = dir.path().join("ffmpeg-link");
    symlink("/bin/sh", &link).unwrap();
    assert!(
        check_tool_executable(&s(&link), &["ffmpeg"]).is_err(),
        "a symlink named ffmpeg that resolves to /bin/sh"
    );

    let open = dir.path().join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    let p = open.join("ffmpeg");
    fs::write(&p, "x").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        check_tool_executable(&s(&p), &["ffmpeg"]).is_err(),
        "an executable in a world-writable directory"
    );
}

#[cfg(unix)]
#[cfg(unix)]
#[test]
fn a_group_writable_directory_is_not_trusted() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("ffmpeg");
    fs::write(&tool, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let info = fs::metadata(&tool).unwrap();
    check_tool_trust(&tool, &info).expect("a private directory must be trusted");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o775)).unwrap();
    assert!(
        check_tool_trust(&tool, &info).is_err(),
        "a group-writable directory must not be trusted"
    );
}

#[cfg(unix)]
fn need_tool(name: &str) -> Option<String> {
    let p = look_path(name);
    if p.is_none() {
        eprintln!("{name} not available");
    }
    p.map(|p| s(&p))
}

/// A cancelled job ends its tool at once (SIGTERM).
#[cfg(unix)]
#[test]
fn a_cancelled_tool_stops_at_once() {
    let Some(sleep) = need_tool("sleep") else { return };
    let (ctx, c) = Context::background().with_cancel();
    let run = Tool::new(&ctx, &sleep, &["30".into()]).spawn().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        c.cancel();
        std::mem::forget(c);
    });
    let start = Instant::now();
    let _ = run.wait();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "tool kept running {:?} after cancel",
        start.elapsed()
    );
}

/// A tool that ignores SIGTERM is killed after the grace period.
#[cfg(unix)]
#[test]
fn a_tool_that_ignores_term_is_killed() {
    let Some(sh) = need_tool("sh") else { return };
    let (ctx, c) = Context::background().with_cancel();
    let run = Tool::new(&ctx, &sh, &["-c".into(), "trap '' TERM; exec sleep 30".into()])
        .spawn()
        .unwrap();
    let pid = run.pid();
    std::thread::sleep(Duration::from_millis(100)); // let the trap take effect
    c.cancel();
    let start = Instant::now();
    let _ = run.wait();
    assert!(
        start.elapsed() < TOOL_STOP_GRACE + Duration::from_secs(1),
        "tool survived {:?} after cancel",
        start.elapsed()
    );
    assert!(!process_alive(pid), "tool process still alive");
}

/// `stop` cancels running work, which ends its tool, and waits for the work to finish.
#[cfg(unix)]
#[test]
fn stop_joins_running_work_and_its_tool() {
    let Some(sleep) = need_tool("sleep") else { return };
    let m = bare();
    let (started_tx, started) = channel::<()>();
    let finished = Arc::new(AtomicBool::new(false));
    let (f2, started_tx) = (finished.clone(), Mutex::new(started_tx));
    *m.run.lock().unwrap() = Some(Arc::new(move |_, item| {
        let run = Tool::new(&item.ctx, &sleep, &["30".into()]).spawn().unwrap();
        let _ = started_tx.lock().unwrap().send(());
        let _ = run.wait();
        f2.store(true, Ordering::SeqCst);
    }));
    m.start_worker();
    m.enqueue(ExportRequest {
        asset_id: "1".into(),
        output_dir: out_dir(),
        ..Default::default()
    })
    .unwrap();
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    let t = Instant::now();
    m.stop();
    assert!(
        finished.load(Ordering::SeqCst),
        "stop returned while the export's tool was still running"
    );
    assert!(
        t.elapsed() < Duration::from_millis(STOP_WAIT_MS.load(Ordering::SeqCst)),
        "stop took {:?}",
        t.elapsed()
    );
}

// ── queue_test.go ──

/// A manager whose worker hands popped items to the test instead of executing them, so ordering and races are
/// deterministic.
struct Harness {
    m: Arc<Manager>,
    popped: Receiver<WorkItem>,
    proceed: Sender<()>,
}

fn harness(real_execute: bool) -> Harness {
    let m = bare();
    let (popped_tx, popped) = channel::<WorkItem>();
    let (proceed, proceed_rx) = channel::<()>();
    let (popped_tx, proceed_rx) = (Mutex::new(popped_tx), Mutex::new(proceed_rx));
    *m.run.lock().unwrap() = Some(Arc::new(move |m, item| {
        let _ = popped_tx.lock().unwrap().send(item.clone());
        let _ = proceed_rx.lock().unwrap().recv();
        if real_execute {
            m.execute(item); // the real path: it must bail on a cancelled context
        } else {
            m.advance(&item.job.id, Phase::Done, 100);
        }
    }));
    m.start_worker();
    Harness { m, popped, proceed }
}

impl Harness {
    fn enqueue(&self, asset: &str, prio: i64) -> ExportJob {
        self.m
            .enqueue(ExportRequest {
                asset_id: asset.into(),
                output_dir: out_dir(),
                priority: prio,
                ..Default::default()
            })
            .unwrap()
    }

    /// Waits for the worker to pop an item, which stays unreleased.
    fn next(&self) -> WorkItem {
        self.popped
            .recv_timeout(Duration::from_secs(2))
            .expect("worker did not pop")
    }

    fn go(&self) {
        self.proceed.send(()).unwrap();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.m.queue.close();
        for _ in 0..8 {
            let _ = self.proceed.send(());
        }
    }
}

#[test]
fn the_queue_runs_by_priority_and_fifo_among_ties() {
    let h = harness(false);
    h.enqueue("x", 0);
    let first = h.next(); // the worker is busy with x; the rest queue up
    h.enqueue("a", 0);
    h.enqueue("b", 5);
    h.enqueue("c", 5);
    h.enqueue("d", 10);
    let mut got = vec![first.req.asset_id];
    h.go();
    for _ in 0..4 {
        got.push(h.next().req.asset_id);
        h.go();
    }
    assert_eq!(got, ["x", "d", "b", "c", "a"]);
}

#[test]
fn the_queue_index_and_prioritize() {
    let h = harness(false);
    let running = h.enqueue("run", 0);
    h.next();
    let a = h.enqueue("a", 0);
    let b = h.enqueue("b", 0);
    let idx = |id: &str| h.m.get(id).unwrap().queue_index;
    assert_eq!((idx(&a.id), idx(&b.id), idx(&running.id)), (1, 2, 0));

    let snap = h.m.prioritize(&b.id, 7).expect("Prioritize queued");
    assert_eq!((snap.priority, snap.queue_index), (7, 1));
    assert_eq!(idx(&a.id), 2, "a's index after b moved ahead");

    assert_eq!(h.m.prioritize(&running.id, 9).unwrap_err(), PrioritizeError::NotQueued);
    assert_eq!(h.m.prioritize("nope", 1).unwrap_err(), PrioritizeError::NotFound);
    h.go();
    assert_eq!(h.next().req.asset_id, "b");
    h.go();
}

#[test]
fn cancelling_a_queued_job_removes_it_at_once() {
    let h = harness(false);
    h.enqueue("run", 0);
    h.next();
    let a = h.enqueue("a", 0);
    let b = h.enqueue("b", 0);
    assert!(h.m.cancel(&a.id));
    assert_eq!(h.m.queue.len(), 1, "queue length after cancel");
    let j = h.m.get(&a.id).unwrap();
    assert_eq!((j.phase, j.queue_index), (Phase::Cancelled, 0));
    assert_eq!(h.m.get(&b.id).unwrap().queue_index, 1);
    h.go();
    assert_eq!(
        h.next().req.asset_id,
        "b",
        "the cancelled job ran, or the order is wrong"
    );
    h.go();
}

/// Cancel after the worker popped the job but before it executes: the queue no longer holds it, so it is treated as
/// running. Its context is cancelled and the real execute path ends it cancelled without doing any work.
#[test]
fn a_cancel_between_pop_and_execute_ends_the_job_cancelled() {
    let h = harness(true);
    let j = h.enqueue("a", 0);
    h.next(); // popped, not yet executing
    assert!(h.m.queue.remove(&j.id).is_none(), "popped job still in the queue");
    assert!(h.m.cancel(&j.id));
    assert_eq!(
        h.m.get(&j.id).unwrap().phase,
        Phase::Queued,
        "a running job was marked as if it were queued"
    );
    h.go();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let got = h.m.get(&j.id).expect("job vanished");
        if got.phase == Phase::Cancelled {
            break;
        }
        assert!(
            got.phase != Phase::Failed && Instant::now() < deadline,
            "job ended {:?} ({}), want cancelled",
            got.phase,
            got.error
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_retry_keeps_the_priority() {
    let h = harness(false);
    h.enqueue("run", 0);
    h.next();
    let a = h.enqueue("a", 4);
    h.m.cancel(&a.id);
    let nj = h.m.retry(&a.id, "tok", "mut").expect("Retry failed");
    assert_eq!(nj.priority, 4);
    h.go();
    h.next();
    h.go();
}

#[test]
fn credentials_are_not_retained_and_a_retry_uses_fresh_ones() {
    let h = harness(false);
    let j =
        h.m.enqueue(ExportRequest {
            asset_id: "x".into(),
            output_dir: out_dir(),
            token: "old-tok".into(),
            mut_: "old-mut".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h.next().req.token, "old-tok", "the running job lost its credentials");
    let stored = h.m.read().requests[&j.id].clone();
    assert!(
        stored.token.is_empty() && stored.mut_.is_empty(),
        "credentials retained in the stored request"
    );
    h.m.cancel(&j.id); // running: cancelled
    h.go();
    h.m.with_job(&j.id, |job| job.phase = Phase::Cancelled);
    h.m.retry(&j.id, "new-tok", "new-mut").expect("Retry failed");
    let item = h.next();
    assert_eq!(
        (item.req.token.as_str(), item.req.mut_.as_str()),
        ("new-tok", "new-mut"),
        "retry credentials"
    );
    h.go();
}

#[test]
fn stop_cancels_the_running_job() {
    let h = harness(false);
    h.enqueue("long", 0);
    let item = h.next();
    h.m.stop();
    assert!(item.ctx.err().is_some(), "Stop left the running job's context live");
    h.go();
}

// ── throttle_test.go ──

struct FakeFg(Mutex<(i64, i64, i64)>);

impl FakeFg {
    fn new() -> Arc<FakeFg> {
        Arc::new(FakeFg(Mutex::new((0, 0, 0))))
    }

    fn stats(self: &Arc<Self>) -> FgStatsFunc {
        let me = self.clone();
        Arc::new(move || *me.0.lock().unwrap())
    }

    fn set(&self, active: i64, need: i64) {
        let mut g = self.0.lock().unwrap();
        g.0 = active;
        g.2 = need;
    }

    fn add(&self, n: i64) {
        self.0.lock().unwrap().1 += n;
    }
}

struct Ctl {
    c: Arc<BwController>,
    fg: Arc<FakeFg>,
    base: Instant,
    off: Arc<Mutex<Duration>>,
    applied: Arc<Mutex<Vec<f64>>>,
}

fn ctl() -> Ctl {
    let fg = FakeFg::new();
    let base = Instant::now();
    let off: Arc<Mutex<Duration>> = Arc::default();
    let applied: Arc<Mutex<Vec<f64>>> = Arc::default();
    let (o2, a2) = (off.clone(), applied.clone());
    let c = BwController::with_hooks(
        Arc::new(Limiter::new(INF, THROTTLE_BURST)),
        Some(fg.stats()),
        0.0,
        Box::new(move || base + *o2.lock().unwrap()),
        Box::new(move |l| a2.lock().unwrap().push(l)),
    );
    Ctl {
        c,
        fg,
        base,
        off,
        applied,
    }
}

impl Ctl {
    /// Advances the clock by one tick after playback wrote `fg_bps` worth of bytes over it, then runs the controller.
    fn step(&self, fg_bps: f64) {
        self.fg.add((fg_bps * THROTTLE_TICK.as_secs_f64()) as i64);
        *self.off.lock().unwrap() += THROTTLE_TICK;
        self.c.tick();
        let _ = self.base;
    }

    fn limit(&self) -> f64 {
        self.c.current_limit().map_or(-1.0, |l| l as f64)
    }

    fn applied(&self) -> Vec<f64> {
        self.applied.lock().unwrap().clone()
    }
}

const NEED: i64 = 200_000;

#[test]
fn the_limit_is_unlimited_without_playback() {
    let h = ctl();
    for _ in 0..3 {
        h.step(0.0);
    }
    assert!(h.c.current_limit().is_none(), "limit set with no playback");
    assert!(h.applied().is_empty(), "SetLimit called while idle");
}

#[test]
fn start_then_additive_increase_multiplicative_decrease() {
    let h = ctl();
    h.fg.set(1, NEED);
    // Playback appears: Starting at the start rate, no evaluation this tick.
    h.step(0.0);
    assert_eq!(h.limit(), DEFAULT_START_BPS);
    assert_eq!(h.c.state(), ThrottleState::Starting);
    // Under pressure (playback below 3x its need): halve.
    h.step(NEED as f64);
    assert_eq!(h.limit(), DEFAULT_START_BPS / 2.0);
    assert_eq!(h.c.state(), ThrottleState::Adaptive);
    // Headroom (above 4x): one step up.
    h.step(5.0 * NEED as f64);
    assert_eq!(h.limit(), DEFAULT_START_BPS / 2.0 + DEFAULT_STEP_BPS);
    // The hysteresis band (3x to 4x): hold, and no redundant SetLimit.
    let n = h.applied().len();
    h.step(3.5 * NEED as f64);
    assert_eq!(
        h.limit(),
        DEFAULT_START_BPS / 2.0 + DEFAULT_STEP_BPS,
        "the hold band changed the limit"
    );
    assert_eq!(h.applied().len(), n, "SetLimit called in the hold band");
    // Playback stops: infinite.
    h.fg.set(0, 0);
    h.step(0.0);
    assert!(h.c.current_limit().is_none(), "limit not cleared when playback stopped");
    assert_eq!(*h.applied().last().unwrap(), INF);
}

#[test]
fn the_floor_clamps_the_limit() {
    let h = ctl();
    h.fg.set(1, NEED);
    h.step(0.0);
    for _ in 0..20 {
        h.step(0.0); // sustained pressure
        assert!(
            h.limit() >= DEFAULT_FLOOR_BPS,
            "limit {} fell below the floor",
            h.limit()
        );
    }
    assert_eq!(h.limit(), DEFAULT_FLOOR_BPS);
    // Staying at the floor must not re-apply the same value every tick.
    let n = h.applied().len();
    h.step(0.0);
    assert_eq!(h.applied().len(), n, "SetLimit re-applied an unchanged floor");
}

/// Playback active but idle for an interval (0 bytes) is no evidence of headroom: be conservative.
#[test]
fn a_zero_byte_interval_decreases() {
    let h = ctl();
    h.fg.set(1, NEED);
    h.step(0.0);
    let before = h.limit();
    h.step(0.0);
    assert_eq!(h.limit(), before / 2.0);
}

/// Defensive: without a threshold the controller must never grow.
#[test]
fn a_non_positive_need_never_increases() {
    for nb in [0, -5] {
        let h = ctl();
        h.fg.set(1, nb);
        h.step(0.0);
        let mut prev = h.limit();
        for _ in 0..5 {
            h.step((100 << 20) as f64); // enormous playback throughput
            let got = h.limit();
            assert!(got <= prev, "need={nb}: limit grew {prev} -> {got}");
            assert!(got >= DEFAULT_FLOOR_BPS, "need={nb}: limit {got} below the floor");
            prev = got;
        }
    }
}

/// Throughput is per interval: a fast burst before playback went idle must not count once playback returns.
#[test]
fn a_fresh_baseline_follows_an_idle_gap() {
    let h = ctl();
    h.fg.set(1, NEED);
    h.step(0.0);
    h.step(50.0 * NEED as f64); // a big burst
    h.fg.set(0, 0);
    h.fg.add(100 << 20); // bytes written while "idle" must not leak into the next interval
    h.step(0.0);
    h.fg.set(1, NEED);
    h.step(0.0); // Starting: a fresh baseline, no evaluation
    assert_eq!(h.limit(), DEFAULT_START_BPS);
    h.step(NEED as f64); // the first complete interval shows pressure
    assert_eq!(
        h.limit(),
        DEFAULT_START_BPS / 2.0,
        "stale bytes leaked into the measurement"
    );
}

#[test]
fn start_and_stop_race_cleanly() {
    let fg = FakeFg::new();
    fg.set(1, NEED);
    let c = BwController::new(Some(fg.stats()), 0.0);
    for _ in 0..50 {
        c.start();
        fg.add(1000);
        c.start(); // idempotent while running
        c.stop();
        assert!(c.current_limit().is_none(), "limit survived stop");
        assert!(c.lim.limit().is_infinite(), "limiter not reset to infinite after stop");
    }
    c.stop(); // idempotent when stopped
}

#[test]
fn starting_during_playback_throttles_at_once() {
    let fg = FakeFg::new();
    fg.set(1, NEED);
    let c = BwController::new(Some(fg.stats()), 0.0);
    c.start();
    assert!(
        c.lim.limit().is_finite(),
        "an export started during playback ran unthrottled until the first tick"
    );
    c.stop();
}

#[test]
fn a_custom_floor_applies_to_the_start_rate() {
    let fg = FakeFg::new();
    fg.set(1, NEED);
    let c = BwController::new(Some(fg.stats()), (2 << 20) as f64); // a floor above the default start rate
    c.tick();
    assert!(
        c.current_limit().is_some_and(|l| l >= 2 << 20),
        "start limit {:?} below the configured floor",
        c.current_limit()
    );
}

struct RecWaiter(Mutex<Vec<usize>>);

impl Waiter for RecWaiter {
    fn wait_n(&self, _: &Context, n: usize) -> anyhow::Result<()> {
        self.0.lock().unwrap().push(n);
        Ok(())
    }
}

#[test]
fn a_throttled_writer_waits_in_chunks() {
    let rw = Arc::new(RecWaiter(Mutex::default()));
    let mut tw = ThrottledWriter {
        ctx: Context::background(),
        w: Vec::new(),
        lim: rw.clone(),
        chunk: THROTTLE_BURST,
    };
    let p = vec![7u8; 150 << 10];
    let (n, e) = tw.write_counted(&p);
    assert!(e.is_none() && n == p.len(), "Write = {n}, {e:?}");
    assert_eq!(*rw.0.lock().unwrap(), [64 << 10, 64 << 10, 22 << 10]);
    assert_eq!(tw.w, p, "bytes altered");
}

struct Short;
impl Write for Short {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        Ok(p.len() / 2)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_short_write_is_an_error() {
    let mut tw = ThrottledWriter {
        ctx: Context::background(),
        w: Short,
        lim: Arc::new(RecWaiter(Mutex::default())),
        chunk: THROTTLE_BURST,
    };
    let (n, e) = tw.write_counted(&[0; 100]);
    assert_eq!(e.expect("a short write").kind(), std::io::ErrorKind::WriteZero);
    assert_eq!(n, 50);
}

#[test]
fn a_cancelled_context_stops_a_throttled_write() {
    let (ctx, c) = Context::background().with_cancel();
    c.cancel();
    let mut tw = ThrottledWriter {
        ctx,
        w: std::io::sink(),
        lim: Arc::new(Limiter::new(1.0, 1)), // effectively blocked for large writes
        chunk: 1,
    };
    assert!(tw.write(b"abc").is_err(), "expected a context error");
}

/// End to end against a real limiter: a finite limit actually slows writes.
#[test]
fn a_real_limiter_paces_writes() {
    let mut tw = ThrottledWriter {
        ctx: Context::background(),
        w: std::io::sink(),
        lim: Arc::new(Limiter::new((64 << 10) as f64, THROTTLE_BURST)), // 64 KiB/s, 64 KiB burst
        chunk: THROTTLE_BURST,
    };
    let start = Instant::now();
    tw.write_all(&vec![0u8; (64 << 10) + (16 << 10)]).unwrap(); // the burst and 16 KiB: about 250 ms
    assert!(
        start.elapsed() >= Duration::from_millis(150),
        "a finite limit did not pace writes ({:?})",
        start.elapsed()
    );
}

#[test]
fn a_snapshot_reports_the_limit_only_while_streaming_from_the_network() {
    let fg = FakeFg::new();
    let bw = BwController::new(Some(fg.stats()), 0.0);
    let m = Arc::new(Manager::bare(None, None, Options::default()).with_bw(bw.clone()));
    insert_job(&m, "j", Phase::Downloading);
    m.with_job("j", |j| j.source = SOURCE_NETWORK.into());
    let j = m.get("j").unwrap();
    assert!(
        j.limit_bps.is_none() && !j.throttled,
        "an unthrottled job reported a limit"
    );
    fg.set(1, NEED);
    bw.start();
    let j = m.get("j").unwrap();
    assert!(
        j.throttled && j.limit_bps == Some(DEFAULT_START_BPS as i64),
        "snapshot limit={:?}",
        j.limit_bps
    );
    // Reuse paths never touch the network, so they are never throttled.
    m.with_job("j", |j| j.source = SOURCE_PLAYBACK.into());
    assert!(
        m.get("j").unwrap().limit_bps.is_none(),
        "a tail-reuse job reported a limit"
    );
    bw.stop();
}

// ── the JSON the API shows ──

#[test]
fn a_job_serialises_as_go_does() {
    let mut j = ExportJob::new("abc", "123");
    j.queue_pos = 3;
    j.created_at = time::OffsetDateTime::UNIX_EPOCH;
    j.updated_at = time::OffsetDateTime::UNIX_EPOCH;
    assert_eq!(
        serde_json::to_string(&j).unwrap(),
        concat!(
            r#"{"jobId":"abc","assetId":"123","phase":"queued","percent":0,"queuePos":3,"priority":0,"#,
            r#""limitBps":null,"throttled":false,"createdAt":"1970-01-01T00:00:00Z","updatedAt":"1970-01-01T00:00:00Z"}"#
        )
    );
    let req: ExportRequest =
        serde_json::from_str(r#"{"assetId":"9","mut":"m","capabilities":{"hiRes":true,"lossless":true},"priority":4}"#)
            .unwrap();
    assert_eq!((req.asset_id.as_str(), req.mut_.as_str(), req.priority), ("9", "m", 4));
    assert!(req.capabilities.hi_res && req.capabilities.lossless);
}

// ── the rest of coverage_test.go and hardening_test.go ──

#[test]
fn the_bitrate_estimates_are_ordered() {
    let c = |l: bool, a: bool, v: bool| {
        bitrate_for_capabilities(&ExportCapabilities {
            lossless: l,
            atmos: a,
            video: v,
            ..Default::default()
        })
    };
    let (aac, alac, atmos, mv) = (
        c(false, false, false),
        c(true, false, false),
        c(false, true, false),
        c(false, false, true),
    );
    assert!(
        aac < atmos && atmos < alac && alac < mv,
        "aac {aac} < atmos {atmos} < alac {alac} < mv {mv} expected"
    );
    assert_eq!((aac, mv), (32, 1000));
}

#[test]
fn the_codec_and_extension_follow_the_capabilities() {
    let cap = |l: bool, a: bool, v: bool| ExportCapabilities {
        lossless: l,
        atmos: a,
        video: v,
        ..Default::default()
    };
    let flac = ExportOptions {
        convert_to_flac: true,
        ..Default::default()
    };
    let none = ExportOptions::default();
    for (i, (c, o, codec, ext)) in [
        (cap(false, false, false), &none, "aac", "m4a"),
        (cap(true, false, false), &none, "alac", "m4a"),
        (cap(true, false, false), &flac, "alac", "flac"),
        (cap(false, true, false), &flac, "atmos", "m4a"),
        (cap(true, false, true), &flac, "mv", "mp4"),
        (cap(false, false, false), &flac, "aac", "m4a"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(derive_codec_ext(&c, o), (codec, ext), "case {i}");
    }
}

#[test]
fn the_quality_label_table() {
    let hi: Vec<String> = vec!["lossless".into(), "hi-res-lossless".into()];
    let plain: Vec<String> = vec!["lossless".into()];
    let cap = |l: bool, h: bool, a: bool, v: bool| ExportCapabilities {
        lossless: l,
        hi_res: h,
        atmos: a,
        video: v,
        ..Default::default()
    };
    for (i, (c, traits, want)) in [
        (cap(false, false, true, true), &vec![], "MV"),
        (cap(false, false, true, false), &vec![], "Atmos"),
        (cap(true, true, false, false), &hi, "Hi-Res Lossless"),
        (cap(true, false, false, false), &hi, "Lossless"),
        (cap(true, true, false, false), &plain, "Lossless"),
        (cap(true, false, false, false), &vec![], "Lossless"),
        (cap(false, false, false, false), &vec![], "AAC"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(derive_quality(&c, traits), want, "case {i}");
    }
}

#[test]
fn not_found_errors_name_their_cause() {
    use crate::pipeline::not_found_err;
    let msg = not_found_err("playlist p.1", None);
    assert!(
        msg == "playlist p.1 not found or has no tracks" && !msg.contains("%!"),
        "nil cause: {msg:?}"
    );
    let cause = anyhow::anyhow!("HTTP 500");
    let msg = not_found_err("playlist p.1", Some(&cause));
    assert_eq!(msg, "playlist p.1: HTTP 500");
}

#[test]
fn slugs() {
    for (i, w) in [
        ("Taylor Swift", "taylor-swift"),
        ("AC/DC", "acdc"),
        ("  Mr.  Brightside  ", "mr-brightside"),
        ("Beyoncé", "beyonc"),
        ("a__b..c", "a-b-c"),
        ("", ""),
        ("!!!", ""),
        ("Rock & Roll - Part 2", "rock-roll-part-2"),
    ] {
        assert_eq!(slugify(i), w, "slugify({i:?})");
    }
}

#[test]
fn the_default_output_dir_honours_xdg_then_home() {
    use crate::fs::default_output_dir_from;
    assert_eq!(
        default_output_dir_from(Some("/music/here".into()), None),
        Path::new("/music/here").join("Adam-Downloads").to_string_lossy()
    );
    let home = PathBuf::from("/home/someone");
    assert_eq!(
        default_output_dir_from(Some(String::new()), Some(home.clone())),
        home.join("Music").join("Adam-Downloads").to_string_lossy()
    );
    assert_eq!(
        default_output_dir_from(None, Some(home.clone())),
        home.join("Music").join("Adam-Downloads").to_string_lossy()
    );
}

#[test]
fn move_file_and_copy_file() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (write_tmp(d.path(), "src", "payload"), d.path().join("dst"));
    move_file(&src, &dst).unwrap();
    assert!(read(&dst) == "payload" && !src.exists());
    assert!(
        move_file(&d.path().join("nope"), &d.path().join("x")).is_err(),
        "moving a missing file must fail"
    );
}

#[test]
fn copy_into_new_claims_the_name_once() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let (src, dst) = (write_tmp(dir, "src", "data"), dir.join("dst"));
    copy_into_new(&src, &dst).unwrap();
    assert!(
        read(&dst) == "data" && !src.exists(),
        "a copy that took the name removes its source"
    );
    write_tmp(dir, "src", "other");
    let e = copy_into_new(&src, &dst).unwrap_err();
    assert_eq!(
        e.kind(),
        std::io::ErrorKind::AlreadyExists,
        "an existing destination must be refused"
    );
    assert!(
        read(&dst) == "data" && read(&src) == "other",
        "a refused copy must change neither file"
    );
    assert!(
        copy_into_new(&dir.join("missing"), &dir.join("fresh")).is_err(),
        "a missing source must fail"
    );
    assert!(
        !dir.join("fresh").exists(),
        "a failed copy must not leave a claimed empty destination"
    );
}

#[test]
fn copy_file_keeps_the_destination_on_failure() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let dst = write_tmp(dir, "dst", "original");
    assert!(
        copy_file(&dir.join("missing"), &dst).is_err(),
        "a missing source must fail"
    );
    assert_eq!(read(&dst), "original", "a failed copy must not touch the destination");
    assert!(
        copy_file(&dst, &dir.join("no-dir/x")).is_err(),
        "an unwritable destination directory must fail"
    );
    let src = write_tmp(dir, "src", "new");
    copy_file(&src, &dst).unwrap();
    assert_eq!(read(&dst), "new", "copying over an existing file");
    for e in fs::read_dir(dir).unwrap().flatten() {
        assert!(
            !e.file_name().to_string_lossy().starts_with(".am-copy-"),
            "temp file {:?} left behind",
            e.file_name()
        );
    }
}

#[test]
fn events_outputs_and_snapshots() {
    let events: Arc<Mutex<Vec<ExportEvent>>> = Arc::default();
    let e2 = events.clone();
    let m = Manager::new(
        None,
        Some(Arc::new(move |ev| e2.lock().unwrap().push(ev))),
        Options::default(),
    );
    insert_job(&m, "j1", Phase::Queued);
    m.write().jobs.get_mut("j1").unwrap().job.asset_id = "a1".into();
    m.advance("j1", Phase::Downloading, 10);
    m.set_output("j1", "/out/x.m4a");
    m.advance("j1", Phase::Done, 100);
    m.fail("j1", "late"); // terminal: ignored
    {
        let ev = events.lock().unwrap();
        assert!(
            ev.len() == 2
                && ev[0].phase == Phase::Downloading
                && ev[1].phase == Phase::Done
                && ev[1].output == "/out/x.m4a"
                && ev[1].percent == 100
                && ev[1].asset_id == "a1",
            "events = {ev:?}"
        );
    }
    assert_eq!(m.get("j1").unwrap().output, "/out/x.m4a");
    assert!(m.get("missing").is_none(), "unknown id");
    let mut list = m.list();
    assert!(list.len() == 1 && list[0].id == "j1", "{list:?}");
    list[0].output = "tampered".into();
    assert_eq!(
        m.get("j1").unwrap().output,
        "/out/x.m4a",
        "list and get must return copies"
    );
    m.stop();
}

#[test]
fn a_concurrent_cancel_and_retry_of_a_failed_job_is_safe() {
    let m = bare();
    *m.run.lock().unwrap() = Some(Arc::new(|m, item| m.fail(&item.job.id, "boom")));
    m.start_worker();
    let j = m
        .enqueue(ExportRequest {
            asset_id: "a".into(),
            output_dir: out_dir(),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if m.get(&j.id).is_some_and(|g| g.phase == Phase::Failed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut hs = Vec::new();
    for _ in 0..8 {
        let (a, b, id) = (m.clone(), m.clone(), j.id.clone());
        let id2 = id.clone();
        hs.push(std::thread::spawn(move || {
            a.cancel(&id);
        }));
        hs.push(std::thread::spawn(move || {
            b.retry(&id2, "t", "m");
        }));
    }
    for h in hs {
        h.join().unwrap();
    }
    for got in m.list() {
        assert!(!got.id.is_empty(), "a job lost its identity");
    }
    assert!(
        m.retry("no-such-job", "t", "m").is_none(),
        "retrying an unknown job must fail"
    );
    m.queue.close();
}

/// A server that reads a request and then says nothing until `release` drops.
fn silent_server() -> (String, std::sync::mpsc::Sender<()>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (tx, rx) = channel::<()>();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for c in l.incoming().flatten() {
            held.push(c);
            if rx.try_recv().is_err() && held.len() > 8 {
                break;
            }
        }
    });
    (url, tx)
}

#[test]
fn an_artwork_download_is_bounded_and_cancellable() {
    use crate::tagger::{MAX_ARTWORK_BYTES, artwork_client, download_artwork_bytes, fetch_artwork_url};
    let (big, _) = crate::ffmpeg_tests::art_server(200, "image/jpeg", vec![0u8; MAX_ARTWORK_BYTES + 1024]);
    assert!(
        fetch_artwork_url(&artwork_client(), &Context::background(), &big).is_err(),
        "an oversized artwork response was accepted"
    );

    let (slow, _keep) = silent_server();
    let (ctx, c) = Context::background().with_cancel();
    let (tx, done) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(download_artwork_bytes(&artwork_client(), &ctx, &slow, 100).is_err());
    });
    std::thread::sleep(Duration::from_millis(50));
    c.cancel();
    let failed = done
        .recv_timeout(Duration::from_secs(3))
        .expect("cancelling the job did not stop the artwork download");
    assert!(failed, "a cancelled download reported success");
}

#[test]
fn network_share_paths_are_recognised() {
    for p in [
        "\\\\host\\share\\ffmpeg.exe",
        "//host/share/ffmpeg.exe",
        "\\\\?\\UNC\\host\\share\\ffmpeg.exe",
    ] {
        assert!(crate::tools::is_unc(p), "{p}");
    }
    for p in [
        "C:\\tools\\ffmpeg.exe",
        "\\\\?\\C:\\tools\\ffmpeg.exe",
        "/usr/bin/ffmpeg",
        "ffmpeg",
    ] {
        assert!(!crate::tools::is_unc(p), "{p}");
    }
}

#[test]
fn long_names_are_cut_to_a_filesystem_limit_and_keep_their_extension() {
    let long = "é".repeat(200); // 400 bytes
    let p = crate::template::limit_components(&format!("{long}/{long}.m4a"));
    let parts: Vec<&str> = p.split('/').collect();
    assert!(parts.iter().all(|c| c.len() <= 255), "{p}");
    assert!(parts[1].ends_with(".m4a") && std::str::from_utf8(parts[1].as_bytes()).is_ok());
    assert_eq!(crate::template::limit_components("a/b.flac"), "a/b.flac");
    assert_eq!(crate::template::sanitize_path_component("a\u{0}b\nc"), "a_b_c");
}

#[test]
fn windows_volumes_include_network_shares() {
    use crate::fs::volume_len;
    let v = |s: &str| s[..volume_len(s)].to_owned();
    assert_eq!(v("C:\\music\\a"), "C:");
    assert_eq!(v("\\\\?\\C:\\music"), "\\\\?\\C:");
    assert_eq!(v("\\\\nas\\music\\a\\b"), "\\\\nas\\music");
    assert_eq!(v("//nas/music/a"), "//nas/music");
    assert_eq!(v("\\\\?\\UNC\\nas\\music\\a"), "\\\\?\\UNC\\nas\\music");
    assert_eq!(v("\\\\nas"), "");
    assert_eq!(v("\\\\nas\\"), "");
    assert_eq!(v("\\music\\a"), "");
    assert_eq!(v("music"), "");
}

#[test]
fn a_volume_probe_never_slices_inside_a_character() {
    for s in ["Ünï/çødé", "é:\\x", "\\\\é\\é", "日本語/日本語", "\\\\?\\é"] {
        let n = crate::fs::volume_len(s);
        assert!(s.is_char_boundary(n), "{s}");
    }
}

#[test]
fn a_path_component_is_limited_in_bytes_on_a_character_boundary() {
    use crate::template::{MAX_SANITIZED_BYTES, limit_component_bytes, sanitize_path_component};
    let long = "日".repeat(85); // 255 bytes
    let got = sanitize_path_component(&long);
    assert!(got.len() <= MAX_SANITIZED_BYTES && !got.is_empty());
    let with_ext = limit_component_bytes(&format!("{}.m4a", "a".repeat(300)), 200);
    assert_eq!(with_ext.len(), 200);
    assert!(with_ext.ends_with(".m4a"));
    assert_eq!(
        sanitize_path_component("Song title"),
        "Song title",
        "short names are untouched"
    );
}

#[test]
fn an_empty_bracketed_field_leaves_no_brackets() {
    let v = tv(|v| {
        v.title = "Song".into();
        v.quality = "AAC".into();
    });
    let t = FilenameTemplate::from("{title} ({tag}) [{quality}] [{genre}]");
    assert_eq!(render_template(&t, &v), "Song [AAC]");
}
