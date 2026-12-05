# Custom direct-output player (Option R): implementation plan

Status: **plan only, no code, NEEDS USER APPROVAL before any phase that touches the lossless path.**
Sources: `bit-perfect-plan.md` sections 7 and 12 (every measured or compiled claim below comes from there; section numbers are
given as "bp §n"), `CLAUDE.md`, and the Go engine's `core/vlc`, `handlers_vlc.go`, `core/diskcache`.

## 1. What it is, and what it is not

An opt-in **backend of the Rust engine** that plays the ALAC files the engine already decrypts, with its own decoder and its
own audio output, instead of handing them to libvlc. Same routes, same cache files, VLC stays the default and the fallback.

It is **not** called "bit-perfect" anywhere a user can see it. What it can honestly claim, per backend (bp §6.1, §12.5):

| Backend | Status string (exact) |
|---|---|
| Windows WASAPI exclusive | `exclusive, integer, native rate` |
| Linux ALSA `hw:` | `direct hw, integer, native rate` |
| Linux PipeWire native stream | `PipeWire native, integer, native rate (server stage unverified)` |
| mono duplicated to a stereo-only device | the string above plus `, mono duplicated` |

Not in scope: Atmos/binaural (they feed VLC a WAV stream and are not bit-exact by nature), AutoEQ and any DSP, the AAC/MSE path
(the browser plays it), music videos, replacing VLC for anything but ALAC. Turning on EQ, Atmos or binaural switches the direct
backend off for that track; the user sees why.

## 2. Constraints that shape everything

1. **ALAC/lossless behaviour must not change** (CLAUDE.md). The cache file, key handling, CBCS decrypt and TFDT patching stay as
   they are. The player only *reads* `~/.cache/adam/playback/{id}-alac.m4a` (or the in-progress download) like libvlc does.
2. **After parity.** The Rust engine reaches Phases 5 to 7 first (`playback`, `vlc` routes, server). Option R is a backend behind
   routes that already exist, so it cannot start before they do.
3. **Default off, one switch, instant fallback to VLC** on any open failure, with the reason shown.
4. **Go and Rust engines expose the same contract.** The new read-only route `GET /api/v1/audio/output` (bp §6.1) must exist in
   both, returning `{"supported": false}` where the Go engine has no direct backend.
5. **No CI hardware.** CI and the Windows VM (RDP "Remote Audio" only, bp §11) cannot prove a device path. Everything that can be
   software-proven is, and the rest is a user-run spike on a real DAC.

## 3. Architecture

```
cache file / in-progress download        (engine-rs: diskcache + StreamingReader, same as the VLC source)
        |  Read + Seek, abort unblocks reads
   [ Source ]──────────────► [ FragmentReader ]   adam-mp4: moov -> track params, moof/trun -> packets
                                   |  Packet { pts_frames, bytes }   (all truns summed, TFDT already patched by the engine)
                              [ AlacDecoder ]      bare decoder, cookie from stsd; catch_unwind; i32 MSB-aligned frames
                                   |  Vec<i32> interleaved, channel order normalised
                              [ Trim ]             priming/trailing from elst (container-level, not the decoder's job)
                                   |
                         SPSC ring (200-500 ms)    lock-free; the only buffer between decode and device
                                   |
                         [ SinkThread ]            device-clocked pull; counts frames written; no gain, no float
                                   |
                  AlsaSink | WasapiSink | PipeWireSink | FileSink (tests)
```

