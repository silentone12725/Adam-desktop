//! The segment downloaders of `aacstream.go`: `fetchSegment`, the streaming music-video download with its lookahead,
//! `fetchMVSegment`, the background caching of a segment a cancelled session left half-done, and the parallel
//! download that keeps playlist order.
//!
//! Differences from Go, on purpose: the HTTP client is `bad-apple-http`'s (IPv4 only, 10 s to connect, 15 s to the
//! response headers, redirects by `safehttp`'s rules, which are stricter than Go's default), and a worker is a thread
//! that polls its context every 20 ms where Go selected on `ctx.Done()`.

use std::collections::HashSet;
use std::io::{self, Cursor, Read, Write};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Condvar, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::wrap;
use bad_apple_http::{Client, HttpGet, HttpResponse};

use super::cache::{
    get_cached_mv_segment, get_cached_segment, mv_cache_enabled, put_cached_mv_segment, put_cached_segment,
};
use super::license::{mv_retry, read_segment_body, segment_status_err, stable_cache_key};
use super::priority::{gate, wait_background};

/// How many segment connections may be open at once while streaming a music video. More connections do not make the
/// download faster (the CDN link is shared and one connection saturates it); their only use is hiding the per-segment
/// request latency, and one segment of lookahead is enough for that.
pub const MV_LOOKAHEAD: usize = 2;

const POLL: Duration = Duration::from_millis(20);

static MV_HTTP: LazyLock<RwLock<Arc<dyn HttpGet>>> = LazyLock::new(|| RwLock::new(Arc::new(Client::mv())));

