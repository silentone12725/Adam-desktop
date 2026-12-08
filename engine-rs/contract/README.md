# Contract between the Go and Rust engines

`scripts/diff_engines.py` starts both engines in disjoint profiles (own `HOME`, `XDG_*`, `TMPDIR`, working directory, certificate
directory and port), sends each the same raw HTTP/1.1 bytes over TLS, and compares what comes back: every response's status
line, headers (names case-insensitive, `Date` dropped, each engine's own port normalised), body, and whether the server closed
the connection. It covers the Host and Origin rules, preflight, the router, plain API answers and a catalogue of malformed
heads and bodies; `--fuzz N --seed S` adds N mutated streams (the differential `FuzzRequestStream`).

`parser-exceptions.json` lists the cases that are allowed to differ, each with the reason. It is empty: the cases that differ
below are not head-parser differences, or are approved changes to the wire contract.

## Known differences from the Go engine

Approved by the user on 2026-12-08, and the reason each stays:

* **`Expect: 100-continue`:** hyper sends `100 Continue` when the handler's body is first read; Go sends it only when the handler
  itself reads it. A request no route answers (404, 405, a redirect) is answered without it, as in Go; only a routed handler
  that never reads its body (a `GET` carrying `Expect`) still gets the interim response. No client of the engine sends `Expect`.
* **Ranges** (`servecontent.rs`): an unknown range unit is ignored and the whole file sent (RFC 9110 14.2), and `bytes=-0` is
  a 416. Go answers 416 to the first and a malformed 206 to the second.
* **`Vary: Origin`** is added to every response that carries the CORS headers (Go sends none).
* **`next` links** from the catalog must be API paths, and library-playlist paging stops after 200 pages.
* The harness case `get /api/v1/vlc/time` differs only when the Go engine under test is built without cgo (no libvlc) and the
  machine has VLC: use the cgo Go build for a like-for-like run.

The Rust side of the head rules is `crates/server/src/headguard.rs` (`GoHeadGuard`): hyper refuses malformed heads before any
of the server's code runs, so HTTP/1.1 connections read through a scanner that applies Go's checks, in Go's order, and answers
with Go's exact bytes.

Not covered here, and needing a signed-in account: sign-in, lossless playback, key fetches.
