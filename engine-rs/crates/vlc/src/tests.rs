//! `callbacks_test.go`, `callbacks_eof_test.go`, `player_closed_test.go` and `sync_stutter_test.go`. The tests that need libvlc
//! skip when it cannot be loaded, as Go's do.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bad_apple_vlc_sys::{Opaque, State};

use super::*;

/// `memSource`.
struct Mem(Mutex<Cursor<Vec<u8>>>);

fn mem(d: &[u8]) -> Mem {
    Mem(Mutex::new(Cursor::new(d.to_vec())))
}

impl Source for Mem {
    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.lock().unwrap().read(buf)
    }
    fn seek(&self, offset: u64) -> io::Result<()> {
        self.0.lock().unwrap().seek(SeekFrom::Start(offset)).map(|_| ())
    }
    fn size(&self) -> i64 {
        self.0.lock().unwrap().get_ref().len() as i64
    }
    fn abort(&self) {}
    fn close(&self) {}
}

/// Records how often the player aborts and closes it, and can fail every seek or every read.
#[derive(Default)]
struct Counting {
    data: Vec<u8>,
    pos: Mutex<u64>,
    aborts: AtomicI32,
    closes: AtomicI32,
    seek_err: bool,
    read_err: bool,
}

fn counting(d: &str) -> Arc<Counting> {
    Arc::new(Counting {
        data: d.as_bytes().to_vec(),
        ..Default::default()
    })
}

/// A shared handle to a counting source, given to the player by value.
struct Shared(Arc<Counting>);

impl Source for Shared {
    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let c = &self.0;
        if c.read_err {
            return Err(io::Error::other("download failed"));
        }
        let mut pos = c.pos.lock().unwrap();
        let rest = &c.data[(*pos as usize).min(c.data.len())..];
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        *pos += n as u64;
        Ok(n)
    }
    fn seek(&self, offset: u64) -> io::Result<()> {
        if self.0.seek_err {
            return Err(io::Error::other("seek failed"));
        }
        *self.0.pos.lock().unwrap() = offset;
        Ok(())
    }
    fn size(&self) -> i64 {
        self.0.data.len() as i64
    }
    fn abort(&self) {
        self.0.aborts.fetch_add(1, Ordering::SeqCst);
    }
    fn close(&self) {
        self.0.closes.fetch_add(1, Ordering::SeqCst);
    }
}

/// Never yields data until aborted: models libvlc reading ahead of an in-progress download.
#[derive(Default)]
struct Blocking {
    aborted: Mutex<bool>,
    cv: Condvar,
    closed: AtomicI32,
}

struct BlockingRef(Arc<Blocking>);

impl Source for BlockingRef {
    fn read(&self, _: &mut [u8]) -> io::Result<usize> {
        let mut a = self.0.aborted.lock().unwrap();
        while !*a {
            a = self.0.cv.wait(a).unwrap();
        }
        Err(io::Error::new(io::ErrorKind::UnexpectedEof, "aborted"))
    }
    fn seek(&self, _: u64) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        -1
    }
    fn abort(&self) {
        *self.0.aborted.lock().unwrap() = true;
        self.0.cv.notify_all();
    }
    fn close(&self) {
        self.0.closed.fetch_add(1, Ordering::SeqCst);
    }
}

fn silent_wav(seconds: usize) -> Vec<u8> {
    const RATE: u32 = 48000;
    const CH: u16 = 2;
    const BITS: u16 = 16;
    let data = (RATE as usize) * (CH as usize) * (BITS as usize) / 8 * seconds;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&((36 + data) as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&CH.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * u32::from(CH) * u32::from(BITS) / 8).to_le_bytes());
    b.extend_from_slice(&(CH * BITS / 8).to_le_bytes());
    b.extend_from_slice(&BITS.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data as u32).to_le_bytes());
    b.resize(b.len() + data, 0);
    b
}