New crates (names follow the repo's crates-mirror-packages rule; `unsafe` only where an OS API needs it, like `drm-sys`):

| Crate | Role | `unsafe` |
|---|---|---|
| `adam-player` | controller, state machine, clock, ring, trim, route-facing API; no OS code | forbidden |
| `adam-alac` | fragment reader + decoder wrapper + channel-order table | forbidden |
| `adam-sink` | the `AudioOutputSink` trait, `FileSink`, `NullSink`, format negotiation types | forbidden |
| `adam-sink-alsa` | `alsa` crate backend (Linux) | allowed, audited |
| `adam-sink-wasapi` | `wasapi` crate backend + MMCSS thread priority (Windows) | allowed, audited |
| `adam-sink-pipewire` | optional, behind a cargo feature | allowed, audited |

### 3.1 The sink trait (bp §12.5, tightened)

```text
trait AudioOutputSink {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError>;   // never silently converts
    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError>;            // blocks for space, device-clocked
    fn delay_frames(&self) -> u64;                                              // for position reporting
    fn pause(&mut self) / resume(&mut self);
    fn flush(&mut self);                     // drop queued audio (seek, stop)
    fn drain(&mut self);                     // play out queued audio (track end, rate change)
    fn close(&mut self);
    fn events(&self) -> Receiver<DeviceEvent>;   // Invalidated (unplug), Busy, FormatLost
}
struct StreamFormat { rate: u32, channels: u16, bits: u8 /*16|24*/, container: Container /*I16|I24in32|I32|I24packed*/ }
struct Negotiated { rate, channels, container, valid_bits, exclusive: bool, backend: &'static str, device: String }
```

`open` fails rather than accepting a different rate or format; the caller decides (fall back to VLC, or tell the user).
`Negotiated` is what the status route reports, read back from the device, never assumed.

### 3.2 Decoder choice (decision D1)

Both candidates were compiled and checked bit-exact against ffmpeg for mono, stereo, 3.0, 5.1 (24-bit) and 6.1 (16-bit) (bp §12.1):

| | Symphonia `symphonia-codec-alac` 0.6.1 | `alac` 0.5.0 |
|---|---|---|
| Fed raw packets (`PacketRef`), no container | yes | yes |
| 24-bit output | MSB-aligned `i32` | MSB-aligned `i32` |
| Channel order | remapped to Symphonia's | raw ALAC order (5.1 comes out C L R Ls Rs LFE) |
| 6.1 16-bit stream | decodes | fails on the last packet (cause not investigated) |
| Maintenance | active | unmaintained since 2018 |
| Licence | **MPL-2.0: `deny.toml` has no MPL-2.0 entry; needs your approval** | MIT/Apache |

Recommendation: Symphonia's ALAC codec only (not its MP4 demuxer: its fragmented reader has open panic issues and ignores `tfdt`,
bp §7.4), behind our own packet iterator, with `catch_unwind` and a fuzz target. If you refuse MPL-2.0: vendor `alac`, fix the 6.1
failure, add a channel-order table (about 3 to 5 days more). Either way the decoder sits behind a small trait so it can change.

### 3.3 Fragment reader

We do not use a general demuxer. The engine's own cache file is the *patched* fMP4, so a reader over the existing `adam-mp4`
crate yields packets directly:

* `stsd` -> ALAC magic cookie (24 bytes, plus the `alac` atom wrapper variants, plus the `chan` atom form, all four proven to
  reach the decoder, bp §12.1) -> rate, channels, bit depth, frame length.
* `moof/traf/trun`: sample sizes and durations, summed over **all** truns in the traf (never just the first: that is exactly the
  TFDT bug CLAUDE.md documents for the *streaming* CBCS path, confirmed still real in 3.3.1 below, just with a different count);
  `mdat` offsets from `data_offset`.
* Seek index: built from `moof` positions as fragments stream in (the download can still be running).
* In-progress files: reads block until bytes arrive; `abort` unblocks them (same contract as `vlc::Source`).

**The reader must not assume a fixed shape (not "always 11 truns", not "always 1 trun"): §3.3.1 found two different real shapes
from two different Apple delivery paths for the same codec.** It sums whatever truns are present and reads durations from
`tfhd.default_sample_duration` when a trun has no per-sample duration field, falling back to `trex` only if `tfhd` has neither.

#### 3.3.1 Verified against a real retail file (2026-12-05)

A genuine Hi-Res Lossless (24-bit/96 kHz) track, downloaded through the real Apple Music Android app (the user's own account,
their own device) to inspect its *offline-download* container (`.../no_backup/assets/hls/<id>/..._audio_..._alac_m.mp4`, read via
the app's own already-attached Frida gadget — box headers and metadata only; no audio content or key material is quoted or
committed here). This is a **different delivery path** from the one CLAUDE.md's "11 truns" note describes (which is about the
*streaming* CBCS fetch `core/fairplay/cbcs.go` drives); the two need not and do not agree, and the reader must handle both:

