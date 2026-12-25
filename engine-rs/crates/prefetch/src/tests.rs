//! `coverage_test.go`, `lifecycle_test.go`, `prefetch_done_test.go`, `prefetch_queue_test.go`,
//! `prefetch_security_test.go` and `session_ownership_test.go`.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::media::{OpenRequest as MediaOpen, Provider, Session as MediaSession, Track};
use bad_apple_core::pipeline::{Codec, Stream, StreamKind};
use bad_apple_playback::{Manager, OpenRequest};

use crate::queue::{MAX_QUEUE_DEPTH, WorkQueue};
use crate::*;

// ── fakes ──

/// Holds every open until its context ends, like a stalled upstream.
struct BlockingProvider {
    opens: AtomicI32,
    current: AtomicI32,
    peak: AtomicI32,
    started: Mutex<Sender<()>>,
}

impl Provider for BlockingProvider {
    fn open(&self, ctx: &Context, _: &MediaOpen) -> Result<MediaSession> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let n = self.current.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(n, Ordering::SeqCst);
        let _ = self.started.lock().unwrap().send(());
        let r = loop {
            if let Some(e) = ctx.err() {
                break Err(e.into());
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        self.current.fetch_sub(1, Ordering::SeqCst);
        r
    }
}

fn blocking_provider() -> (Arc<BlockingProvider>, Receiver<()>) {
    let (tx, rx) = channel();
    (
        Arc::new(BlockingProvider {
            opens: AtomicI32::new(0),
            current: AtomicI32::new(0),
            peak: AtomicI32::new(0),
            started: Mutex::new(tx),
        }),
        rx,
    )
}

fn creds() -> impl Fn() -> String + Send + Sync + 'static {
    || "t".to_owned()
}

fn new_blocking_scheduler(workers: usize) -> (Arc<Scheduler>, Arc<BlockingProvider>, Receiver<()>) {
    let (prov, rx) = blocking_provider();
    let pm = Arc::new(Manager::without_reaper(prov.clone()));
    (Scheduler::new(pm, creds(), || "m".to_owned(), None, workers), prov, rx)
}

struct OkProvider;

impl Provider for OkProvider {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        Ok(MediaSession {
            kind: "song".into(),
            tracks: vec![Track {
                kind: StreamKind::Audio,
                codec: Codec::Aac,
                codec_string: String::new(),
                sample_rate: 0,
                bit_depth: 0,
                bit_rate: 0,
                channel_count: 0,
                codec_mime_type: String::new(),
                spatial_audio: String::new(),
                open: Arc::new(|_| {
                    Ok(Stream {
                        kind: StreamKind::Audio,
                        codec: Codec::Aac,
                        ..Stream::new(Arc::new(NoSource))
                    })
                }),
            }],
            ..Default::default()
        })
    }
}

struct NoSource;
impl bad_apple_core::pipeline::Source for NoSource {
    fn stream(&self, _: &Context, _: &mut dyn std::io::Write) -> Result<()> {
        Ok(())
    }
}

fn ok_scheduler() -> (Arc<Scheduler>, Arc<Manager>) {
    let pm = Arc::new(Manager::without_reaper(Arc::new(OkProvider)));
    (Scheduler::new(pm.clone(), creds(), || "m".to_owned(), None, 1), pm)
}

/// A scheduler with no workers and no playback manager, as the Go tests build one by hand.
fn bare() -> Arc<Scheduler> {
    Arc::new(Scheduler::bare(
        None,
        Arc::new(String::new),
        Arc::new(String::new),
        None,
    ))
}