/// `mvHTTPClient`.
pub fn mv_client() -> Arc<dyn HttpGet> {
    MV_HTTP.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Replaces the segment client (tests, or an embedder with its own transport).
pub fn set_mv_client(c: Arc<dyn HttpGet>) {
    *MV_HTTP.write().unwrap_or_else(|e| e.into_inner()) = c;
}

/// `shortKey`: the tail of a cache key for log lines.
pub fn short_key(k: &str) -> String {
    if k.len() <= 20 {
        return k.to_owned();
    }
    match k.get(k.len() - 20..) {
        Some(tail) => format!("...{tail}"),
        None => format!("...{}", String::from_utf8_lossy(&k.as_bytes()[k.len() - 20..])),
    }
}

/// The URL to fetch and the `Range` header a `#bytes=<off>-<end>` fragment asks for.
fn split_range(url: &str) -> (String, String) {
    match url.find("#bytes=") {
        Some(i) => (url[..i].to_owned(), format!("bytes={}", &url[i + "#bytes=".len()..])),
        None => (url.to_owned(), String::new()),
    }
}

fn get(ctx: &Context, fetch_url: &str, range_hdr: &str) -> Result<HttpResponse> {
    let hdrs: Vec<(&str, &str)> = if range_hdr.is_empty() {
        Vec::new()
    } else {
        vec![("Range", range_hdr)]
    };
    mv_client().get(ctx, fetch_url, &hdrs)
}

fn ctx_err(ctx: &Context) -> Result<()> {
    ctx.check().map_err(anyhow::Error::from)
}

/// `io.Copy` with an optional copy of the bytes (`io.MultiWriter(w, &buf)`): the destination is written first.
fn copy_tee(r: &mut dyn Read, w: &mut dyn Write, mut tee: Option<&mut Vec<u8>>) -> io::Result<u64> {
    let mut buf = vec![0u8; 32 * 1024];
    let mut n = 0u64;
    loop {
        let k = match r.read(&mut buf) {
            Ok(0) => return Ok(n),
            Ok(k) => k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        w.write_all(&buf[..k])?;
        if let Some(t) = tee.as_deref_mut() {
            t.extend_from_slice(&buf[..k]);
        }
        n += k as u64;
    }
}

/// A counting semaphore whose waiters notice a finished context.
struct Sem {
    used: Mutex<usize>,
    cv: Condvar,
    cap: usize,
}

impl Sem {
    fn new(cap: usize) -> Sem {
        Sem {
            used: Mutex::new(0),
            cv: Condvar::new(),
            cap,
        }
    }

    /// False when the context ended first.
    fn acquire(&self, ctx: &Context) -> bool {
        let mut g = self.used.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *g < self.cap {
                *g += 1;
                return true;
            }
            if ctx.err().is_some() {
                return false;
            }
            g = self.cv.wait_timeout(g, POLL).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn release(&self) {
        *self.used.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.cv.notify_all();
    }

    /// Waits until every permit is back (Go acquires all of them).
    fn drain(&self) {
        let mut g = self.used.lock().unwrap_or_else(|e| e.into_inner());
        while *g != 0 {
            g = self.cv.wait_timeout(g, POLL).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// `fetchSegment`: downloads `cache_key` (a cache hit returns at once) with up to three tries and exponential backoff.
/// Handles a `#bytes=<off>-<end>` range fragment. The cache is keyed without the rotating query parameters; the fetch
/// keeps the signed ones the CDN needs.
pub fn fetch_segment(ctx: &Context, cache_key: &str) -> Result<Vec<u8>> {
    let stable = stable_cache_key(cache_key);
    if let Some(c) = get_cached_segment(&stable) {
        return Ok(c);
    }
    let (fetch_url, range_hdr) = split_range(cache_key);
    const MAX_RETRIES: u32 = 3;
    for attempt in 0..MAX_RETRIES {
        ctx_err(ctx)?;
        let resp = match get(ctx, &fetch_url, &range_hdr) {
            Ok(r) => r,
            Err(e) => {
                if mv_retry(ctx, attempt, MAX_RETRIES) {
                    continue;
                }
                return Err(wrap("fetch", e));
            }
        };
        if let Err(e) = segment_status_err(resp.status, &range_hdr) {
            drop(resp);
            if mv_retry(ctx, attempt, MAX_RETRIES) {
                continue;
            }
            return Err(e);
        }
        let mut body = resp.body;
        let data = read_segment_body(&mut body);
        drop(body);
        match data {
            Ok(d) => {
                put_cached_segment(&stable, &d);
                return Ok(d);
            }
            Err(e) => {
                if mv_retry(ctx, attempt, MAX_RETRIES) {
                    continue;
                }
                return Err(wrap("read body", e));
            }
        }
    }
    Err(anyhow!("all retries exhausted"))
}

/// `streamMVSegmentDirect`: fetches `url` and pipes the bytes to `w` as they arrive, with no whole-segment buffering;
/// when the MV cache is on the segment is also captured into it. Nothing is retried once bytes have been written:
/// resending from byte 0 after a partial write would give MSE `[partial][full]` garbage.
pub fn stream_mv_segment_direct(ctx: &Context, url: &str, w: &mut dyn Write) -> Result<()> {
    let disk_key = stable_cache_key(url);
    if let Some(c) = get_cached_mv_segment(&disk_key) {
        eprintln!(
            "[mv-seg] stream cache HIT key=...{} len={}",
            short_key(&disk_key),
            c.len()
        );
        return w.write_all(&c).map_err(Into::into);
    }
    let (fetch_url, range_hdr) = split_range(url);
    const MAX_RETRIES: u32 = 3;
    for attempt in 0..MAX_RETRIES {
        ctx_err(ctx)?;
        let resp = match get(ctx, &fetch_url, &range_hdr) {
            Ok(r) => r,
            Err(e) => {
                if !mv_retry(ctx, attempt, MAX_RETRIES) {
                    return Err(wrap("fetch", e));
                }
                continue;
            }
        };
        if let Err(e) = segment_status_err(resp.status, &range_hdr) {
            drop(resp);
            if !mv_retry(ctx, attempt, MAX_RETRIES) {
                return Err(e);
            }
            continue;
        }
        let tee = mv_cache_enabled();
        let mut cache_buf = Vec::new();
        let mut body = gate(ctx, resp.body);
        let copied = copy_tee(&mut *body, w, tee.then_some(&mut cache_buf));
        drop(body);
        if let Err(e) = copied {
            if tee {
                kick_mv_segment_background(&disk_key, &fetch_url, &range_hdr);
            }
            return Err(wrap("stream body", e.into()));
        }
        if tee {
            put_cached_mv_segment(&disk_key, &cache_buf);
        }
        return Ok(());
    }
    Err(anyhow!("all retries exhausted"))
}

/// One prefetched segment: an open body (or the cached bytes), or why there is none. Dropping `done` tells the worker
/// the body has been drained, so it can release its connection slot.
struct Prefetched {
    body: Option<Box<dyn Read + Send>>,
    disk_key: String,
    /// The segment's own url (with its range), so an interrupted copy can be finished in the background.
    url: String,
    err: Option<anyhow::Error>,
    done: Option<Sender<()>>,
}

impl Prefetched {
    fn failed(e: anyhow::Error) -> Prefetched {
        Prefetched {
            body: None,
            disk_key: String::new(),
            url: String::new(),
            err: Some(e),
            done: None,
        }
    }
}

fn prefetch_worker(ctx: Context, sem: Arc<Sem>, idx: usize, url: String, tx: SyncSender<Prefetched>) {
    let disk_key = stable_cache_key(&url);
    // A seek producer is fetching the segment the player waits on: do not open another connection against the same CDN
    // bandwidth meanwhile.
    if let Err(e) = wait_background(&ctx) {
        sem.release();
        let _ = tx.send(Prefetched::failed(e.into()));
        return;
    }
    if let Some(c) = get_cached_mv_segment(&disk_key) {
        eprintln!("[dl] mv#{idx} prefetch cache HIT len={}", c.len());
        sem.release();
        let _ = tx.send(Prefetched {
            body: Some(Box::new(Cursor::new(c))),
            disk_key: String::new(),
            url: String::new(),
            err: None,
            done: None,
        });
        return;
    }
    let (fetch_url, range_hdr) = split_range(&url);
    // The retries cover getting the headers only: once the body flows, partial bytes are already in the output.
    let mut last_err: Option<anyhow::Error> = None;
    let mut resp: Option<HttpResponse> = None;
    for attempt in 0..3 {
        if let Some(e) = ctx.err() {
            last_err = Some(e.into());
            break;
        }
        match get(&ctx, &fetch_url, &range_hdr) {
            Err(e) => {
                last_err = Some(wrap("fetch", e));
                if !mv_retry(&ctx, attempt, 3) {
                    break;
                }
            }
            Ok(r) => {
                if let Err(e) = segment_status_err(r.status, &range_hdr) {
                    last_err = Some(e);
                    if !mv_retry(&ctx, attempt, 3) {
                        break;
                    }
                    continue;
                }
                last_err = None;
                resp = Some(r);
                break;
            }
        }
    }
    let Some(resp) = resp else {
        let e = last_err.unwrap_or_else(|| anyhow!("all retries exhausted"));
        // A download cancelled by a seek or a close is expected.
        if ctx.err().is_none() {
            eprintln!("[dl] mv#{idx} prefetch error: {e}");
        }
        sem.release();
        let _ = tx.send(Prefetched::failed(e));
        return;
    };
    // The headers are in: hand the open body over and hold the slot until it has been drained.
    eprintln!("[dl] mv#{idx} prefetch headers ready");
    let (done_tx, done_rx) = channel::<()>();
    let _ = tx.send(Prefetched {
        body: Some(resp.body),
        disk_key,
        url,
        err: None,
        done: Some(done_tx),
    });
    while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = done_rx.recv_timeout(POLL) {
        if ctx.err().is_some() {
            break;
        }
    }
    sem.release();
}

/// Sends `v` on a bounded channel, giving up when the context ends first.
fn send_or_ctx<T>(tx: &SyncSender<T>, mut v: T, ctx: &Context) -> bool {
    loop {
        match tx.try_send(v) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(back)) => {
                if ctx.err().is_some() {
                    return false;
                }
                v = back;
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

/// `DownloadMVSegmentsStreaming`: segment 0 (the init segment) is streamed alone, before any other connection opens;
/// the rest are fetched with at most `min(prefetch, MV_LOOKAHEAD)` connections open at once. A prefetched segment's
/// body is handed over as soon as its headers arrive and drained in order, so the file grows continuously, not in
/// end-of-segment jumps.
pub fn download_mv_segments_streaming(
    ctx: &Context,
    urls: &[String],
    w: &mut dyn Write,
    prefetch: usize,
) -> Result<()> {
    eprintln!(
        "[dl] DownloadMVSegmentsStreaming nURLs={} prefetch={prefetch} firstURL={}",
        urls.len(),
        urls.first().map_or("(none)", String::as_str)
    );
    if urls.is_empty() {
        return Ok(());
    }
    let (ctx, canceller) = ctx.with_cancel();

    let t0 = Instant::now();
    eprintln!("[dl] mv#0 streaming directly (no buffer)");
    if let Err(e) = stream_mv_segment_direct(&ctx, &urls[0], w) {
        canceller.cancel();
        return Err(wrap("segment 0", e));
    }
    let eff = prefetch.clamp(1, MV_LOOKAHEAD);
    eprintln!(
        "[dl] mv#0 done elapsed={:.2}s lookahead={eff}",
        t0.elapsed().as_secs_f64()
    );
    if urls.len() == 1 {
        return Ok(());
    }

    let (ahead_tx, ahead_rx) = sync_channel::<Receiver<Prefetched>>(eff);
    let rest: Vec<String> = urls[1..].to_vec();
    let pctx = ctx.clone();
    std::thread::spawn(move || {
        let sem = Arc::new(Sem::new(eff));
        for (i, url) in rest.into_iter().enumerate() {
            let (tx, rx) = sync_channel::<Prefetched>(1);
            if !send_or_ctx(&ahead_tx, rx, &pctx) {
                return;
            }
            if !sem.acquire(&pctx) {
                let e = pctx.err().map_or_else(|| anyhow!("context done"), anyhow::Error::from);
                let _ = tx.send(Prefetched::failed(e));
                return;
            }
            let (c, s) = (pctx.clone(), sem.clone());
            std::thread::spawn(move || prefetch_worker(c, s, i + 1, url, tx));
        }
        // Wait for every worker to release its slot before closing `ahead`.
        sem.drain();
    });

    for (idx, rx) in (1..).zip(ahead_rx.iter()) {
        let Ok(r) = rx.recv() else {
            canceller.cancel();
            return Err(anyhow!("segment {idx}: prefetch worker ended"));
        };
        if let Some(e) = r.err {
            canceller.cancel();
            return Err(wrap(format!("segment {idx}"), e));
        }
        let t1 = Instant::now();
        let tee = mv_cache_enabled() && !r.disk_key.is_empty();
        let mut cache_buf = Vec::new();
        let mut body = gate(&ctx, r.body.expect("a segment without an error has a body"));
        let copied = copy_tee(&mut *body, w, tee.then_some(&mut cache_buf));
        drop(body);
        drop(r.done); // tells the worker to release its slot
        let n = match copied {
            Ok(n) => n,
            Err(e) => {
                // The player moved on (a seek or a stop) mid-segment: let this one finish for the next open.
                if tee && !r.url.is_empty() {
                    let (fetch_url, range_hdr) = split_range(&r.url);
                    kick_mv_segment_background(&r.disk_key, &fetch_url, &range_hdr);
                }
                canceller.cancel();
                return Err(wrap(format!("segment {idx} stream"), e.into()));
            }
        };
        if mv_cache_enabled() && !cache_buf.is_empty() {
            put_cached_mv_segment(&r.disk_key, &cache_buf);
        }
        eprintln!(
            "[dl] mv#{idx} stream done size={n}B elapsed={:.2}s",
            t1.elapsed().as_secs_f64()
        );
    }
    Ok(())
}

/// `mvBgDownloads`: the segments being cached in the background, so a retry that cancels the same request does not
/// start a second download.
static BG_DOWNLOADS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Whether a background download of `disk_key` is running.
pub fn bg_download_running(disk_key: &str) -> bool {
    BG_DOWNLOADS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(disk_key)
}

/// `fetchMVSegment`: like [`fetch_segment`] with the music-video cache, which a cancelled session completes in the
/// background so the next try or the next play of the same track finds the segment there.
pub fn fetch_mv_segment(ctx: &Context, url: &str) -> Result<Vec<u8>> {
    let disk_key = stable_cache_key(url);
    if let Some(c) = get_cached_mv_segment(&disk_key) {
        eprintln!("[mv-seg] cache HIT key={} len={}", short_key(&disk_key), c.len());
        return Ok(c);
    }
    eprintln!("[mv-seg] cache MISS key={}", short_key(&disk_key));
    let (fetch_url, range_hdr) = split_range(url);
    const MAX_RETRIES: u32 = 3;
    for attempt in 0..MAX_RETRIES {
        if let Some(e) = ctx.err() {
            kick_mv_segment_background(&disk_key, &fetch_url, &range_hdr);
            return Err(e.into());
        }
        let resp = match get(ctx, &fetch_url, &range_hdr) {
            Ok(r) => r,
            Err(e) => {
                if !mv_retry(ctx, attempt, MAX_RETRIES) {
                    return Err(wrap("fetch", e));
                }
                continue;
            }
        };
        if let Err(e) = segment_status_err(resp.status, &range_hdr) {
            drop(resp);
            if !mv_retry(ctx, attempt, MAX_RETRIES) {
                return Err(e);
            }
            continue;
        }
        let mut body = resp.body;
        let data = read_segment_body(&mut body);
        drop(body);
        match data {
            Ok(d) => {
                if mv_cache_enabled() {
                    put_cached_mv_segment(&disk_key, &d);
                }
                return Ok(d);
            }
            Err(e) => {
                if !mv_retry(ctx, attempt, MAX_RETRIES) {
                    return Err(wrap("read body", e));
                }
            }
        }
    }
    Err(anyhow!("all retries exhausted"))
}

/// `kickMVSegmentBackground`: downloads a segment a cancelled session left unfinished, in a thread with its own
/// 10-minute context so it outlives that session. A no-op while one is already running for the key.
pub fn kick_mv_segment_background(disk_key: &str, fetch_url: &str, range_hdr: &str) {
    if !BG_DOWNLOADS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(disk_key.to_owned())
    {
        return;
    }
    let (disk_key, fetch_url, range_hdr) = (disk_key.to_owned(), fetch_url.to_owned(), range_hdr.to_owned());
    std::thread::spawn(move || {
        background_download(&disk_key, &fetch_url, &range_hdr);
        BG_DOWNLOADS.lock().unwrap_or_else(|e| e.into_inner()).remove(&disk_key);
    });
}

fn background_download(disk_key: &str, fetch_url: &str, range_hdr: &str) {
    let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(600));
    let resp = match get(&ctx, fetch_url, range_hdr) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[mv-seg] bg-dl error key={}: {e}", short_key(disk_key));
            return;
        }
    };
    if let Err(e) = segment_status_err(resp.status, range_hdr) {
        eprintln!("[mv-seg] bg-dl {e} key={disk_key}");
        return;
    }
    let mut body = resp.body;
    let data = match read_segment_body(&mut body) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[mv-seg] bg-dl read error key={}: {e}", short_key(disk_key));
            return;
        }
    };
    if mv_cache_enabled() {
        put_cached_mv_segment(disk_key, &data);
        eprintln!("[mv-seg] bg-dl cached key={} len={}", short_key(disk_key), data.len());
    }
}

/// `DownloadSegmentsParallel`: fetches up to `concurrency` segments at once and writes them to `w` in playlist order.
/// The launcher is a thread of its own so the drain loop starts at once: segments already in the cache reach the
/// decryptor without waiting for slow network segments to be launched. Memory is at most `concurrency` segments: one
/// permit is held from the launch of a segment until the writer has taken it.
pub fn download_segments_parallel(ctx: &Context, urls: &[String], w: &mut dyn Write, concurrency: usize) -> Result<()> {
    eprintln!(
        "[dl] DownloadSegmentsParallel nURLs={} concurrency={concurrency} firstURL={}",
        urls.len(),
        urls.first().map_or("(none)", String::as_str)
    );
    type Res = Result<Vec<u8>>;
    let (txs, rxs): (Vec<SyncSender<Res>>, Vec<Receiver<Res>>) = urls.iter().map(|_| sync_channel::<Res>(1)).unzip();
    let (ctx, canceller) = ctx.with_cancel();
    let sem = Arc::new(Sem::new(concurrency));

    let (lctx, lsem, lurls) = (ctx.clone(), sem.clone(), urls.to_vec());
    std::thread::spawn(move || {
        for (i, url) in lurls.into_iter().enumerate() {
            if !lsem.acquire(&lctx) {
                for tx in &txs[i..] {
                    let e = lctx.err().map_or_else(|| anyhow!("context done"), anyhow::Error::from);
                    let _ = tx.send(Err(e));
                }
                return;
            }
            let (c, tx) = (lctx.clone(), txs[i].clone());
            std::thread::spawn(move || {
                let t0 = Instant::now();
                let r = fetch_segment(&c, &url);
                match &r {
                    Ok(d) => eprintln!(
                        "[dl] seg#{i} arrived size={}B elapsed={:.2}s",
                        d.len(),
                        t0.elapsed().as_secs_f64()
                    ),
                    // A fetch cut off because playback stopped is not an error.
                    Err(e) if c.err().is_none() => {
                        eprintln!("[dl] seg#{i} error elapsed={:.2}s: {e}", t0.elapsed().as_secs_f64())
                    }
                    Err(_) => {}
                }
                // The permit stays held until the writer has taken this segment: it is released in the loop below. Letting go
                // here would let a paused client leave the launcher fetching on, with the whole track waiting in memory.
                let _ = tx.send(r);
            });
        }
    });

    for (i, rx) in rxs.into_iter().enumerate() {
        let r = rx.recv().unwrap_or_else(|_| Err(anyhow!("download worker ended")));
        match r {
            Err(e) => {
                canceller.cancel();
                return Err(wrap(format!("segment {i}"), e));
            }
            Ok(data) => {
                w.write_all(&data)?;
                sem.release();
            }
        }
    }
    Ok(())
}
