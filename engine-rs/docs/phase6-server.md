# Phase 6: the server

The `adam-server` crate is the `engine-rs` binary: the loopback HTTPS API of `engine/cmd`, with the same routes, the same guard
and the same start-up and shutdown behaviour.

## What is in

* **Transport:** tokio, hyper and rustls (TLS 1.3 only, ALPN `h2` and `http/1.1`), the name-constrained loopback CA published
  through `ADAM_LOOPBACK_CERT_DIR` before the first handshake, the per-user peer check on Linux (`/proc/net/tcp`), a 10 s head
  read timeout and a 64 KiB header block, no write timeout, request contexts cancelled when the client goes.
* **Pipeline:** `corsPreflightHandler(requireToken(token, mux))` as `App::handle`: the guard (Host, Origin, preflight), the
  token gate, then a ServeMux-compatible router (`router.rs`: method patterns, `{id}`, subtree patterns, 404, 405 with `Allow`,
  301 to the clean path).
* **Routes:** the 69 API routes and `/fonts/`, checked against `verification/routes/*.json` by
  `handlers::inventory_tests::the_routes_are_the_go_inventory_exactly`. `/fonts/` is `http.FileServer` over `fonts/` next to the
  binary, with `ServeContent`'s range, `If-Modified-Since`, `If-Range` and precondition rules (`servecontent.rs`).
* **Assembly** (`assemble.rs`): `ApiServer::new`, `start` and `stop` in `NewAPIServer`'s order: the DRM manager first (as the
  CBCS dialer), then the playback manager, scheduler, disk cache, library, export manager and libvlc. `main.rs` reads
  `config.yaml`, starts, and stops on SIGINT, SIGTERM, SIGHUP or (with `ADAM_EXIT_ON_STDIN_EOF=1`) stdin EOF, with the 20 s
  watchdog and the second-signal exit.
* **Adapters** (`adapters.rs`): `core/fairplay` as the Apple provider's `FairPlay`, the DRM manager as the account token
  source and CBCS dialer, and the disk cache as the export manager's `AudioCache`.

## Tests

Every Go test of `engine/cmd` has a row in `PARITY.md` that names a Rust test (`python3 -I scripts/parity.py check`). The live
tests (`engine/core/e2e` and the two `cmd` ones) are `#[ignore]`d and need credentials: run them with
`cargo test -p bad-apple-e2e -p bad-apple-server -- --ignored live_`.

## Not done yet

These are the parts of the plan that need either a second engine to compare against or a Windows machine, and so are not
covered by the Rust tests above:

1. **`GoHeadGuard` and `FuzzRequestStream`:** hyper rejects malformed HTTP/1 request heads before the guard runs, so the
   status, headers and body of those 400s are hyper's, not Go's. The differential parser fuzz against the Go engine is not
   written, and the exceptions list (`contract/parser-exceptions.md`) does not exist yet.
2. **The differential harness** (both engines, one fixture tree, `volatile-fields.json`, `header-classes.json`,
   `state-classes.json`), the golden captures, and the schema layer of the route inventory.
3. **Idle timeout:** Go closes a keep-alive connection after 2 minutes idle; the Rust server has the head read timeout and the
   header limit but no idle timer yet.
4. **Windows:** the owner-SID peer check (`GetExtendedTcpTable`, `peercred_windows.go`) is not ported; on Windows the peer
   check is skipped. This needs the native Windows CI job to build and test.
5. **Sign-in, lossless and the real FairPlay path** run only against the user's account; the code is wired
   (`assemble.rs`) and the live tests are in place, but they were not run here.
6. **Phase 7:** the Electron spawn-contract tests against both binaries, `ADAM_ENGINE_IMPL`, `scripts/build-engine.sh`
   for Rust, and the installers.
