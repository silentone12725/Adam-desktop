# Contract between the Go and Rust engines

`scripts/diff_engines.py` starts both engines in disjoint profiles (own `HOME`, `XDG_*`, `TMPDIR`, working directory, certificate
directory and port; each binary is copied into its profile next to a fixture `fonts/` folder and `libdrm_client.so`) and compares
what comes back over HTTP/1.1 on TLS. Use the engine built with cgo and `-tags adamplay_backend` (the full engine): without the
DRM layer the identity routes answer 503 in Go and the identity scenarios compare nothing useful. HTTP/2 is not exercised.

    python3 -I scripts/diff_engines.py --go PATH --rust PATH [--skip parser,routes,identity-env,api-token] [--only SUBSTR]
                                       [--slow | --group identity-rotation] [--fuzz N --seed S]

## Files

| File | What it is |
|---|---|
| `routes.json` | The gate: the 69 API routes and `/fonts/` (class `static`), each with `kind`, `mutating`, a sample request and the expected status. `crates/server/src/route_inventory_tests.rs` asserts the routes registered by `register_all` equal this file exactly (and that every sample reaches its own pattern), so a route cannot be added or dropped silently. |
| `debug-routes.json` | The five `pprof` routes (`ADAM_DEBUG=1` only): exempt from matching, not ported. |
| `header-classes.json` | Every response header belongs to a class: `exact`, `per_engine` (checked against each engine's own expected value: `Access-Control-Allow-Origin`), `generated` (`Date`, IMF-fixdate within 5 s), `derived` (`Content-Length`, `Transfer-Encoding`: consistent with the body and with each other, equal across engines when the bodies are), `must_be_absent`, `ignored`, `rust_only` (approved extras; none today), plus `required` headers per kind. A header in no class fails the run. |
| `volatile-fields.json` | JSON path to rule (`number`, `hex`, `time-rfc3339`, `string`, `sort-by`, ...), each with a reason; `hex` can pair a value with a captured variable (identity token, saved-identity ids by label). A field that differs and has no rule fails the run. |
| `state-classes.json` | After a group the engines are stopped and the two profile trees compared: `deterministic` (bytes equal), `canonicalized` (JSON equal after dropping time fields; `library.enc` is decrypted with the profile's own key), `random` (format, size, mode, loopback CA fingerprint and constraints), `presence` (existence, mode, lock released), `must_be_absent`, `excluded` (with a reason). Saved identity folders are paired by label. A path in no class fails the run. |
| `scenarios.json` | Step language with captured variables (`${var}`, `${other:var}` for the other engine's value): the identity token table, cache and library flows, the `/fonts/` file server, `ADAM_DEVICE_PROFILE` and `ADAM_API_TOKEN` engines. |
| `parser-exceptions.json` | Head-parser cases allowed to differ (empty). |

## What is covered

* **parser group:** 97 raw-stream cases (Host, Origin, preflight, router, malformed heads and bodies) and seeded fuzz streams.
* **routes group:** for every row of `routes.json`: the sample request, a preflight (`OPTIONS`), and for GETs an own-origin request
  (`Origin: http://127.0.0.1:<port>`) and a `HEAD`; status, headers by class, body (JSON structurally, SSE event by event, text,
  zip entries and manifest, binary by hash). The libvlc routes compare normally when both engines have libvlc; if only one has it
  the run records an environment exception with the reason instead of comparing.
* **Identity token table** (`identity-token-table`): token missing, empty, wrong, 64 and 65 characters, body not JSON, unknown
  field, trailing data, over the size limit, bad kind, unknown preset and id, apply, saveCurrentAs, duplicate and invalid labels,
  export (short and long passphrase, bad label, unknown source and id, success), the other engine's export imported (cross-read both
  ways), duplicate import, wrong passphrase, five failed imports then 429, an unwritable identities folder (500, no path), the
  store limit of ten. `identity-env`: `ADAM_DEVICE_PROFILE` set (409). `api-token`: `ADAM_API_TOKEN` forms and precedence.
  `identity-token-rotation` (`--slow`, about 21 minutes): a token from one rotation ago is accepted, from two is refused.
* **Fonts:** files, `HEAD`, ranges, `If-Modified-Since`, `If-Match`, `If-Range`, index.html, directory listing, redirects, path
  cleaning and traversal attempts.
* **State:** the profile trees after each group (see `state-classes.json`), the safety checks (profile variables inside the
  engine's own tree, no open file in the real Adam profile) and a clean exit on closing stdin.

## Not covered

Anything that needs an Apple account or the network (sign-in, lossless playback, key fetches, catalog/lyrics/artwork success
paths: samples use invalid ids so both engines answer before any request leaves the machine), identity `apply` while signed in
(409), HTTP/2, multipart range bodies (random boundary), the 35-second SSE heartbeat, golden captures, the system MIME tables
that Go's `mime.TypeByExtension` reads for extensions beyond its built-ins (the fixture fonts avoid them).

## Known differences from the Go engine

Approved by the user on 2026-12-08, and the reason each stays:

* **`Expect: 100-continue`:** hyper sends `100 Continue` when the handler's body is first read; Go sends it only when the handler
  itself reads it. A request no route answers (404, 405, a redirect) is answered without it, as in Go; only a routed handler
  that never reads its body (a `GET` carrying `Expect`) still gets the interim response. No client of the engine sends `Expect`.
* **Ranges** (`servecontent.rs`): an unknown range unit is ignored and the whole file sent (RFC 9110 14.2), and `bytes=-0` is
  a 416. Go answers 416 to the first and a malformed 206 to the second.
* **Idle player position:** with nothing loaded Go (libvlc) answers `posMs`/`lengthMs` -1, Rust 0.
* **Library cache:** the Rust engine also keeps each library item as Apple sent it (`metadata` in `library.enc`).
* **`ttlDays`** on `/cache/mv` (a time limit only the Rust engine has) is sent only when set.
* **`Vary: Origin`** is added to every response that carries the CORS headers, by both engines.
* **`next` links** from the catalog must be API paths, and library-playlist paging stops after 200 pages.
* **Resumable downloads (Rust only):** a cache download cut off after a checkpoint leaves `<file>.tmp` and `<file>.tmp.resume`
  (good byte count, then the resume state) and the next play carries on from there; start-up and shutdown keep a partial whose
  note the file backs and remove the rest. Go removes every `.tmp`. Compare the profiles of a run that is not cut off.
* The Go engine built without cgo has no libvlc and no DRM layer; always compare against the cgo build (`-tags adamplay_backend`).

The Rust side of the head rules is `crates/server/src/headguard.rs` (`GoHeadGuard`): hyper refuses malformed heads before any
of the server's code runs, so HTTP/1.1 connections read through a scanner that applies Go's checks, in Go's order, and answers
with Go's exact bytes.

Not covered here, and needing a signed-in account: sign-in, lossless playback, key fetches.