fn test_player() -> Option<Player> {
    match Player::new() {
        Ok(p) => {
            p.set_volume(0);
            Some(p)
        }
        Err(e) => {
            eprintln!("libvlc unavailable: {e}");
            None
        }
    }
}

// ── callbacks_test.go ──

#[test]
fn a_source_plays_from_callbacks() {
    let Some(p) = test_player() else { return };
    p.load_source(Box::new(mem(&silent_wav(3)))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let (_, length, state) = p.time();
        if state == "playing" && length > 0 {
            assert!((2500..=3500).contains(&length), "length = {length}ms, want ~3000ms");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (_, length, state) = p.time();
    panic!("never reached playing: state={state} length={length}");
}

#[test]
fn stop_unblocks_a_pending_read() {
    let Some(p) = test_player() else { return };
    let src = Arc::new(Blocking::default());
    p.load_source(Box::new(BlockingRef(src.clone()))).unwrap();
    std::thread::sleep(Duration::from_millis(300)); // let the input thread block in read
    let (tx, rx) = std::sync::mpsc::channel();
    let p = Arc::new(p);
    let p2 = p.clone();
    std::thread::spawn(move || {
        p2.stop();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("stop deadlocked on a blocked read callback");
    assert_eq!(src.closed.load(Ordering::SeqCst), 1, "source not closed after stop");
}

#[test]
fn a_new_source_replaces_the_previous() {
    let Some(p) = test_player() else { return };
    let first = Arc::new(Blocking::default());
    p.load_source(Box::new(BlockingRef(first.clone()))).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let (tx, rx) = std::sync::mpsc::channel();
    let p = Arc::new(p);
    let p2 = p.clone();
    std::thread::spawn(move || {
        let _ = tx.send(p2.load_source(Box::new(mem(&silent_wav(1)))));
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("load_source deadlocked replacing a blocked source")
        .unwrap();
    assert_eq!(first.closed.load(Ordering::SeqCst), 1, "previous source not closed");
}

// ── callbacks_eof_test.go ──

/// libvlc reaching its end only means the track's data ended when the source said so with a clean EOF. A failed read must not
/// look like an end, and a seek must clear it.
#[test]
fn the_data_end_is_told_from_a_read_failure() {
    let cm = CallbackMedia::new(Box::new(mem(b"abcd")));
    let mut buf = [0u8; 8];
    assert_eq!(cm.read(&mut buf), 4, "first read");
    assert!(!cm.ended(), "eof set before the data was exhausted");
    assert!(
        cm.read(&mut buf) == 0 && cm.ended(),
        "read at the end must be 0 with eof set"
    );
    assert!(cm.seek_to(0) == 0 && !cm.ended(), "a seek must clear eof");
    assert_eq!(cm.read(&mut buf), 4, "read after seek");

    let bad = CallbackMedia::new(Box::new(Shared(Arc::new(Counting {
        read_err: true,
        ..Default::default()
    }))));
    assert!(
        bad.read(&mut buf) == -1 && !bad.ended(),
        "a failed read is -1 and not an end"
    );
}

// ── player_closed_test.go ──

/// A player with no libvlc media player behind it is what `close` leaves, and what every method must survive.
#[test]
fn a_closed_players_methods_are_safe_no_ops() {
    let p = Player::closed(100);
    assert!(p.load("http://127.0.0.1/x").unwrap_err().contains("player closed"));

    let src = counting("abc");
    let e = p.load_source(Box::new(Shared(src.clone()))).unwrap_err();
    assert!(e.contains("player closed"), "{e}");
    assert!(
        src.aborts.load(Ordering::SeqCst) == 1 && src.closes.load(Ordering::SeqCst) == 1,
        "a refused source must be aborted and closed exactly once"
    );

    assert_eq!(p.volume(), (100, false), "the last request, not muted");
    assert_eq!(p.time(), (0, 0, "stopped"));
    p.pause();
    p.resume();
    p.set_time(-5);
    p.set_time(1000);
    p.stop();
    p.close();
    p.close(); // closing twice is harmless
}

#[test]
fn volume_is_clamped_and_remembered_without_a_player() {
    let p = Player::closed(0);
    for (i, want) in [(-10, 0), (0, 0), (50, 50), (200, 200), (999, 200)] {
        p.set_volume(i);
        assert_eq!(p.volume().0, want, "set_volume({i})");
    }
}

#[test]
fn source_ended_reflects_the_attached_source() {
    let p = Player::closed(0);
    assert!(!p.source_ended(), "no source attached: not ended");
    let cm = Arc::new(CallbackMedia::new(Box::new(Shared(counting("ab")))));
    p.attach_for_test(&cm);
    assert!(!p.source_ended(), "data not yet exhausted: not ended");
    let mut buf = [0u8; 4];
    cm.read(&mut buf);
    cm.read(&mut buf);
    assert!(p.source_ended(), "a clean EOF must read as ended");
    cm.seek_to(0);
    assert!(!p.source_ended(), "a seek must clear the ended state");
    p.detach_for_test();
}

#[test]
fn the_state_names() {
    // libvlc_state_t: NothingSpecial, Opening, Buffering, Playing, Paused, Stopped, Ended, Error.
    for (raw, want) in [
        (0, "stopped"),
        (1, "opening"),
        (2, "buffering"),
        (3, "playing"),
        (4, "paused"),
        (5, "stopped"),
        (6, "ended"),
        (7, "error"),
        (42, "unknown"),
    ] {
        assert_eq!(State::from_raw(raw).name(), want, "state {raw}");
    }
}

#[test]
fn the_callback_entry_points_over_a_memory_source() {
    let src = counting("0123456789");
    let cm = Arc::new(CallbackMedia::new(Box::new(Shared(src.clone()))));
    let op = Opaque::new(cm.clone());

    assert_eq!(op.read(&mut []), 0, "a zero-length read");
    assert_eq!(op.seek(4), 0, "seek to 4");
    let mut buf = [0u8; 3];
    assert!(cm.read(&mut buf) == 3 && &buf == b"456", "read after seek: {buf:?}");
    assert_eq!(op.open(), (0, 10), "open reports the size");
    op.close(); // libvlc closing its handle must not release the source: the player owns it
    assert_eq!(
        src.closes.load(Ordering::SeqCst),
        0,
        "the libvlc close callback must not close the source"
    );

    let failing = Arc::new(CallbackMedia::new(Box::new(Shared(Arc::new(Counting {
        seek_err: true,
        ..Default::default()
    })))));
    let fop = Opaque::new(failing);
    assert_eq!(fop.seek(1), -1, "a failing seek");
    assert_eq!(fop.open().0, -1, "open fails when the first seek does");
    fop.release();
    op.release();
}

// ── sync_stutter_test.go ──

/// Whether continuous `set_time` calls (a 100 ms drift-correction loop) block. Needs `TEST_VLC_FILE`, a local H.264 mp4;
/// without it the test skips, as Go's does.
#[test]
fn sync_stutter_needs_a_video_file() {
    let Ok(file) = std::env::var("TEST_VLC_FILE") else {
        eprintln!("TEST_VLC_FILE not set — skipping the VLC sync stutter test");
        return;
    };
    let Some(p) = test_player() else { return };
    p.load(&format!("file://{file}")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        let (pos, _, state) = p.time();
        if state == "playing" && pos > 0 {
            break;
        }
    }
    std::thread::sleep(Duration::from_secs(2));
    let mut durs = Vec::new();
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
        let (cur, _, state) = p.time();
        if state != "playing" {
            continue;
        }
        let t = Instant::now();
        p.set_time(cur + 30);
        durs.push(t.elapsed());
    }
    assert!(
        !durs.is_empty(),
        "no samples collected: VLC never entered the playing state"
    );
    durs.sort();
    eprintln!(
        "set_time latency: p50={:?} max={:?}",
        durs[durs.len() / 2],
        durs[durs.len() - 1]
    );
}
