//! The engine epoch and the SSE event bus (`epochManager`, `eventBus`).
//!
//! Every event carries the epoch generation it was emitted in, so a client can discard anything older than the last
//! `engine.snapshot` it saw. The bus keeps the last [`RING_SIZE`] events so a reconnecting client (`Last-Event-ID`) is
//! replayed what it missed, or told to resync when the ring no longer holds it.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use time::OffsetDateTime;

/// Why the engine epoch advanced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EpochReason {
    #[serde(rename = "engine-start")]
    EngineStart,
    #[serde(rename = "session-changed")]
    SessionChanged,
}

/// An immutable snapshot of the current engine epoch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EpochInfo {
    pub generation: u64,
    pub reason: EpochReason,
    /// When this epoch began.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

pub struct EpochManager {
    info: Mutex<EpochInfo>,
}

impl Default for EpochManager {
    fn default() -> Self {
        Self::new()
    }
}

impl EpochManager {
    pub fn new() -> EpochManager {
        // Generation 1 first, so 0 unambiguously means "the client has never seen a snapshot".
        EpochManager {
            info: Mutex::new(EpochInfo {
                generation: 1,
                reason: EpochReason::EngineStart,
                since: OffsetDateTime::now_utc(),
            }),
        }
    }

    pub fn advance(&self, reason: EpochReason) -> EpochInfo {
        let mut g = self.info.lock().unwrap_or_else(|e| e.into_inner());
        *g = EpochInfo {
            generation: g.generation + 1,
            reason,
            since: OffsetDateTime::now_utc(),
        };
        *g
    }

