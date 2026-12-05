# engine-rs

A Rust port of the Go engine in `../engine/`. It is a skeleton for now: every crate is empty and the
`engine-rs` binary only parses `--api <port>` like `engine/cmd/main.go` and exits.

## Rollout

The Rust engine will run side by side with the Go engine, then replace it. Electron will pick the
implementation with `ADAM_ENGINE_IMPL=rust` (not wired yet; the Go engine stays the default until the
Rust one passes the same tests and the lossless path is verified).

## Crate map

| Crate (dir under `crates/`) | Ports (Go) |
|---|---|
| `appdir` | `engine/internal/appdir` |
| `core` | `internal/ring`, `internal/randid`, `internal/vlog`, `core/media`, `core/pipeline`, `core/tracer`, `utils/config`, `utils/mvlabel` |
| `hls` | `core/hls` |
| `mp4` | `mp4ff` usages |
| `diskcache` | `core/diskcache` |
| `library` | `core/library` |
| `ampapi` | `utils/ampapi` |
| `lyrics` | `utils/lyrics` |
| `apple` | `core/apple` |
| `fairplay` | `core/fairplay`, `utils/alacstream` |
| `streams` | `utils/aacstream` (including the Widevine cdm) |
| `drm-sys` | FFI to `drm/libdrm_client` |
| `drm` | `core/drm` |
| `vlc-sys` | FFI to libvlc |
| `vlc` | `core/vlc` |
| `playback` | `core/playback` |
| `prefetch` | `core/prefetch` |
| `export` | `core/export` |
| `dsp` | `core/autoeq`, `core/cavern`, `core/ffmpeg` (behind the `dsp` feature, unwired) |
| `server` | `engine/cmd` (binary `engine-rs`) |

Package names are `adam-<crate>`.

## Build and test

```sh
cd engine-rs
cargo build --workspace
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p bad-apple-server -- --api 20030
```

## Rules

- No `unsafe` outside the `*-sys` crates (`drm-sys`, `vlc-sys`); the workspace lint is `forbid`.
- ALAC/lossless behaviour must be byte-identical to the Go engine.
- Dependencies are added only when code uses them. Do not copy code from other Rust projects.
- `engine-rs/target/` is never committed.

## Concurrency model

The media pipeline is blocking: sources and stages use `std::io::Read`/`Write` on OS threads joined by
in-memory pipes (`bad_apple_core::pipe`), the way the Go engine uses goroutines and `io.Pipe`. Cancellation,
deadlines and context values travel in `bad_apple_core::context::Context`. Only the HTTP server layer is
async; it hands work to these threads. This keeps libvlc and FairPlay FFI calls (which block) simple and
lets the Rust code follow the Go code line by line.
