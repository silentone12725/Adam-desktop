//! Port of `engine/utils/aacstream/radio.go`: live radio (Apple Music 1 and the other live stations), an HLS live playlist
//! of CMAF AAC segments encrypted with Widevine (cbcs). The key is asked of the station's key server and it rotates every
//! few segments, so each segment is decrypted with the key of the `EXT-X-KEY` line in force for it.
//!
//! [`RadioStream`] is a live fMP4 byte stream (one init segment, then fragments until it is stopped) that a player reads
//! through [`LiveReader`], which can seek anywhere inside what it still holds.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::{Canceller, Context};
use bad_apple_core::gourl;
use bad_apple_http::{HttpClient, HttpResponse};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::stream::decrypt_mp4_streaming_opt;
use crate::wv::KEY_TYPE_CONTENT;
use crate::wv::identity::{init_constants, new_default_cdm};

const WIDEVINE_KEYFORMAT: &str = "urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed";
/// The most a playlist, segment or licence answer may be.
const MAX_BODY: u64 = 32 << 20;
/// Bytes kept behind the reader (a player that has to look back a little: the AAC reader re-reads its packets by offset).
const KEEP_BEHIND: usize = 4 << 20;
/// The producer waits when the reader is this far behind it (a paused station): the stream resumes where it stopped.
const MAX_AHEAD: usize = 16 << 20;
/// How long between two reads of the live playlist.
const POLL: Duration = Duration::from_secs(4);
/// A live station is one long run of requests, so a single failed one is asked again, from a fresh playlist, after a
/// growing pause. This many failures in a row end the stream.
const RETRIES: u32 = 5;
const RETRY_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });

/// One media segment with the key line and init map that apply to it.
#[derive(Debug, Clone, PartialEq)]
pub struct RadioSegment {
    pub seq: u64,
    pub uri: String,
    pub init_uri: String,
    /// Base64 of the whole `pssh` box.
    pub pssh: String,
    /// The `data:` URI, as the key server wants it.
    pub key_uri: String,
    pub duration: f64,
}

fn resolve(base: &str, reference: &str) -> String {
    gourl::parse(base)
        .and_then(|b| b.parse(reference))
        .map_or_else(|_| reference.to_owned(), |u| u.string())
}

/// The value of attribute `name` (`NAME="value"`) in an HLS tag line.
fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let pat = format!("{name}=\"");
    let mut from = 0;
    while let Some(i) = line[from..].find(&pat) {
        let at = from + i;
        // a whole attribute name, not the tail of another ("KEYFORMAT" holds no "URI=")
        if at == 0 || matches!(line.as_bytes()[at - 1], b':' | b',') {
            let rest = &line[at + pat.len()..];
            return rest.find('"').map(|e| &rest[..e]);
        }
        from = at + pat.len();
    }
    None
}

/// `parseRadioMedia`: the media segments of a live playlist (none without an `EXT-X-MEDIA-SEQUENCE`).
pub fn parse_radio_media(base: &str, text: &str) -> Vec<RadioSegment> {
    let (mut out, mut seq, mut have_seq) = (Vec::new(), 0u64, false);
    let (mut pssh, mut key_uri, mut init_uri) = (String::new(), String::new(), String::new());
    let mut dur = 0f64;
    for line in text.split('\n') {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            if let Ok(n) = v.trim().parse() {
                seq = n;
                have_seq = true;
            }
        } else if line.starts_with("#EXT-X-KEY:") {
            if attr(line, "KEYFORMAT") == Some(WIDEVINE_KEYFORMAT)
                && let Some(uri) = attr(line, "URI")
                && let Some((_, b64)) = uri
                    .strip_prefix("data:text/plain;")
                    .and_then(|r| r.split_once("base64,"))
            {
                key_uri = uri.to_owned();
                pssh = b64.to_owned();
            }
        } else if line.starts_with("#EXT-X-MAP:") {
            if let Some(u) = attr(line, "URI") {
                init_uri = resolve(base, u);
            }
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            dur = v.split(',').next().unwrap_or("").trim().parse().unwrap_or(0.0);
        } else if !line.is_empty() && !line.starts_with('#') {
            if have_seq {
                out.push(RadioSegment {
                    seq,
                    uri: resolve(base, line),
                    init_uri: init_uri.clone(),
                    pssh: pssh.clone(),
                    key_uri: key_uri.clone(),
                    duration: dur,
                });
            }
            seq += 1;
        }
    }
    out
}