    pub fn current(&self) -> EpochInfo {
        *self.info.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// One SSE frame: `id: N`, `event: type`, `data: {json}`.
#[derive(Debug, Clone, PartialEq)]
pub struct SseEvent {
    pub id: i64,
    pub kind: String,
    /// The payload, already serialised as Go's `json.Marshal` would (struct fields in declaration order).
    pub data: String,
    /// The engine epoch when it was emitted.
    pub generation: u64,
}

/// Events kept for replay; a power of two.
pub const RING_SIZE: usize = 256;
const RING_MASK: usize = RING_SIZE - 1;
/// What a subscriber may fall behind by before it is disconnected.
const SUBSCRIBER_BUFFER: usize = 64;

struct Inner {
    clients: HashMap<String, SyncSender<SseEvent>>,
    /// The monotonic event ID; every allocation goes through the lock.
    seq: i64,
    ring: Vec<Option<SseEvent>>,
    /// The next write slot (unbounded; masked on access).
    ring_pos: usize,
    /// Valid entries, 0 to [`RING_SIZE`].
    ring_len: usize,
}

pub struct EventBus {
    inner: Mutex<Inner>,
    epoch: Arc<EpochManager>,
}

/// What [`EventBus::subscribe_and_replay`] hands back.
pub struct Subscription {
    pub id: String,
    pub events: Receiver<SseEvent>,
    /// Ring events newer than the client's last ID.
    pub replay: Vec<SseEvent>,
    /// The client asked for a replay but the ring no longer holds what it missed (or the IDs started over): it must resync.
    pub truncated: bool,
}

/// `randID`: 8 random bytes as hex.
pub fn rand_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl EventBus {
    pub fn new(epoch: Arc<EpochManager>) -> EventBus {
        EventBus {
            inner: Mutex::new(Inner {
                clients: HashMap::new(),
                seq: 0,
                ring: vec![None; RING_SIZE],
                ring_pos: 0,
                ring_len: 0,
            }),
            epoch,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `nextID`: one ID, allocated under the bus lock so it is ordered with the ring writes.
    pub fn next_id(&self) -> i64 {
        let mut g = self.lock();
        g.seq += 1;
        g.seq
    }

    /// `unsubscribe`: drops the subscriber, which ends its receiver.
    pub fn unsubscribe(&self, id: &str) {
        self.lock().clients.remove(id);
    }

    /// `emit`: assigns an ID, appends to the ring and broadcasts, all under one lock so IDs, ring writes and fan-out are
    /// atomic with respect to each other. A subscriber that cannot keep up is disconnected, not skipped: it would otherwise
    /// keep a stale view believing it is current, and reconnects with `Last-Event-ID` to a replay (or a resync signal).
    pub fn emit<T: serde::Serialize>(&self, kind: &str, data: &T) {
        let data = bad_apple_core::gojson::marshal(data)
            .map_or_else(|_| "null".to_owned(), |b| String::from_utf8_lossy(&b).into_owned());
        // The epoch is read outside the bus lock: an event emitted just before an advance carries the old generation, which
        // is right, since it was produced before the boundary.
        let generation = self.epoch.current().generation;
        let mut g = self.lock();
        g.seq += 1;
        let ev = SseEvent {
            id: g.seq,
            kind: kind.to_owned(),
            data,
            generation,
        };
        let slot = g.ring_pos & RING_MASK;
        g.ring[slot] = Some(ev.clone());
        g.ring_pos += 1;
        if g.ring_len < RING_SIZE {
            g.ring_len += 1;
        }
        g.clients.retain(|_, tx| match tx.try_send(ev.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        });
    }

    /// `ringBounds`: the IDs of the oldest and newest events in the ring, both 0 when it is empty.
    pub fn ring_bounds(&self) -> (i64, i64) {
        let g = self.lock();
        if g.ring_len == 0 {
            return (0, 0);
        }
        let oldest_slot = g.ring_pos - g.ring_len;
        let oldest = g.ring[oldest_slot & RING_MASK].as_ref().map_or(0, |e| e.id);
        let newest = g.ring[(g.ring_pos - 1) & RING_MASK].as_ref().map_or(0, |e| e.id);
        (oldest, newest)
    }

    /// `subscribeAndReplay`: registers a subscriber and returns the ring events with ID greater than `after_id`, atomically,
    /// so none can be emitted in the gap. `after_id` -1 is a first-time connect (no replay).
    pub fn subscribe_and_replay(&self, after_id: i64) -> Subscription {
        let mut g = self.lock();
        let id = rand_id();
        let (tx, rx) = sync_channel(SUBSCRIBER_BUFFER); // absorbs events emitted while the replay is written
        g.clients.insert(id.clone(), tx);

        let mut replay = Vec::new();
        let mut truncated = false;
        if after_id > g.seq {
            // The client has seen events this bus never issued: the engine restarted and its IDs started over. Nothing it
            // remembers applies; make it resync.
            truncated = true;
        } else if after_id >= 0 && g.ring_len > 0 {
            let oldest_slot = g.ring_pos - g.ring_len;
            let oldest_id = g.ring[oldest_slot & RING_MASK].as_ref().map_or(0, |e| e.id);
            if after_id < oldest_id - 1 {
                truncated = true; // events between after_id+1 and oldest_id-1 were evicted
            } else {
                for i in 0..g.ring_len {
                    if let Some(ev) = &g.ring[(oldest_slot + i) & RING_MASK]
                        && ev.id > after_id
                    {
                        replay.push(ev.clone());
                    }
                }
            }
        }
        Subscription {
            id,
            events: rx,
            replay,
            truncated,
        }
    }

    pub fn client_count(&self) -> usize {
        self.lock().clients.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use super::*;

    fn bus() -> EventBus {
        EventBus::new(Arc::new(EpochManager::new()))
    }

    fn recv(s: &Subscription) -> SseEvent {
        s.events
            .recv_timeout(Duration::from_millis(100))
            .expect("timeout waiting for an event")
    }

    #[test]
    fn an_emitted_event_reaches_a_subscriber() {
        let b = bus();
        let s = b.subscribe_and_replay(-1);
        b.emit("test.event", &serde_json::json!({"k": "v"}));
        assert_eq!(recv(&s).kind, "test.event");
    }

    #[test]
    fn ids_increase() {
        let b = bus();
        let s = b.subscribe_and_replay(-1);
        for k in ["a", "b", "c"] {
            b.emit(k, &serde_json::Value::Null);
        }
        let mut prev = 0;
        for _ in 0..3 {
            let ev = recv(&s);
            assert!(ev.id > prev, "event ID {} not greater than previous {prev}", ev.id);
            prev = ev.id;
        }
    }

    #[test]
    fn a_reconnect_replays_what_it_missed() {
        let b = bus();
        let s = b.subscribe_and_replay(-1);
        for k in ["ev1", "ev2", "ev3"] {
            b.emit(k, &serde_json::Value::Null);
        }
        let mut last = 0;
        for _ in 0..3 {
            last = recv(&s).id;
        }
        b.unsubscribe(&s.id);
        // Reconnect with Last-Event-ID = last-1 (missed ev3).
        let again = b.subscribe_and_replay(last - 1);
        assert!(!again.truncated, "replay must not be truncated for recent events");
        assert!(!again.replay.is_empty(), "expected at least one replayed event");
        assert!(
            again.replay.iter().all(|e| e.id > last - 1),
            "replayed IDs must be greater than the requested one"
        );
    }

    #[test]
    fn a_first_connect_has_no_replay() {
        let b = bus();
        b.emit("old", &serde_json::Value::Null);
        let s = b.subscribe_and_replay(-1);
        assert!(s.replay.is_empty() && !s.truncated);
    }

    #[test]
    fn an_evicted_id_is_truncated() {
        let b = bus();
        for _ in 0..RING_SIZE + 10 {
            b.emit("fill", &serde_json::Value::Null);
        }
        assert!(
            b.subscribe_and_replay(1).truncated,
            "the requested ID was evicted from the ring"
        );
    }

    #[test]
    fn ring_bounds() {
        let b = bus();
        assert_eq!(b.ring_bounds(), (0, 0), "an empty bus");
        b.emit("x", &serde_json::Value::Null);
        b.emit("y", &serde_json::Value::Null);
        let (oldest, newest) = b.ring_bounds();
        assert!(oldest != 0 && newest != 0 && oldest <= newest, "{oldest} {newest}");
    }

    #[test]
    fn unsubscribing_closes_the_channel() {
        let b = bus();
        let s = b.subscribe_and_replay(-1);
        b.unsubscribe(&s.id);
        assert_eq!(
            s.events.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn emit_and_subscribe_race_cleanly() {
        let b = Arc::new(bus());
        let mut hs = Vec::new();
        for _ in 0..10 {
            let b = b.clone();
            hs.push(std::thread::spawn(move || {
                b.emit("concurrent", &serde_json::Value::Null)
            }));
        }
        for _ in 0..5 {
            let b = b.clone();
            hs.push(std::thread::spawn(move || {
                let s = b.subscribe_and_replay(-1);
                std::thread::sleep(Duration::from_millis(1));
                b.unsubscribe(&s.id);
            }));
        }
        for h in hs {
            h.join().unwrap();
        }
    }

    /// A consumer that stops reading must be disconnected, not silently dropped from: it would otherwise keep a stale view
    /// believing it is current. Other subscribers are unaffected, and the bus never blocks.
    #[test]
    fn a_slow_consumer_is_disconnected() {
        let b = bus();
        let slow = b.subscribe_and_replay(-1);
        let fast = b.subscribe_and_replay(-1);
        let mut got = 0;
        for i in 0..200 {
            b.emit("tick", &serde_json::Value::Null);
            match fast.events.try_recv() {
                Ok(_) => got += 1,
                Err(_) => panic!("the fast subscriber missed event {i}"),
            }
        }
        assert_eq!(got, 200);
        let delivered = slow.events.iter().count(); // must end (closed), not block for ever
        assert!(
            (1..=SUBSCRIBER_BUFFER).contains(&delivered),
            "the slow subscriber drained {delivered} buffered events, want 1..=64 before the close"
        );
        assert_eq!(b.client_count(), 1, "only the fast one is left");
    }

    /// After an engine restart event IDs start over, so a client's Last-Event-ID can be larger than anything the new bus ever
    /// issued. That must read as "resync", not as an empty replay.
    #[test]
    fn a_last_event_id_from_before_a_restart_is_truncated() {
        let b = bus();
        b.emit("a", &serde_json::Value::Null);
        b.emit("b", &serde_json::Value::Null);
        let s = b.subscribe_and_replay(500);
        assert!(s.truncated && s.replay.is_empty(), "truncated with no replay");
        let s = b.subscribe_and_replay(1);
        assert!(
            !s.truncated && s.replay.len() == 1,
            "a current Last-Event-ID must still replay normally"
        );
        assert!(
            !bus().subscribe_and_replay(0).truncated,
            "a fresh bus and Last-Event-ID 0 must not be flagged"
        );
    }

    #[test]
    fn events_carry_the_epoch_generation() {
        let epoch = Arc::new(EpochManager::new());
        let b = EventBus::new(epoch.clone());
        let s = b.subscribe_and_replay(-1);
        b.emit("a", &serde_json::Value::Null);
        epoch.advance(EpochReason::SessionChanged);
        b.emit("b", &serde_json::Value::Null);
        assert_eq!((recv(&s).generation, recv(&s).generation), (1, 2));
        assert_eq!(epoch.current().reason, EpochReason::SessionChanged);
    }
}
