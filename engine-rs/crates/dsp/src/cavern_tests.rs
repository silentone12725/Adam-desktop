//! `cavern_test.go` and `stream_fake_server_test.go`.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::Source;

use crate::cavern::*;

struct Bytes {
    data: Vec<u8>,
    err: Option<&'static str>,
}

impl Source for Bytes {
    fn stream(&self, _: &Context, w: &mut dyn Write) -> Result<()> {
        w.write_all(&self.data)?;
        match self.err {
            Some(e) => Err(anyhow!("{e}")),
            None => Ok(()),
        }
    }
}

fn bytes(d: &[u8]) -> Arc<dyn Source> {
    Arc::new(Bytes {
        data: d.to_vec(),
        err: None,
    })
}

fn chunk(b: &[u8]) -> Vec<u8> {
    let mut out = (b.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(b);
    out
}

const EOS: [u8; 4] = [0xff; 4];

fn bg() -> Context {
    Context::background()
}

#[test]
fn the_streaming_wav_header() {
    let mut buf = Vec::new();
    write_streaming_wav_header(&mut buf).unwrap();
    let h = &buf;
    let u16_at = |o: usize| u16::from_le_bytes(h[o..o + 2].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(h[o..o + 4].try_into().unwrap());
    assert!(
        h.len() == 44 && &h[0..4] == b"RIFF" && &h[8..12] == b"WAVE" && &h[36..40] == b"data",
        "not a RIFF/WAVE header: {h:?}"
    );
    assert!(
        u16_at(20) == 3 && u16_at(22) == 2 && u32_at(24) == 48000 && u16_at(34) == 32,
        "header must describe 48 kHz stereo float32"
    );
    assert!(
        u32_at(28) == 48000 * 2 * 4 && u16_at(32) == 8,
        "byte rate / block align inconsistent with the format"
    );
    assert!(
        u32_at(4) == 0xFFFF_FFFF && u32_at(40) == 0xFFFF_FFFF,
        "sizes must be open-ended for a live stream"
    );
}

#[test]
fn read_socket_copies_chunks_until_the_end_marker() {
    let (client, mut server) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let mut wire = chunk(b"abc");
        wire.extend(chunk(b"defg"));
        wire.extend(EOS);
        server.write_all(&wire).unwrap();
    });
    let mut out = Vec::new();
    read_socket(&bg(), &client, &mut out).unwrap();
    assert_eq!(out, b"abcdefg");
}

#[test]
fn read_socket_errors() {
    let oversized = (MAX_CHUNK as u32 + 1).to_le_bytes().to_vec();
    let mut truncated_data = 10u32.to_le_bytes().to_vec();
    truncated_data.push(b'x');
    for (name, wire) in [
        ("truncated length", vec![0x01u8, 0x00]),
        ("truncated data", truncated_data),
        ("oversized chunk", oversized),
    ] {
        let (client, mut server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let _ = server.write_all(&wire);
        });
        assert!(
            read_socket(&bg(), &client, &mut io::sink()).is_err(),
            "{name}: want an error"
        );
    }
    let (ctx, c) = bg().with_cancel();
    c.cancel();
    let (client, _server) = UnixStream::pair().unwrap();
    let e = read_socket(&ctx, &client, &mut io::sink()).unwrap_err();
    assert_eq!(e.to_string(), "context canceled");
}

#[test]
fn feed_socket_frames_the_input_and_ends_with_the_marker() {
    let (client, mut server) = UnixStream::pair().unwrap();
    let payload = vec![7u8; 10000]; // more than one 4 KiB read
    let p2 = payload.clone();
    let done = std::thread::spawn(move || {
        let r = feed_socket(&bg(), &client, &*bytes(&p2));
        drop(client);
        r
    });
    let mut raw = Vec::new();
    server.read_to_end(&mut raw).unwrap();
    done.join().unwrap().unwrap();
    let (mut got, mut rest) = (Vec::new(), &raw[..]);
    loop {
        let n = i32::from_le_bytes(rest[..4].try_into().unwrap());
        rest = &rest[4..];
        if n < 0 {
            break;
        }
        got.extend_from_slice(&rest[..n as usize]);
        rest = &rest[n as usize..];
    }
    assert!(
        got == payload && rest.is_empty(),
        "framed {} bytes ({} trailing), want {}",
        got.len(),
        rest.len(),
        payload.len()
    );
}

