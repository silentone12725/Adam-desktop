# Contract between the Go and Rust engines

`scripts/diff_engines.py` starts both engines in disjoint profiles (own `HOME`, `XDG_*`, `TMPDIR`, working directory, certificate
directory and port), sends each the same raw HTTP/1.1 bytes over TLS, and compares what comes back: every response's status
line, headers (names case-insensitive, `Date` dropped, each engine's own port normalised), body, and whether the server closed
the connection. It covers the Host and Origin rules, preflight, the router, plain API answers and a catalogue of malformed
heads and bodies; `--fuzz N --seed S` adds N mutated streams (the differential `FuzzRequestStream`).

`parser-exceptions.json` lists the cases that are allowed to differ, each with the reason. It is empty: every case matches.

The Rust side of the head rules is `crates/server/src/headguard.rs` (`GoHeadGuard`): hyper refuses malformed heads before any
of the server's code runs, so HTTP/1.1 connections read through a scanner that applies Go's checks, in Go's order, and answers
with Go's exact bytes.

Not covered here, and needing a signed-in account: sign-in, lossless playback, key fetches.
