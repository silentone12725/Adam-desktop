# Direct-output ALAC player: progress

An opt-in second playback backend for lossless audio: the engine decodes ALAC itself and writes PCM straight to the sound
device (ALSA on Linux, WASAPI exclusive mode on Windows) instead of handing the file to VLC. VLC stays the default and the only
backend until this ships. The Go engine never gets it (`GET /api/v1/audio/output` answers `{"supported": false}` there).

* What to build: [`../custom-player-spec.md`](../custom-player-spec.md)
* Why, and the research behind it: [`../custom-player-plan.md`](../custom-player-plan.md), [`../bit-perfect-plan.md`](../bit-perfect-plan.md)
* The phase list: "Phase 8" in the engine-rs plan. This file tracks it.
* Branch: `feature/alac-player` (cut from `rust-engine`; not merged into it).

Rule for every phase: no change to the VLC or lossless path that exists today (`core/vlc`, `fairplay` CBCS, the VLC routes).
The player is additive code behind a switch that is off by default.

## Where it stands

| Phase | What | State |
|---|---|---|
| 0 | Decisions D1 to D7 | D1 to D6 decided; D7 open (see below) |
| 1 | Reader and decoder, no OS needed (`adam-alac`) | **Done** |
| 2 | Player core with a fake sink (`adam-player`, `adam-sink`) | **Done** |
| 3 | Fixtures and the decode-equality gate | **Done**, except the fairplay-pipeline pass (below) |
| 4 | Linux ALSA backend (`adam-sink-alsa`) | Not started |
| 5 | Windows WASAPI backend (`adam-sink-wasapi`) | Not started |
| 6 | Route wiring and rollout | Not started |
| 7 | Opt-in soak | Not started |

Phases 4, 5 and 7 need hardware or testers; 6 needs the engine's playback routes.

## What exists

| Crate | Holds | Tests |
|---|---|---|
| `adam-alac` | fMP4 packet reader with a seek index built as it reads, edit-list (`edts/elst`) trim, Symphonia decoder wrapper, `PcmStream`, fixture builders | 9 decode-equality + 16 reader |
| `adam-sink` | the `Sink` trait and format types, `VolumeCurve`, `FileSink`, `FakeSink`, `status_label` | 12 |
| `adam-player` | the state machine and the `Player` API: a decode thread feeds a bounded ring, a sink thread drains it; position is frames written minus the sink's delay, never wall-clock time | 23 |

Also: fuzz targets `alac_packets` and `alac_decoder` (`engine-rs/fuzz`), 30 s each with no crash; 11 FFmpeg-encoded fixtures
(376 KB) under `crates/alac/testdata`, regenerated with `cargo run -p bad-apple-alac --example gen_fixtures`.

Run the lot:

```sh
cd engine-rs
cargo test -p bad-apple-alac -p bad-apple-sink -p bad-apple-player
ADAM_REQUIRE_FFMPEG=1 cargo test -p bad-apple-alac   # fails instead of skipping when ffmpeg is missing
cargo +nightly fuzz run alac_decoder -- -max_total_time=30   # from engine-rs/fuzz
```

## Decisions

| | Decision | Status |
|---|---|---|
| D1 | Decoder: Symphonia (`symphonia-codec-alac`) against FFmpeg's decoder | **Symphonia.** Both match `ffmpeg -f s32le` on 11 of 11 sources (mono to 8 channels, 16 and 24 bit, 44.1/48/96 kHz); Symphonia ran 254x real time on 24-bit 96 kHz stereo, libavcodec 220x. Both pass, so the no-C-dependency one wins. Numbers are in the docs of `tests/gate.rs`. |
| D2 | Touching the VLC route is authorised | Decided (not used yet) |
| D3 | PipeWire freed only through its runtime client API, session-scoped, reverted on shutdown | Decided; belongs to Phase 4 |
| D4 | Volume is a dB-linear curve, unity only at exactly 100% | Decided; implemented in `VolumeCurve` |
| D5 | Windows exclusive mode, released on pause and focus loss | Decided; belongs to Phase 5 |
| D6 | A rate change between tracks is an explicit, observable `Paused` transition | Decided; implemented and tested |
| D7 | Hardware spike (`examples/dac_spike`) on a real DAC | **Open:** which contributor and which hardware |

## Differences from the spec, and why

* **Volume at 0%:** the §6.1 comment says 0% is -60 dB, but its code returns 0.0. The code was followed: 0% is a mute and 1% is
  -59.4 dB.
* **`events()`** returns `Option<Receiver>`, taken once, and `Player` is `Sync`.
* **Gapless** is continuous writes with no `sink.drain()` between tracks of the same format; drain happens at the end of the queue
  and before a format change. Draining at every boundary would leave an audible gap.
* **Channel order:** 6.1 and 7.1 follow FFmpeg's back-pair order, so a sink must use the back-variant speaker masks for them.
* **Pause and seek** take effect between writes, so a device that blocks while paused needs a write that returns within about
  one device buffer.
* The epoch counter is called `epoch` (`gen` is a keyword in edition 2024).

## Not done yet

* **Phase 3 leftover:** the §9 fixture pass through the existing `crates/fairplay` pipeline needs CBCS-encrypted fixtures.
* **Phase 4, ALSA:** exact-rate negotiation with read-back, `Busy` on errno 16, the PipeWire request from D3, and a write that
  cannot block for longer than one device buffer.
* **Phase 5, WASAPI:** a `cargo check` on the Windows VM first (there is no Windows target in the Linux build environment), then
  release on pause and focus loss, the error mapping, the MMCSS call.
* **Hardware spike (D7)** on a physical DAC, for both backends.
* **Phase 6, wiring:**
  * the second `vlc` route implementation and `GET /api/v1/audio/output`;
  * the Settings switch (accent `#fc3c44`, default off);
  * EQ, Atmos and binaural forcing VLC;
  * an `bad_apple_player::Source` over the engine's `StreamingReader`, with its `abort`;
  * a fall back to VLC when the player reports `Failed`;
  * engine shutdown through `Player::stop` and `Drop`.
* **Phase 7, soak:** opt-in nightly with the switch on for testers; no regression in the default VLC path.

## Updating this file

Change the table and the "Not done yet" list in the same commit as the work. Keep numbers (tests, speeds) next to where they
were measured.
