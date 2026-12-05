# Direct-output ALAC player: implementation specification

This is the authoritative spec to build against. `custom-player-plan.md` and `bit-perfect-plan.md` are the research and
audit trail behind it (why these choices, what was tried, what a reader asking "but what about X" should go check); this
document states what to build, not how it was decided. Where the two disagree, this document wins; update the plan docs to
match if they drift.

**Status: not approved to implement.** Decisions D1–D7 (§11) must be answered, and the Rust engine must have reached parity
(Phases 5–7 of the main port), before any code in this spec is written. Nothing here changes VLC's behaviour: it stays the
default and the only backend until this ships, default off.

## 1. Purpose

An opt-in backend of the Rust engine that plays the ALAC files the engine's existing CBCS pipeline has already decrypted and
patched, using an in-engine decoder and a direct audio output, instead of handing the file to libvlc. Same HTTP routes, same
cache files on disk, same fallback: any failure to open the direct backend falls back to VLC and says why.

### 1.1 Non-goals

Atmos/binaural (fed to VLC as a WAV stream; not bit-exact by construction), AutoEQ or any DSP, the AAC/MSE path (plays in the
browser), music videos, replacing VLC for anything other than ALAC playback. A track with EQ, Atmos, or binaural turned on
never uses this backend; §8 defines exactly how that is decided and reported.

### 1.2 Labelling

Never say "bit-perfect." The only strings a user or a log may show, verbatim:

| Backend | String |
|---|---|
| Windows WASAPI exclusive | `exclusive, integer, native rate` |
| Linux ALSA `hw:` | `direct hw, integer, native rate` |
| Linux PipeWire native stream | `PipeWire native, integer, native rate (server stage unverified)` |
| Mono content on a stereo-only device, append to the string above | `, mono duplicated` |

## 2. Input contract: what this reader actually consumes

This is the single most load-bearing section of this spec, and it was wrong in earlier drafts, so it is stated precisely.

**The reader never sees Apple's wire format.** It opens the engine's own cache file
(`~/.cache/adam/playback/{assetId}-alac.m4a`, or the in-progress download via the same `StreamingReader` VLC's source already
uses), which is the output of the engine's existing CBCS pipeline (`core/fairplay/cbcs.go` and Go `utils/alacstream`, already
ported to Rust in `crates/fairplay` and `crates/alacstream`). That pipeline, before this cache file is ever written:

* **Removes encryption from `stsd`.** `enca.remove_encryption()` renames the sample entry from `enca` back to `alac` (the
  format `sinf/frma` names) and deletes the `sinf` child. **The reader must expect a bare `alac` sample entry, not `enca`.**
  There is no `cbcs`/`cenc` scheme, no `tenc`, in the file this reader opens.
* **Removes encryption from every fragment.** `remove_encryption_boxes` strips `senc`, `saiz`, `saio` (and `seig` sample
  groups) from each `traf`, adjusting `trun.data_offset` for the bytes removed. **The reader never sees per-sample IVs or
  subsample tables.** (These existed in the real files inspected on the wire — §2.1 — but are gone by the time this reader
  runs. Decrypt correctness is `crates/fairplay`'s job, already tested against Go byte-for-byte; it is out of scope here.)
* **Patches `tfdt`/`tfhd`/`mfhd` in place, in `patch_alac_fragment`/`patch_alac_fragment_seq`.** It does **not** add, split,
  or merge `trun` boxes: whatever number of truns the source fragment had, the patched fragment still has. **The reader must
  not assume a fixed trun count.**
* **Leaves `moov`/`edts` untouched** (the patch functions only touch `moof`/`traf`). If the source has no `edts`, neither
  does the cache file.

So: this reader's job is to parse a *plaintext*, already-patched fMP4 with a bare `alac` stsd entry, clean fragments (no
senc/saiz/saio), and whatever trun/sample shape the source had. §2.1 states what that shape actually is, measured from real
files; §2.2 gives the exact box grammar to implement against.

### 2.1 Real fragment shapes (measured, not assumed)