fn payload(reason: &str, current: i64, n: usize) -> ContextPayload {
    let mut p = ContextPayload::default();
    p.context.reason = reason.into();
    p.current_index = current;
    for i in 0..n {
        p.tracks.push(TrackItem {
            asset_id: char::from(b'a' + (i % 26) as u8).to_string(),
            signals: TrackSignals {
                play_count: i as i64,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    p
}

fn ids(ts: &[TrackItem]) -> String {
    ts.iter().map(|t| t.asset_id.as_str()).collect()
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

// ── coverage_test.go ──

#[test]
fn cache_config_bounds_are_validated() {
    for c in [
        CacheConfig::default(),
        CacheConfig {
            prewarm_limit_mb: 1,
            ..Default::default()
        },
        CacheConfig {
            persist_limit_mb: MAX_CACHE_LIMIT_MB,
            ..Default::default()
        },
        CacheConfig {
            persist_ttl_days: MAX_CACHE_TTL_DAYS,
            ..Default::default()
        },
    ] {
        c.validate().unwrap_or_else(|e| panic!("{c:?} rejected: {e}"));
    }
    for c in [
        CacheConfig {
            prewarm_limit_mb: -1,
            ..Default::default()
        },
        CacheConfig {
            prewarm_limit_mb: MAX_CACHE_LIMIT_MB + 1,
            ..Default::default()
        },
        CacheConfig {
            persist_limit_mb: -1,
            ..Default::default()
        },
        CacheConfig {
            persist_limit_mb: MAX_CACHE_LIMIT_MB + 1,
            ..Default::default()
        },
        CacheConfig {
            persist_ttl_days: -1,
            ..Default::default()
        },
        CacheConfig {
            persist_ttl_days: MAX_CACHE_TTL_DAYS + 1,
            ..Default::default()
        },
    ] {
        assert!(c.validate().is_err(), "{c:?} must be rejected");
    }
}

#[test]
fn set_cache_config_applies_each_field_independently() {
    let (s, ..) = new_blocking_scheduler(1);
    s.set_cache_config(CacheConfig {
        prewarm_limit_mb: 10,
        persist_limit_mb: 20,
        persist_ttl_days: 3,
    });
    assert_eq!(
        s.get_cache_config(),
        CacheConfig {
            prewarm_limit_mb: 10,
            persist_limit_mb: 20,
            persist_ttl_days: 3
        }
    );
    // An out-of-range field is ignored without discarding the valid ones next to it.
    s.set_cache_config(CacheConfig {
        prewarm_limit_mb: -5,
        persist_limit_mb: 99,
        persist_ttl_days: MAX_CACHE_TTL_DAYS + 1,
    });
    assert_eq!(
        s.get_cache_config(),
        CacheConfig {
            prewarm_limit_mb: 10,
            persist_limit_mb: 99,
            persist_ttl_days: 3
        }
    );
    s.stop();
}

#[test]
fn stats_report_the_counters_and_the_hit_ratio() {
    let (s, ..) = new_blocking_scheduler(1);
    assert_eq!(s.stats().cache_hit_ratio, 0.0, "no results yet");
    s.total_cached.store(3, Ordering::SeqCst);
    s.total_failed.store(1, Ordering::SeqCst);
    s.total_cancelled.store(2, Ordering::SeqCst);
    s.total_retries.store(4, Ordering::SeqCst);
    s.dedup_hits.store(5, Ordering::SeqCst);
    s.playback_yields.store(6, Ordering::SeqCst);
    let st = s.stats();
    assert_eq!(
        (
            st.total_cached,
            st.total_failed,
            st.total_cancelled,
            st.total_retries,
            st.dedup_hits,
            st.playback_yields
        ),
        (3, 1, 2, 4, 5, 6)
    );
    assert_eq!(st.cache_hit_ratio, 0.75);
    s.stop();
}

#[test]
fn tracks_are_selected_by_the_reason() {
    assert!(select_tracks(&payload("queue-change", 0, 0)).is_empty());
    // The next five after the current item.
    assert_eq!(ids(&select_tracks(&payload("queue-change", 1, 10))), "cdefg");
    assert_eq!(
        ids(&select_tracks(&payload("manual-play", 7, 10))),
        "ij",
        "a short tail"
    );
    assert!(
        select_tracks(&payload("queue-change", 9, 10)).is_empty(),
        "current is the last"
    );
    assert_eq!(
        ids(&select_tracks(&payload("queue-change", -7, 3))),
        "abc",
        "a negative index starts at 0"
    );
    assert_eq!(ids(&select_tracks(&payload("hover-preview", 0, 5))), "a");
    assert_eq!(
        ids(&select_tracks(&payload("something-else", 0, 8))),
        "abc",
        "the default takes three"
    );
    assert_eq!(ids(&select_tracks(&payload("", 0, 2))), "ab");
}

#[test]
fn selecting_tracks_never_aliases_the_callers_list() {
    let p = payload("queue-change", 0, 8);
    let mut got = select_tracks(&p);
    got[0].asset_id = "ZZ".into();
    assert_ne!(p.tracks[1].asset_id, "ZZ");
}

#[test]
fn the_open_reasons_rank_by_score() {
    let mut p = payload("album-open", 0, 6);
    p.tracks[3].signals.favorite = true;
    p.tracks[1].signals.explicit_selection = true;
    let got = select_tracks(&p);
    assert_eq!(got.len(), 6, "up to 25 tracks all come back");
    assert_eq!(got[0].asset_id, p.tracks[3].asset_id, "a favourite ranks first");
    for w in got.windows(2) {
        assert!(
            score_track(&w[1]) <= score_track(&w[0]),
            "not sorted by descending score"
        );
    }
}

#[test]
fn a_long_list_keeps_its_five_best() {
    let mut p = payload("playlist-open", 0, 60);
    for (i, t) in p.tracks.iter_mut().enumerate() {
        t.asset_id = char::from_u32(0x100 + i as u32).unwrap().to_string();
        t.signals.play_count = 0;
    }
    let best = [50usize, 7, 33, 21, 58];
    for i in best {
        p.tracks[i].signals.favorite = true;
        p.tracks[i].signals.apple_popularity = i as f64 / 100.0;
    }
    let got = select_tracks(&p);
    assert_eq!(got.len(), 5, "a long list is cut to 5");
    let want: Vec<&str> = best.iter().map(|&i| p.tracks[i].asset_id.as_str()).collect();
    for g in &got {
        assert!(
            want.contains(&g.asset_id.as_str()),
            "{:?} is not one of the five best",
            g.asset_id
        );
    }
    for w in got.windows(2) {
        assert!(
            score_track(&w[1]) <= score_track(&w[0]),
            "the five must come back best first"
        );
    }
}

#[test]
fn the_score_components_add_up() {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let sig = |f: fn(&mut TrackSignals)| {
        let mut t = TrackItem::default();
        t.signals.queue_distance = 9;
        f(&mut t.signals);
        t
    };
    assert!(near(score_track(&TrackItem::default()), 0.35), "queue distance 0 alone");
    assert_eq!(
        score_track(&sig(|_| {})),
        0.0,
        "beyond five away scores nothing for distance"
    );
    let mut back = TrackItem::default();
    back.signals.queue_distance = -2;
    let mut fwd = TrackItem::default();
    fwd.signals.queue_distance = 2;
    assert_eq!(score_track(&back), score_track(&fwd), "distance is symmetric");
    assert!(near(score_track(&sig(|s| s.favorite = true)), 0.40));
    assert!(
        near(score_track(&sig(|s| s.play_count = 1000)), 0.10),
        "play count is capped"
    );
    assert!(
        near(score_track(&sig(|s| s.skip_count = 1000)), -0.10),
        "skip penalty is capped"
    );
    assert!(near(score_track(&sig(|s| s.recent_interaction = true)), 0.05));
}

#[test]
fn errors_are_classified_by_category() {
    let e = |m: &str| anyhow!("{m}");
    for (err, want) in [
        (None, FAIL_REASON_RETRY_EXHAUSTED),
        (Some(e("HTTP 401 from upstream")), FAIL_REASON_AUTH),
        (Some(e("Forbidden")), FAIL_REASON_AUTH),
        (Some(e("catalog item not found")), FAIL_REASON_NOT_FOUND),
        (Some(e("status 404")), FAIL_REASON_NOT_FOUND),
        (Some(e("context deadline exceeded")), FAIL_REASON_TIMEOUT),
        (Some(e("read: connection reset by peer")), FAIL_REASON_NETWORK),
        (Some(e("dial tcp: lookup failed")), FAIL_REASON_NETWORK),
        (Some(e("something odd")), FAIL_REASON_RETRY_EXHAUSTED),
    ] {
        assert_eq!(classify_error(err.as_ref()), want, "{err:?}");
    }
}

#[test]
fn only_permanent_reasons_are_not_retried() {
    for r in [
        FAIL_REASON_NETWORK,
        FAIL_REASON_TIMEOUT,
        FAIL_REASON_RETRY_EXHAUSTED,
        FAIL_REASON_CANCELLED,
    ] {
        assert!(is_retryable(r), "{r} should be retried");
    }
    for r in [FAIL_REASON_AUTH, FAIL_REASON_NOT_FOUND] {
        assert!(!is_retryable(r), "{r} is permanent");
    }
}

#[test]
fn job_accounting_and_the_snapshot() {
    let j = WarmJob::new("j", 1, 3, None);
    assert_eq!(j.snapshot().status, Phase::Queued, "a fresh job");
    j.start_one();
    assert_eq!(j.snapshot().status, Phase::Running, "work in flight");
    assert_eq!(j.finish_cached(), (1, 3));
    j.start_one();
    assert_eq!(j.finish_failed(), (1, 3));
    assert!(!j.claim_done(), "one item is still outstanding");
    j.start_one();
    j.finish_cancelled();
    let snap = j.snapshot();
    assert_eq!(
        (snap.status, snap.cached, snap.failed, snap.cancelled, snap.warming),
        (Phase::Done, 1, 1, 1, 0)
    );
    assert!(j.claim_done(), "the first caller sees the end");
    assert!(!j.claim_done(), "the end is announced once");
    let j2 = WarmJob::new("", 1, 2, None);
    j2.skip_cancelled();
    j2.skip_cancelled();
    assert!(j2.claim_done(), "skipped items count toward completion");
}

#[test]
fn a_running_job_can_be_inspected_and_cancelled() {
    let (prov, started) = blocking_provider();
    let kinds: Arc<Mutex<Vec<EventKind>>> = Arc::default();
    let k2 = kinds.clone();
    let sink: EventSink = Arc::new(move |ev| k2.lock().unwrap().push(ev.kind));
    let pm = Arc::new(Manager::without_reaper(prov));
    let s = Scheduler::new(pm, creds(), || "m".to_owned(), Some(sink), 1);

    assert!(s.status("nope").is_none(), "an unknown job has no status");
    assert!(!s.cancel("nope"), "cancelling an unknown job must report false");

    let id = s.submit(&payload("queue-change", 0, 4));
    started
        .recv_timeout(Duration::from_secs(3))
        .expect("the worker never started");
    let snap = s.status(&id).expect("a live job");
    assert!(
        snap.total == 3 && snap.status != Phase::Done,
        "status = {:?} total {}",
        snap.status,
        snap.total
    );
    assert!(s.cancel(&id), "cancel of a live job must report true");
    wait_until("the cancelled job to finish and be pruned", || s.status(&id).is_none());
    let kinds = kinds.lock().unwrap().clone();
    assert!(
        kinds.contains(&EventKind::JobStarted) && kinds.contains(&EventKind::JobCancelled),
        "events = {kinds:?}"
    );
    s.stop();
}

#[test]
fn a_submit_with_no_tracks_registers_nothing() {
    let (s, ..) = new_blocking_scheduler(1);
    let id = s.submit(&ContextPayload::default());
    assert!(!id.is_empty(), "a job id is still returned");
    assert!(s.status(&id).is_none(), "an empty job must not be registered");
    s.stop();
}

#[test]
fn the_prewarm_count_and_clear() {
    let (s, ..) = new_blocking_scheduler(1);
    assert_eq!(s.prewarm_count(), 0, "starts empty");
    {
        let mut st = s.write();
        st.pre_warmed
            .insert("a".into(), PreWarmedEntry::with_session("s1", Instant::now()));
        st.pre_warmed
            .insert("b".into(), PreWarmedEntry::with_session("s2", Instant::now()));
    }
    assert_eq!(s.prewarm_count(), 2);
    s.clear_pre_warmed();
    assert_eq!(s.prewarm_count(), 0, "clear must empty the map");
    s.stop();
}

#[test]
fn waiting_for_playback_returns_at_once_when_there_is_none() {
    let started = Instant::now();
    bare().await_playback_idle(&Context::background());
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "no playback manager: nothing to yield to"
    );
    let (s2, ..) = new_blocking_scheduler(1);
    let started = Instant::now();
    s2.await_playback_idle(&Context::background());
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "an idle playback manager must not delay warming"
    );
    assert_eq!(
        s2.playback_yields.load(Ordering::SeqCst),
        0,
        "no yield may be counted when playback is idle"
    );
    s2.stop();
}

// ── lifecycle_test.go ──

/// `Stop` must end running jobs (their sessions are opened under the scheduler's context) and the workers, and be safe to
/// repeat.
#[test]
fn stop_cancels_running_jobs_and_workers() {
    let (s, prov, started) = new_blocking_scheduler(2);
    let mut p = ContextPayload::default();
    p.context.reason = "album-open".into();
    p.tracks = vec![
        TrackItem {
            asset_id: "A".into(),
            storefront: "us".into(),
            ..Default::default()
        },
        TrackItem {
            asset_id: "B".into(),
            storefront: "us".into(),
            ..Default::default()
        },
    ];
    s.submit(&p);
    started
        .recv_timeout(Duration::from_secs(3))
        .expect("no job reached the provider");
    let t = Instant::now();
    s.stop();
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "Stop did not return: a job ignored cancellation"
    );
    assert_eq!(
        prov.current.load(Ordering::SeqCst),
        0,
        "provider calls still running after Stop"
    );
    s.stop(); // idempotent
}

#[test]
fn closing_the_queue_wakes_a_blocked_pop() {
    let q: Arc<WorkQueue<WorkItem>> = Arc::new(WorkQueue::new());
    let (tx, rx) = channel();
    let q2 = q.clone();
    std::thread::spawn(move || {
        let _ = tx.send(q2.pop().is_some());
    });
    std::thread::sleep(Duration::from_millis(20));
    q.close();
    let got = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("close did not wake the blocked pop");
    assert!(!got, "pop on a closed empty queue reported an item");
}

/// A burst of expired or mismatched claims must not become a burst of re-opens, and a stalled upstream must not pin a
/// re-warm for ever.
#[test]
fn rewarms_are_bounded_and_cancellable() {
    let (s, prov, _started) = new_blocking_scheduler(1);
    let entry = PreWarmedEntry {
        req: OpenRequest {
            asset_id: "X".into(),
            storefront: "us".into(),
            ..Default::default()
        },
        ..PreWarmedEntry::with_session("", Instant::now())
    };
    let handles: Vec<_> = (0..20)
        .map(|_| {
            let (s, e) = (s.clone(), entry.clone());
            std::thread::spawn(move || s.rewarm(&e))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    let peak = prov.peak.load(Ordering::SeqCst);
    assert!(
        peak as usize <= MAX_CONCURRENT_REWARMS,
        "{peak} re-warms ran at once, cap is {MAX_CONCURRENT_REWARMS}"
    );
    let t = Instant::now();
    s.stop();
    for h in handles {
        h.join().unwrap();
    }
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "Stop left re-warm threads blocked on a stalled provider"
    );
}

// ── prefetch_done_test.go ──

#[test]
fn a_jobs_end_is_announced_once() {
    let done = Arc::new(AtomicI32::new(0));
    let d2 = done.clone();
    let sink: EventSink = Arc::new(move |ev| {
        if ev.kind == EventKind::JobDone {
            d2.fetch_add(1, Ordering::SeqCst);
        }
    });
    let s = Arc::new(Scheduler::bare(
        None,
        Arc::new(String::new),
        Arc::new(String::new),
        Some(sink),
    ));
    let job = Arc::new(WarmJob::new("j", 1, 2, None));
    job.set_cached(2);
    s.write().jobs.insert("j".into(), job.clone());
    std::thread::scope(|sc| {
        for _ in 0..8 {
            sc.spawn(|| s.check_job_done(&job));
        }
    });
    assert_eq!(done.load(Ordering::SeqCst), 1, "job end announced more than once");
}

// ── prefetch_queue_test.go ──

fn item(score: f64) -> WorkItem {
    WorkItem {
        job: Arc::new(WarmJob::new("", 0, 0, None)),
        track: TrackItem::default(),
        token: String::new(),
        mut_: String::new(),
        lossless: false,
        hi_res: false,
        ctx: Context::background(),
        base_score: score,
        enqueued_at: Instant::now(),
    }
}

#[test]
fn a_closed_queue_hands_the_item_back() {
    let q = WorkQueue::new();
    q.close();
    let back = q
        .push(item(1.0))
        .expect("push on a closed queue must hand the item back");
    assert_eq!(back.base_score, 1.0);
    assert_eq!(q.depth(), 0, "a closed queue must not accept work");
}

#[test]
fn a_full_queue_evicts_the_lowest_score() {
    let q = WorkQueue::new();
    for i in 0..MAX_QUEUE_DEPTH {
        assert!(
            q.push(item((i + 1) as f64)).is_none(),
            "unexpected eviction while filling"
        );
    }
    let low = q
        .push(item(0.5))
        .expect("a lower-scored newcomer must be the one rejected");
    assert_eq!(low.base_score, 0.5);
    let ev = q.push(item(1e9)).expect("the lowest queued item must be evicted");
    assert_eq!(ev.base_score, 1.0);
    assert_eq!(
        q.pop().expect("an item").base_score,
        1e9,
        "pop must return the highest score first"
    );
}

// ── prefetch_security_test.go ──

#[test]
fn a_completed_job_is_pruned_and_an_incomplete_one_is_not() {
    let s = bare();
    let done = Arc::new(WarmJob::new("test-job-1", 1, 1, None));
    done.set_cached(1);
    let part = Arc::new(WarmJob::new("test-job-2", 1, 2, None));
    part.set_cached(1);
    {
        let mut st = s.write();
        st.jobs.insert("test-job-1".into(), done.clone());
        st.jobs.insert("test-job-2".into(), part.clone());
    }
    s.check_job_done(&done);
    s.check_job_done(&part);
    let st = s.mu.read().unwrap();
    assert!(
        !st.jobs.contains_key("test-job-1"),
        "checkJobDone should prune a completed job"
    );
    assert!(
        st.jobs.contains_key("test-job-2"),
        "checkJobDone must NOT prune an incomplete job"
    );
}

fn entry_at(id: &str, expires_in: i64, lossless: bool, hi_res: bool) -> PreWarmedEntry {
    let expires_at = if expires_in >= 0 {
        Instant::now() + Duration::from_secs(expires_in as u64)
    } else {
        Instant::now() - Duration::from_secs(-expires_in as u64)
    };
    PreWarmedEntry {
        lossless,
        hi_res,
        ..PreWarmedEntry::with_session(id, expires_at)
    }
}

#[test]
fn an_expired_pre_warmed_entry_is_not_returned() {
    let s = bare();
    s.write()
        .pre_warmed
        .insert("asset1".into(), entry_at("sess-1", -3600, false, false));
    assert_eq!(s.take_pre_warmed("asset1", false, false), None);
}

#[test]
fn a_valid_pre_warmed_entry_is_returned_once() {
    let s = bare();
    s.write()
        .pre_warmed
        .insert("asset2".into(), entry_at("sess-2", 3600, false, false));
    assert_eq!(s.take_pre_warmed("asset2", false, false).as_deref(), Some("sess-2"));
    assert_eq!(
        s.take_pre_warmed("asset2", false, false),
        None,
        "the entry is consumed on the first take"
    );
}

/// A session pre-warmed at one quality tier must not go to a request for the other: serving a lossless session to an AAC
/// request, or the reverse, would play the wrong codec.
#[test]
fn a_quality_mismatch_is_rejected_and_consumed() {
    let s = bare();
    s.write()
        .pre_warmed
        .insert("asset3".into(), entry_at("sess-3", 3600, false, false)); // warmed for AAC
    assert_eq!(
        s.take_pre_warmed("asset3", true, false),
        None,
        "requesting lossless must not get the AAC session"
    );
    assert!(
        !s.mu.read().unwrap().pre_warmed.contains_key("asset3"),
        "the mismatched entry must be consumed"
    );
    s.write()
        .pre_warmed
        .insert("asset4".into(), entry_at("sess-4", 3600, true, false));
    assert_eq!(
        s.take_pre_warmed("asset4", true, false).as_deref(),
        Some("sess-4"),
        "a match succeeds"
    );
}

#[test]
fn a_missing_pre_warmed_entry_is_not_found() {
    assert_eq!(bare().take_pre_warmed("nonexistent", false, false), None);
}

/// Hi-res is a tier of lossless: a session warmed for the capped tier must not serve a hi-res request, nor the reverse, or
/// the tier chosen in Settings is silently ignored for the next track.
#[test]
fn the_hi_res_tier_must_match() {
    // (name, warmed hi-res, wanted hi-res, warmed lossless, wanted lossless, expected)
    for (name, warmed_hi, want_hi, warmed_ll, want_ll, ok) in [
        ("capped entry, hi-res request", false, true, true, true, false),
        ("hi-res entry, capped request", true, false, true, true, false),
        ("hi-res entry, hi-res request", true, true, true, true, true),
        ("capped entry, capped request", false, false, true, true, true),
        (
            "hiRes flag without lossless is ignored",
            false,
            true,
            false,
            false,
            true,
        ),
    ] {
        let s = bare();
        s.write()
            .pre_warmed
            .insert("a".into(), entry_at("s", 3600, warmed_ll, warmed_hi));
        assert_eq!(s.take_pre_warmed("a", want_ll, want_hi).is_some(), ok, "{name}");
    }
}

#[test]
fn error_digits_inside_ids_are_not_status_codes() {
    for (msg, want) in [
        ("open 1440340123: connection reset by peer", FAIL_REASON_NETWORK),
        ("webplayback 1440340123: HTTP 401", FAIL_REASON_AUTH),
        ("status 403 forbidden", FAIL_REASON_AUTH),
        ("catalog 1404123: 404", FAIL_REASON_NOT_FOUND),
        ("asset 9403401: timeout", FAIL_REASON_TIMEOUT),
    ] {
        assert_eq!(classify_error(Some(&anyhow!("{msg}"))), want, "{msg}");
    }
}

// ── session_ownership_test.go ──

fn wait_pre_warmed(s: &Scheduler, asset: &str) -> PreWarmedEntry {
    let mut got = None;
    wait_until("the track to be pre-warmed", || {
        got = s.mu.read().unwrap().pre_warmed.get(asset).cloned();
        got.is_some()
    });
    got.unwrap()
}

/// Prefetch of a track playback already opened must not capture, and later release, playback's session.
#[test]
fn prefetch_never_releases_the_playback_session() {
    let (s, pm) = ok_scheduler();
    let playing = pm
        .open(
            &Context::background(),
            &OpenRequest {
                asset_id: "Y".into(),
                storefront: "us".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let mut p = ContextPayload::default();
    p.context.reason = "album-open".into();
    p.tracks = vec![TrackItem {
        asset_id: "Y".into(),
        storefront: "us".into(),
        ..Default::default()
    }];
    s.submit(&p);

    let mut e = wait_pre_warmed(&s, "Y");
    assert_ne!(e.session_id, playing.id, "prefetch captured the playback session");
    e.expires_at = Instant::now() - Duration::from_secs(1);
    s.write().pre_warmed.insert("Y".into(), e);
    s.prune_expired_pre_warmed();
    assert!(
        pm.get_session(&playing.id).is_some(),
        "pruning pre-warmed sessions deleted the session the user is playing"
    );
    s.stop();
}

#[test]
fn a_rewarm_keeps_the_lossless_tier() {
    let (s, _pm) = ok_scheduler();
    s.rewarm(&PreWarmedEntry {
        lossless: true,
        req: OpenRequest {
            asset_id: "L".into(),
            lossless: true,
            ..Default::default()
        },
        ..PreWarmedEntry::with_session("", Instant::now())
    });
    assert!(
        s.take_pre_warmed("L", true, false).is_some(),
        "the re-warmed lossless session was stored as AAC and rejected"
    );
    s.stop();
}

#[test]
fn the_queue_depth_is_bounded_and_every_job_accounted() {
    // No workers: nothing drains the queue, as when workers yield to playback.
    let s = bare();
    let mut p = ContextPayload::default();
    p.context.reason = "album-open".into();
    for i in 0..25 {
        p.tracks.push(TrackItem {
            asset_id: char::from(b'a' + i as u8).to_string(),
            signals: TrackSignals {
                play_count: i,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let job_ids: Vec<String> = (0..40).map(|_| s.submit(&p)).collect(); // 40 x 25 = 1000 items
    assert_eq!(s.wq.depth(), MAX_QUEUE_DEPTH);
    let mut queued: std::collections::HashMap<*const WarmJob, i64> = Default::default();
    s.wq.with_items(|items| {
        for it in items {
            *queued.entry(Arc::as_ptr(&it.job)).or_default() += 1;
        }
    });
    for id in job_ids {
        let Some(j) = s.mu.read().unwrap().jobs.get(&id).cloned() else {
            continue; // fully evicted jobs are done and pruned
        };
        let snap = j.snapshot();
        let q = queued.get(&Arc::as_ptr(&j)).copied().unwrap_or(0);
        assert_eq!(
            snap.cancelled + q,
            snap.total,
            "job {id}: cancelled {} + queued {q} != total {}",
            snap.cancelled,
            snap.total
        );
    }
}

// ── the JSON the server reads and writes ──

#[test]
fn the_payload_decodes_and_the_events_encode_as_in_go() {
    let p: ContextPayload = serde_json::from_str(
        r#"{"context":{"type":"album","id":"1","reason":"album-open"},"currentIndex":2,"lossless":true,"hiRes":true,
            "tracks":[{"assetId":"9","storefront":"us","metadata":{"albumTrackIndex":3},
                       "signals":{"favorite":true,"applePopularity":0.5,"playCount":4,"queueDistance":-1}}]}"#,
    )
    .unwrap();
    assert_eq!(
        (p.context.reason.as_str(), p.current_index, p.lossless, p.hi_res),
        ("album-open", 2, true, true)
    );
    assert_eq!(p.tracks[0].metadata.album_track_index, 3);
    assert!(p.tracks[0].signals.favorite && p.tracks[0].signals.queue_distance == -1);

    let mut ev = Event::new(EventKind::TrackCached, "j1", 7);
    ev.asset_id = "9".into();
    ev.cached = 1;
    ev.total = 3;
    assert_eq!(
        serde_json::to_string(&ev).unwrap(),
        r#"{"kind":"prefetch.cached","jobId":"j1","generation":7,"assetId":"9","total":3,"cached":1}"#
    );
    assert_eq!(
        serde_json::to_string(&Event::new(EventKind::JobCancelled, "j1", 7)).unwrap(),
        r#"{"kind":"prefetch.cancelled","jobId":"j1","generation":7}"#
    );
}

/// Refuses every open with the given words.
struct Refusing(&'static str);

impl Provider for Refusing {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        Err(anyhow::anyhow!("{}", self.0))
    }
}

#[test]
fn a_track_that_cannot_be_opened_counts_as_failed() {
    // A permanent refusal is not retried; a passing one is, after a second.
    for (why, retries) in [("401 unauthorized", false), ("connection reset", true)] {
        let pm = Arc::new(Manager::without_reaper(Arc::new(Refusing(why))));
        let s = Scheduler::new(pm, creds(), || "m".to_owned(), None, 1);
        let id = s.submit(&payload("queue-change", 0, 2));
        if retries {
            wait_until("a retry", || s.total_retries.load(Ordering::SeqCst) > 0);
            s.stop();
        } else {
            wait_until("the failure", || s.total_failed.load(Ordering::SeqCst) >= 1);
            assert_eq!(s.total_retries.load(Ordering::SeqCst), 0);
        }
        assert!(!id.is_empty());
        assert_eq!(s.prewarm_count(), 0);
    }
}

#[test]
fn a_stale_or_mismatched_session_is_warmed_again_and_clearing_releases_them() {
    let (s, pm) = ok_scheduler();
    let take = |lossless: bool, expires: i64| {
        let mut entry = entry_at("old", expires, false, false);
        entry.req.asset_id = "a".into();
        s.write().pre_warmed.insert("a".into(), entry);
        assert_eq!(s.take_pre_warmed("a", lossless, false), None);
        wait_until("the re-warm", || s.prewarm_count() == 1);
    };
    take(false, -5);
    take(true, 500);
    let warmed = s.write().pre_warmed.get("a").cloned().expect("warmed");
    assert!(warmed.lossless, "at the quality just asked for");
    s.clear_pre_warmed();
    assert_eq!(s.prewarm_count(), 0);
    assert!(!pm.is_streaming());
    s.stop();
}