| Field | Real value (this file) | Source box |
|---|---|---|
| `frameLength` | 4096 | `alac` magic cookie inside `stsd/enca/alac` |
| `bitDepth` | 24 | same |
| `numChannels` | 2 | same |
| `sampleRate` | 96000 | same |
| `maxFrameBytes` / `avgBitRate` | 24580 / 4,612,096 | same |
| Sample entry | `enca` wrapping `alac` (not a bare `alac` entry) | `stsd` |
| `sinf/schm` scheme | `cbcs`, version 1.0 | confirms the CBCS assumption used throughout this port |
| `sinf/schi/tenc` | `per_sample_iv_size = 8` (not 16), placeholder all-zero KID | matches the existing "placeholder KID" comment in `aacstream.go` |
| `edts`/`elst` | **absent** | `trak` has no `edts` child at all |
| Truns per `traf` | **1**, not 11 | `moof/traf/trun` |
| Samples per trun | 351 (checked on two consecutive moofs) | `trun.sample_count` |
| Per-sample duration | not in the trun; comes from `tfhd.default_sample_duration = 4096` for every sample | `tfhd` flags `0x8` |
| Per-sample size | explicit per sample in the trun (varies, e.g. 9754/9097/8468 bytes); `tfhd.default_sample_size` is present as a fallback hint only | `tfhd` flags `0x10`, `trun` flags `0x200` |
| `tfdt` continuity | moof 2's `baseMediaDecodeTime` = 1,437,696 = exactly `351 * 4096` from moof 1 | confirms monotonic accumulation holds across this shape too |
| `senc` subsample flag | set, but with exactly one subsample per sample covering the whole sample (`clear=0`, `encrypted=<full size>`) — functionally full-sample encryption, just not expressed as "no subsample info" | `senc` flags `0x2` |

#### 3.3.2 Corroboration from a live streaming session (2026-12-05)

With the same app streaming (not downloading) a different Lossless track, the master HLS playlist it fetched
(`cache/playback_assets/hls/<assetId>/P*_lossless.m3u8`, read the same way) carries an `EXT-X-SESSION-DATA` block
(`com.apple.hls.audioAssetMetadata`, base64 JSON) that describes the ALAC variant *before any segment byte was read*:

```json
"audio-alac-stereo-48000-24": {
  "AUDIO-FORMAT-ID": "alac", "BIT-DEPTH": 24, "SAMPLE-RATE": 48000, "CHANNEL-COUNT": "2",
  "IS-SINGLE-FILE": true, "FIRST-SEGMENT-DURATION": 14.93333, "FIRST-SEGMENT-LENGTH": 3127947,
  "FIRST-SEGMENT-OFFSET": 1023, "AUDIO-SESSION-KEY-IDS": ["1", "2"]
}
```

Every variant in the playlist (the AAC fallback tiers included) is `"IS-SINGLE-FILE": true` with a ~15 s first segment — the
*streaming* path uses the same single-file, large-segment container shape as the offline download in §3.3.1, not many small
HLS `.m4s` segments. The master playlist's two `EXT-X-SESSION-KEY` lines (`skd://itunes.apple.com/p<id>/c6` for the content key,
`skd://itunes.apple.com/P000000000/s1/e1` for the shared prefetch key) match Adam's own dual-key model exactly.

This session's player initially stayed on an AAC tier for one track even with Streaming Quality set to Lossless, so at that
point only the playlist metadata (not raw bytes) supported the streaming case. §3.3.3 closes that gap directly.

#### 3.3.3 Confirmed with raw bytes from a real streaming fragment (2026-12-05)