Measured directly from box bytes of real retail content (Apple Music Android app, the user's own account and device, read via
the app's own Frida gadget; box headers and metadata only, no audio content or key material retained). Two independent real
files, one from an offline download and one from a live stream, agree:

| | File A (download) | File B (stream) |
|---|---|---|
| `bitDepth` / `sampleRate` | 24 / 96000 | 24 / 48000 |
| `avgBitRate` | 4,612,096 | 2,304,000 (its `gr2304` bitrate group) |
| `edts`/`elst` | absent | absent |
| Truns per `traf` | **1** | **1** |
| Samples in that trun | 351 | 175 |
| Sample duration | not in the trun; `tfhd.default_sample_duration = 4096` for every sample | same |
| Sample size | explicit per sample in the trun (varies); `tfhd.default_sample_size` present only as a fallback hint | same |
| `tfdt` continuity | moof 2 = `351 * 4096` exactly | moof 2 = `175 * 4096` exactly |

Both real files found so far: **one large trun per moof** (not the 11-truns-of-16-and-1 shape documented elsewhere for an
earlier or different observation), duration from the `tfhd` default rather than per-sample, explicit per-sample sizes,
monotonic `tfdt` across fragments. **The reader's default test shape is this one.** It must *also* correctly read the
11×16+1×1 shape (§2.2 covers both with the same grammar: sum whatever truns are present, resolve duration from the trun if
present else from `tfhd`), because that shape was itself derived from a real, specific VLC bug and a reader that cannot
handle it is wrong. No real file with that exact shape has been directly inspected in this round; do not special-case either
shape, implement the grammar once and let it produce both.

Not yet found in any real file: a gapless `edts/elst`, a mono or multichannel real ALAC track, a `shift`/`roll` sample group.
Treat their absence as "handle if present, default to none" — not as proof they never occur.

### 2.2 Box grammar the reader implements

Built on `adam-mp4` (already covers every box named below). No general demuxer; this is a purpose-built reader.

```
InitSegment (ftyp, moov)
  moov
    mvhd                              -- ignored beyond sanity (timescale, if ever needed)
    trak
      tkhd                            -- track_id
      edts? / elst?                   -- if present: priming/trailing frame counts for Trim (§4)
      mdia/minf/stbl/stsd
        alac (AudioSampleEntry)       -- MUST be bare `alac`, not `enca`; reject anything else as "not this engine's cache format"
          channels, samplesize, samplerate  (base AudioSampleEntry fields; cross-check against the cookie, do not trust alone)
          alac (magic cookie box, 24 bytes after its own 4-byte version/flags header):
            u32 frameLength            -- samples per full-length ALAC frame (4096 in both real files)
            u8  compatibleVersion
            u8  bitDepth
            u8  pb, mb, kb             -- Rice coding parameters, opaque to the reader, pass through to the decoder
            u8  numChannels
            u16 maxRun
            u32 maxFrameBytes
            u32 avgBitRate
            u32 sampleRate
    mvex/trex?                        -- default sample duration/size fallback if a fragment's tfhd lacks its own default (rare; prefer tfhd when both exist)
repeat: Fragment (moof, mdat)
  moof
    mfhd                               -- sequence_number (patched by the engine; informational only)
    traf  (exactly one per moof in every file seen; do not assume this, just don't special-case more)
      tfhd                             -- flags decide which of these are present:
                                          base_data_offset (rare in this cache's output)
                                          sample_description_index
                                          default_sample_duration   <-- used when a trun has no per-sample duration (both real files)
                                          default_sample_size       <-- fallback hint only; trun's explicit size wins when present
                                          default_sample_flags
      tfdt                             -- version 0 or 1; base_media_decode_time; verify monotonic (sum of prior truns' durations)
      trun* (one or more; sum ALL of them -- this is the exact bug class CLAUDE.md documents for a different fragment shape)
        per trun: sample_count, optional data_offset, optional first_sample_flags,
                  per sample (per trun's own flags): optional duration, optional size, optional flags, optional composition offset
      -- no senc/saiz/saio/seig/pssh: already stripped before this reader ever sees the file
  mdat                                 -- sample bytes at trun.data_offset-relative positions; feed each sample's bytes to the decoder packet-by-packet
```

**Packet duration/size resolution, in order:** per-sample value in the trun if its flags set it; else `tfhd`'s default; else
(only if `tfhd` has neither) the init segment's `trex` default; else it is a malformed file and `open` fails.

**TFDT accumulation:** identical rule to the engine's own patcher — sum `trun.duration(default)` over **every** trun in the
traf, never just the first. Verify it against the fragment's own `tfdt` when both are available (both real files: exact
match); a mismatch beyond rounding is a parse error, not something to silently trust one side of.

### 2.3 Seeking and in-progress reads

