// Package prefetch implements background cache warming for upcoming tracks.
//
// The Scheduler accepts a ContextPayload (PUT /api/v1/playback/context) and
// enqueues HLS segment warming jobs for each selected track.  Workers stream
// each track to io.Discard, which fills the engine's segment cache as a side-
// effect.  On subsequent real playback the segments are already in cache, so
// "Stream open" latency drops from 35–60 s to ~2 s.
//
// Separation of concerns:
//   - The renderer sends context + UI-derived signals.
//   - The scheduler owns all scheduling policy (which tracks, what order,
//     concurrency, retries).  Clients must not assume a particular algorithm.
//   - Scoring weights and strategy specifics are implementation details.
//   - Progress events are emitted over SSE via the EventSink.
//
// The package is split across a few files by concern:
//   - queue.go: the generic bounded priority queue of *workItem.
//   - job.go: the event/job model (WarmJob, Event, TrackItem, etc.).
//   - scheduler.go: the Scheduler orchestration (Submit, workers, retries).
package prefetch