#[test]
fn feed_socket_reports_a_source_error() {
    let (client, mut server) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = server.read_to_end(&mut s);
    });
    let src = Bytes {
        data: b"x".to_vec(),
        err: Some("cdn failed"),
    };
    let e = feed_socket(&bg(), &client, &src).unwrap_err();
    assert_eq!(e.to_string(), "cdn failed");
}

#[test]
fn ensure_hrtf_enables_the_headphone_virtualizer() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join(".config/Cavern/Save.dat");
    ensure_hrtf_in(home.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        MINIMAL_SAVE_DAT,
        "an absent Save.dat must be created"
    );

    std::fs::write(&path, "2\n0\nFalse\n").unwrap();
    ensure_hrtf_in(home.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        MINIMAL_SAVE_DAT,
        "a Save.dat with the virtualizer off must be rewritten"
    );

    let custom = "6\n1\n2\nTrue\n";
    std::fs::write(&path, custom).unwrap();
    ensure_hrtf_in(home.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        custom,
        "a user's Save.dat with the virtualizer on must be left alone"
    );
}

#[test]
fn the_binary_is_found_by_env_then_path() {
    assert_eq!(
        cavern_binary_in(Some("/opt/cavern/CavernPipeServer"), None).as_deref(),
        Some("/opt/cavern/CavernPipeServer"),
        "$ADAM_CAVERN must take precedence"
    );
    let empty = tempfile::tempdir().unwrap();
    assert!(
        cavern_binary_in(Some(""), Some(empty.path().as_os_str())).is_none(),
        "no binary on PATH must report unavailable"
    );
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("CavernPipeServer");
    std::fs::write(&bin, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(
        cavern_binary_in(None, Some(d.path().as_os_str())).as_deref(),
        Some(bin.to_str().unwrap())
    );
}

#[test]
fn streaming_without_a_server_is_not_found() {
    let home = tempfile::tempdir().unwrap();
    let mut s = CavernSource::new(bytes(b""));
    s.home = Some(home.path().into());
    // With no $ADAM_CAVERN and an empty PATH there is no binary: the lookup is what the real source does.
    let empty = tempfile::tempdir().unwrap();
    if cavern_binary_in(None, Some(empty.path().as_os_str())).is_none() && !is_available() {
        let e = s.stream(&bg(), &mut io::sink()).unwrap_err();
        assert!(e.to_string().contains("not found"), "got {e}");
    }
}

// ── stream_fake_server_test.go: this test binary doubles as the server ──

/// When `FAKE_CAVERN` is set this test serves the Unix socket the real server would, so `stream` can be exercised end to end
/// without .NET. It is how the spawned child runs; in a normal run it returns at once.
///
/// - `echo`: returns each input chunk as PCM, then the end-of-stream marker
/// - `hang`: accepts the connection and never answers
/// - `exit`: exits without opening the socket
#[test]
fn fake_cavern_server() {
    let Ok(mode) = std::env::var("FAKE_CAVERN") else { return };
    std::process::exit(run_fake_server(&mode));
}

fn run_fake_server(mode: &str) -> i32 {
    use std::os::unix::net::UnixListener;
    if mode == "exit" {
        return 3;
    }
    let tmp = std::env::var("TMPDIR").unwrap_or_default();
    let Ok(ln) = UnixListener::bind(std::path::Path::new(&tmp).join(PIPE_NAME)) else {
        return 2;
    };
    let Ok((mut conn, _)) = ln.accept() else { return 2 };
    let mut hdr = [0u8; 8];
    if conn.read_exact(&mut hdr).is_err()
        || hdr[0] != 32
        || hdr[1] != 1
        || u16::from_le_bytes([hdr[2], hdr[3]]) != 2
        || u32::from_le_bytes(hdr[4..8].try_into().unwrap()) != 1024
    {
        return 4; // the handshake is part of the protocol
    }
    if mode == "hang" {
        std::thread::sleep(Duration::from_secs(60));
        return 0;
    }
    loop {
        let mut lb = [0u8; 4];
        if conn.read_exact(&mut lb).is_err() {
            return 5;
        }
        let n = i32::from_le_bytes(lb);
        if n < 0 {
            let _ = conn.write_all(&[0xFF; 4]); // end of stream
            return 0;
        }
        let mut data = vec![0u8; n as usize];
        if conn.read_exact(&mut data).is_err() {
            return 5;
        }
        let _ = conn.write_all(&lb);
        let _ = conn.write_all(&data);
    }
}

fn with_fake_server(mode: &str, inner: Arc<dyn Source>) -> (CavernSource, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let mut s = CavernSource::new(inner);
    s.home = Some(home.path().into());
    s.binary = Some(std::env::current_exe().unwrap().to_string_lossy().into_owned());
    s.server_args = [
        "--exact",
        "cavern_tests::fake_cavern_server",
        "--nocapture",
        "--test-threads=1",
    ]
    .map(String::from)
    .to_vec();
    s.server_env = vec![("FAKE_CAVERN".into(), mode.into())];
    (s, home)
}

#[test]
fn a_stream_runs_end_to_end_through_the_server() {
    let input: Vec<u8> = b"ec3-frame-".repeat(1000); // larger than one 4096-byte feed chunk
    let (s, _home) = with_fake_server("echo", bytes(&input));
    let mut out = Vec::new();
    s.stream(&bg(), &mut out).unwrap();
    assert!(
        out.len() >= 44
            && &out[..4] == b"RIFF"
            && &out[8..12] == b"WAVE"
            && u32::from_le_bytes(out[40..44].try_into().unwrap()) == 0xFFFF_FFFF,
        "the output must start with an open-ended WAV header"
    );
    assert!(
        out[44..] == input[..],
        "the PCM the server returns must follow the header unchanged ({} bytes, want {})",
        out.len() - 44,
        input.len()
    );
}

#[test]
fn a_server_that_never_appears_is_an_error() {
    let (s, _home) = with_fake_server("exit", bytes(b"x"));
    let (ctx, _c) = bg().with_timeout(Duration::from_millis(400));
    let e = s.stream(&ctx, &mut io::sink()).unwrap_err().to_string();
    assert!(e.contains("deadline exceeded") || e.contains("socket"), "got {e}");
}

#[test]
fn a_cancelled_context_stops_the_stream() {
    let (s, _home) = with_fake_server("hang", bytes(b"x"));
    let (ctx, c) = bg().with_cancel();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(s.stream(&ctx, &mut io::sink()).is_err());
    });
    std::thread::sleep(Duration::from_millis(500));
    let t = Instant::now();
    c.cancel();
    let failed = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("stream did not return after the context was cancelled; the server process would leak");
    assert!(failed, "a cancelled stream must report an error");
    assert!(t.elapsed() < Duration::from_secs(5));
}