After the track above actually played in Lossless, the ALAC segment appeared on disk
(`cache/playback_assets/hls/<assetId>/P*_audio_..._gr2304_alac_m.mp4`) and was read the same way (box headers/metadata only).
This is a **different track** from §3.3.1 (24-bit/**48 kHz**, `avgBitRate=2,304,000` matching its `gr2304` bitrate group) and
confirms the shape directly, not just via playlist metadata:

| Field | This streamed file | §3.3.1 downloaded file |
|---|---|---|
| bitDepth / sampleRate | 24 / 48000 | 24 / 96000 |
| `sinf/schm` scheme | `cbcs` | `cbcs` |
| `edts`/`elst` | absent | absent |
| Truns per `traf` | **1** | **1** |
| Samples per trun | 175 (moof 1 and 2) | 351 |
| Duration source | `tfhd.default_sample_duration = 4096`, not per-sample | same |
| `tfdt` continuity | moof 2 = 716,800 = exactly `175 * 4096` from moof 1 | moof 2 = exactly `351 * 4096` from moof 1 |

Two different tracks, two different bit depths/sample rates/bitrates, one from an offline download and one from a live stream,
all agree: **real current retail Apple Music ALAC delivery — streaming included — uses one large trun per moof with duration
taken from the `tfhd` default, not "11 truns of 16+1 samples."** This is no longer a metadata inference; it is read directly
from real fragment bytes in both delivery paths. CLAUDE.md's "11 truns" note was tied to a real, specific VLC failure, so it is
not dismissed here — it may describe an older encoder pass, a different catalog region, or a case this session did not reach —
but it is not the shape either real file actually has today, and the reader must not assume it is the only shape.

Consequences for the reader and for Phase 1's fixtures:
* **No `elst` on either real track.** `Trim` still gets built (a *different* track could still carry one), but "none found" is
  now the observed default across two independent files, not a guess. Still open: whether any Apple track ships gapless `elst`
  at all.
* **The reader must not hardcode a trun count.** Both real files found so far use one large trun per moof with an implicit
  `tfhd`-default duration and explicit per-sample sizes; the fixture generator's default shape should match this, while still
  also producing the 11×16+1×1 shape CLAUDE.md documents, since a reader that only handles one of the two is wrong.
* **`senc`'s "subsample, but the one subsample is the whole sample" encoding must be read correctly** wherever this plan's test
  CBCS/mp4 tooling parses `senc` (it is a different bit pattern from "no subsample info", and a parser that only handles one of
  the two forms will misread real files). This is a note for whoever writes the fixtures, not a decrypt concern for Option R
  itself (Option R only reads the plaintext the engine's existing CBCS stage has already produced).
* 24-bit/96 kHz, stereo, `frameLength=4096` matches the project's existing synthetic 24/96 test assumptions, so no change needed
  there — this just upgrades it from "assumed plausible" to "confirmed from retail content."

## 4. Contract: what the existing routes mean on the direct backend

Read `handlers_vlc.go` at implementation time; the routes are `load`, `pause`, `resume`, `seek`, `stop`, `volume`, `time`.

| Route | Direct backend behaviour |
|---|---|
| `POST /vlc/load` | open source, probe format, `sink.open(format)`; failure -> VLC takes it, response says why |
| `pause` / `resume` | sink pause/resume; ring keeps filling until full |
| `seek` | seek index -> packet boundary -> decoder reset -> discard frames up to the target -> `flush` -> refill |
| `stop` | abort source reads, flush, close |
| `volume` | **locked at 100 % while direct** (decision D4); the route answers with the actual value and `locked: true` |
| `time` | `base_frame + frames_written - delay_frames`, over the sample rate; never wall clock (bp §12.5) |
| `GET /api/v1/audio/output` | `Negotiated` + backend string + `dsp_bypassed` + `reason` for any fallback |

Gapless and rate changes: the next track's format is known from its init segment before the current one ends. Same rate and
format: keep the stream open and append. Different: `drain`, `close`, reopen at the new rate (a short gap, decision D6, which the
user must accept; DACs relock their clock).

## 5. Backends

### 5.1 Linux `alsa` (device `hw:` only)

* `HwParams`: ask for the exact rate, channels and a format in the order `S32_LE`, `S24_3LE`, `S24_LE`, `S16_LE` for 24-bit
  material and `S16_LE`, `S32_LE` for 16-bit; read back rate and format and refuse a mismatch (bp §12.2: VLC's own ALSA module
  never tries `S24_*` and silently takes the nearest rate, which is why it is not enough).
* USB DACs expose `S24_3LE` or `S32_LE`, never `S24_LE`; HDA exposes `S24_LE` and `S32_LE`. S24_3LE packing from the MSB-aligned
  `i32` was checked byte for byte against `ffmpeg -f s24le` (bp §12.2).
* **Busy device:** on a PipeWire desktop the card is normally held. `alsa::Error` with errno 16 from `snd_pcm_open` becomes
  `SinkError::Busy` and the user sees instructions. **The engine never changes WirePlumber/PipeWire configuration** (decision D3).
* Clock: the device is the master, so there is no drift-correction resampling (the VLC failure mode of bp §11).

### 5.2 Windows `wasapi` (exclusive, event-driven)

* Names verified by reading `wasapi` 0.28.0 (bp §12.3): `WaveFormat::new(store_bits, valid_bits, type, rate, ch, mask)`,
  `StreamMode::EventsExclusive { period_hns }`, `is_supported_exclusive_with_quirks`, `calculate_aligned_period_near`,
  `write_to_device`. **Not compiled yet** (no Windows target installed); the first task of its phase is `cargo check` on the VM.
* 24-bit goes in a 32-bit container with `valid_bits = 24`; the MSB-aligned `i32` is already in that shape.
* Errors surface as `WasapiError::Windows(code)`: `AUDCLNT_E_DEVICE_IN_USE` -> Busy, `AUDCLNT_E_DEVICE_INVALIDATED` ->
  Invalidated (stop with a message, offer VLC), `AUDCLNT_E_UNSUPPORTED_FORMAT` -> refuse (no silent shared-mode fallback),
  `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` -> re-align the period and retry once.
* The crate has no MMCSS call: the engine adds `AvSetMmThreadCharacteristics` itself on the sink thread.
* Exclusive mode silences every other app on that device. The switch says so (decision D5).

### 5.3 PipeWire native (optional, feature-gated)

Negotiates S16/S24/S32 at 44.1 to 192 kHz and the graph followed the stream rate on a null sink, but the stream's port config is
`F32P`: PipeWire is a float graph, so integers are **not** passed untouched (bp §12.2). It is therefore labelled as above and
never as direct. It exists for users who cannot free their card, and may be dropped if it adds nothing over VLC-on-pulse (which
was already bit-identical when rates matched, bp §11).

## 6. Phases

Each phase ends green (`cargo test`, clippy `-D warnings`, fmt, `scripts/lint.sh`, Windows VM run) and closes its ledger rows.

| # | Phase | Deliverable | Gate (software unless stated) |
|---|---|---|---|
| 0 | **Prerequisites** | Rust engine Phases 5 to 7 done: `vlc` route layer, diskcache `StreamingReader`, status/capabilities routes; decisions D1 to D7 answered | parity gate for those routes |
| 1 | **Reader + decoder, offline** | `adam-alac`: fragment reader, cookie parsing, decoder wrapper, `Trim`; a CLI that decodes a cache file to raw PCM | PCM equals ffmpeg's decode **sample for sample** on synthetic 16/44.1, 24/96, 24/192, mono, 5.1, 6.1 files built from our own `mp4` crate in **both** verified real-world shapes (§3.3.1): the streaming shape (11 truns of 16+1 samples, identical TFDTs across fragments) and the progressive-download shape (1 trun of ~351 variable-size samples per moof, duration from `tfhd` default); both with and without `elst`; SHA-256 of PCM pinned; fuzz targets for the packet iterator and decoder; a signed-in real-file check for the streaming shape specifically, since only the download shape is confirmed so far |
| 2 | **Player core** | `adam-player` + `adam-sink` with `FileSink`/`NullSink`: state machine, ring, clock, seek, gapless append, rate-change reopen, the route handlers behind a feature flag | deterministic tests: seek lands on the right frame, position equals frames written minus delay, no overrun/underrun accounting error over a 10-minute synthetic track, abort unblocks every blocked call, `FileSink` output equals Phase 1's PCM |
| 3 | **Linux ALSA backend** | `adam-sink-alsa` | CI: negotiation logic against a recorded `HwParams` table; real: **you** run `examples/dac_spike` (bp §12.6) on a DAC |
| 4 | **Windows WASAPI backend** | `adam-sink-wasapi` | CI: compile + the format-selection unit tests on the VM; real: spike on a DAC; error mapping checked with injected `WasapiError` values |
| 5 | **Rollout** | Settings -> Audio switch (accent `#fc3c44`), `GET /api/v1/audio/output`, fallback reasons, Go engine answers `supported:false` | route contract tests in both engines; manual: switch on/off mid-track, unplug, busy device, EQ on |
| 6 | **Soak** | opt-in nightly with the switch on for testers | no regression in the default (VLC) path; crash/underrun counters from status |

Effort (from the audit, bp §4.5 and §7.6): about 4.5 to 6 weeks for the Windows path, 7.5 to 10 weeks for both operating systems,
high risk. Phases 1 and 2 are the bulk of the OS-independent work and the only ones fully provable without hardware; if the
project stops after Phase 2 nothing user-visible has changed and nothing is lost.

## 7. Test strategy

* **Decoder truth:** ffmpeg's decode of the same file, compared as raw integers (24-bit as MSB-aligned s32, 16-bit as s16),
  stating the format each time. ffmpeg itself truncated the identical-TFDT test file to 1 s (bp §7.5), so the comparison input is a
  file *our* reader accepts and ffmpeg can also read (one fragment per file, or a re-muxed copy), and the cache-file path is
  compared against our own reader's output, pinned by hash.
* **Position and seek:** property tests: for random seek targets and pause points, reported position is within one period of the
  frames actually written; seek never repeats or skips a frame (frame-counter + marker samples).
* **Failure injection:** a fake sink that returns Busy / Invalidated / short writes; a source that stalls and aborts; the
  `drm-sys`-style fake-library pattern already used in this repo.
* **Hardware (user):** `examples/dac_spike` matrix: 16/44.1, 24/96, 24/192, mono, a rate change between tracks, hot-unplug, a held
  device, and a 10-minute drift check (`frames_written - delay` against wall time). Pass/fail criteria are in bp §12.6.
  A digital loopback (optical/coax out to a capture input) is the only way to prove the bits at the device; without one the claim
  stays "exclusive/direct, integer, native rate".

## 8. Risks

| Risk | Why it matters | Mitigation |
|---|---|---|
| A Windows driver converts internally in exclusive mode | the label could overstate | the label never says "bit-perfect"; loopback proof offered to anyone who has the hardware |
| Real Apple files differ from synthetic ones in ways not yet seen (odd channel layouts, an `elst` on some other track, `mvex` surprises) | audible clicks or wrong length | §3.3.1 already found and specced two real shapes; `Trim` defaults to none when no `elst`; fall back to VLC on any parse surprise |
| Decoder panics on hostile data | engine crash | `catch_unwind` + fuzzing + the packet iterator validates sizes before decode |
| PipeWire holds the card | the Linux path is unusable on most desktops | clear Busy message; no config changes; VLC fallback; PipeWire-native optional |
| Exclusive mode surprises users (other apps go silent) | support burden | explicit text on the switch; off by default |
| Seek/gapless/rate-change behaviour differs from VLC | regressions users notice | behind the switch; same route tests as the VLC path; soak phase |
| 4.5 to 10 weeks of work for a feature few users can verify | opportunity cost | Phases 1 and 2 are independently valuable (a tested decoder and a deterministic player core) and can stop there |

## 9. Decisions needed from you

| # | Decision | Recommendation |
|---|---|---|
| D1 | Decoder: Symphonia ALAC (needs MPL-2.0 in `deny.toml`) or vendored `alac` | Symphonia ALAC codec only, with the trait boundary |
| D2 | Approve touching the VLC route layer (`load`/`seek`/`volume`/`time` get a second backend) | yes, after parity, behind the switch |
| D3 | Linux with PipeWire: instructions only, or may the engine ever change PipeWire/WirePlumber config | instructions only |
| D4 | Volume while direct: locked at 100 % (use the DAC/amp), or a digital volume that drops the "direct" label | locked at 100 % |
| D5 | Windows: is exclusive mode wanted, and can you test on a physical machine with a DAC | yes, with a physical machine |
| D6 | Is a short gap acceptable when the sample rate changes between tracks | yes |
| D7 | Which hardware will you spike on (DAC model, OS, PipeWire or plain ALSA) | needed before Phase 3 |

## 10. First concrete step (when approved)

Phase 1, task 1: read `handlers_vlc.go` and `core/vlc` (Source, abort, SetTime) to fix the exact route semantics, then build the
synthetic fixture generator (Apple-shaped fMP4 with our `mp4` crate plus ffmpeg as the reference), because every later gate
rests on it. No production code and no change to the lossless path until D1, D2 and the parity prerequisite are settled.