* **Seek index:** built incrementally from `moof` positions as the file is read; a fragment's first sample's accumulated
  decode time (from 2.2's TFDT rule) is its seek target. No separate seek table format; this index lives in memory per open
  file.
* **In-progress downloads:** the source is `Read + Seek`, same contract as the existing VLC `Source`/`StreamingReader`: a
  read past the currently-downloaded point blocks until more bytes arrive; `abort()` unblocks every blocked read with an
  error. The reader must not assume the file is complete or of a known final length when it starts.

## 3. Decoder

### 3.1 Choice (decision D1, §11) — resolved by verification, not preference

A fourth candidate search (2026-12-05, crates.io + the repos directly) turned up a licence-clean alternative not in the
original audit:

| | `symphonia-codec-alac` 0.6.1 | `rff-codec-alac` 0.6.2 | `alac` 0.5.0 |
|---|---|---|---|
| Fed raw packets, no container | yes (`PacketRef`) | yes (own `rff-core` packet type) | yes |
| 24-bit output | MSB-aligned `i32` | `f32` for >16-bit, exact for 20/24-bit (its own claim) | MSB-aligned `i32` |
| Channel order | remapped to Symphonia's own | remapped to FFmpeg's own (documented: ALAC's C L R... becomes L R C LFE...) | raw ALAC order (untested past 5.1) |
| Multichannel (1–8 ch) | supported | **explicitly designed for it** (its stated purpose) | fails a 6.1/16-bit synthetic stream |
| Licence | MPL-2.0 — **not** in `deny.toml`; needs a policy exception | **Apache-2.0 — already in `deny.toml`, no policy change** | MIT/Apache |
| Maintenance / track record | 6.6M downloads, years of real use | **0 downloads outside its own project, created 2026-11-19 (~2.5 weeks old), one dominant contributor, project's own README says "pre-1.0, not yet independently audited"** | unmaintained since 2018 |

`rff-codec-alac` is part of `remade_ffmpeg_rs` (Apache-2.0, github.com/Remade-With-Rust), a from-scratch Rust reimplementation
of FFmpeg's codecs. Its sibling codecs carry specific, checkable bit-exactness claims against real conformance suites (all
315 libvpx VP9 vectors, 147/147 JCT-VC HEVC streams, FFmpeg itself for H.264/MP3, and so on), which is a real signal of
engineering rigor — but the project's own marketing copy ("819,521 Active Installs," "Build the new internet," a linked
"sovereign distributed cloud" product) is the kind of language that should be weighed against, not taken as, evidence; a
crate (707 downloads as of 2026-12-06, still effectively all from its own project, three weeks old) with a single
dominant contributor is not yet "maintained" by any track-record definition, whatever its test suite claims.

**Round 2 (2026-12-06), per your "D1 find more mature and tested": two more candidates were checked properly, not by
download count alone.**