struct ErrWriter;

impl Write for ErrWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failing_writer_is_an_error() {
    let (s, _home) = with_fake_server("echo", bytes(b"x"));
    assert!(
        s.stream(&bg(), &mut ErrWriter).is_err(),
        "a writer that fails must be an error"
    );
}

/// The real CavernPipeServer sends no end marker: after our end marker it stops and closes the connection (`PipeHandler`
/// breaks out of its loop on `-1`). That close is the end of the stream when the end marker went out, and a dead server
/// when it did not.
#[test]
fn a_server_that_closes_after_our_end_marker_ends_the_stream_cleanly() {
    use std::sync::atomic::AtomicBool;
    let run = |ended: bool, wire: Vec<u8>| {
        let (client, mut server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let _ = server.write_all(&wire);
            // dropping the socket closes the connection
        });
        let mut out = Vec::new();
        let r = read_socket_ending(&bg(), &client, &mut out, &AtomicBool::new(ended));
        (r, out)
    };
    let mut wire = chunk(b"abc");
    wire.extend(chunk(b"defg"));
    let (r, out) = run(true, wire.clone());
    r.unwrap();
    assert_eq!(out, b"abcdefg");
    // before the end marker was sent, a close is a server that died
    assert!(run(false, wire.clone()).0.is_err());
    // a close in the middle of a chunk is an error either way
    let mut cut = chunk(b"abc");
    cut.extend([5u8, 0, 0, 0, b'x']);
    assert!(run(true, cut).0.is_err());
    // and an explicit end marker still ends it
    let mut marked = chunk(b"ab");
    marked.extend(EOS);
    assert_eq!(run(false, marked).1, b"ab");
}

#[test]
fn feeding_marks_the_end_only_after_the_marker_is_written() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (client, mut server) = UnixStream::pair().unwrap();
    let ended = AtomicBool::new(false);
    feed_socket_marking(&bg(), &client, &*bytes(b"xyz"), &ended).unwrap();
    assert!(ended.load(Ordering::SeqCst));
    drop(client);
    let mut all = Vec::new();
    server.read_to_end(&mut all).unwrap();
    assert!(all.ends_with(&EOS));
}

