# Bit-perfect lossless output: plan

Status: PLAN ONLY. No source file was changed. Everything that touches the VLC/lossless path is marked **NEEDS USER APPROVAL** and must be opt-in (default off, behaviour unchanged).

Verification legend: **VERIFIED** = run on this machine (2026-12-05, libvlc 3.0.24, temp HOME, no Adam profile touched). **UNVERIFIED** = from memory of VLC/ALSA/PipeWire/Microsoft docs. Web search and fetch were unavailable during this research (the search tool returned a model error), so every external-documentation claim below is UNVERIFIED and must be re-checked against the official pages before implementation.

## 1. Definition

Bit-perfect means: the PCM samples decoded from the cached ALAC file (same values, same rate, same bit depth, same channel order) are what the DAC driver receives. Specifically:

- no gain (software volume at exactly unity, or bypassed), no dither, no noise shaping, no limiter
- no sample-rate conversion (including VLC's drift-compensation resampler, see 3.1), no time stretch
- no mixing with other streams (system mixer, other apps, notification sounds)
- no up/down mix of channels, no bit-depth truncation (a 24-bit track delivered as 16-bit is not bit-perfect; delivered as 32-bit container with the 24 bits left-justified and zero low byte is)
- float32 as a transport is acceptable only when it is provably exact (any 24-bit integer fits in a float32 mantissa, so int to float to int round-trips exactly, VERIFIED below for 16 and 24 bit), but only if the device path converts back without gain

Out of scope (not bit-perfect by nature): Atmos/binaural (Cavern, FFmpeg HRTF), AutoEQ, crossfade, the AAC/MSE path (lossy), mini player, anything where the user turned on EQ or spatial audio. When any of those is active the status must say `bitPerfect: false, reason: "dsp"`.

## 2. What this machine showed (VERIFIED)

Method: a small C program against libvlc 3.0.24 (`libvlc_new` with explicit args, like the Go cgo wrapper but with `--aout=afile` / amem), playing synthetic ALAC files made with ffmpeg (16-bit/44.1 kHz white noise, 24-bit/96 kHz pink noise), output compared sample-for-sample with `ffmpeg -i X.m4a -f s16le|s32le`. Scripts live in the session scratchpad only (`.../scratchpad/tools/play.c`, `amem.c`, `c2.py`). `vlc`/`cvlc` binaries are NOT installed here (only libvlc and plugins), so the C harness replaces `cvlc`.

Results:

| Case | Result |
|---|---|
| afile, `--audiofile-format=s16`, 16-bit source, vol 100 | BIT-EXACT (441000/441000 samples) |
| afile, `float32`, 16-bit source, default resampler | NOT exact: 40 samples short, 100% of samples differ, correlation ~0.9. Deterministic over 3 runs |
| afile, `float32`, 16-bit, `--audio-resampler=soxr` | BIT-EXACT |
| afile, `float32`, 24-bit/96 kHz, `--audio-resampler=soxr` or `ugly` | BIT-EXACT (960000/960000, after rounding float back to 24-bit value) |
| afile, `float32`, 24-bit/96 kHz, `--audio-resampler=speex_resampler` | NOT exact (max diff huge) |
| amem S16N, 16-bit | BIT-EXACT |
| afile s32 / s16l / s24l / fl32 format strings | produce an empty file; this build's afile accepts only `u8`, `s16`, `float32` (plus spdif/a52/dts) |

Key conclusions:

1. VLC's decode and its default s16 chain are lossless: ALAC decode -> aout with a matching format is untouched.
2. **A resampler is silently inserted in the float32 chain and the default one (speex) is not transparent even at ratio 1:1.** The cause is UNVERIFIED (likely VLC 3's always-present drift-compensation resampler in the aout filter chain; the missing 40 samples are consistent with the speex filter delay). Practical rule: bit-perfect mode must pass `--audio-resampler=soxr` or `ugly` (both exact at 1:1 here) and must be tested on the real output module (alsa/pulse), not only afile.
3. **Volume unity was NOT proven.** With afile and amem, `libvlc_audio_set_volume` at 99 and 50 changed nothing (still bit-exact), so these test sinks do not exercise VLC's software volume stage. I cannot claim "100% is unity" from this machine. It must be tested with the real alsa/pulse module through a loopback capture (section 5), or the engine must avoid the software volume entirely. UNVERIFIED.
4. The 24-bit afile test shows float32 transport is exact (given a transparent resampler).

## 3. Linux options (libvlc 3.0.24; plugins present here: alsa, pulse, jack, afile, amem, adummy; resamplers: soxr, speex, ugly)

Option names below that I confirmed in plugin strings on this machine: `alsa-audio-device`, `alsa-audio-channels`, `alsa-gain`, `audiofile-file/format/wav/channels`. The `--audio-resampler`, `--aout`, `--no-audio-time-stretch` options were accepted by libvlc_new in my runs. Others (`--spdif`, `--audio-filter`) not checked beyond name; UNVERIFIED.

### 3.1 ALSA direct (recommended primary)
- Args: `--aout=alsa --alsa-audio-device=hw:CARD=X,DEV=0 --audio-resampler=soxr --no-audio-time-stretch`. Use `hw:` not `plughw:` (plughw inserts ALSA's rate/format conversion) and not `default`/`pulse`/`pipewire` (routes into the sound server).
- True bit-perfect: yes, if the device supports the track's rate/format natively and no other app holds it. VLC's alsa module negotiates format with the hardware; whether VLC then picks s16/s32/float for a 24-bit track is UNVERIFIED (VLC 3 alsa tries the stream format first, then fallbacks; it has "format lost/ no supported sample format" error paths seen in the plugin strings).
- Conditions: DAC supports the rate (44.1/48/88.2/96/176.4/192) and 24-bit (S24_3LE/S32_LE) natively. USB DACs usually do; onboard HDA codecs often only some rates; HDMI (this machine has only NVidia HDMI cards) depends on the sink.
- Failure modes: device busy (PipeWire/Pulse holds the card; hw: open fails with EBUSY), rate/format unsupported (open fails or VLC falls back to a different rate and then resamples, silently), hw: PCM blocked by PipeWire's ACP (card profile) so the device is not even listed.
- Detect and fall back: before enabling, engine opens the chosen `hw:` device read-only probe (`snd_pcm_open` NONBLOCK + `snd_pcm_hw_params_test_*` for rate/format, or `aplay -L`/`/proc/asound/cardN/pcm0p/sub0/hw_params` while playing). If it fails: report `bitPerfect:false, reason:"device-busy"|"rate-unsupported"`, keep playing on the default chain. After start, read `/proc/asound/cardN/pcm0p/sub0/hw_params` to report the real format/rate (this is the authoritative actual output).
- Per-track rate switching: VLC re-creates the aout when the stream format changes, so a new track at 96 kHz reopens hw with 96 kHz. UNVERIFIED for libvlc 3 gapless between different rates (expect a short gap).

### 3.2 PipeWire (default desktop here: "PulseAudio on PipeWire 1.6.12")
Without exclusive access PipeWire mixes in float32 and runs the graph at one rate (default 48 kHz), so shared mode is **not** bit-perfect for 44.1/96 kHz sources (the graph resamples). Mitigations, all UNVERIFIED against current docs:
- Allow the graph to follow the stream: `default.clock.allowed-rates = [ 44100 48000 88200 96000 176400 192000 ]` in a PipeWire config drop-in, or set per session `pw-metadata -n settings 0 clock.force-rate <rate>`. This removes SRC but still goes through the float32 mixer; with one stream at unity gain the samples are float-converted and converted back at the sink, which is bit-exact for <= 24-bit in principle, but only if the stream volume and the node volumes are exactly 1.0 and no other stream is present. "Bit-perfect-ish", provable only by loopback test.
- Better: PipeWire exposes an ALSA PCM; or release the card with a WirePlumber rule / `pw-cli` profile "off" for the card so `hw:` becomes free, then use 3.1. The engine must not change the user's audio config silently; show instructions instead. Any automatic action = NEEDS USER APPROVAL.
- Pulse module (`--aout=pulse`) negotiates a sample spec; with a pulse-compat server it is shared mode and the server may resample. Pulse module has `format lost` handling, no exclusive mode.
- JACK (`--aout=jack`): graph runs at a fixed rate; bit-perfect only if JACK rate equals track rate. Not recommended.

### 3.3 VLC options summary
| Option | Use |
|---|---|
| `--aout=alsa` + `--alsa-audio-device=hw:...` | direct device |
| `--audio-resampler=soxr` (or `ugly`) | VERIFIED: needed, default speex corrupts the float32 chain |
| `--no-audio-time-stretch` | prevents scaletempo-style stretching on rate change; no effect seen in my test |
| `--no-spdif`/`--spdif` | irrelevant for PCM; do not enable |
| `--audio-filter`, `--gain`, `--audio-replay-gain-mode=none` | make sure no filter/ReplayGain active (defaults are off; confirm) |
| software volume | cannot be disabled by an option in VLC 3.0 that I know of; keep `libvlc_audio_set_volume(100)` and prove unity by loopback, else UNVERIFIED |
| `--alsa-gain` | present in alsa plugin (VERIFIED string); expected neutral at default 1.0, UNVERIFIED |

Go change (NEEDS USER APPROVAL): `libvlc_new(0, nil)` becomes `libvlc_new(n, args)` only when the bit-perfect switch is on (a new `NewWithArgs` constructor; the existing `New` keeps `0,nil`). VLC instance args are fixed at creation, so toggling requires re-creating the instance between tracks. `SetVolume` must be a no-op (locked at 100) while bit-perfect is on. Rust `vlc-sys` needs `libvlc_new` with argv (already needed), `libvlc_audio_output_list_get`, `libvlc_audio_output_device_enum/set` for device choice, and the `vlc` crate a `Config { aout, device, resampler }`.

### 3.4 Alternative: own ALSA sink fed by VLC amem (larger work, NEEDS USER APPROVAL)
Use `libvlc_audio_set_callbacks` (amem, VERIFIED bit-exact for S16N) to get decoded PCM and write it to ALSA `hw:` from the engine (Rust `alsa` crate or Go `cgo`). Gives full control (exact format/rate negotiation, honest reporting, hardware-volume control) and removes VLC's aout-module quirks, at the cost of owning clocking, buffering, pause/seek flush and A/V position reporting. Effort ~2 weeks. Note amem FL32 produced NaN in my harness (my callback setup was incomplete), so use integer formats (S16N, S32N) for this route: UNVERIFIED for 24-bit.

## 4. Windows (VLC 3.x, libvlc 3.0)

Honest summary (UNVERIFIED, from memory, to be re-checked on videolan docs):
- VLC 3.0 audio outputs on Windows: `mmdevice` (WASAPI shared, default), `directsound`, `waveout`, `adummy`, `afile`, `amem`. DirectSound and WaveOut go through the Windows mixer or legacy layers and are not bit-perfect.
- `mmdevice` in VLC 3.0 opens the device in **shared mode**. It exposes `--mmdevice-passthrough` (SPDIF/HDMI encoded bitstream: AC3/DTS/EAC3 etc.), which is for compressed passthrough, not for PCM exclusive. I do not believe libvlc 3.0 supports WASAPI exclusive mode for PCM. Treat as "VLC cannot do it".
- In shared mode the Windows audio engine mixes at the device's configured "default format" (Sound settings, e.g. 24-bit 48 kHz) and resamples everything else with its own SRC: not bit-perfect unless the track rate equals the default format AND the stream passes through at unity (Windows converts to float internally; with APO/enhancements disabled and no other stream it is typically exact for same-rate, but this is not guaranteed).
- libvlc 4 (not released as stable; UNVERIFIED) has a reworked aout; not an option now.
- KS / ASIO: no VLC module. ASIO needs a driver-specific path.

Real solution (NEEDS USER APPROVAL, new code, effort 2 to 4 weeks, risk medium-high):
1. Engine gets a **WASAPI exclusive sink**: take decoded PCM from VLC via amem callbacks (as in 3.4) or decode the cached ALAC directly in-engine (a Rust ALAC decoder crate exists as an option) and write to `IAudioClient` opened with `AUDCLNT_SHAREMODE_EXCLUSIVE`, event-driven, with the exact format (`IsFormatSupported` per track, 16/24/32-bit, track rate). In Rust: `windows` crate (or `wasapi` crate). In Go: syscall/COM via cgo or `go-wca`.
2. Device list via `IMMDeviceEnumerator`; a "Use exclusive mode" per device; handle `AUDCLNT_E_DEVICE_IN_USE` and "exclusive not allowed" (device property "Allow applications to take exclusive control" off) by falling back to VLC shared.
3. Per-track format change = close and reopen the exclusive stream (short gap; true gapless across rates is impossible in exclusive mode).
4. Volume: exclusive mode bypasses the Windows mixer, so the slider must be digital (gain, not bit-perfect) or locked at 100%; hardware volume exists only on some devices.
5. Alternative cheaper step: shared mode with the user's device default format set to match (documented tip), plus `soxr` resampler so VLC itself does not alter samples. Not true bit-perfect.

Testing on the existing Windows VM: per memory `reference_windows_vm`, it is a podman/winpodx Windows 11 VM reached over SSH/RDP with no real audio hardware mentioned and no desktop session unless someone signs in. UNVERIFIED whether it has any audio endpoint (likely none or a virtual one). It can test: building, device enumeration, exclusive-format negotiation errors, the cgo engine starting with the new flag, and the afile/amem PCM equality test (section 5.1). It cannot test: real exclusive access, DAC rate switching, loopback of a real device. Those need the user's physical machine and DAC. The Apple account/lossless playback itself also needs the user to sign in (never enter credentials).

## 5. Verification methods (prove it without trusting the output chain)

### 5.1 Decode equality (offline, no device) - VERIFIED here
```sh
ffmpeg -f lavfi -i "anoisesrc=d=5:r=44100:c=white:a=0.5" -ac 2 -c:a alac -sample_fmt s16p t16.m4a
ffmpeg -i t16.m4a -f s16le ref16.raw                       # reference (use -f s32le for 24-bit)
# libvlc harness (cvlc not installed here); with cvlc it would be:
# cvlc --aout=afile --audiofile-file=out.raw --audiofile-format=s16 --no-audiofile-wav --audio-resampler=soxr t16.m4a vlc://quit
python3 -I compare.py ref16.raw out.raw      # sample-for-sample equality
```
Proves: VLC's decoder + the chain up to the sink are lossless for that format and resampler setting (it caught the speex float32 corruption). Does not prove: real device module behaviour, software volume, hardware conversion. Real engine files: run against the engine's `{assetId}-alac.m4a` from a temp-HOME test, never the real profile; the same harness can be run through `LoadSource` to cover the callback source.

### 5.2 Known-pattern test file
Use a file containing a full-scale ramp/all-bit-patterns (e.g. a 16-bit counter sequence 0..65535 and a 24-bit LFSR) encoded with ffmpeg alac; any gain or dither shows as a mismatch of a specific pattern. Proves exactness for every code, including +/- full scale (catches clipping at gain > 1 or 1/32768 scaling errors).

### 5.3 Real-device loopback (needed for volume unity and device path)
- Linux: ALSA `snd-aloop`: play to `hw:Loopback,0,0`, record `hw:Loopback,1,0` with `arecord -D hw:Loopback,1,0 -f S32_LE -r 96000 -c 2 cap.wav`, compare to ref after trimming the offset (cross-correlate to align). Needs `modprobe snd-aloop` (root, user approval). Proves the VLC alsa module path (format, volume stage, resampler) up to the ALSA boundary; does not prove the DAC or USB path. Also read `/proc/asound/.../hw_params` for the actual rate/format.
- PipeWire: record the sink monitor with `pw-record --target <sink>` for shared-path evidence only (shows what PipeWire mixed, not what the DAC got).
- Windows: WASAPI loopback capture (shared mode only; does not work for exclusive streams). For exclusive, only a digital loopback (S/PDIF or USB DAC with a digital out into an interface) proves it. Needs user hardware.
- Digital loopback hardware (optical/coax out to an input recorded at the same rate) is the only proof for the physical DAC, optional.

### 5.4 Unity-gain proof
Run 5.3 at slider 100 with a full-scale ramp; any non-zero mismatch means the volume stage is not unity. If the VLC software volume turns out not to be exactly unity, bit-perfect mode must bypass it (3.4 or hardware volume).

## 6. Rollout design

- Setting: Settings -> Audio -> "Bit-perfect output" toggle, default OFF, accent `#fc3c44`. Sub-controls: Output device (list from engine), Mode on Linux (Auto / ALSA direct), on Windows (Shared / Exclusive when available). Added in `electron/src/engine-playback.js` / `electron/src/engine/*.js`, then `cd electron && npm run build:engine`; stored in prefs; pushed to the engine via a new endpoint (`POST /api/v1/audio/output`) or startup flags.
- Volume: when ON the app slider is locked at 100% and shows "Volume is controlled by your DAC/system" (or a hardware volume if the device offers one). The engine never applies software gain in this mode. Mute stays allowed (silence is not a sample change while playing).
- Device selection: enumerate via `libvlc_audio_output_device_enum` (Go/Rust) or ALSA `aplay -L`/WASAPI endpoints; persist by stable id (`hw:CARD=Name,DEV=0`, Windows endpoint ID).
- Sample-rate switching: automatic per track (aout reopen). Expect a short gap on rate change; gapless only when consecutive tracks share rate/depth. Seek: `libvlc_media_player_set_time` keeps the same aout, no format change.
- Fallback: any open failure or a mismatch detected by the status probe falls back to the current default chain (unchanged behaviour), with a visible reason. Never fall back silently.
- Status: add to `/api/v1/status` and `/api/v1/capabilities` an `audioOutput` object: `{ bitPerfect: bool, requested: bool, reason, module, device, rate, bits, channels, resampled: bool, softwareGain: bool }`. Rate/bits come from `/proc/asound/cardN/pcm0p/sub0/hw_params` (Linux), WASAPI negotiated format (Windows), or the VLC aout format as a fallback. Electron shows "Bit-perfect, 96 kHz / 24-bit, hw:USB DAC" or "Not bit-perfect: device in use".
- Never enabled when Atmos binaural, AutoEQ or crossfade is active.

## 7. Phased plan

| Phase | Work | Effort | Needs user HW/account | Flags |
|---|---|---|---|---|
| 0 | Re-verify the UNVERIFIED docs claims online; add the afile/amem harness as a Go/Rust test (synthetic ALAC, soxr vs default resampler) | 1-2 days | no | none (test only) |
| 1 | `vlc.NewWithArgs` + config (aout, device, resampler) in Go and Rust `vlc` crate; device enumeration endpoint; status field `audioOutput` (read-only reporting even when OFF) | 3-5 days | no | adds code on the VLC path: **NEEDS USER APPROVAL** |
| 2 | Linux ALSA direct, toggle, lock volume, probe + fallback + `/proc/asound` reporting | 4-6 days | yes: a real DAC, `hw:` free of PipeWire | **NEEDS USER APPROVAL** |
| 3 | Loopback proof (snd-aloop) incl. unity gain; decide whether VLC software volume is bypassable, else amem + own ALSA sink (3.4) | 3-10 days | snd-aloop (root), real DAC for final check | **NEEDS USER APPROVAL** |
| 4 | Windows: shared mode + soxr + format guidance; then WASAPI exclusive sink (amem or in-engine ALAC decode) | 2-4 weeks | yes: Windows PC with DAC; VM only for build/enumeration | **NEEDS USER APPROVAL** |
| 5 | Settings UI, docs, release notes | 2-3 days | no | UI only |

Test gates: Go `go vet ./... && go test ./...` (and `-tags adamplay_backend` vet), new tests: arg builder unit tests, harness equality test (skip when libvlc plugins missing), `TestArch` unchanged. Rust `cargo test -p vlc -p vlc-sys` plus the same equality harness; default-OFF path must produce an identical `libvlc_new(0,nil)` call (assert in a test) so existing lossless behaviour is provably unchanged. Windows: engine builds with the cgo tag, start-up log has no `adamplay_backend build tag not set`.

Risks: VLC volume stage may not be unity (3.4 fallback); PipeWire owning the card; hot-plugging DACs; libvlc instance args fixed at creation (rebuild instance on toggle); gaps between tracks of different rates; exclusive mode on Windows blocks all other app sound.

## 8. Open questions for the user

1. Approve touching the VLC init path (opt-in, default off, `libvlc_new(0,nil)` preserved when off)?
2. What DAC/OS will you test on (USB DAC? onboard? HDMI)? Linux with PipeWire or a dedicated ALSA setup?
3. Accept "volume locked at 100% while bit-perfect" (hardware volume only), or do you want a digital volume that disables the bit-perfect label?
4. Is a custom output sink (amem + own ALSA/WASAPI writer) acceptable if VLC's volume stage cannot be proven unity?
5. May the engine ever change PipeWire/WirePlumber config for you, or only show instructions?
6. Windows: is exclusive mode (blocks other apps' sound) wanted, and can you test on a physical machine?
7. Is a short gap on sample-rate change acceptable?