*Symphonia's ALAC codec specifically* (not "Symphonia the project is big," which was the weaker argument made above) has
its own, checkable history: added in commit `6e4653c` ("alac: Implement decoder," v0.5.0, November 2021 — closing issue
#32, a feature request that sat open for months until the maintainer wrote it himself after a would-be contributor in
issue #60 didn't finish it), then hardened by real bugs found through dedicated fuzzing over the following four years —
`93b20ff` ("fuzz: Expand fuzzing coverage and fix FLAC & ALAC OOM/panic bugs," #442), `bed61c7` ("alac: Validate
mid_side_shift to not overflow," #341) — and compatibility-hardened for exactly the cookie-wrapping shape this spec's §2
cares about (`0056feb`, "alac: Support magic cookies preceeded by FRMA and ALAC atoms"; `83cfad8`, "alac: Populate
missing codec parameter fields from magic cookie"). The project also ships `symphonia-check`, a standing tool that
decodes a file with Symphonia and diffs it against ffmpeg's own decode — the exact oracle comparison §9 already requires
us to build, already in routine use upstream. That is four years of real-world mileage, fuzz-found-and-fixed bugs, and
field-driven compatibility fixes for our specific container shape — a genuine maturity signal for the *codec*, not just
the project's download count. The MPL-2.0 licensing question is unchanged by this.

*FFmpeg's own native ALAC decoder (`libavcodec`), via FFI*, is more mature and tested than either Rust option by a wide
margin — it is one of the most widely deployed, longest-running ALAC decoders in existence (15+ years, used by VLC
itself, among thousands of other tools), which is what "more mature and tested" means taken at face value. Two Rust
binding candidates: `ffmpeg-next`/`ffmpeg-sys-next` (WTFPL, 9.6M+ downloads, but the binding itself is explicitly
"maintenance-mode only" per its own README — a large, broad API surface we would use a sliver of) and `rsmpeg` (MIT,
877 GitHub stars, 337K downloads, actively maintained, tracks FFmpeg 6.*/7.*). Either requires linking the actual FFmpeg C
library (`unsafe` FFI — the same category this project already carries for `drm-sys`/`vlc-sys`, not a new one) and raises
a licensing question `deny.toml` does not currently answer: FFmpeg's base build (no `--enable-gpl` components) is
LGPL-2.1, and `libavcodec`'s ALAC decoder is a native FFmpeg decoder, not a wrapped GPL dependency, so a minimal
ALAC-only FFmpeg build stays LGPL-2.1 — the same license libvlc already carries, which this codebase already consumes by
dynamic linking (see CLAUDE.md's "Windows engine with ALAC/DRM" and `scripts/build-ffmpeg.sh`, which already builds a
minimal custom FFmpeg for other purposes). Dynamic linking to an LGPL library, with no static bundling of the LGPL'd
object code, is the safe-harbor case LGPL is designed for, and there's a precedent already in this exact codebase for it.

**Decision, unchanged in shape, updated in substance:** still not picked from README claims — the Phase 1 gate (§9),
PCM-equals-ffmpeg byte-for-byte on every fixture, still decides. But the field of real candidates for that gate is now
three, not two, and the two Rust-only options both have genuine maturity evidence behind them (not just adoption
numbers): run the gate against `symphonia-codec-alac` (pure Rust, no `unsafe`, 4-year track record, MPL-2.0) and, **pending
your approval of an LGPL-2.1 entry in `deny.toml`**, FFmpeg's native decoder via `rsmpeg` (the actively-maintained,
narrower-surface binding of the two FFI options; prefer a thin hand-written wrapper around `ffmpeg-sys-next`'s raw
bindings over pulling in `rsmpeg`'s or `ffmpeg-next`'s full high-level API, matching this project's existing `-sys` +
hand-written-safe-wrapper pattern for `drm-sys`/`vlc-sys`). `rff-codec-alac` drops from primary candidate to a fallback
kept only as an Apache-2.0, no-licence-question tie-breaker if both of the above are rejected or fail the gate — it is
the least mature of the three real options, not the frontrunner it looked like before this round of research. Vendoring
and fixing `alac` 0.5.0 remains the last-resort fallback (no licence question, 3–5 days to fix its 6.1 failure and add a
channel-order table). `soundkit-alac` (10 downloads) and `backspin-lossless-decoders` (2 downloads, C source with Rust
bindings, not pure Rust despite its pitch) were checked again and ruled out on maturity alone, unchanged from before.

**Open question back to you:** will an LGPL-2.1 entry in `deny.toml` be approved for a minimal, dynamically-linked
FFmpeg ALAC decoder, on the same basis libvlc is already allowed? If yes, FFmpeg-via-`rsmpeg` enters the Phase 1 gate
alongside Symphonia (both real, both mature, decided by the byte-exact test, not preference). If no, the gate runs
Symphonia against `rff-codec-alac` as originally planned, with Symphonia now the better-evidenced of the two and the
likely winner on maturity grounds if both pass — though still decided by the gate, not by this writeup.

Whichever wins, it sits behind `catch_unwind` around every decode call, a fuzz target over the packet iterator, and this
trait, so the rest of the spec past this point is decoder-agnostic:

```rust
trait AlacDecoder {
    fn configure(&mut self, cookie: &AlacCookie) -> Result<(), DecodeError>;
    /// One ALAC packet in, up to `frameLength` interleaved i32 samples out (MSB-aligned at `bitDepth`).
    fn decode(&mut self, packet: &[u8], out: &mut [i32]) -> Result<usize, DecodeError>;
    fn reset(&mut self);
}
```

### 3.2 Channel order

Output channel order must match the `numChannels` field's implied layout (mono, stereo, or multichannel per the ALAC spec's
own channel-layout convention, cross-checked against a `chan` box when present). Symphonia remaps to its own order; if the
vendored-`alac` fallback is used, the port must add the equivalent table so output order is identical either way. No real
multichannel ALAC file has been inspected yet (§2.1); this must still be implemented and fixture-tested (§9) before shipping,
not deferred to "we'll find out."

## 4. Gapless trim

Parses `edts/elst` when present (§2.2) into leading/trailing frame counts to discard after decode. Both real files inspected
have no `edts` at all, so the default path is simply "no trim" — this is now an observed fact for two files, not a guess, but
is not proof no Apple ALAC file ever carries one. Implement trim unconditionally; test it with synthetic fixtures that do
carry an `elst` (§9), independent of whether a real example has been found.

## 5. Player core

```
Source (Read+Seek, §2.3) -> FragmentReader (§2.2) -> AlacDecoder (§3) -> Trim (§4) -> ring buffer (200-500 ms, SPSC) -> Sink (§6/§7)
```

* **Clock:** the sink is the time source. `position = base_frame + frames_written - sink.delay_frames()`, over the sample
  rate. Never wall-clock time (a device's own clock can drift from the host's).
* **Ring buffer:** fixed-capacity SPSC, sized 200–500 ms of audio at the stream's own rate/channel count. Decode thread
  pushes, sink thread pulls; backpressure is "decode thread blocks," not "drop samples."
* **State machine:** `Stopped -> Opening -> Playing <-> Paused -> Draining -> Stopped`, plus `Failed(reason)` reachable from
  any state, which the route layer (§8) turns into a VLC fallback. A rate/format change between tracks (§8) routes
  through `Paused` via an explicit `Draining -> Paused -> Opening -> Playing` sequence, not a hidden stall; see §8 for why.

## 6. Sink trait

```rust
trait AudioOutputSink {
    /// Never silently converts: an unsupported combination is Err, not a downgrade.
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError>;
    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError>;  // blocks for space, device-clocked
    fn delay_frames(&self) -> u64;
    fn pause(&mut self);
    fn resume(&mut self);
    fn flush(&mut self);   // drop queued audio: seek, stop
    fn drain(&mut self);   // play out queued audio: track end, rate change
    fn close(&mut self);
    fn events(&self) -> Receiver<DeviceEvent>;  // Invalidated (unplug), Busy, FormatLost
}

struct StreamFormat { rate: u32, channels: u16, bits: u8, container: Container }  // Container: I16 | I24In32 | I32 | I24Packed
struct Negotiated   { rate: u32, channels: u16, container: Container, valid_bits: u8, exclusive: bool, backend: &'static str, device: String }
enum SinkError { Busy, Unsupported, Invalidated, Io(std::io::Error) }
enum DeviceEvent { Invalidated, Busy, FormatLost }
```

### 6.1 Volume (decision D4) — a real curve, not a lock

A usable volume control, applied as the last step before `write()`, outside the sink itself (so every backend gets it for
free and none has to implement it):

```rust
/// 0..=100. 100 is the only value that does not execute `apply()` at all -- not "multiply by 1.0", a literal branch
/// around the multiply, so the untouched-at-max claim in §1.2 stays true at the integer level, not just numerically.
struct VolumeCurve { percent: u8 }

impl VolumeCurve {
    /// dB-linear taper (the standard professional-fader curve: equal steps in `percent` are equal steps in perceived
    /// loudness, unlike a naive linear-amplitude mapping, which feels non-linear to a human ear). 0% = -60 dB (not full
    /// silence -- avoids a steep cliff at the bottom of the range), 100% = 0 dB = unity.
    fn gain(&self) -> f64 {
        if self.percent == 0 { return 0.0; }
        let db = -60.0 * (100 - self.percent as i32) as f64 / 100.0;
        10f64.powf(db / 20.0)
    }

    /// Applied with rounding (not truncation) on the MSB-aligned i32 samples; a no-op (literally skipped, see above)
    /// at percent == 100.
    fn apply(&self, frames: &mut [i32]) {
        if self.percent == 100 { return; }
        let g = self.gain();
        for s in frames.iter_mut() {
            *s = (*s as f64 * g).round() as i32;
        }
    }
}
```

This replaces the earlier "locked at 100%" default with a real, usable slider. The label in §1.2 is still honest because it
is conditional, not blanket: `GET /api/v1/audio/output` (§8) reports the backend string unchanged (`exclusive, integer,
native rate`, etc.) only while `percent == 100`; at any other value it appends `, software volume applied` so a user who
cares can tell the difference, without the feature being locked away from everyone else.

`Negotiated` (read back from the device, never assumed) is exactly what `GET /api/v1/audio/output` (§8) reports.

## 7. Backends

### 7.1 Linux ALSA (`adam-sink-alsa`), device `hw:` only

* `HwParams`: request the exact rate and channel count; try formats in order `S32_LE`, `S24_3LE`, `S24_LE`, `S16_LE` for
  24-bit material, `S16_LE`, `S32_LE` for 16-bit; **read the negotiated rate/format back and fail `open` on any mismatch**
  (VLC's ALSA module silently takes the nearest rate and never tries `S24_*`; this is exactly the bug this backend exists to
  avoid, so do not reintroduce it). USB DACs expose `S24_3LE` or `S32_LE`, never `S24_LE`; HDA exposes `S24_LE`/`S32_LE`.
* **Busy device:** `alsa::Error` with `errno() == 16` from `snd_pcm_open` on a PipeWire-held card maps to `SinkError::Busy`.
  **Never write to WirePlumber/WritePlumber's on-disk config to free the device.** Instead (decision D3, revised): request
  it as a **runtime, session-scoped change through PipeWire's own client API** (`pipewire-rs`, already in the dependency
  audit from the earlier research) — set the ALSA sink node's profile/`api.alsa.exclusive` property for the duration of
  this process only, the same way any other PipeWire client can ask for a node property without touching a config file on
  disk. Record the node's state before changing it; **restore it explicitly in the engine's existing shutdown path**
  (`releaseResources()`, the same place MPRIS/the mini window/the log already get torn down) so the change does not
  outlive the process even on a crash — mirrored by the engine's existing "nothing for the next start to clean up" rule.
  If the PipeWire client API refuses the request (another client holds it more strongly, or the user's WirePlumber policy
  denies it), that is still `SinkError::Busy`, not a retry loop.