#[test]
fn the_speaker_layouts_match_cavern() {
    // channel counts index Cavern's HomeStandardMatrix: 6, 8, 10 and 12 channels
    let got: Vec<(&str, u16, u32)> = Layout::ALL
        .into_iter()
        .map(|l| (l.name(), l.channels(), l.wav_mask()))
        .collect();
    assert_eq!(
        got,
        [
            ("binaural", 2, 0x3),
            ("5.1", 6, 0x60F),
            ("7.1", 8, 0x63F),
            ("7.1.2", 10, 0x563F),
            ("7.1.4", 12, 0x2D63F),
        ]
    );
    for l in Layout::ALL {
        assert_eq!(Layout::parse(l.name()), Some(l));
        assert_eq!(l.wav_mask().count_ones() as u16, l.channels(), "{}", l.name());
    }
    assert_eq!(Layout::parse("9.1.6"), None);
}

#[test]
fn the_save_dat_of_a_layout_is_what_cavern_reads() {
    assert_eq!(Layout::Binaural.save_dat(), MINIMAL_SAVE_DAT);
    let s = Layout::S712.save_dat();
    let lines: Vec<&str> = s.lines().collect();
    // count, 3 lines per channel, environment type, three size values, the virtualizer flag
    assert_eq!(lines[0], "10");
    assert_eq!(lines.len(), 1 + 3 * 10 + 1 + 3 + 1);
    assert_eq!(&lines[1..4], ["0", "-30", "False"], "front left");
    assert_eq!(&lines[10..13], ["0", "0", "True"], "the LFE channel");
    assert_eq!(
        &lines[25..28],
        ["-45", "-70", "False"],
        "top front left: elevation, azimuth"
    );
    assert_eq!(
        lines.last(),
        Some(&"False"),
        "no headphone virtualizer in a speaker layout"
    );
}

#[test]
fn a_speaker_layout_has_an_extensible_wav_header() {
    let mut b = Vec::new();
    write_streaming_wav_header_for(&mut b, Layout::S714).unwrap();
    assert_eq!(b.len(), 68);
    assert_eq!(&b[0..4], b"RIFF");
    assert_eq!(u16::from_le_bytes([b[20], b[21]]), 0xFFFE);
    assert_eq!(u16::from_le_bytes([b[22], b[23]]), 12);
    assert_eq!(u32::from_le_bytes([b[40], b[41], b[42], b[43]]), 0x2D63F);
    assert_eq!(u32::from_le_bytes([b[28], b[29], b[30], b[31]]), 48000 * 12 * 4);
    assert_eq!(&b[60..64], b"data");
    assert_eq!(b[44], 3, "the float subformat");
    let mut st = Vec::new();
    write_streaming_wav_header_for(&mut st, Layout::Binaural).unwrap();
    let mut plain = Vec::new();
    write_streaming_wav_header(&mut plain).unwrap();
    assert_eq!(st, plain);
}

/// Against a real CavernPipeServer: `ADAM_CAVERN` is the server and `ADAM_TEST_EC3` an E-AC-3 file (a 7.1 bed will do).
/// Every layout must give a WAV header with its channel count and whole frames of audible float32 samples.
#[test]
#[ignore = "needs a built CavernPipeServer and an E-AC-3 file"]
fn every_layout_renders_through_the_real_server() {
    let (Some(bin), Some(file)) = (std::env::var_os("ADAM_CAVERN"), std::env::var_os("ADAM_TEST_EC3")) else {
        panic!("set ADAM_CAVERN and ADAM_TEST_EC3");
    };
    let data = std::fs::read(file).unwrap();
    for l in Layout::ALL {
        let home = tempfile::tempdir().unwrap();
        let mut src = CavernSource::new(bytes(&data)).with_layout(l);
        src.home = Some(home.path().to_path_buf());
        src.binary = Some(bin.to_string_lossy().into_owned());
        let mut out = Vec::new();
        src.stream(&Context::background(), &mut out)
            .unwrap_or_else(|e| panic!("{}: {e:#}", l.name()));
        let hlen = if l == Layout::Binaural { 44 } else { 68 };
        assert!(out.len() > hlen, "{}: no audio", l.name());
        let ch = u16::from_le_bytes([out[22], out[23]]);
        assert_eq!(ch, l.channels(), "{}", l.name());
        let pcm = &out[hlen..];
        let frame = usize::from(ch) * 4;
        assert_eq!(pcm.len() % frame, 0, "{}: whole frames", l.name());
        let peak = pcm
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b).abs())
            .fold(0f32, f32::max);
        let secs = pcm.len() as f64 / frame as f64 / 48000.0;
        eprintln!("{}: {} ch, {:.2} s, peak {:.3}", l.name(), ch, secs, peak);
        assert!(peak > 0.01, "{}: silent", l.name());
    }
}
