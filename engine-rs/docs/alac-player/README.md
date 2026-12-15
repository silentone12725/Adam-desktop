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
| 3 | Fixtures and the decode-equality gate | **Done**, including the pass through the real fairplay decryption (`adam-fairplay`: `an_encrypted_alac_file_decrypts_into_the_same_audio_as_the_clear_file`, both fragment shapes, with a wrong-key control) |
| 4 | Linux ALSA backend (`adam-sink-alsa`) | **Built and tested without hardware**; opened a real card here (negotiation only); needs a DAC for the rest |
| 5 | Windows WASAPI backend (`adam-sink-wasapi`) | **Built**; compiles, lints and passes its tests on the Windows VM; needs a DAC |
| 6 | Route wiring and rollout | **Built**: `adam-server` `direct` module, `GET`/`PUT /api/v1/audio/output`, Settings switch (off by default) |
| 7 | Opt-in soak | Not started |

Phases 4, 5 and 7 need hardware or testers; 6 needs the engine's playback routes.

## What exists

| Crate | Holds | Tests |
|---|---|---|
| `adam-alac` | fMP4 packet reader with a seek index built as it reads, and regular progressive `.m4a` files (`stsz`/`stts`/`stsc`/`stco`/`co64`, `moov` before or after `mdat`; the 11 FFmpeg sources decode to the pinned PCM with no re-boxing), edit-list (`edts/elst`) trim, Symphonia decoder wrapper, `PcmStream`, fixture builders | 13 decode-equality + 16 reader |
| `adam-sink` | the `Sink` trait and format types, `VolumeCurve`, `FileSink`, `FakeSink`, `status_label` | 12 |
| `adam-player` | the state machine and the `Player` API: a decode thread feeds a bounded ring, a sink thread drains it; position is frames written minus the sink's delay, never wall-clock time | 23 |

| `adam-sink-alsa` | `hw:` devices only; exact rate, channels and format read back from the device; PipeWire released through `pw-cli` for this session only and restored; underrun recovery; libasound loaded with `dlopen`; `examples/dac_spike` | 20 (fake device) + 2 (real library) |
| `adam-sink-wasapi` | exclusive, event-driven; one worker thread owns the COM objects and the real-time thread class; the device is released on `pause()` and reopened on `resume()` | 4 portable + 3 on Windows |
| `adam-server` (`direct.rs`, `handlers/audio_output.rs`) | `Direct`: the player behind the `vlc/*` routes, per-track fallback to libvlc with a reason, `Read + Seek` over the cache's `Source`s | 5 + 3 + route tests |
| Electron (`src/engine/direct-output.js`) | Settings > Audio Quality > Direct audio output, accent `#fc3c44`, default off | 8 |

Also: fuzz targets `alac_packets` and `alac_decoder` (`engine-rs/fuzz`), 30 s each with no crash; 11 FFmpeg-encoded fixtures
(376 KB) under `crates/alac/testdata`, regenerated with `cargo run -p adam-alac --example gen_fixtures`.

Run the lot:

```sh
cd engine-rs
cargo test -p adam-alac -p adam-sink -p adam-player
ADAM_REQUIRE_FFMPEG=1 cargo test -p adam-alac   # fails instead of skipping when ffmpeg is missing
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

* **Hardware (D7):** `cargo run -p adam-sink-alsa --example dac_spike -- --device hw:2,0 --rate 96000 --bits 24` on a DAC, and the same for WASAPI
  on Windows. Exact negotiation, the buffer-realign retry (WASAPI), `Busy` handling and release on pause can only be shown there.
* **Windows:** the server compiles there and the sink crate's tests pass; nothing has played through a real endpoint (the VM has none).
* **Focus loss:** not wired on purpose. The device is released on pause, stop and the end of the queue. Releasing it when the window
  merely loses focus would stop music whenever another app is clicked; an opt-in setting could be added if wanted.
* **Real account:** lossless playback through the switch, the libvlc fall back and the Windows exclusive-mode warning end to end.
* **Phase 7, soak:** opt-in nightly with the switch on for testers; no regression in the default libvlc path.

## How it is wired

`vlc/load` asks `Direct::wants` first: switch on, a lossless song, no spatial audio (those stay on libvlc), and this session not
already failed. If the direct player cannot play the track, libvlc loads it and `GET /api/v1/audio/output` says why
(`fallback_reason`). `pause`, `resume`, `stop`, `seek`, `volume` and `time` answer from the direct player only while it holds the
track. With the switch off nothing in the libvlc path changes (the existing route tests are unchanged and pass).

### Choosing a direct output device

Settings > Audio Quality > Direct output device saves the ALSA hardware output or WASAPI render endpoint.
Automatic keeps the backend's usual device selection. A change applies on the next direct load, so the current
track can finish on the device it opened. If the selected device is unavailable when loading a track, the existing
VLC fallback reports the reason. Local ALAC files use direct output only and report an error in that case.

## Updating this file

Change the table and the "Not done yet" list in the same commit as the work. Keep numbers (tests, speeds) next to where they
were measured.

## Playing regular `.m4a` files (local library and picked files)

`POST /api/v1/audio/local` with `{"path": "/abs/file.m4a", "startMs": 0}` plays a regular ALAC file through the direct player and
answers `{"sessionId": "local-N", "lengthMs": ...}`. Pause, resume, time, volume and stop are the existing `vlc/*` routes; `vlc/seek`
takes the returned session id. Rust engine only, listed in `RUST_ONLY` in `handlers/mod.rs`.

* Only the direct player plays these. With the switch off or no device layer the route answers 409; libvlc is never involved.
* The path is confined (the request comes from a web page): the music folder (`XDG_MUSIC_DIR`, else `~/Music`), or files and folders the
  user picked, listed one absolute path per line in the file named by `ADAM_LOCAL_PICKED`, which the Electron main process
  must write (the page cannot). Paths are resolved first, so `..` and symlinks out of a folder are refused (403). Not ALAC: 415.
* **Not built:** the Electron side (a native file/folder dialog that writes `ADAM_LOCAL_PICKED`) and any UI to start a local file.