* No drift-correction resampling of any kind: the device is the clock master, full stop.

### 7.2 Windows WASAPI (`adam-sink-wasapi`), exclusive, event-driven

Built against `wasapi` 0.28.0 (verified by reading its source; **not yet compiled** — no Windows target installed outside
the VM, so the first implementation task is `cargo check` there before anything else).

* `WaveFormat::new(store_bits, valid_bits, type, rate, ch, mask)`; 24-bit material uses a 32-bit container with
  `valid_bits = 24` (the decoder's MSB-aligned `i32` output is already in this shape, no repacking needed).
* `StreamMode::EventsExclusive { period_hns }`, sized via `calculate_aligned_period_near`; `is_supported_exclusive_with_quirks`
  checked before `initialize_client`, never falling back to shared mode silently.
* Error mapping, from `WasapiError::Windows(code)`:
  - `AUDCLNT_E_DEVICE_IN_USE` -> `SinkError::Busy`
  - `AUDCLNT_E_DEVICE_INVALIDATED` -> `SinkError::Invalidated` (stop, surface a message, offer VLC)
  - `AUDCLNT_E_UNSUPPORTED_FORMAT` -> `SinkError::Unsupported` (never silently retry in shared mode)
  - `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` -> re-align the period once and retry; any further failure is `Unsupported`
* The crate has no MMCSS call; add `AvSetMmThreadCharacteristics("Pro Audio")` on the sink thread explicitly.

#### 7.2.1 The silence-other-apps cost (decision D5) — no way around it, so minimize its window

Checked against Microsoft's own documentation (`learn.microsoft.com/windows/win32/coreaudio/exclusive-mode-streams`,
`.../user-mode-audio-components`, `IAudioClient::Initialize`): **there is no WASAPI mode that gives format-exact,
unmixed PCM without seizing the device.** Shared mode — including the low-latency `IAudioClient3` path Microsoft added in
Windows 10 — always goes through the audio engine's (`Audiodg.dll`) own fixed mix format; Microsoft's own guidance is to
prefer that low-latency shared path "unless you have a hard requirement for bit-exact output or custom sample rates,"
which this backend has by definition. Exclusive mode is the only way to get the file's own rate/format with no engine in
the path, and Microsoft's own docs state plainly that doing so "seizes the audio endpoint — all system sounds,
notifications, and audio from other applications are silenced" while it is open. This is not an implementation gap to
work around; it is what exclusive mode *is*.

