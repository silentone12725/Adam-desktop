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

## Done since

* **`GoHeadGuard`** (`headguard.rs`) and the differential harness (`scripts/diff_engines.py`, `contract/`): the same
  request streams go to the Go and the Rust engine and every response is compared; 97 curated cases plus seeded fuzz
  streams (`--fuzz N --seed S`). Known gap: with `Expect: 100-continue`, hyper sends `100 Continue` at once where Go
  sends it only when the handler reads the body.
* **Idle timeout** (2 minutes, `serve.rs`) and the **Windows peer check** (`drm-sys/winpeer.rs`, `winstats.rs`); the
  workspace tests and the Electron contract tests pass on the Windows VM.
* **Phase 7 pieces:** `ADAM_ENGINE_IMPL` (`electron/platform.mjs`, `test/engine-impl.test.mjs`),
  `scripts/build-engine-rs.sh`, and the CI job.

## Route gate and differential contract

`contract/routes.json` (69 API routes + `/fonts/`) is checked against the real assembly by
`route_inventory_tests.rs`, and drives the harness: every row's sample, preflight, own-origin and HEAD variants go to both
engines, compared under `header-classes.json` and `volatile-fields.json`; scenarios cover the identity token table, cache,
library and `/fonts/`; after each group the profile trees are compared under `state-classes.json`. See `contract/README.md` for
exactly what is and is not covered. Differences the harness found and fixed in the Rust engine: whole floats written as `0.0`
instead of `0`; `syncedAt` in UTC instead of the local offset; MV cache size and clear ignoring the decrypted-track folder;
`/fonts/` content type of `index.html`, `Last-Modified` on 412 and 416 answers; saved identity folders created 0755 instead of 0700.

## Not done yet

1. Golden captures and the HTTP/2 comparison are not done; `contract/parser-exceptions.json` is empty.
2. Sign-in, lossless and the real FairPlay path run only against the user's account (not run here).
3. Installers and the cutover (Phase 7 beyond the above).