/// What Apple's play/assets endpoint answers for a station.
#[derive(Debug, Clone, PartialEq)]
pub struct RadioAssets {
    pub playlist_url: String,
    pub key_server_url: String,
}

fn escape(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn read_limited(r: HttpResponse, what: &str) -> Result<Vec<u8>> {
    let status = r.status;
    let mut body = Vec::new();
    r.body.take(MAX_BODY).read_to_end(&mut body)?;
    if status != 200 {
        bail!("GET {what}: HTTP {status}");
    }
    Ok(body)
}

fn get(http: &dyn HttpClient, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
    let r = http.get(ctx, url, headers)?;
    read_limited(r, url.split('?').next().unwrap_or(url))
}

/// `FetchRadioAssets`: asks for the stream of a live station.
pub fn fetch_radio_assets(
    http: &dyn HttpClient,
    ctx: &Context,
    station_id: &str,
    station_hash: &str,
    token: &str,
    mut_: &str,
    drm: bool,
) -> Result<RadioAssets> {
    let mut q = format!(
        "format=stream&hasDrm={drm}&id={}&kind=radioStation&mediaType=0&keyFormat=web",
        escape(station_id)
    );
    if !station_hash.is_empty() {
        q.push_str(&format!("&stationHash={}", escape(station_hash)));
    }
    let auth = format!("Bearer {token}");
    let body = get(
        http,
        ctx,
        &format!("https://amp-api.music.apple.com/v1/play/assets?{q}"),
        &[
            ("Authorization", auth.as_str()),
            ("Media-User-Token", mut_),
            ("Origin", "https://music.apple.com"),
        ],
    )?;
    let v: Value = serde_json::from_slice(&body).map_err(|_| anyhow!("radio assets: no stream for {station_id}"))?;
    let a = v["results"]["assets"]
        .get(0)
        .ok_or_else(|| anyhow!("radio assets: no stream for {station_id}"))?;
    Ok(RadioAssets {
        playlist_url: a["url"].as_str().unwrap_or("").to_owned(),
        key_server_url: a["keyServerUrl"].as_str().unwrap_or("").to_owned(),
    })
}

/// `radioKey`: asks the station's key server for the content key of one `pssh`.
pub fn radio_key(
    http: &dyn HttpClient,
    ctx: &Context,
    key_server: &str,
    pssh_b64: &str,
    key_uri: &str,
    token: &str,
    mut_: &str,
) -> Result<Vec<u8>> {
    init_constants();
    let pssh = STANDARD.decode(pssh_b64)?;
    let cdm = new_default_cdm(&pssh)?;
    let lr = cdm.get_license_request()?;
    let body = json!({
        "challenge": STANDARD.encode(&lr), "uri": key_uri, "key-system": "com.widevine.alpha", "event": "beats1",
    })
    .to_string();
    let auth = format!("Bearer {token}");
    let mut resp = http.post(
        ctx,
        key_server,
        &[
            ("Authorization", auth.as_str()),
            ("X-Apple-Music-User-Token", mut_),
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("X-Apple-Renewal", "true"),
            ("Origin", "https://music.apple.com"),
        ],
        body.as_bytes(),
    )?;
    let mut rb = Vec::new();
    (&mut resp.body).take(1 << 20).read_to_end(&mut rb)?;
    let v: Value = serde_json::from_slice(&rb).unwrap_or(Value::Null);
    let Some(license) = v["license"].as_str().filter(|l| !l.is_empty()) else {
        bail!(
            "radio licence refused (HTTP {}, code {})",
            resp.status,
            v["errorCode"].as_i64().unwrap_or(0)
        );
    };
    let lb = STANDARD.decode(license)?;
    let keys = cdm
        .get_license_keys(&lr, &lb)
        .map_err(|e| anyhow!("radio licence: {e}"))?;
    keys.iter()
        .find(|k| k.key_type == KEY_TYPE_CONTENT && k.value.len() == 16)
        .map(|k| k.value.clone())
        .ok_or_else(|| anyhow!("radio licence has no content key"))
}

// ── the live byte stream ──

#[derive(Default)]
struct State {
    data: Vec<u8>,
    /// The stream offset of `data[0]`.
    base: u64,
    /// The furthest offset a reader has reached.
    read: u64,
    done: bool,
    err: Option<String>,
    /// Keep every byte and never hold the writer back (a finite download that is played and sought in).
    retain_all: bool,
}

/// A growing byte buffer with one writer and any number of readers: what a live stream, or a download that a player
/// reads while it arrives, is held in. See [`LiveReader`].
pub struct LiveBuffer {
    st: Mutex<State>,
    cv: Condvar,
}

impl LiveBuffer {
    /// An empty buffer. `retain_all` keeps everything written (a finite stream a player seeks in); otherwise the bytes far
    /// behind the reader are let go and the writer waits when the reader falls far behind (a live stream).
    pub fn new(retain_all: bool) -> Arc<LiveBuffer> {
        Arc::new(LiveBuffer {
            st: Mutex::new(State {
                retain_all,
                ..State::default()
            }),
            cv: Condvar::new(),
        })
    }

    /// The writing side; `ctx` ends a wait for room.
    pub fn writer(self: &Arc<Self>, ctx: Context) -> LiveWriter {
        LiveWriter {
            live: self.clone(),
            ctx,
        }
    }

    pub fn reader(self: &Arc<Self>) -> LiveReader {
        LiveReader {
            live: self.clone(),
            pos: 0,
        }
    }

    /// Why the buffer ended, when it ended with a failure.
    pub fn error(&self) -> Option<String> {
        self.lock().err.clone()
    }

    /// How many bytes were written so far.
    pub fn written(&self) -> u64 {
        let g = self.lock();
        g.base + g.data.len() as u64
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ends the data: readers see the end (or `err`) once they have read what was written. A later call changes nothing.
    pub fn finish(&self, err: Option<String>) {
        let mut g = self.lock();
        if !g.done {
            g.err = err;
            g.done = true;
        }
        self.cv.notify_all();
    }
}

/// The producer's side: what the decryptor writes.
pub struct LiveWriter {
    live: Arc<LiveBuffer>,
    ctx: Context,
}

impl Write for LiveWriter {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        let mut g = self.live.lock();
        // A reader that is far behind (a paused station) holds the producer back; stopping ends the wait.
        while !g.retain_all
            && !g.done
            && self.ctx.err().is_none()
            && g.data.len() > MAX_AHEAD
            && g.base + (g.data.len() as u64) > g.read + MAX_AHEAD as u64
        {
            let (ng, _) = self
                .live
                .cv
                .wait_timeout(g, Duration::from_millis(200))
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
        g.data.extend_from_slice(p);
        self.live.cv.notify_all();
        Ok(p.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A live station as a byte stream of decrypted fMP4. Dropping it stops the fetching.
pub struct RadioStream {
    live: Arc<LiveBuffer>,
    cancel: Canceller,
}

/// A reader over a [`RadioStream`]: blocks until the bytes arrive, seeks within what is still held (everything from a few
/// MiB behind the furthest read), and reads `Ok(0)` once the stream has ended or been aborted.
pub struct LiveReader {
    live: Arc<LiveBuffer>,
    pos: u64,
}

impl RadioStream {
    /// `StartRadio`: begins fetching and decrypting a station. `parent` is the context the stream outlives requests with.
    pub fn start(
        parent: &Context,
        http: Arc<dyn HttpClient>,
        station_id: &str,
        station_hash: &str,
        token: &str,
        mut_: &str,
    ) -> Result<Arc<RadioStream>> {
        let (ctx, cancel) = parent.with_cancel();
        let assets = fetch_radio_assets(&*http, &ctx, station_id, station_hash, token, mut_, true)?;
        if assets.playlist_url.is_empty() || assets.key_server_url.is_empty() {
            bail!("radio assets: no stream for {station_id}");
        }
        let live = LiveBuffer::new(false);
        let (l, c) = (live.clone(), ctx.clone());
        let (token, mut_) = (token.to_owned(), mut_.to_owned());
        std::thread::Builder::new().name("adam-radio".into()).spawn(move || {
            let r = run(&*http, &c, &l, &assets, &token, &mut_);
            if c.err().is_some() {
                l.finish(None);
            } else {
                l.finish(r.err().map(|e| e.to_string()));
            }
            eprintln!("[radio] stream stopped");
        })?;
        Ok(Arc::new(RadioStream { live, cancel }))
    }

    pub fn reader(&self) -> LiveReader {
        self.live.reader()
    }

    /// Why the stream ended, when it ended with a failure.
    pub fn error(&self) -> Option<String> {
        self.live.error()
    }

    /// Stops the fetching and wakes every reader (they see the end of the data). Safe from any thread, while a read blocks.
    pub fn abort(&self) {
        self.cancel.cancel();
        self.live.finish(None);
    }
}

impl Drop for RadioStream {
    fn drop(&mut self) {
        self.live.finish(None);
    }
}

impl Read for LiveReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut g = self.live.lock();
        loop {
            if self.pos < g.base {
                return Err(io::Error::other("behind what the live stream still holds"));
            }
            let off = (self.pos - g.base) as usize;
            if off < g.data.len() {
                let n = buf.len().min(g.data.len() - off);
                buf[..n].copy_from_slice(&g.data[off..off + n]);
                self.pos += n as u64;
                g.read = g.read.max(self.pos);
                // Let go of what is far behind.
                let drop_to = g.read.saturating_sub(KEEP_BEHIND as u64);
                if !g.retain_all && drop_to > g.base + (KEEP_BEHIND as u64) {
                    let cut = (drop_to - g.base) as usize;
                    g.data.drain(..cut);
                    g.base += cut as u64;
                }
                self.live.cv.notify_all();
                return Ok(n);
            }
            if g.done {
                return match &g.err {
                    Some(e) => Err(io::Error::other(e.clone())),
                    None => Ok(0),
                };
            }
            g = self.live.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Seek for LiveReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let g = self.live.lock();
        let target = match to {
            SeekFrom::Start(o) => Some(o),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(_) => {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "a live stream has no end"));
            }
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        if target < g.base {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "behind what the live stream still holds",
            ));
        }
        self.pos = target;
        Ok(target)
    }
}

fn run(
    http: &dyn HttpClient,
    ctx: &Context,
    live: &Arc<LiveBuffer>,
    assets: &RadioAssets,
    token: &str,
    mut_: &str,
) -> Result<()> {
    let mut variant = String::new();
    let (mut next, mut started, mut key, mut key_id, mut wrote_hdr) = (0u64, false, Vec::new(), String::new(), false);
    let mut out = LiveWriter {
        live: live.clone(),
        ctx: ctx.clone(),
    };
    let mut failures = 0;
    while ctx.err().is_none() {
        // One look at the playlist and at the segments that are new in it; true when there will be no more.
        let mut pass = || -> Result<bool> {
            if variant.is_empty() {
                let master = String::from_utf8_lossy(&get(http, ctx, &assets.playlist_url, &[])?).into_owned();
                // The first variant is the higher-rate AAC-LC one.
                variant = master
                    .split('\n')
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with('#'))
                    .map(|l| resolve(&assets.playlist_url, l))
                    .ok_or_else(|| anyhow!("radio: no variant in playlist"))?;
            }
            let text = String::from_utf8_lossy(&get(http, ctx, &variant, &[])?).into_owned();
            let segs = parse_radio_media(&variant, &text);
            if segs.is_empty() {
                bail!("radio: empty playlist");
            }
            // A list with an end is a recording (a radio episode): all of it, once.
            let ended = text.lines().any(|l| l.trim() == "#EXT-X-ENDLIST");
            if !started {
                // Live: a few segments behind the edge, so playback has something to chew on.
                next = if ended {
                    segs[0].seq
                } else {
                    segs[segs.len().saturating_sub(3)].seq
                };
                started = true;
            }
            let from = next;
            for sg in segs.iter().filter(|s| s.seq >= from) {
                if ctx.err().is_some() {
                    return Ok(true);
                }
                if sg.pssh.is_empty() {
                    bail!("radio: segment without a Widevine key line");
                }
                if sg.pssh != key_id || key.is_empty() {
                    key = radio_key(http, ctx, &assets.key_server_url, &sg.pssh, &sg.key_uri, token, mut_)?;
                    key_id.clone_from(&sg.pssh);
                }
                let init = get(http, ctx, &sg.init_uri, &[])?;
                let seg = get(http, ctx, &sg.uri, &[])?;
                decrypt_mp4_streaming_opt(
                    ctx,
                    io::Cursor::new(init).chain(io::Cursor::new(seg)),
                    &key,
                    &mut out,
                    !wrote_hdr,
                )
                .map_err(|e| anyhow!("radio decrypt: {e}"))?;
                wrote_hdr = true;
                next = sg.seq + 1;
                failures = 0;
            }
            Ok(ended)
        };
        match pass() {
            Ok(true) => break,
            Ok(false) => {
                failures = 0;
                let _ = ctx.sleep(POLL);
            }
            Err(e) => {
                failures += 1;
                if failures >= RETRIES {
                    return Err(e);
                }
                key_id.clear();
                let _ = ctx.sleep(RETRY_PAUSE * failures);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYLIST: &str = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:100\n\
#EXT-X-MAP:URI=\"init.mp4\"\n\
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"data:text/plain;charset=UTF-8;base64,QUJD\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\",KEYFORMATVERSIONS=\"1\"\n\
#EXTINF:10.0,\nseg100.m4s\n#EXTINF:9.5 ,\nseg101.m4s\n\
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"data:text/plain;charset=UTF-8;base64,REVG\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"\n\
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://fairplay\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n\
#EXTINF:10.0,\nhttps://cdn.example/x/seg102.m4s\n";

    #[test]
    fn a_live_playlist_gives_each_segment_its_key_line_and_init() {
        let segs = parse_radio_media("https://host.example/a/b/variant.m3u8", PLAYLIST);
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0].seq, 100);
        assert_eq!(segs[0].uri, "https://host.example/a/b/seg100.m4s");
        assert_eq!(segs[0].init_uri, "https://host.example/a/b/init.mp4");
        assert_eq!(segs[0].pssh, "QUJD");
        assert!(segs[0].key_uri.starts_with("data:text/plain;charset=UTF-8;base64,"));
        assert_eq!(segs[1].duration, 9.5);
        // The rotated key applies from its line on; a FairPlay key line does not replace it.
        assert_eq!((segs[2].seq, segs[2].pssh.as_str()), (102, "REVG"));
        assert_eq!(segs[2].uri, "https://cdn.example/x/seg102.m4s");
    }

    #[test]
    fn a_playlist_without_a_sequence_has_no_segments() {
        assert!(parse_radio_media("https://h/p.m3u8", "#EXTM3U\n#EXTINF:5,\na.m4s\n").is_empty());
    }

    #[test]
    fn attributes_match_whole_names() {
        let l = "#EXT-X-KEY:KEYFORMAT=\"k\",URI=\"u\"";
        assert_eq!(attr(l, "URI"), Some("u"));
        assert_eq!(attr(l, "KEYFORMAT"), Some("k"));
        assert_eq!(attr("#EXT-X-MAP:XURI=\"a\"", "URI"), None);
    }

    fn live() -> (Arc<LiveBuffer>, LiveReader) {
        let l = LiveBuffer::new(false);
        let r = l.reader();
        (l, r)
    }

    #[test]
    fn a_reader_blocks_for_bytes_seeks_back_and_sees_the_end() {
        let (l, mut r) = live();
        let mut w = LiveWriter {
            live: l.clone(),
            ctx: Context::background(),
        };
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            w.write_all(b"hello ").unwrap();
            w.write_all(b"world").unwrap();
            l.finish(None);
        });
        let mut s = String::new();
        r.read_to_string(&mut s).unwrap();
        t.join().unwrap();
        assert_eq!(s, "hello world");
        r.seek(SeekFrom::Start(6)).unwrap();
        let mut b = [0u8; 5];
        r.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"world");
        assert!(r.seek(SeekFrom::End(0)).is_err());
    }

    #[test]
    fn a_buffer_that_retains_all_can_be_sought_back_to_the_start() {
        let l = LiveBuffer::new(true);
        let mut w = l.writer(Context::background());
        let mut r = l.reader();
        let chunk = vec![3u8; 1 << 20];
        for _ in 0..12 {
            w.write_all(&chunk).unwrap();
            let mut sink = vec![0u8; 1 << 20];
            r.read_exact(&mut sink).unwrap();
        }
        assert_eq!(l.written(), 12 << 20);
        assert_eq!(r.seek(SeekFrom::Start(0)).unwrap(), 0);
        let mut b = [0u8; 4];
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, [3; 4]);
    }

    #[test]
    fn an_abort_wakes_a_blocked_reader_and_old_bytes_are_let_go() {
        let (l, mut r) = live();
        let l2 = l.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            l2.finish(None);
        });
        let mut b = [0u8; 4];
        assert_eq!(r.read(&mut b).unwrap(), 0, "an aborted stream reads as ended");
        t.join().unwrap();

        let (l, mut r) = live();
        let mut w = LiveWriter {
            live: l.clone(),
            ctx: Context::background(),
        };
        let chunk = vec![7u8; 1 << 20];
        for _ in 0..12 {
            w.write_all(&chunk).unwrap();
            let mut sink = vec![0u8; 1 << 20];
            r.read_exact(&mut sink).unwrap();
        }
        assert!(l.lock().base > 0, "the bytes far behind the reader are dropped");
        assert!(r.seek(SeekFrom::Start(0)).is_err(), "and cannot be sought back to");
    }

    #[test]
    fn references_resolve_against_the_playlist_and_unparsable_ones_pass_through() {
        assert_eq!(
            resolve("https://cdn.example/a/b.m3u8", "seg1.m4s"),
            "https://cdn.example/a/seg1.m4s"
        );
        assert_eq!(
            resolve("https://cdn.example/a/b.m3u8", "/z/s.m4s"),
            "https://cdn.example/z/s.m4s"
        );
        assert_eq!(resolve("https://cdn.example/a/", "https://other/x"), "https://other/x");
    }

    #[test]
    fn query_values_escape_everything_but_unreserved_characters() {
        assert_eq!(escape("ra.978194965"), "ra.978194965");
        assert_eq!(escape("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn a_playlist_with_a_sequence_numbers_segments_and_keeps_the_last_widevine_key() {
        let segs = parse_radio_media("https://h.example/p/index.m3u8", PLAYLIST);
        assert_eq!(segs.iter().map(|s| s.seq).collect::<Vec<_>>(), [100, 101, 102]);
        assert_eq!(segs[0].uri, "https://h.example/p/seg100.m4s");
        assert_eq!(segs[0].init_uri, "https://h.example/p/init.mp4");
        assert_eq!(segs[1].duration, 9.5);
        // the FairPlay key line does not replace the Widevine one
        assert_eq!(segs[2].pssh, "REVG");
        assert!(segs[2].key_uri.ends_with("REVG"));
    }

    #[test]
    fn a_failed_stream_ends_after_what_was_written_and_reports_why_once() {
        let (l, mut r) = live();
        let mut w = l.writer(Context::background());
        w.write_all(b"abc").unwrap();
        l.finish(Some("boom".into()));
        l.finish(Some("later".into()));
        assert_eq!(l.written(), 3);
        assert_eq!(l.error().as_deref(), Some("boom"), "the first ending wins");
        let mut out = Vec::new();
        let _ = r.read_to_end(&mut out);
        assert_eq!(out, b"abc");
    }

    #[test]
    fn a_writer_waits_for_a_reader_that_is_far_behind_until_the_context_ends() {
        let l = LiveBuffer::new(false);
        let (ctx, cancel) = Context::background().with_cancel();
        let mut w = l.writer(ctx);
        // fill past the limit with nobody reading
        let chunk = vec![0u8; MAX_AHEAD + 1];
        w.write_all(&chunk).unwrap();
        let t = std::thread::spawn(move || {
            w.write_all(b"x").unwrap();
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!t.is_finished(), "held back while the reader is behind");
        cancel.cancel();
        t.join().unwrap();
    }

    struct Down(std::sync::atomic::AtomicU32);

    impl bad_apple_http::HttpGet for Down {
        fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            bail!("connection reset")
        }
    }

    impl HttpClient for Down {
        fn post(&self, _: &Context, _: &str, _: &[(&str, &str)], _: &[u8]) -> Result<HttpResponse> {
            bail!("connection reset")
        }
    }

    #[test]
    fn a_failed_request_is_asked_again_before_the_station_ends() {
        let http = Down(Default::default());
        let assets = RadioAssets {
            playlist_url: "https://host.example/a.m3u8".into(),
            key_server_url: "https://host.example/key".into(),
        };
        let (live, _reader) = live();
        assert!(run(&http, &Context::background(), &live, &assets, "t", "u").is_err());
        assert_eq!(http.0.load(std::sync::atomic::Ordering::SeqCst), RETRIES);
    }
}