The mitigation, which is Microsoft's own stated best practice (same page): **hold the exclusive stream only while audio
is actually playing, and release it immediately otherwise** — not just on `stop()`, but on `pause()` too, and when the
app is backgrounded/loses focus. Concretely: `pause()` calls `close()` on the WASAPI client (not just a logical pause),
and `resume()` reopens it; a focus-loss or background event (surfaced by the engine's existing window/tray code) triggers
the same close. This does not remove the cost, but it shrinks the window where other apps are silenced to the moments
this backend is genuinely producing sound, rather than the whole time the app is open or a track is loaded but paused.
The settings switch (§8) states the tradeoff plainly before the user turns it on.

### 7.3 Linux PipeWire native (`adam-sink-pipewire`), optional, feature-gated

Negotiates S16/S24/S32 at 44.1–192 kHz; the graph follows the stream's own rate. But the stream's own port config is
`F32P` — PipeWire is an internal float graph, so integers are **not** passed through untouched even when negotiation
succeeds. Hence the honest label in §1.2 (`PipeWire native, integer, native rate (server stage unverified)`), never the ALSA
backend's `direct` wording. Build only if users without a free-able card want *something* better than VLC-on-pulse; drop if
it adds nothing measurable over it.

## 8. Route and status contract

Existing routes (`handlers_vlc.go`: `load`, `pause`, `resume`, `seek`, `stop`, `volume`, `time`) gain a second, equal-shape
implementation; the wire contract (request/response bodies, status codes) does not change.

| Route | Direct-backend behaviour |
|---|---|
| `POST /vlc/load` | open `Source`, probe via §2, `sink.open(negotiated_format)`; on any failure, fall back to VLC and report the reason in the response |
| `pause`/`resume` | `sink.pause()`/`resume()`; the ring keeps filling while paused |
| `seek` | seek index (§2.3) -> fragment boundary -> decoder `reset()` -> discard frames up to target -> `sink.flush()` -> refill |
| `stop` | abort the source's blocked reads, `sink.flush()`, `sink.close()` |
| `volume` | **locked at 100% while the direct backend is active** (decision D4); the route still answers with the actual value and an added `locked: true` field |
| `time` | `base_frame + frames_written - sink.delay_frames()`, computed as in §5; never wall clock |
| `GET /api/v1/audio/output` (new route) | `{ supported: bool, active: bool, backend, negotiated: Negotiated-or-null, dsp_bypassed: bool, fallback_reason: string-or-null }`. The Go engine always answers `{ supported: false }` |

**DSP interaction:** EQ, Atmos, or binaural active on a track means the direct backend is never opened for it; `load` takes
the VLC path and `GET /api/v1/audio/output` reports `dsp_bypassed: false, active: false` with a reason, not a silent
downgrade.

**Gapless and rate changes (decision D6):** the next track's format is known (from its own init segment, §2.2) before the
current one ends. Same rate/format: keep the sink open, `drain()` the old stream, append the new one without
`close`/`open` — true gapless, no state change. Different rate or format: **the player explicitly transitions to
`Paused` before switching**, not a silent drain-and-reopen — concretely: `drain()` the old stream, emit a
`FormatChanging` player event (so the UI can show a brief "switching to 24-bit/96kHz" state rather than a bare stall),
`close()`, `sink.open()` at the new `Negotiated` format, then `resume()` into `Playing`. This is the same mechanism as a
user-initiated pause/resume, just triggered by the player instead of the user, which is why it is specified as an
explicit state transition (§5) rather than left as an implementation detail: it must be observable (the route layer's
`time`/`GET /api/v1/audio/output` reflect `Paused` during the switch) and testable (§9) the same way a real pause is.

## 9. Test requirements (the Phase 1/2 gate; nothing here ships without all of these green)

* **Fixture generator** (built on `adam-mp4`, `ffmpeg` as the independent reference) produces, at minimum:
  - The §2.1 default shape (one large trun, `tfhd`-default duration, explicit per-sample sizes) at 16-bit/44.1kHz,
    24-bit/96kHz, 24-bit/48kHz, mono, and a synthetic multichannel case.
  - The 11×16+1×1 shape, separately, so both are exercised by the same reader code path with no shape-specific branch.
  - A variant with a real-shaped `edts/elst` (leading and trailing trim), even with no real example found yet.
  - All of the above also as `enca`-wrapped/CBCS-encrypted inputs fed through the *existing, already-tested* `crates/fairplay`
    pipeline first, so the fixture generator's own correctness is checked against that pipeline's output, not just assumed.
* **Decode equality:** this reader + decoder's PCM output equals ffmpeg's decode of the same fixture, sample for sample,
  for every fixture above; SHA-256 of the PCM is pinned per fixture in the test suite.
* **Fuzzing:** a `cargo-fuzz` target over the packet iterator (malformed trun/tfhd/moof input must error, never panic) and
  one over the decoder's packet-decode call (`catch_unwind` must never be needed in practice, but is there as a backstop).
* **Property tests:** random seek targets land on the correct frame (checked via a marker-sample fixture); reported position
  is within one sink period of frames actually written; no double-counted or skipped frame across a pause/resume or a
  rate-change reopen.
* **Fake-sink tests** (no hardware required): a `FakeSink` that returns `Busy`/`Invalidated`/short writes on command, and a
  source that stalls then `abort()`s, covering every state transition in §5 and every error branch in §6/§8.
* **Real-file check (you, not CI):** once a real signed-in cache file exists, run the reader against it and diff its parsed
  structure against this spec's §2.1 table; if it disagrees, this spec is wrong and gets corrected before anything else
  proceeds.
* **Hardware spike (a contributor, not CI — D7):** `examples/dac_spike` — the matrix and pass/fail criteria are in
  `custom-player-plan.md` §12.6; summarized here as the gate for §7.1/§7.2 specifically: 16/44.1, 24/96, 24/192, mono, a
  rate change mid-session, hot-unplug, a held device, and a 10-minute `frames_written - delay` drift check against wall
  clock. Which contributor and which hardware is still open (§11); §7.1/§7.2 are not "done" until someone runs it and the
  spec is updated with the real result, the same standard §2.1's real-file findings were held to.

## 10. Crates

| Crate | Contents | `unsafe` |
|---|---|---|
| `adam-player` | §5 state machine, ring, clock, route-facing API | forbidden |
| `adam-alac` | §2 fragment reader, §3 decoder wrapper and channel-order table, §4 trim | forbidden |
| `adam-sink` | §6 trait, `FileSink`/`FakeSink` for §9, format types | forbidden |
| `adam-sink-alsa` | §7.1 | allowed, audited |
| `adam-sink-wasapi` | §7.2 | allowed, audited |
| `adam-sink-pipewire` | §7.3, cargo-feature-gated | allowed, audited |

## 11. Decisions (resolved 2026-12-05, D1 updated and D5 confirmed final 2026-12-06, except D7)

| # | Decision | Resolution |
|---|---|---|
| D1 | Decoder | **Still picked by §9's gate, not preference — but the field changed 2026-12-06 per "find more mature and tested."** `symphonia-codec-alac`'s ALAC code specifically (not just the project) has 4 years of history, real fuzz-found-and-fixed bugs, and compatibility fixes for our exact cookie-wrapping shape — genuine maturity evidence, MPL-2.0 exception still needed. FFmpeg's native decoder via FFI (`rsmpeg`, MIT binding) is more mature still (15+ years, the most battle-tested ALAC decoder that exists) but needs an **LGPL-2.1 `deny.toml` entry — open question, your call**, on the same dynamic-linking basis libvlc is already allowed under. `rff-codec-alac` (707 downloads, 3 weeks old) demoted to tie-breaker fallback, no longer the frontrunner. Run the gate against Symphonia and, if LGPL-2.1 is approved, FFmpeg-via-`rsmpeg`; otherwise against Symphonia and `rff-codec-alac` as originally planned. Full comparison in §3.1. |
| D2 | Touch the VLC route layer | **Authorized by the user, 2026-12-05.** CLAUDE.md's "stop and ask" is otherwise unchanged for anything outside this spec. |
| D3 | Linux + PipeWire: free a held device how | **Session-scoped only, via PipeWire's own runtime client API** (not a config-file edit); the prior node state is restored explicitly in the engine's existing shutdown path, never left to outlive the process. Detail in §7.1. |
| D4 | Volume while direct | **A real dB-linear volume curve (§6.1), not a lock.** Unity (no-op, not "multiply by 1.0") only at 100%; the status route appends `, software volume applied` below that so the label stays honest without disabling the feature. |
| D5 | Windows exclusive mode | **Confirmed final, 2026-12-06 ("use the recommended").** Checked against Microsoft's own documentation: no WASAPI mode gives format-exact unmixed PCM without seizing the device — confirmed platform behaviour, not a gap, so there is no "other way that doesn't do that." §7.2.1's mitigation (release the exclusive stream on `pause()` and on focus loss, not only on `stop()`) is Microsoft's own stated best practice for this exact situation, adopted exactly as documented, not a weaker approximation of it. No open question remains on D5. |
| D6 | Rate change between tracks | **An explicit `Paused` state during the switch (§5/§8), not a hidden stall** — a `FormatChanging` event the UI can show, routed through the same pause/resume path a user-initiated pause already uses. |
| D7 | Which hardware you will spike §9 on (DAC model, OS, PipeWire-or-plain-ALSA) | **Open.** A contributor, not necessarily you, will run the hardware test — required before §7.1/§7.2 are considered done; which contributor and which hardware is still unspecified. |

## 12. What this spec deliberately leaves to the plan docs

Effort estimates, phase-by-phase sequencing, risk analysis, the full crate-maturity audit, and the record of what earlier
drafts got wrong are in `custom-player-plan.md`; the Linux/Windows/PipeWire audio-stack research (resamplers, volume
unity-gain measurements, VLC's own limitations) is in `bit-perfect-plan.md`. This document does not restate them because
they do not change what gets built — only this document, §1–§11, does.
