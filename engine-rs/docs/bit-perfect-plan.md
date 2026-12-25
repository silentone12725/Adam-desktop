# Bit-perfect lossless output: plan (audited 2026-12-05)

Status: PLAN ONLY. No source file was changed. Everything that touches the VLC/lossless path is marked **NEEDS USER APPROVAL** and must be opt-in (default off, behaviour unchanged when off), as CLAUDE.md requires.

Verification legend:

- **VERIFIED-RUN**: run on this machine (libvlc 3.0.24, temp HOME, no Adam profile touched).
- **VERIFIED-SRC**: read in the VLC `3.0.x` branch source (raw files under `https://raw.githubusercontent.com/videolan/vlc/3.0.x/`, browsable at `https://code.videolan.org/videolan/vlc/-/tree/3.0.x`). Note the installed libvlc is 3.0.24; the branch head may differ slightly, so behaviours that matter were also confirmed by `--verbose=2` logs from the installed build.
- **VERIFIED-DOC**: read in primary documentation, URL given.
- **UNVERIFIED**: could not be established; the reason is given.

How the first draft was wrong or incomplete is listed in the Audit log at the end.

## 1. Definition

Bit-perfect means: the PCM samples decoded from the cached ALAC file (same values, same rate, same bit depth, same channel order) are what the DAC driver receives. Specifically:

- no gain (software volume at exactly unity, or bypassed), no dither, no noise shaping, no limiter
- no sample-rate conversion (including VLC's always-present resampler stage, see 2.3), no time stretch
- no mixing with other streams (system mixer, other apps, notification sounds)
- no up/down mix of channels, no bit-depth truncation. A 24-bit track in a 32-bit container is exact only if the 24 valid bits are the **most significant** ones (MSB-aligned, low byte zero). This is the convention of ffmpeg's `s32` output, of VLC's `S32N`, of ALSA `S32_LE`, of `WAVEFORMATEXTENSIBLE` with `wValidBitsPerSample=24` in a 32-bit container (VERIFIED-DOC: "the actual PCM data is left-aligned within the container", https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ksmedia/ns-ksmedia-waveformatextensible), and of Symphonia/alac-crate `i32` output (3.3 below). It is **not** the convention of ALSA `S24_LE` (low three bytes of a 32-bit word, right-aligned; VERIFIED-SRC https://raw.githubusercontent.com/alsa-project/alsa-lib/master/include/pcm.h) or `S24_3LE` (three packed bytes).
- float32 as a transport is acceptable only when exact: any 24-bit integer fits the float32 mantissa, so int to float to int round-trips exactly (VERIFIED-RUN below, 16 and 24 bit), but only if the path back to integer applies no gain.

Out of scope (not bit-perfect by nature): Atmos/binaural (Cavern, FFmpeg HRTF), AutoEQ, crossfade, the AAC/MSE path, mini player. When any is active the status must say `bitPerfect: false, reason: "dsp"`.

## 2. What this machine showed

Method: C program against libvlc 3.0.24 (`libvlc_new` with explicit args, `--aout=afile` / amem) playing synthetic ALAC made with ffmpeg (16-bit/44.1 kHz white noise, 24-bit/96 kHz pink noise). Output compared byte-for-byte or sample-for-sample with `ffmpeg -i X.m4a -f s16le|s32le`. `vlc`/`cvlc` binaries are not installed (only libvlc and plugins), so the C harness replaces `cvlc`. Harness lives in the session scratchpad only.

### 2.1 Like-for-like comparison rules

afile accepts only `--audiofile-format=u8|s16|float32` here (other strings produce an empty file; VERIFIED-RUN). So:

- 16-bit source: reference `ffmpeg -f s16le`. afile `s16` is compared byte-for-byte. afile `float32` is converted back with `round(x*32768)` and compared as integers.
- 24-bit source: reference `ffmpeg -f s32le` (MSB-aligned, low byte zero). afile `float32` is converted with `round(x*2147483648)` and compared as integers (equivalent to comparing the 24 valid bits).
- afile has no software-volume stage (it never installs `volume_set`), so volume tests through afile/amem say nothing about unity gain (2.4).

### 2.2 Results (VERIFIED-RUN, re-run and extended during the audit)

| Case | Result |
|---|---|
| afile s16, 16-bit source, vol 100 | BIT-EXACT (441000/441000 samples) |
| afile float32, 16-bit, default resampler (module `samplerate`) | NOT exact: 440960 samples out (40 short), 440900/440960 differ, max diff 10899 |
| same, with `--no-audio-time-stretch` | identical failure (so scaletempo is not the cause) |
| float32, `--audio-resampler=soxr` or `ugly` (with or without time stretch) | BIT-EXACT |
| float32, `--audio-resampler=speex` | full length (441000) but NOT exact (440976 differ, first samples 0) |
| float32, `--audio-resampler=samplerate` | same failure as default (it is the default here) |
| float32, 24-bit/96 kHz, soxr or ugly | BIT-EXACT |
| float32, 24-bit/96 kHz, default | NOT exact |
| amem S16N, 16-bit | BIT-EXACT |

### 2.3 Why the default float32 chain is not exact (cause established)

1. `--verbose=2` log of the failing run: `using audio resampler module "samplerate"`. On this distro's libvlc 3.0.24 the default resampler (`--audio-resampler` unset, `add_module("audio-resampler", ...)` in `src/libvlc-module.c`, VERIFIED-SRC) resolves to the libsamplerate plugin. Other builds resolve differently (bandlimited has score 20, ugly 2, speex/soxr 0 in 3.0.x source). **The default depends on which plugins the build has, so always pass `--audio-resampler` explicitly.** The Windows build's default is UNVERIFIED (no Windows libvlc plugin list read).
2. `aout_FiltersNew` in `src/audio_output/filters.c` always instantiates a resampler for the stream (`FindResampler`), and `aout_FiltersPlay` runs it "even if resampling is 0" (comment in source; VERIFIED-SRC). The `samplerate` plugin (accepts FL32 only) and `speex` (FL32 and S16N) are real converters even at 1:1; `ugly` and soxr pass equal rates through unchanged. Observed: at 1:1 the samplerate output is not the input (first sample -3466 vs -2395, best alignment lag 0), i.e. the signal is filtered, not delayed.
3. The 40-sample shortfall is therefore a **symptom of a real, signal-altering stage**, not a mere trailing-flush artifact of afile: with soxr or ugly the same afile sink writes the full 441000 samples. Whether the missing 40 frames are held inside libsamplerate and never drained at stop could not be separated from the filtering, and it does not matter for the conclusion.
4. Only the float32 chain meets the samplerate plugin. When the output module keeps integer formats (afile s16, ALSA with S16/S32), the resampler candidates exclude it (log: `using audio resampler module "ugly"` for s16). The ALSA module asks the device for the stream's own integer format first (`alsa.c`: tests `pcm_format`, then FLOAT, then S32, then S16; VERIFIED-SRC), so the ALSA hw: path normally stays integer and avoids this failure. The risk is a device that offers only float.
5. scaletempo (`--audio-time-stretch`, default true, `libvlc-module.c`) is inserted before the resampler (`filters.c`, VERIFIED-SRC). It is bit-transparent at rate 1.0 in my runs, but in the s16 path the log shows `conversion: 's16l'->'f32l'` and back `'f32l'->'s16l'` around it. With `--no-audio-time-stretch` the log shows a single `'s16l'->'s16l'` (no conversion). For 24-bit-in-S32 the float round trip is exact, but `--no-audio-time-stretch` removes the extra conversions and is kept as hygiene.

### 2.4 Volume stage (answers the previous "unity not proven")

From the 3.0.x source (VERIFIED-SRC):

- `libvlc_audio_set_volume(mp, v)` does `aout_VolumeSet(aout, v / 100.f)` (`lib/audio.c`). 100 gives 1.0.
- ALSA (`modules/audio_output/volume.h` via `aout_SoftVolumeSet`): `gain = volume^3`, so 100 gives exactly 1.0; initial gain is the `alsa-gain` option (default 1.0, range 0 to 8).
- The software amplifier is `aout_volume_Amplify` (`src/audio_output/volume.c`): factor = `output_factor * gain_factor`, where `gain_factor` comes from ReplayGain (`audio-replay-gain-mode` default `none`) times the global `--gain` (default 1.0). The mixers skip the work at exactly unity: `float.c` has `if (f_multiplier == 1.f) return;`, `integer.c` has `if (mult == (1 << 24)) return;` for S32N (and equivalent for S16N/U8). So at volume 100 with defaults the stage is bypassed bit-exactly, in both float and integer formats.
- Corollary: for integer output formats the software volume is real (integer mixer), for FL32/FL64 the float mixer; for formats with no mixer the gain request is silently ignored (`aout_GainNotify` returns 0 always, "XXX: ideally, return -1", `output.c`). Not a concern at 100.
- Config contamination risk: libvlc reads the user's `vlcrc` unless `--ignore-config` is passed (`src/libvlc.c` checks `ignore-config`; `lib/core.c` does not set it; VERIFIED-SRC). `alsa-gain`, `gain` or replay-gain preferences in a vlcrc would change the result. Bit-perfect mode must pass `--ignore-config`. (The current Go wrapper calls `libvlc_new(0, nil)`, so it does read vlcrc today.)
- PulseAudio module is different: VLC's volume is converted into a server-side sink-input volume (`pulse.c` `VolumeSet`), not applied by VLC's mixer. The `mmdevice` module uses `ISimpleAudioVolume` (shared-mode session volume, cubic taper) and software gain only above 100% (`mmdevice.c` `VolumeSetLocked`).
- `libvlc_audio_set_volume` returns -1 and does nothing while no aout exists (`GetAOut` NULL); the wrapper must re-apply volume after the output starts (the Go `SetVolume` already re-sends on play).

Conclusion: "volume locked at 100%" is sufficient on the ALSA module, provided `--ignore-config`, no replay gain, no `--gain`. It still has to be confirmed through a loopback test (5.3) on real alsa for the release, but the source analysis predicts exact unity.

## 3. Linux options

Option names verified in the 3.0.x source or in this build's plugin strings: `--aout=<module>`, `--alsa-audio-device=<id>` (default `default`), `--alsa-audio-channels`, `--alsa-gain` (default 1.0, 0 to 8), `--audio-resampler=<module>` (default empty = best-scoring module), `--audio-time-stretch` / `--no-audio-time-stretch` (default true), `--audio-replay-gain-mode=none|track|album` (default `none`), `--gain` (default 1.0), `--audio-filter`, `--ignore-config` (all VERIFIED-SRC from `libvlc-module.c`, `alsa.c`, `volume.h`). `--mmdevice-passthrough` and `--mmdevice-audio-device`, `--mmdevice-volume` exist for Windows (4).

### 3.1 ALSA direct (recommended primary)
- Args: `--ignore-config --aout=alsa --alsa-audio-device=hw:CARD=X,DEV=0 --audio-resampler=soxr --no-audio-time-stretch --audio-replay-gain-mode=none`. Use `hw:` not `plughw:`/`default`/`pulse`/`pipewire`.
- What the VLC alsa module really does (VERIFIED-SRC, `modules/audio_output/alsa.c`):
  - opens the device name verbatim with `snd_pcm_open(..., SND_PCM_NO_AUTO_RESAMPLE)` and calls `snd_pcm_hw_params_set_rate_resample(pcm, hw, 0)`; a `hw:` device has no plug layer, so ALSA does no conversion; nothing is "untouched by VLC" except the stages in 2.3/2.4, which are bypassed at unity/equal rate;
  - format negotiation: wants the stream's format (`S16N`, `S32N`, `FL32`, `FL64`, `U8`), else tries FLOAT, then S32, then S16. **It never tries S24_LE or S24_3LE.** A DAC that only offers S24_3LE (some older USB DACs) falls to S16 and VLC converts S32 to S16 by `>> 16` (truncation, no dither; `converter/format.c`, VERIFIED-SRC). That is not bit-perfect for 24-bit tracks. Most USB DACs and HDA codecs expose S32_LE, so they are fine;
  - rate: `snd_pcm_hw_params_set_rate_near`. If the device lacks the exact rate, VLC silently uses the nearest and resamples with the chosen `--audio-resampler`. This is the silent-fallback risk: the status probe must compare the real `hw_params` rate with the track rate;
  - applies VLC's software volume (`aout_SoftVolumeStart`), so 2.4 applies.
- 24-bit ALAC arrives from libavcodec as `S32N` MSB-aligned (log: `input 's32l' 96000 Hz`, `modules/codec/avcodec/audio.c` maps `AV_SAMPLE_FMT_S32P` to `VLC_CODEC_S32N`), which maps one-to-one onto ALSA `S32_LE`. 16-bit arrives as `S16N`.
- Authoritative actual-output probe (VERIFIED-DOC): `/proc/asound/card*/pcm*p/sub*/hw_params` shows "the hardware parameters set for this sub-stream" while a stream is open (https://docs.kernel.org/sound/designs/procfile.html). Example of the real content (format, rate, channels, period/buffer size) in https://gitlab.freedesktop.org/pipewire/pipewire/-/issues/2199 : `format: S32_LE`, `rate: 48000 (48000/1)`. When no stream is open the file reads `closed`. This is the plan's reporting source for Linux. It reports the kernel-level format only; it cannot reveal a resample done before the device (VLC does it before), so the engine must also compare against the VLC aout format log or the track rate.
- Failure modes: device busy (a sound server holds it; `snd_pcm_open` fails with EBUSY and VLC pops a dialog string), rate/format unsupported (nearest-rate resample, S16 fallback), `hw:` hidden by the server's card profile.
- Detect and fall back: before enabling, probe with `snd_pcm_open` NONBLOCK + `snd_pcm_hw_params_test_rate/format` (no sound played). On failure report `bitPerfect:false, reason:"device-busy"|"rate-unsupported"|"format-unsupported"` and keep the default chain.
- Per-track rate switching: VLC re-creates the aout when the format changes (`AOUT_RESTART_OUTPUT` in `dec.c`); a short gap is expected. Gapless across different rates in libvlc 3: UNVERIFIED (needs a real device).

### 3.2 PipeWire (this machine: PipeWire 1.6.12 with pulse server)
- The graph runs in float32 and one clock rate; streams of other rates are resampled unless the graph rate follows them. VERIFIED-DOC (https://docs.pipewire.org/page_man_pipewire_conf_5.html, https://docs.pipewire.org/1.4/page_man_pipewire-props_7.html): "The graph sample rate will be switched when devices are idle" using `default.clock.allowed-rates` (up to 32 rates, off by default), the graph's processing format is always float 32, and a stream-side resampler is used when rates differ; `node.rate` is "only a suggestion, applied when devices are idle and the rate is in the allowed list"; `node.force-rate` / runtime `clock.force-rate` (https://docs.pipewire.org/page_man_pipewire_1.html) force a rate, and "running streams will automatically resample to match".
- This machine already has `clock.allowed-rates = [ 44100, 48000, 88200, 96000, 192000, 384000 ]` (read with `pw-metadata -n settings`, read-only). So rate-following is configured here, but whether the pulse-module stream makes the graph switch is UNVERIFIED (requires playing audio through the real sink; not done).
- Mixed through the float graph, a single stream at unity with exact conversions can be sample-exact in principle, but this cannot be asserted without a loopback test (5.3). Treat PipeWire shared mode as "not guaranteed bit-perfect" and say so in the UI.
- VLC's pulse module (VERIFIED-SRC, `pulse.c`): it requests the stream rate with `PA_STREAM_FIX_RATE`, which in PulseAudio means "use the sample rate of the sink, possibly ignoring the rate in the spec" (https://raw.githubusercontent.com/pulseaudio/pulseaudio/master/src/pulse/def.h); VLC then reads the granted rate (`fmt->i_rate = spec->rate`) and **resamples itself** with `--audio-resampler`. So with `--aout=pulse` it is VLC, not the server, that converts to the sink rate (the first draft said "the server may resample"). The rate that matters is therefore the sink's current rate, which is the graph rate. There is no exclusive mode and no way to avoid this with the pulse module alone.
- Better: `--aout=alsa` with the card released by the server (WirePlumber device profile "off" for that card, or a dedicated DAC the server ignores) so `hw:` is free. Any automatic change of the user's audio configuration = NEEDS USER APPROVAL; the engine shows instructions instead.
- JACK: fixed graph rate; not recommended.

### 3.3 VLC options summary
| Option | Use | Status |
|---|---|---|
| `--aout=alsa` + `--alsa-audio-device=hw:...` | direct device | VERIFIED-SRC |
| `--audio-resampler=soxr` (fallback `ugly`) | needed; default may be libsamplerate or speex (2.3). `ugly` is exact at 1:1 but is nearest-neighbour when it must convert, so prefer soxr if the plugin exists. Windows soxr plugin presence: UNVERIFIED | VERIFIED-RUN |
| `--no-audio-time-stretch` | removes the scaletempo stage and the int-to-float-to-int conversions | VERIFIED-RUN/SRC |
| `--ignore-config` | stops vlcrc from injecting gain/resampler/replay-gain | VERIFIED-SRC |
| `--audio-replay-gain-mode=none`, no `--gain`, `--alsa-gain` default 1.0 | keep unity | VERIFIED-SRC (defaults) |
| `--spdif`/`--no-spdif` | irrelevant for PCM; leave off | VERIFIED-SRC (default false) |
| software volume | not removable by an option in 3.0; unity is bypassed exactly (2.4) | VERIFIED-SRC |

Go change (NEEDS USER APPROVAL): `libvlc_new(0, nil)` becomes `libvlc_new(n, args)` only when the bit-perfect switch is on (a new constructor; existing `New` keeps `0,nil`). VLC instance args are fixed at creation, so toggling re-creates the instance between tracks. `SetVolume` is a no-op (locked at 100) while bit-perfect is on. Rust `vlc-sys` needs `libvlc_new` with argv, and the `vlc` crate a `Config { aout, device, resampler }`. `libvlc_audio_output_device_enum/set` (`lib/audio.c`) list devices; for ALSA they list the `snd_device_name_hint` names (`EnumDevices` in `alsa.c`).

### 3.4 Own sink fed by VLC amem: **dead end for hi-res (corrected)**
The first draft proposed amem with S32N for 24-bit. In libvlc 3.0 this is impossible: `modules/audio_output/amem.c` `Start()` rejects anything but `"S16N"` (`strcmp(format, "S16N") /* TODO: amem-format */`) and forces `fmt->i_format = VLC_CODEC_S16N` (VERIFIED-SRC). So amem always delivers 16-bit, and 24-bit tracks would be truncated by VLC's converter. This also explains the NaN seen earlier with amem FL32 (the format is not supported, it was not a harness bug). amem is therefore usable only for 16-bit tracks, and the same limit kills "amem into WASAPI exclusive" for hi-res on Windows. An own sink needs its own decoder: that is Option R (section 7).

## 4. Windows (libvlc 3.0.x)

### 4.1 What libvlc 3.0 can do (VERIFIED-SRC, branch 3.0.x)
- Audio output modules present in `modules/audio_output/`: `mmdevice` (capability score 150), `directsound` (100), `waveout` (50), `winstore`, `adummy`, `file` (afile), `amem`, plus `wasapi.c` which is an "aout stream" back-end of mmdevice. There is no ASIO or Kernel Streaming module in 3.0.x.
- `mmdevice` + `wasapi` open **PCM only in shared mode**: `wasapi.c` sets `shared_mode = AUDCLNT_SHAREMODE_SHARED` for linear (PCM) formats and `AUDCLNT_SHAREMODE_EXCLUSIVE` only for S/PDIF and HDMI passthrough formats (`b_spdif`/`b_hdmi` branches). So the first draft's belief "libvlc 3.0 cannot do WASAPI exclusive for PCM" is **confirmed**, with the nuance that exclusive mode is used for compressed bitstream passthrough (AC3/DTS/E-AC3/TrueHD per `--mmdevice-passthrough`: 0 disabled, 1 "Enabled (AC3/DTS only)", 2 "Enabled"; description "HDMI/SPDIF audio passthrough", `mmdevice.c`). It cannot carry decoded ALAC PCM; do not try to wrap PCM in IEC 61937.
- In shared mode `Initialize` is called with flags 0, so no `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`/SRC flag: the stream rate must equal the engine mix format's. If not, `IsFormatSupported` returns the closest format (S_FALSE) and `wasapi.c` adopts it (`vlc_FromWave(pwf_closest, &fmt)`), after which **VLC's own resampler converts**, not Windows. Docs: in shared mode the audio engine only converts between integer PCM and its internal float, and the stream must "typically" have the same rate and channel count as the device's shared-mode format (https://learn.microsoft.com/en-us/windows/win32/coreaudio/device-formats , https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-isformatsupported : "The audio engine represents sample values internally as floating-point numbers"). So with the user's Windows "Default Format" set to the track's rate and bit depth, shared mode is rate-exact, but still passes the Windows float mixer, session volume and any APO: exactness is plausible, not guaranteed (UNVERIFIED without a digital loopback).
- DirectSound and WaveOut remain available in 3.0 (VERIFIED-SRC) and sit on legacy layers; not bit-perfect candidates.
- libvlc 4: not stable; out of scope (UNVERIFIED claims removed).

### 4.2 Real solution: in-engine WASAPI exclusive sink (NEEDS USER APPROVAL)
Because of 3.4, the PCM must come from an in-engine ALAC decoder (Option R, section 7), not from libvlc. WASAPI facts (VERIFIED-DOC):
- Exclusive mode seizes the endpoint (system sounds are silenced); users may disable it per device ("Allow applications to take exclusive control"); default is enabled with preemption of shared streams. Provide a user-visible fallback to shared mode and release the device when not playing (https://learn.microsoft.com/en-us/windows/win32/coreaudio/exclusive-mode-streams; failures `AUDCLNT_E_DEVICE_IN_USE`, `AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED` listed at https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-initialize).
- Exclusive mode: the app must use a format the hardware explicitly supports; `IsFormatSupported` returns S_OK or `AUDCLNT_E_UNSUPPORTED_FORMAT` and gives no closest match; for 1- and 2-channel PCM call it once with `WAVEFORMATEX` and once with `WAVEFORMATEXTENSIBLE` because some drivers answer differently (https://learn.microsoft.com/en-us/windows/win32/coreaudio/device-formats).
- Event-driven exclusive requires `hnsPeriodicity == hnsBufferDuration`, and `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` forces a second `Initialize` with the aligned size; exclusive push buffers are limited to 2 s (initialize docs above).
- Volume: `ISimpleAudioVolume` and session volume have no effect on exclusive streams; use `IAudioEndpointVolume` (hardware/endpoint) or lock at 100% (https://learn.microsoft.com/en-us/windows/win32/coreaudio/exclusive-mode-streams).
- Sample layout: 24-bit in a 32-bit container = `wBitsPerSample=32`, `wValidBitsPerSample=24`, MSB-aligned (see section 1), which equals `i32` from the Rust decoders.
- Shared-mode alternative with `IAudioClient3` low-period streams is documented as a lower-risk option unless "bit-exact output or custom sample rates" are required (same exclusive-mode page), which is exactly our requirement, so exclusive stays.

### 4.3 Cheaper steps (not bit-perfect, no new sink)
- Shared mode with the user's device default format matching the track, plus `--audio-resampler=soxr` so VLC never degrades samples; documented as "high-quality, not bit-perfect".
- `--mmdevice-audio-device` selects the endpoint by id; `--mmdevice-volume` (float 0 to 1.25) exists.

### 4.4 Rust crate maturity (crates.io and GitHub APIs, 2026-12-05)
| Crate | Latest | Last release | Notes |
|---|---|---|---|
| `wasapi` (HEnquist/wasapi-rs) | 0.28.0 | 2026-11-28 | 635k downloads, 96 stars, last push 2026-12-03, README: shared and exclusive modes, event-driven and polled buffering, probing of exclusive-mode rates/formats; has `is_supported_exclusive_with_quirks` and `calculate_aligned_period_near` (source) |
| `windows` (microsoft/windows-rs) | 0.101.0 | 2026-11-30 | official bindings, 130M recent downloads |
| `cpal` | 0.18.2 | 2026-08-16 | **shared mode only on WASAPI** (every `Initialize` uses `AUDCLNT_SHAREMODE_SHARED`); exclusive mode is open issue #106 (2016) and open PR #1368 "opt-in exclusive output support" (2026-09, not merged) |
| `alsa` (diwic/alsa-rs) | 0.12.1 | 2026-07-31 | thin libasound bindings, 164 stars |

Verdict: a WASAPI exclusive sink with the `wasapi` crate is realistic; cpal cannot do it today (4.4 table; see also 7.2).

### 4.5 Effort
- WASAPI exclusive sink only (decoded PCM in, device out): enumeration, format negotiation incl. the two-struct quirk, aligned event-driven loop, MMCSS priority, endpoint volume, unplug/`DEVICE_INVALIDATED` handling, shared fallback: about 1.5 to 2.5 weeks of focused work with the `wasapi` crate. This replaces the first draft's blanket "2 to 4 weeks", which bundled an amem route that does not work. The in-engine decoder and player core are separate (section 7).
- `libvlc 3.0 --mmdevice-*` plus passthrough cannot shortcut this (4.1).

### 4.6 Testing on the Windows VM
Memory notes (`reference_windows_vm.md`, `project_windows_port_scope.md`) describe a winpodx/podman Windows 11 VM over SSH and RDP (a desktop session exists only while someone is signed in over RDP) and never mention an audio device. UNVERIFIED whether it exposes any audio endpoint (RDP audio redirection can create a virtual one). It can test: building, device enumeration, `IsFormatSupported` negotiation against whatever endpoint exists, the offline decode-equality harness. It cannot prove exclusive-mode bit-exactness on a DAC, driver rate switching, or digital loopback. Those need the user's physical machine and DAC. Signed-in lossless playback also needs the user (never enter credentials).

## 5. Verification methods (prove it without trusting the output chain)

### 5.1 Decode equality (offline, no device) - VERIFIED-RUN
```sh
ffmpeg -f lavfi -i "anoisesrc=d=5:r=44100:c=white:a=0.5" -ac 2 -c:a alac -sample_fmt s16p t16.m4a
ffmpeg -i t16.m4a -f s16le ref16.raw                       # reference (use -f s32le for 24-bit)
# libvlc harness (cvlc not installed); with cvlc it would be:
# cvlc --ignore-config --aout=afile --audiofile-file=out.raw --audiofile-format=s16 --no-audiofile-wav --audio-resampler=soxr --no-audio-time-stretch t16.m4a vlc://quit
cmp ref16.raw out.raw
```
Proves: VLC decode plus the chain up to the sink is lossless for that format and resampler setting; it caught the default-resampler corruption. Does not prove: real device module, software volume, hardware conversion. Real engine files: run on a **copy** of an `{assetId}-alac.m4a` made by the user (the audit did not read `~/.cache/adam`).

### 5.2 Known-pattern test file
A full-scale ramp/square 16-bit file and a 24-bit LFSR file with full-scale extremes (generated during the audit, see Option R results) show any gain, dither or clipping as a mismatch at specific codes.

### 5.3 Real-device loopback (needed for volume unity and device path)
- Linux: ALSA `snd-aloop`: play to `hw:Loopback,0,0`, record `hw:Loopback,1,0` with `arecord -f S32_LE -r 96000 -c 2`, align by cross-correlation, compare. `modprobe snd-aloop` needs root = user approval (not run). Proves the VLC alsa path (format, volume, resampler) up to the ALSA boundary; not the DAC or USB link.
- PipeWire: `pw-record --target <sink monitor>` shows what the graph mixed only.
- Windows: WASAPI loopback capture is shared mode only. Exclusive streams need a digital loopback (S/PDIF or USB DAC with digital out) = user hardware.

### 5.4 Unity-gain proof
Source analysis (2.4) predicts exact bypass at 100. Confirm once with 5.3 and a full-scale ramp at slider 100; any mismatch means the stage is not unity and Option R (7) becomes necessary for that platform.

## 6. Rollout design (VLC-based path)

- Setting: Settings -> Audio -> "Bit-perfect output", default OFF, accent `#fc3c44` (CLAUDE.md). Sub-controls: Output device (list from engine), Linux mode (Auto / ALSA direct), Windows mode (Shared / Exclusive when available). Added in `electron/src/engine-playback.js` / `electron/src/engine/*.js`, then `cd electron && npm run build:engine`.
- Volume: when ON the slider is locked at 100%, with text "Volume is controlled by your DAC/system". Engine applies no software gain. Mute allowed.
- Device selection: enumerate via `libvlc_audio_output_device_enum` (Linux) or WASAPI endpoints (Windows); persist a stable id.
- Rate switching automatic per track; gap on rate change; seek via `libvlc_media_player_set_time` keeps the aout.
- Fallback: any open failure or probe mismatch falls back to the current default chain with a visible reason. Never silently.
- Never enabled when Atmos binaural, AutoEQ or crossfade is active.

### 6.1 Status contract (corrected)
`/api/v1/status` and `/api/v1/capabilities` (and the SSE `engine.snapshot` payload, `version: 1`, which embeds a `capabilities` object) are consumed by the Electron app and the Rust port is meant to be a byte-compatible drop-in checked against Go-recorded fixtures. The Go engine emits no `audioOutput` key, so adding it to those payloads changes the contract. Compatible way:

1. Add a **new additive route**, `GET /api/v1/audio/output` (and `POST` to change settings), leaving `/status`, `/capabilities` and the snapshot byte-identical. The OpenAPI schema (`verification/api-schema.json`) and route-coverage tests then get one new route, not changed shapes.
2. If the user wants it inside `/capabilities` for convenience, include the `audioOutput` object **only when the opt-in is on** and omit the key entirely when off, so default output stays byte-identical to Go; update fixtures in the same change. The Go engine must gain the same field or the Rust-vs-Go fixtures diverge in the on state.
3. Shape: `{ bitPerfect, requested, reason, module, device, rate, bits, channels, resampled, softwareGain }`. Rate/bits come from `/proc/asound/.../hw_params` (Linux), the negotiated WASAPI format (Windows), or the VLC aout format log as fallback.

## 7. Option R: replace libvlc with an in-engine Rust decoder and output sink (opt-in backend)

Context: the user pasted an AI-written answer claiming Symphonia (isomp4 + alac) plus CPAL could replace VLC for bit-perfect ALAC. The paste itself was not available to the audit, so each claim is checked against what such answers typically say and against the real crates. Everything below about versions and APIs is from crates.io, docs.rs sources and GitHub on 2026-12-05.

### 7.1 Versions and APIs that are real today
- Symphonia: stable 0.5.5 (2025-10-11) and **0.6.1 (2026-08-13)**; 0.6.0 was released 2026-05-15 after alphas. The 0.6 API is a breaking redesign (migration guide `docs/guides/migration/0p6.md` on the `main` branch: https://github.com/pdeljanov/Symphonia/blob/main/docs/guides/migration/0p6.md). Notably the GitHub default branch `main` is 0.6, while `master` still holds the 0.5 code, so examples copied from `master` are 0.5.
  - 0.5: `get_probe().format(&hint, mss, &fmt_opts, &meta_opts)`, `get_codecs().make(&track.codec_params, &opts)`, `AudioBufferRef`, `SampleBuffer::<f32>::copy_interleaved_ref`, `next_packet()` returns `Err` at EOF.
  - 0.6: `get_probe().probe(&hint, mss, fmt_opts, meta_opts)` (options by value), `format.default_track(TrackType::Audio)`, `get_codecs().make_audio_decoder(params.audio().unwrap(), &AudioDecoderOptions::default())`, `GenericAudioBufferRef` with `samples_interleaved()` / `copy_to_slice_interleaved()` (the `SampleBuffer`/`RawSampleBuffer` types are removed), `next_packet()` returns `Ok(None)` at EOF, `Packet` fields are public (`pts`, `dts`, `dur`, `data`), `PacketRef` allows zero-copy decode of packets from a non-Symphonia demuxer. MSRV 1.85 (edition 2024). Code that mixes `SampleBuffer` with `AudioDecoderOptions`, or `.format(&hint,...)` with `make_audio_decoder`, does not compile against any release.
  - The audit compiled and ran a throwaway 0.6.1 program (7.5); a 0.5-style snippet would not compile against it.
- cpal: 0.17.3 (2026-02-18), 0.18.0/0.18.1 (June 2026), **0.18.2 (2026-08-16)**. 0.18 renames `StreamTrait::play` to `start`, merges `InputCallbackInfo`/`OutputCallbackInfo` into `CallbackInfo`, makes `DeviceTrait`/`StreamTrait` `Send + Sync`, adds loopback/duplex/`stop()`-drain APIs, removes `ErrorKind::Xrun`, migrates to Rust 2024 (cpal `CHANGELOG.md`, https://github.com/RustAudio/cpal/blob/master/CHANGELOG.md). Code using the 0.15 `build_output_stream(&config, data_cb, err_cb, None)` shape or `play()` is not current.
- rodio: 0.23.0 (2026-10-11). Symphonia features are named `symphonia-alac`, `symphonia-isomp4`, `symphonia-all`, etc. (`Cargo.toml` features in the rodio repo); the defaults enable `flac, mp3, mp4, vorbis, wav` and `cpal`'s `pulseaudio`, **not** ALAC. rodio's output is a float mixer over cpal and cannot be bit-perfect, so it is not a candidate.
- `alac` crate: 0.5.0 from **2018-02-18**, unmaintained (repo `ebarnard/alac.rs`, last push 2019-03-14, 10 stars). Edition 2015 source (it still compiled with the current toolchain as a dependency here).

### 7.2 cpal versus the `wasapi` and `alsa` crates (claim 2)
- WASAPI exclusive: **cpal does not support it** (every `Initialize` is `AUDCLNT_SHAREMODE_SHARED` in `src/host/wasapi/{device,stream}.rs`; issue #106 "Support Exclusive Mode" open since 2016; PR #1368 open). The `wasapi` crate does (README: "Shared and exclusive modes", "Event-driven and polled buffering", "Probing of the sample rates, channel counts and formats a device supports in exclusive mode"; maintained by Henrik Enquist, CamillaDSP author; release 0.28.0 on 2026-11-28). Formats: the crate takes a `WaveFormat` (`WAVEFORMATEXTENSIBLE`) so 16/24/32 containers with valid-bits are expressible; I read the API surface, I did not build a sink.
- ALSA `hw:` and integer formats: cpal's ALSA host does list `hw:`/`plughw:` devices (`enumerate.rs`) and maps `I16`->S16LE, `I24`->**S24LE**, `I32`->S32LE (`device.rs`, `hw_params.rs`); `S24_3LE` is commented out (unsupported). Its `I24` therefore means 24 bits in the low three bytes of a 32-bit word, which is *not* the MSB-aligned layout of the decoders (a `>> 8` is needed), and DACs offering only S24_3LE are out of reach. It calls `set_rate(..., Nearest)`, so it can silently choose another rate unless the code checks the granted config. cpal wraps the ALSA callback loop and format negotiation for you but hides what you need to control; for bit-perfect use the `alsa` crate (0.12.1, 2026-07-31) directly.
- Maturity: cpal is the best-known cross-platform crate (32M downloads, 4k stars, active) but is a general-purpose shared-mode abstraction; wasapi-rs and alsa-rs are small, actively released, single-maintainer crates (96 and 164 stars).

### 7.3 24-bit ALAC in 32-bit containers (claim 3) - from source and measured
- **Symphonia** (0.5.x and 0.6.x, `symphonia-codec-alac/src/lib.rs`): decodes into `AudioBuffer<i32>` and then shifts every sample left by `32 - bit_depth` ("if the bit-depth is less-than 32, shift the final samples up"). So 16-bit becomes `<<16`, 24-bit becomes `<<8`: **MSB-aligned**, same as ffmpeg `s32le`, ALSA `S32_LE` and WASAPI `wValidBitsPerSample=24` in 32.
- **`alac` crate 0.5.0** (`src/dec.rs`): `Sample` trait documented as "Constructs Self from a right-aligned sample"; `i16` returns the value unshifted (and asserts bit depth <= 16), `i32` returns `sample << (32 - bits)`: MSB-aligned as well. `decode_packet` is a bare packet decoder, so it needs our own packet extraction. Its `Mp4PacketReader` needs an `stco` chunk table and therefore cannot read fragmented MP4.
- Measured (7.5): both decoders are sample-identical to ffmpeg for 16-bit (after `>> 16` for Symphonia's i32) and 24-bit (direct), and ffmpeg's decode of the 24-bit test file equals the source WAV samples `<< 8`.
- Pitfall: Symphonia 0.6.1 reported `bits_per_sample = None` and `sample_format = None` for the ALAC track (verified by a debug print); the bit depth must be read from the 24-byte ALAC cookie (`extra_data`, byte 5 of the specific config) or from the decoder's own config. Assuming 16 or 24 is how wrong-sounding output happens: a missed `>> 16` on 16-bit data is a +96 dB gain, a missed `<< 8` on 24-bit data into an S32 sink is -48 dB.
- ALSA `S24_LE` (low three bytes) and `S24_3LE` need explicit repacking; avoid them when `S32_LE` is offered.

### 7.4 Our fMP4 and Symphonia's isomp4 (claim 4)
- Our files: Apple fMP4 with identical TFDTs that `cbcs.go` patches monotonically, 11 truns per moof (CLAUDE.md).
- Symphonia's isomp4 reader **does not parse `tfdt` at all** (no reference in the crate source); it derives each fragment's start from the cumulative sample duration of the previous segments (`MoofSegment::new` in `symphonia-format-isomp4/src/stream.rs`, summing `trun.total_duration` over all truns of the traf). Consequences: it is immune to the identical-TFDT problem (and it would also ignore a real timestamp gap), and it sums all truns, which is the same rule our patcher needs. It `expect`s an `mvex` atom in the moov for fragmented files (panics otherwise), and the repo has open issues on fragmented MP4 robustness (#559 trun first-sample flags panic, #583 subtract overflow, #586 unbounded memory on endless streams, #601 zero duration; all open on 2026-12-05). The engine would parse untrusted-ish network-derived bytes inside a decrypting pipeline, so a panic is a stop-the-music bug unless wrapped (`catch_unwind`) and fuzzed.
- Measured (7.5): on fragmented ALAC files from ffmpeg, including a copy with every `tfdt` zeroed (all fragments the same TFDT), Symphonia demuxes the full file, decodes sample-identical to ffmpeg's decode of the correctly timestamped version and the final packet pts is the same. Meanwhile **ffmpeg itself** decoded only 1.02 s of the same-TFDT copy (180224 of 882000 bytes), which is why the reference must come from the monotonic file.
- Seeking: `format.seek(SeekMode::Accurate, SeekTo::Timestamp{..})` works on those files and lands on the packet boundary at or before the target (requested 100000 landed at 98304, 200000 at 196608, 150000 at 147456); the caller must decode and discard the frames up to the exact sample, and must call the decoder's `reset()`. Output after the seek was byte-identical to the reference from that offset, also for the same-TFDT copy. A seek into the not-yet-downloaded part of a growing cache file needs a blocking `MediaSource` like the existing `StreamingReader`.
- Recommendation: **prefer feeding raw ALAC packets from our own mp4 parsing** (`engine-rs/crates/mp4` already parses `moof/traf/trun`, 6.4k lines, Go-compat tested) into a bare decoder (Symphonia's ALAC codec through `PacketRef`, or a vendored/forked `alac`), because (a) the engine already owns demux, seek tables and the growing-file case; (b) it avoids Symphonia's fragmented-mp4 panics; (c) timing then follows our rules (sum of all truns), not a third parser. Using Symphonia's whole stack is the quick path for a first prototype (about 1 day versus about 3 to 5 days) and passes the tests here. Decoder choice: Symphonia's ALAC codec (actively maintained, 0.6.1, "Great" support grade in its README, MPL-2.0) over the `alac` crate (2018, unmaintained) unless license or MSRV forbid it. Both were bit-exact on the synthetic files; neither has been fuzzed against Apple's real encoder output in this audit.

### 7.5 Bit-exactness proof (claim 5): run and result
Throwaway cargo project under the session scratchpad (own `CARGO_HOME`, nothing in the repo, `engine-rs/Cargo.lock` untouched): `symphonia =0.6.1` (features `isomp4`, `alac`) and `alac =0.5.0` (no default features). Test files made with ffmpeg: 16-bit/44.1 kHz stereo white noise, 24-bit/96 kHz stereo pink noise, a 16-bit ramp-plus-full-scale-square pattern, a 24-bit LFSR pattern with full-scale extremes; each encoded to fragmented ALAC (`frag_custom+empty_moov+default_base_moof`, 0.7 to 1 s fragments), plus copies with every `tfdt` zeroed. Reference: `ffmpeg -f s16le` (16-bit) or `-f s32le` (24-bit) of the monotonic file. Output of the Rust decoders compared byte-for-byte (`cmp`-equivalent, length and content).

| File | Symphonia 0.6.1 | `alac` 0.5.0 on Symphonia-demuxed packets |
|---|---|---|
| 16-bit/44.1k noise (54 packets) | BIT-EXACT (882000 B) | BIT-EXACT |
| 24-bit/96k noise (118 packets) | BIT-EXACT (3840000 B) | BIT-EXACT |
| same, all tfdt = 0 | BIT-EXACT | BIT-EXACT |
| 16-bit pattern | BIT-EXACT (529200 B) | BIT-EXACT |
| 24-bit pattern (extremes) | BIT-EXACT (2304000 B) | BIT-EXACT |

Also: ffmpeg's 24-bit decode equals the source WAV samples `<< 8`, so the chain source -> ALAC -> Rust equals the source. Seek test as in 7.4.

Limits of this proof, stated honestly: synthetic stereo signals only; ffmpeg's ALAC encoder, not Apple's; no real cache file (not read, by rule); no mono/multichannel/escape-frame/`shift` (extra low bytes) coverage beyond what ffmpeg's encoder emits; 5 s files. Before trusting it on Apple's files the same harness must be run by the user on a copy of a real `{assetId}-alac.m4a` (16- and 24-bit, ideally with `ffmpeg` on the patched-monotonic file as reference), plus fuzzing of the demux/decode path (`cargo fuzz`, as engine-rs already does for other parsers). Gapless/trim: Symphonia 0.6 applies gapless trimming by default (`AudioDecoderOptions::gapless`), which would drop frames compared with ffmpeg if Apple's files carry edit-list or priming data; set it off and decide delay handling explicitly. Whether Apple's files carry any: UNVERIFIED (not inspected).

### 7.6 What an engine-side player must replace from VLC (claim 6)
Current surface: `engine/core/vlc/player.go` (312 lines: `Load`, `LoadSource`, `SetTime`, `Time`, `SourceEnded`, `Pause`, `Resume`, `SetVolume`, `Volume`, `Stop`, `Close`), `callbacks.go` (read/seek callbacks over a `Source` with `Abort`), routes `POST /api/v1/vlc/load|pause|resume|stop|seek|volume` and `GET /api/v1/vlc/time` (`handlers_vlc.go`, `vlcgate.go` session gating, `vlc_load_order.go` arrival-order loading), the loopback `/audio` fallback, and Atmos binaural fed as a streaming WAV.

| Item | Work | Notes |
|---|---|---|
| Source and demux | read the committed cache file or the in-progress `StreamingReader`; parse fMP4 (own crate) | reuse `Source`/`Abort` semantics; seek past the download point blocks until bytes arrive |
| Decode | ALAC to i16/i32 MSB-aligned | 7.3 to 7.5 |
| Gapless handoff | pre-open next track's decoder, same-format continue in the same device stream; format change = close and reopen device (gap) | VLC 3 gives a gap on any aout restart; matching that is acceptable, true gapless across rates is impossible in WASAPI exclusive |
| Seek (`SetTime`) | seek to packet at or before target, decode-and-discard, flush the device buffer, keep stream open | must keep the "safe immediately after Load" behaviour and gating by session |
| Pause/resume | device-level pause (ALSA `snd_pcm_pause` where supported else drop/prepare and refill; WASAPI `Stop`/`Start`) | VLC logs "device cannot be paused" on some ALSA devices and emulates (`PauseDummy`) |
| Position/length (`/vlc/time`) | frame counter minus the device buffer delay (`snd_pcm_delay`, `GetStreamLatency`/padding) | states `playing/paused/stopped/ended/error` must match |
| `SourceEnded` | decoder EOS plus drain | needed by the engine's end-of-track logic |
| Volume policy | locked at 100% in this backend; mute = silence write; optional digital gain would break the label | `/vlc/volume` keeps its shape but becomes a no-op or clamps |
| Device hot-unplug | ALSA `-ENODEV`/xrun recovery; WASAPI `AUDCLNT_E_DEVICE_INVALIDATED` (VLC itself falls back to the default device on invalidation, `mmdevice.c`) | choose: stop with error status, or fall back to the VLC backend |
| Per-track sample-rate/format switching | reopen device with exact format; probe first (`hw_params_test_*`, `IsFormatSupported`) | status must show the real result |
| Atmos/binaural | VLC currently receives streaming WAV from Cavern (float32 PCM) and FFmpeg AAC paths use MSE | simplest: leave these on VLC (not bit-perfect anyway); Option R handles only plain ALAC |
| EQ/AutoEQ | per CLAUDE.md, EQ applies to FFmpeg paths only, not VLC, so nothing regresses; any future EQ would live in `engine-rs/crates/dsp` and disables the bit-perfect label | no work now |
| Route parity | the six `/vlc/*` routes and their JSON stay identical; the new backend sits behind the same handlers | byte-compat tests against the Go recordings |

Unavoidable for Windows exclusive whichever way it is built (because libvlc 3.0 cannot do it and amem is S16-only): in-engine decode, the WASAPI sink (enumeration, two-struct format probing, aligned event-driven loop, MMCSS priority, endpoint volume, invalidation recovery, exclusive-denied fallback), position/delay accounting, per-track reopen, and the status reporting. The player core (state machine, seek, pause, position, gating) is the same work on Linux and Windows and would be written once.

Effort and risk (engineer-weeks, one engineer, excluding review and user-hardware time): demux/decode adapter and harness 1; player core with route parity 2 to 3; Linux ALSA sink (`alsa` crate) 1.5 to 2; Windows WASAPI exclusive sink (`wasapi` crate) 1.5 to 2.5; fuzzing, soak and hardware validation 1.5. About 7.5 to 10 weeks for both OSes, about 4.5 to 6 for Windows only (decoder + core + WASAPI). Risk: high. It adds a second playback engine to a path that "is working"; seek/gating/streaming-reader races are exactly where the VLC callback source already needed fixes (`sync_stutter_test.go`, `player_closed_test.go`); and Apple-file edge cases are unproven (7.5).

### 7.7 Constraints and recommendation (claim 7)
- Option R must be an **opt-in backend behind the same `/api/v1/vlc/*` routes, default off**, selected only when the bit-perfect setting is on, never changing the existing VLC/ALAC behaviour. **NEEDS USER APPROVAL.** It must start after the Rust engine reaches route parity, because it is a Rust-only component (the Go engine keeps the VLC path), and it must not delay parity work.
- Do **not** replace libvlc wholesale (VLC remains for default playback, Atmos paths and as the fallback).

Updated recommendation:
- **Linux**: ship the VLC `--aout=alsa` direct mode first (Phases 1 to 3, about 2 weeks including loopback proof). It needs no new decoder, keeps integer S16/S32 end to end and has a bypassed volume stage. Known gaps: DACs that only offer S24_3LE, silent nearest-rate resampling (probe and report), PipeWire holding the card. Option R on Linux only if loopback shows VLC's stages are not transparent on real hardware or users hit the S24_3LE gap.
- **Windows**: there is no VLC-based way to bit-perfect. Offer the documented "match the device default format + soxr" shared-mode tip as the interim, and make **Option R (Windows exclusive sink with the `wasapi` crate) the Windows route**, sequenced after Rust-engine parity. Do not use cpal for this. Do not use amem for hi-res.

## 8. Phased plan (revised)

| Phase | Work | Effort | Needs user HW/account | Flags |
|---|---|---|---|---|
| 0 | Re-verified documentation (done in this audit); add the afile equality harness as a Go/Rust test (synthetic ALAC; default resampler vs soxr) and the Rust decode-equality harness (7.5) | 1 to 2 days | no | test only |
| 1 | `vlc.NewWithArgs` + config (aout, device, resampler, `--ignore-config`) in Go and Rust `vlc` crate; device enumeration; read-only status route `GET /api/v1/audio/output` (6.1) | 3 to 5 days | no | touches VLC init: **NEEDS USER APPROVAL** |
| 2 | Linux ALSA direct, toggle, lock volume, probe + fallback + `/proc/asound` reporting | 4 to 6 days | yes: a real DAC with `hw:` free of the sound server | **NEEDS USER APPROVAL** |
| 3 | Loopback proof (snd-aloop) incl. unity gain; decision on Option R for Linux | 3 to 5 days | snd-aloop (root), real DAC | **NEEDS USER APPROVAL** |
| 4a | Windows interim: shared mode + soxr + format guidance | 2 to 3 days | Windows PC | **NEEDS USER APPROVAL** |
| 4b | Option R, Windows: ALAC adapter, player core behind `/vlc/*`, WASAPI exclusive sink (7.6) | 4.5 to 6 weeks, after Rust-engine parity | Windows PC with DAC; VM for build/enumeration only | **NEEDS USER APPROVAL**, opt-in, default off |
| 4c | Option R, Linux ALSA sink (only if Phase 3 says so) | 1.5 to 2 weeks on top of 4b core | real DAC | **NEEDS USER APPROVAL** |
| 5 | Settings UI, docs, release notes | 2 to 3 days | no | UI only |

Test gates that can run on this machine: `go vet ./... && go test ./...` (and `-tags adamplay_backend` vet), arg-builder unit tests, harness equality tests (skip when libvlc plugins are missing), `TestArch` unchanged, Rust `cargo test` for the vlc crates, the decode-equality harness (synthetic files), fuzzing. Default-OFF must produce an identical `libvlc_new(0, nil)` call (assert in a test). Gates that need the user's hardware: real-alsa loopback (snd-aloop needs root), DAC rate switching, any WASAPI exclusive test, digital loopback, signed-in lossless playback.

Risks: software volume not proven unity on real alsa (predicted fine by source, 2.4); PipeWire owning the card; hot-plug; libvlc args fixed at creation (rebuild instance on toggle); gaps across rates; exclusive mode on Windows blocks all other apps; Option R adds a second engine (7.6).

## 9. Open questions for the user

1. Approve touching the VLC init path (opt-in, default off, `libvlc_new(0,nil)` preserved when off, plus `--ignore-config` only in bit-perfect mode)?
2. What DAC and OS will you test on (USB DAC, onboard, HDMI)? Does the DAC offer S32_LE or only S24_3LE (`cat /proc/asound/cardN/stream0`)? PipeWire or a dedicated ALSA setup?
3. Accept "volume locked at 100% while bit-perfect" (hardware or endpoint volume only), or digital volume that drops the bit-perfect label?
4. Approve the new additive route `GET /api/v1/audio/output` rather than extending `/status` and `/capabilities` (6.1)? If you want it in `/capabilities`, accept that key only appears when the option is on, in both the Go and Rust engines.
5. May the engine ever change PipeWire/WirePlumber config for you, or only show instructions?
6. Windows: do you want exclusive mode (blocks other apps' sound), can you test on a physical machine, and do you approve Option R (in-engine decoder + WASAPI sink) sequenced after Rust-engine parity?
7. Is a short gap on sample-rate change acceptable?
8. Can you provide a copy of one real 16-bit and one real 24-bit cached `-alac.m4a` (copied out of `~/.cache/adam` by you) so the decode-equality harness and fuzz seeds can use Apple's real encoder output?
9. Does the Windows VM expose any audio endpoint (RDP audio redirection)? Unknown from the notes.

## 10. Audit log (2026-12-05)

Search connectors: the Exa web search/fetch connector (`web_search_exa`, `web_fetch_exa`) worked (Microsoft Learn, docs.pipewire.org, kernel docs, GitLab issues). Direct `curl` to raw.githubusercontent.com, code.videolan.org, crates.io and the GitHub API also worked and was used for VLC 3.0.x, cpal, Symphonia, wasapi-rs and rodio source. Experiments ran in the session scratchpad only, with a temp HOME and a separate `CARGO_HOME`; `~/.config/adam`, `~/.cache/adam`, `drm/files` and the repo were not touched; PipeWire settings were read, not modified.

### 10.1 Claims changed
- 3.4 "amem S16N/S32N for 24-bit": wrong. libvlc 3.0 amem accepts only S16N (`amem.c`). Route removed for hi-res; the earlier "FL32 NaN" was an unsupported format, not a harness bug.
- 2.3 "likely drift-compensation resampler / speex filter delay": replaced. Default resampler on this build is libsamplerate (`samplerate` module); it is a real filter at 1:1 (lag 0, first sample already different); scaletempo is not involved (tested with `--no-audio-time-stretch`); the 40-sample shortage is a symptom of that stage, not an afile flush artifact (soxr/ugly give full length through the same sink). Speex also fails (full length, wrong values), which the first draft listed only for 24-bit.
- 2.4 "volume unity not proven, 99 and 50 changed nothing": the cause is that afile and amem have no volume stage; with alsa the stage is `gain = vol^3`, exactly 1.0 at 100 and the float/integer mixers skip at exactly 1.0 (source). Added `--ignore-config`, because libvlc reads vlcrc and the Go wrapper does not pass it.
- 3.1 "VLC alsa negotiates... UNVERIFIED": now specified (format order, no S24 formats, `set_rate_near`, `NO_AUTO_RESAMPLE`, hw rate resample off).
- 3.2 "pulse module is shared mode and the server may resample": corrected, VLC resamples itself because it uses `PA_STREAM_FIX_RATE` and adopts the sink rate; volume is a server-side sink-input volume there.
- 4 "mmdevice opens shared mode, passthrough is for compressed bitstreams": confirmed, refined (exclusive only for S/PDIF/HDMI passthrough, flags 0 so no OS rate conversion, VLC resamples on S_FALSE). "libvlc 4 reworked aout" claim dropped as unsourced.
- 4.5 effort "2 to 4 weeks": replaced by 1.5 to 2.5 weeks for the sink alone and 4.5 to 6 weeks including the decoder and player core, since the amem shortcut does not exist.
- 5.x/6 status contract: `audioOutput` inside `/status` and `/capabilities` is a contract change; replaced by an additive route or an on-only key (6.1).
- Phase table split: 4 into 4a/4b/4c, Option R sequenced after Rust-engine parity.
- 3.3 `--no-audio-time-stretch` "no effect seen": it removes int-float-int conversions around scaletempo (visible in logs), kept.

### 10.2 Claims confirmed
- The 16-bit afile s16 path is bit-exact; soxr and ugly are exact at 1:1 in float32 for 16 and 24 bit (re-run).
- Option names `--aout`, `--audio-resampler`, `--no-audio-time-stretch`, `--alsa-audio-device`, `--alsa-gain`, `--mmdevice-passthrough`, `--mmdevice-audio-device` and their defaults (source).
- No ASIO/KS module in 3.0; DirectSound/WaveOut present and legacy.
- libvlc 3.0 cannot open WASAPI exclusive for PCM.
- `/proc/asound/cardN/pcmMp/subK/hw_params` is the documented place for the live hardware params (reads `closed` when idle).
- WASAPI facts: exclusive-mode mechanics, `IsFormatSupported`, event-driven alignment, endpoint volume (Microsoft Learn).
- PipeWire `default.clock.allowed-rates`, `clock.force-rate`, float processing format and resampler behaviour (docs.pipewire.org).
- 24-bit left-justified in 32-bit; ALSA S24_LE low-bytes vs S32_LE.

### 10.3 Still unverified (with reason)
- Windows VLC build's default resampler and whether the soxr plugin ships (no Windows plugin list read).
- Whether the pulse-module stream makes this machine's PipeWire graph switch rate (needs audible playback through the real sink; not done).
- Real-alsa unity gain and gapless across rate changes (need a real device / `snd-aloop` root).
- Whether the Windows VM has any audio endpoint (memory notes silent).
- Behaviour on Apple's real ALAC files: gapless/edit-list trimming, `shift` bytes, mono, `mvex` presence; decoders not fuzzed. **Partially settled 2026-12-05** (`custom-player-plan.md` §3.3.1): one real Hi-Res Lossless retail file (read via the Android app's own Frida gadget, box headers/metadata only, nothing committed) confirmed 24-bit/96 kHz/stereo, no `elst`, and a fragment shape (1 trun of ~351 variable-size samples per moof) that is *not* the 11-truns-per-moof shape this plan assumed elsewhere for the streaming path — both now need covering, not just one. Still open: whether any real track ships gapless `elst`, and the streaming-path shape itself is still unconfirmed against a real signed-in session.
- Whether exclusive mode on user DACs accepts 24-in-32 (device specific).
- Seek-while-downloading behaviour of a Symphonia/own-demux player against `StreamingReader`.
- The pasted AI answer itself was not available; claims about its content in 7.1 and 7.2 are checked against the real crates, not against its text.

### 10.4 Wrong or missing in the first version
- Said the 24-bit amem route was possible (it is not).
- Mis-attributed the resampler corruption ("likely drift compensation, consistent with speex delay").
- Said "server may resample" for pulse (VLC does it).
- Missed that VLC alsa has no S24 formats and silently picks the nearest rate.
- Missed `--ignore-config` and the vlcrc contamination risk of `libvlc_new(0,nil)`.
- Proposed putting `audioOutput` into `/status` and `/capabilities`, breaking the byte-compatible contract (and the SSE snapshot).
- Described `afile` accepted formats but compared 24-bit without stating the alignment convention.
- Claimed the Windows plan needed only 2 to 4 weeks and could use amem; neither holds.
- Had no section on replacing libvlc (Option R), on 24-bit alignment per decoder, on fMP4/TFDT handling, or on crate maturity.

## 11. Checks run afterwards on this machine and the Windows VM (2026-12-05)

Harness: a 20-line C program on libvlc 3.0.24 (`libvlc_new` with `--ignore-config`, `--audio-resampler=soxr`, `--no-audio-time-stretch`, volume set to 100), temp HOME, synthetic ALAC files made with ffmpeg (white noise, 16-bit/44.1 kHz and 24-bit/96 kHz), reference = ffmpeg's decode of the same file. Output captured from a temporary PipeWire null sink (real-time paced, created and unloaded for each run; nothing was played through the speakers), compared frame for frame after cutting the silence before and after.

| Check | Result |
|---|---|
| `--aout=pulse` on PipeWire 1.6.12 (pipewire-pulse), sink 44.1 kHz s16, 16-bit/44.1 kHz file, volume 100 | **All 132,300 frames identical to the reference.** So libvlc volume 100 is unity gain on the pulse path, and soxr at 1:1 is transparent. An early run showed 1,228 frames missing at the end; it was my capture stopping too soon, a longer capture gave the full length. |
| Same, 24-bit/96 kHz file into a 96 kHz s32 sink | **All 288,000 frames identical** (VLC sends float32; 24-bit values survive float32 and the sink's conversion exactly). |
| Rate mismatch (44.1 kHz file into a 96 kHz sink, 96 kHz file into a 44.1 kHz sink) | The stream arrived at the sink **at the file's own rate** (`pactl list sink-inputs` shows s16le 44100 and float32le 96000) and PipeWire resampled it ("Resample method: PipeWire"). Not bit-perfect, as expected. |
| ALSA module through a file plugin on a null slave (no root, so no `snd-aloop`) | VLC negotiates **S16 for a 16-bit source** (no float conversion). The null slave drains faster than real time, so VLC corrected for clock drift and dropped or repeated 1 to 5 frames at block boundaries. This is a property of my sink, not proof against a real card, but it shows VLC does drift correction by resampling when the device clock and the stream clock disagree. **Real-hardware drift behaviour stays UNVERIFIED** and is a risk for "bit-perfect" on a card whose clock drifts. |
| Windows VM: audio hardware | Only two **Remote Audio** (RDP) endpoints with status Unknown; `Audiosrv` running. There is no real device, so exclusive mode and a DAC cannot be tested there. |
| Windows VM: VLC 3.0.24 plugins | Resamplers shipped: **`speex` and `ugly` only. There is no `soxr`.** So the Windows interim must use `--audio-resampler=ugly` (bit-exact at 1:1 in the earlier agent test, to be re-run on the VM), not soxr. Audio outputs: `mmdevice`, `wasapi`, `directsound`, `waveout`, `afile`, `amem`, `adummy`. Strings in `libmmdevice_plugin.dll` offer only `mmdevice-passthrough` ("HDMI/SPDIF audio passthrough"), no PCM exclusive option, consistent with section 4. |
| Real Apple ALAC files | None to test: the playback cache holds one AAC file and no ALAC. UNVERIFIED until a signed-in session plays a lossless track. |

Correction to section 3.2: on **pipewire-pulse** the pulse module does **not** resample inside VLC; it sends its own rate and PipeWire resamples. The `PA_STREAM_FIX_RATE` behaviour described there is PulseAudio proper; pipewire-pulse did not honour it in this test. The plan must therefore handle both servers, and must not assume which one resamples; the way to be sure is to read the sink-input spec (`pactl list sink-inputs`) and the sink rate and report any mismatch as "not bit-perfect".

Still UNVERIFIED after this pass: unity gain and drift on a real ALSA `hw:` device (needs `snd-aloop`, which needs root, or a real DAC), rate switching of the PipeWire graph onto a hardware sink (the null sink has its own fixed rate), gapless across rate changes, Windows resampler behaviour on the VM, Windows exclusive mode, and anything about Apple's real files.

## 12. Option R: verified crate APIs and open spikes (2026-12-05)

Scope: Option R (section 7) is an opt-in, default-off in-engine Rust ALAC player, deferred until the Rust engine reaches parity (Phases 5 to 7). Everything in 7.x/12 is **NEEDS USER APPROVAL** and changes nothing in the VLC/lossless path. Evidence labels: **COMPILED** = a stub using the exact names was built with `cargo check`/`cargo build` against the real crate version (throwaway projects in the session scratchpad, own `CARGO_HOME`, temp HOME, nothing in the repo; `engine-rs/Cargo.lock` untouched); **RAN** = also executed; **READ** = read in source/docs only; **UNVERIFIED** = reason given. Toolchain: rustc 1.100.1; installed Rust targets: only `x86_64-unknown-linux-gnu` (`rustup target list --installed`), so nothing Windows-specific was compiled.

### 12.1 Bare ALAC decoders fed raw packets (no container)

| | `symphonia-codec-alac` 0.6.1 | `alac` 0.5.0 |
|---|---|---|
| Entry point (COMPILED, RAN) | `symphonia::default::codecs::AlacDecoder::try_new(&AudioCodecParameters, &AudioDecoderOptions) -> Result<AlacDecoder>`; params built by hand: `let mut p = AudioCodecParameters::new(); p.codec = CODEC_ID_ALAC; p.with_extra_data(cookie.into_boxed_slice());` (`CODEC_ID_ALAC` is in `symphonia::core::codecs::audio::well_known`). Decode: `AudioDecoder::decode_ref(&mut self, &PacketRef) -> Result<GenericAudioBufferRef>` with `PacketRef::new(track_id: u32, pts: Timestamp, dur: Duration, data: &[u8])`; read with `.samples_interleaved()` and `.copy_to_slice_interleaved(&mut [i32])`; `reset()` after a seek. | `alac::StreamInfo::from_cookie(&[u8]) -> Result<StreamInfo, InvalidData>`, `alac::Decoder::new(StreamInfo)`, `Decoder::decode_packet::<S>(&mut self, packet: &[u8], out: &mut [S]) -> Result<&[S], InvalidData>` with `S` = `i16` or `i32`, `out.len() >= stream_info().max_samples_per_packet()` (asserts), and `S::bits() >= bit_depth` (asserts; so a 24-bit stream cannot go to `i16`). |
| Cookie (READ `symphonia-common-0.6.1/src/apple/audio/alac.rs`, `alac-0.5.0/src/lib.rs`; COMPILED/RAN with all variants) | 24-byte ALACSpecificConfig, optionally preceded by a `frma` atom (12 bytes skipped) and/or an `alac` atom header (12 bytes skipped), or a **48-byte** form: the 24 bytes followed by a 24-byte `chan` channel-layout atom (size 24, `chan`, version 0, layout tag, two reserved zeros). Anything else is rejected (`size != 24 && != 48` after unwrapping). All four forms (raw 24, `alac`-wrapped, `frma`+`alac`, 24+`chan`=48) decoded to identical bytes. Layout tags accepted: mono, stereo, 3.0, 4.0, 5.0, 5.1, 6.1, 7.1 (Apple tags 100<<16 | 1 ... 127<<16 | 8); a tag whose channel count disagrees with `num_channels` is an error. Without `chan`, the layout is chosen from the channel count. | Reads the first 24 bytes (after skipping `frma`/`alac`), ignores any trailing bytes including the `chan` atom, so there is no layout check and no layout information. All four variants decoded identically. |
| Derived values | `frame_length` (be32, limit 16*4096), `bit_depth` (<= 32), `num_channels` (1 to 8), `sample_rate`, `pb/mb/kb`, `max_run`, `max_frame_bytes`, `avg_bit_rate`. The track's `bits_per_sample` is **not** set on the codec params (observed `None`); take the depth from cookie byte 5. | same fields via `StreamInfo::{sample_rate, bit_depth, channels, max_frames_per_packet, max_samples_per_packet}` |
| Integer output layout (RAN, byte-compared with `ffmpeg -f s16le/s32le`) | always `i32` planar internally, then shifted `<< (32 - bit_depth)`: 16-bit values land at `<<16`, 24-bit at `<<8` (**MSB-aligned**). For 16-bit sinks do `>> 16`. Bit-exact on 16/24-bit stereo, mono, 3.0, 5.1 (24-bit) and 6.1 (16-bit) files. | `i16`: right-aligned, unshifted. `i32`: `sample << (32 - bits)` (**MSB-aligned**). Bit-exact on the same files **except** one failure below. |
| Mono and >2 channels (RAN) | Mono OK (one plane, `FRONT_CENTER`). Multichannel is **remapped to Symphonia's channel order** (5.1: FL FR FC LFE BL BR, same as ffmpeg; 6.1: FL FR FC LFE BC BL BR, i.e. ffmpeg's 6.1(back) order with BC moved). Verified with distinct sine per channel: all channels equal the ffmpeg reference after the known permutation. | Mono OK. Multichannel comes out in **raw ALAC element order** (5.1: C L R Ls Rs LFE, verified as ffmpeg channels [2,0,1,4,5,3]) with no remap; the engine must permute using its own table. **Failed**: a 7-channel (6.1) 16-bit/48 kHz stream with identical pink-noise channels returned `InvalidData("zero block contains too many samples for channel")` on its last (short) packet after 23 good packets (94208 of 96000 frames). The same layout with distinct channels decoded fine, and Symphonia and ffmpeg decode the failing file. Cause UNVERIFIED (not investigated in its source). |
| Edit list / priming / trailing trim | Not applied by the decoder (no `trim` handling in `symphonia-codec-alac`). `Packet` has `trim_start`/`trim_end` fields that the container reader fills; with `PacketRef::new(...)` they are zero, so nothing is trimmed. | Not applied (bare packet decoder). |
| What the engine must do | Parse `elst` (media_time, segment_duration) and any iTunes-style priming from `moov` itself, compute the number of leading frames to drop and the trailing frames to cut, and apply it **after decode, before the sink**, otherwise output is longer than ffmpeg's (ffmpeg honours `elst`). Apple's real files: whether they carry priming or trailing padding is UNVERIFIED (no real file). Our synthetic files had no `elst`. |
| Maintenance, licence | Symphonia 0.6.1 released 2026-08-13, active (GitHub pushed 2026-12-01, 139 open issues); README grades ALAC "Great". Open ALAC issues: #612 "Fix integer overflow panics in the predictor and mid-side decorrelation", #636 "Speed up the decoder". Licence **MPL-2.0**. MSRV 1.85, edition 2024. | Last release 0.5.0 on **2018-02-18**, last push 2019-03-14, 10 stars; MIT/Apache-2.0; edition 2015. |
| `cargo deny` with the repo's `deny.toml` (RAN, `cargo deny check licenses` against a copy of `engine-rs/deny.toml`) | **Rejected**: six Symphonia crates fail "license is not explicitly allowed" because the allow-list has no `MPL-2.0`. Using Symphonia needs a deliberate one-line allow-list change (weak, file-level copyleft; obligations apply to modified MPL files only). **NEEDS USER APPROVAL.** | passes (MIT/Apache-2.0 is allowed). |

Decoder to pick: **`symphonia-codec-alac` through `PacketRef`**, because it is maintained, handles the `chan` layout and channel order, decoded every test file bit-exactly and did not fail on the stream that broke `alac`. Conditions: user approves allowing MPL-2.0 in `deny.toml`; the engine wraps decode in `catch_unwind` and is fuzzed (open issue #612 shows hostile input can hit overflow checks in debug builds). If MPL-2.0 is refused, the fallback is a vendored fork of `alac` (MIT/Apache) with the zero-block failure fixed and a channel-order table added, which costs about 3 to 5 extra days. Using only the `alac` crate unmodified is **not** recommended (unmaintained since 2018, observed failure).

### 12.2 Linux sinks

#### (a) PipeWire native (`pipewire` crate)
- Crate: `pipewire` **0.10.1** (2026-08-19, MIT, MSRV 1.80, 4.2M downloads), with `libspa` 0.10.1. It builds against the system headers: `pkg-config --modversion libpipewire-0.3` = 1.6.12 here, `-I/usr/include/pipewire-0.3 -I/usr/include/spa-0.2` present, `clang` present for bindgen. Build requirements: libpipewire dev headers, libspa headers, libclang. Cargo features gate the newer property keys: **`NODE_RATE` and `TARGET_OBJECT` need `v0_3_33`/`v0_3_44`, `NODE_FORCE_RATE` needs `v0_3_45`** (without the feature they do not exist, observed compile error), so enable `features = ["v0_3_45"]` or higher. `NODE_LATENCY` is ungated.
- COMPILED and RAN against 1.6.12: `pw::stream::StreamBox::new(&core, name, properties!{...})`; properties `*pw::keys::MEDIA_TYPE/MEDIA_CATEGORY/MEDIA_ROLE`, `NODE_RATE => "1/96000"`, `NODE_FORCE_RATE`, `NODE_LATENCY => "1024/96000"`, `TARGET_OBJECT`; format via `libspa::param::audio::AudioInfoRaw::{new, set_format, set_rate, set_channels, set_position, parse}` with `AudioFormat::{S16LE, S24LE, S24_32LE, S32LE}` (`S24LE` = packed 3 bytes, `S24_32LE` = 24 bits in a 32-bit word); serialization with `PodSerializer` into an `EnumFormat` object; `stream.connect(Direction::Output, None, StreamFlags::AUTOCONNECT | MAP_BUFFERS | RT_PROCESS, &mut params)`; listener callbacks `state_changed`, `param_changed`, `process` (`dequeue_buffer()`, `datas_mut()[0].chunk_mut()` offset/stride/size); quitting with `MainLoopRc::loop_().add_timer(..).update_timer(Some(Duration), None)`.
- Experiment (RAN, silent): a **temporary null sink** (`pactl load-module module-null-sink sink_name=bp_test`, default sink verified unchanged before and after, module unloaded afterwards, count of `bp_test` sinks 0) and a client writing zero samples with explicit `TARGET_OBJECT`. Negotiation succeeded for S16LE@44100, S32LE@96000, S24_32LE@192000 and S24LE@88200. `pw-dump` showed:
  - the stream node's own `Format` param is the requested integer format and rate (e.g. `S32LE`, 96000), so integers and the file's rate can be requested;
  - the graph followed the stream: the sink's `Format` param ran at the stream rate (44100, 96000, 192000, 88200) on this machine because `clock.allowed-rates = [ 44100, 48000, 88200, 96000, 192000, 384000 ]` is configured (read via `pw-metadata`), while `clock.rate` stays 48000 and `clock.force-rate` 0;
  - **but the stream node's `PortConfig` is `mode: dsp, format: F32P`, and the link and the sink node carry `F32P`**. The integer-to-float conversion happens inside the stream adapter before the link. PipeWire therefore does **not** pass integers untouched through the graph: the graph's processing format is always float32 (VERIFIED-DOC https://docs.pipewire.org/1.4/page_man_pipewire-props_7.html: "the graph processing format is always float 32"). 24-bit integers survive float32 exactly, but a conversion back to integer happens in the ALSA sink adapter and whether it dithers, applies any gain, or resamples there could not be seen (a null sink has no ALSA stage). **PipeWire native = "float graph, server stage unverified".** It cannot prove the final hardware stage.
  - Opening the same rate/format on a real sink node and reading its `Format` and `PortConfig` is the missing part of the proof and needs sound on a real sink (spike, 12.5).
- `PW_KEY_NODE_LATENCY`: a hint only ("just a suggestion", props doc above). `node.force-rate` forces the graph rate "while the node is active; the last node to activate wins" (same page), `node.rate` is a suggestion applied when devices are idle and the rate is allowed.

#### (b) `alsa` crate 0.12.1 (2026-07-31, "Apache-2.0/MIT", edition 2021; libasound 1.2.16.1 headers here)
- COMPILED and RAN: `PCM::new(&str, Direction::Playback, nonblock: bool) -> Result<PCM>`; `HwParams::any(&pcm)`; `hw.test_format(Format) / test_rate(u32)`; `hw.set_format/set_rate/set_rate_near/set_channels/set_access`; `Format::{S16LE, S24LE, S243LE, S32LE, FloatLE}` (note the spelling `S243LE` = S24_3LE); `pcm.hw_params(&hw)` then read back with `pcm.hw_params_current()?.get_rate()/get_format()`; `pcm.delay() -> Result<Frames>`, `pcm.avail_delay()`, `pcm.state()`, `pcm.pause(bool)`, `pcm.drain()`, `pcm.drop()`, `pcm.prepare()`, `pcm.try_recover(err, silent)`, `pcm.io_i32()` / `io_checked::<S>()` then `writei(&[S])`. READ in `alsa-0.12.1/src/pcm.rs`.
- Probe without writing (RAN; `PCM::new(..., nonblock=true)`, `HwParams::any`, `test_*` only, never `prepare`/`start`/`writei`, so no sound is possible):

| Device | open | formats | rates |
|---|---|---|---|
| `hw:0,3` (NVidia HDMI 0) | OK | S16_LE, S32_LE (no S24_LE, no S24_3LE, no float) | 32000..192000, 2 to 8 ch |
| `hw:1,0`, `hw:CARD=sofhdadsp,DEV=0`, `hw:1,31` (laptop analog) | OK | S16_LE, S24_LE, S32_LE (no S24_3LE) | 48000 only, 2 ch |
| `hw:9,0` | `snd_pcm_open` errno 2 (ENOENT) | | |

- EBUSY: the devices opened fine because PipeWire had them suspended (no stream). To show how a busy device surfaces, a single process opened `hw:0,3` twice (one playback substream): the second `PCM::new` returned `Err(e)` with `e.errno() == 16` (EBUSY), `e.func() == "snd_pcm_open"`, display text `ALSA function 'snd_pcm_open' failed with error 'Device or resource busy (16)'`. The engine can match on `errno() == 16` and show "device in use, stop the other player or release the card" without touching WirePlumber. A real held-by-PipeWire EBUSY (PipeWire actively playing on the card) was not reproduced because that needs audible playback: UNVERIFIED but the same errno path.
- S24 variants in the wild (READ): ALSA defines `S24_LE` = "signed 24 bit, using low three bytes in 32-bit word" and `S24_3LE` = three packed bytes, `S32_LE` = full 32-bit (https://raw.githubusercontent.com/alsa-project/alsa-lib/master/include/pcm.h, kernel `SNDRV_PCM_FORMAT_S24_LE 6 /* low three bytes */`, `S24_3LE 32 /* in three bytes */`). The Linux USB-audio driver maps the descriptor's subframe size to the format: **3-byte subframe gives only S24_3LE, 4-byte subframe gives S32_LE** (https://raw.githubusercontent.com/torvalds/linux/master/sound/usb/format.c, `switch (sample_bytes)`), so many USB DACs offer S24_3LE or S32_LE but never S24_LE; HDA codecs here offer S24_LE and S32_LE (table above). The engine must therefore support S32_LE (direct from MSB-aligned i32), S24_3LE and S24_LE, preferring S32_LE.
- Packing from an MSB-aligned `i32` `v` (checked byte-for-byte against `ffmpeg -f s24le` on the 24-bit LFSR test file): **S32_LE** = `v` unchanged. **S24_3LE** = bytes `[(v>>8)&0xff, (v>>16)&0xff, (v>>24)&0xff]` (little endian). **S24_LE** = `v >> 8` (arithmetic) stored in a 32-bit word. 16-bit tracks: `(v >> 16) as i16` for S16_LE, or shift left into the 24/32 containers for DACs without S16.

### 12.3 Windows `wasapi` crate (READ only; no Windows target installed here)

Crate `wasapi` **0.28.0** (2026-11-28, MIT, edition 2024, MSRV 1.85; 5 releases in the last 3 months, 7 open issues, 96 stars, one maintainer, pins `windows` 0.62.2). Names below are from `wasapi-0.28.0/src/{api,waveformat,errors}.rs` and `examples/playnoise_exclusive.rs`:
- Enumeration: `initialize_mta()`; `DeviceEnumerator::new()`, `.get_default_device(Direction::Render)`, `.get_device_collection(Direction)`, `.get_device(&str id)`, `.register_notification_callback(...)`; `Device::{get_id, get_friendlyname, get_state, get_device_format, get_iaudioclient}`.
- Probing: `AudioClient::get_mixformat() -> WasapiRes<WaveFormat>`; `is_supported(&WaveFormat, ShareMode) -> WasapiRes<Option<WaveFormat>>` (exclusive: `Ok(None)` if supported, error otherwise; shared may return the closest format); `is_supported_exclusive_with_quirks(&WaveFormat) -> WasapiRes<WaveFormat>`: tries the format as given, then as `WAVEFORMATEX` for 1 or 2 channels only (skipped for 24-bit, because a 24-bit `WAVEFORMATEX` may be accepted and treated as 24-in-32), then several channel masks, returns `WasapiError::UnsupportedFormat` if none works, and **the returned format carries the accepted mask, which may differ from the requested one** (use that one for `initialize_client`).
- Format: `WaveFormat::new(storebits: usize, validbits: usize, sample_type: SampleType, samplerate: usize, channels: usize, channel_mask: Option<u32>)` (`SampleType::{Int, Float}`). For 24-bit in a 32-bit container pass `(32, 24, Int, rate, ch, mask)`; for packed 24 pass `(24, 24, Int, ...)`. `None` mask = one bit per channel (`(1<<ch)-1`: mono = `0x1` front-left, stereo = `0x3`). There is no `new_extensible` in 0.28.0; `WaveFormat::new` always builds a `WAVEFORMATEXTENSIBLE` and `to_waveformatex()` yields the plain form where unambiguous. `make_channelmasks(n)` and `make_simple_channelmask(n)` exist.
- Initialise: `AudioClient::initialize_client(&mut self, &WaveFormat, Direction, StreamMode, Option<GUID>) -> WasapiRes<()>`; exclusive event-driven = `StreamMode::EventsExclusive { period_hns: i64 }` (period and buffer duration are set equal, as the API requires, https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-initialize), exclusive polling = `PollingExclusive { buffer_duration_hns, period_hns }`; the crate refuses automatic conversion in exclusive mode (`WasapiError::AutomaticFormatConversionInExclusiveMode`). Periods: `get_device_period() -> (default, min)` in 100 ns; `calculate_aligned_period_near(desired, align_bytes: Option<u32>, &WaveFormat)` (the example passes `Some(128)` for Intel HD-Audio devices); `calculate_period_100ns(frames, rate)`.
- Run: `set_get_eventhandle() -> Handle` (`Handle::wait_for_event(timeout_ms)` returns `WasapiError::EventTimeout` on timeout, `as_handle()` for `WaitForMultipleObjects` so a shutdown event can wake the thread); `get_buffer_size()`, `get_current_padding()`, `get_available_space_in_frames()` (in exclusive events mode it returns the full buffer size); `get_audiorenderclient()` then **`AudioRenderClient::write_to_device(&[u8], Option<BufferFlags>)`** (whole frames only, `DataLengthMismatch` otherwise; the first outline's `write_to_device_from_slice` does not exist); `start_stream()`, `stop_stream()`, `reset_stream()`; `get_audioclock()` with `get_position()`/`get_frequency()`; `get_stream_latency()`.
- Errors: HRESULTs are **not** mapped to crate variants. They surface as `WasapiError::Windows(windows_core::Error)`; the engine matches `werr.code()` against `windows::Win32::Media::Audio::{AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_E_ENDPOINT_CREATE_FAILED}` plus `E_INVALIDARG`, exactly as the crate's `playnoise_exclusive` example does (it handles `BUFFER_SIZE_NOT_ALIGNED` by reading `get_buffer_size()`, computing the aligned period with `calculate_period_100ns`, creating a **new** `AudioClient` and initialising again). `AUDCLNT_E_DEVICE_INVALIDATED` on unplug is documented for `IAudioClient::Initialize`/`IsFormatSupported` (https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-initialize) and is expected from `GetBuffer`/`GetCurrentPadding` during playback (the latter UNVERIFIED for this crate since no device was available).
- Thread priority: the crate has no MMCSS call. The engine's render thread must call `AvSetMmThreadCharacteristicsW` (Avrt) itself through the `windows` crate (Microsoft: exclusive-mode apps "can call the MMCSS functions to increase thread priority", https://learn.microsoft.com/en-us/windows/win32/coreaudio/exclusive-mode-streams; and WASAPI itself raises the priority of the system transfer threads there). The crate's `windows` features list does not include Avrt, so it needs its own `windows` dependency (separate version in the lock file is acceptable: the call uses only integers and a handle).
- Mono ALAC to a stereo-only DAC: exclusive mode needs a format the device explicitly supports, and many devices reject 1 channel. Duplicating the mono channel to L and R (mask `0x3`, `SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT`) is **a transformation done by the engine**; the sample values are unchanged but the stream is not "the same channel layout", so the status must say "mono duplicated to stereo", never plain exact. Same for any up-mix and for channel permutations (the permutation is lossless, the duplication is not an identity).
- Maturity verdict: fit for an exclusive sink (exclusive, events, probing helpers); cpal is not (12.4).

### 12.4 cpal, for the record
cpal 0.18.2 stays out: WASAPI is shared-only (`AUDCLNT_SHAREMODE_SHARED` everywhere in `src/host/wasapi/*`; exclusive = issue #106 and PR #1368, both open), its ALSA backend maps `I24` to S24_LE (not S24_3LE, commented out in source), and it chooses rates with `set_rate(..., Nearest)`.

### 12.5 Integration boundary (sketch, no repo code)

```text
trait AudioOutputSink: Send {
    // Try to open the device in exactly this format; never silently pick another.
    fn open(&mut self, want: StreamFormat) -> Result<NegotiatedFormat, OpenError>;
    // Interleaved frames in `want`'s sample layout; blocks or returns frames accepted.
    fn write(&mut self, frames: &[u8]) -> Result<usize, SinkError>;
    fn pause(&mut self) -> Result<(), SinkError>;      // device pause, or drop+refill if unsupported
    fn resume(&mut self) -> Result<(), SinkError>;
    fn flush(&mut self) -> Result<(), SinkError>;      // discard queued audio (seek, stop)
    fn drain(&mut self) -> Result<(), SinkError>;      // finish queued audio (end of track, rate change)
    fn delay_frames(&self) -> Result<u64, SinkError>;  // frames written but not yet heard
    fn close(&mut self);
    fn poll_events(&mut self) -> Vec<DeviceEvent>;     // Unplugged, Invalidated, Underrun, Busy, FormatChanged
}
struct StreamFormat   { rate: u32, channels: u8, layout: ChannelLayout, depth: BitDepth /*16|24|32 valid bits*/, container: Container /*S16|S24_3|S24_in_32_low|S32*/ }
struct NegotiatedFormat { granted: StreamFormat, backend: Backend, device_id: String, transformations: Vec<Transform> /* e.g. MonoDuplicated, ChannelPermuted */, notes: Vec<String> }
```

- Backends behind the trait: `AlsaHw`, `PipeWireNative`, `WasapiExclusive`. A `VlcBackend` stays the default and is **not** an `AudioOutputSink`; the existing player object keeps its methods.
- The routes keep their shapes: `POST /api/v1/vlc/load` chooses the backend once per load (VLC unless the opt-in is on and every precondition holds); `pause`/`resume`/`seek`/`stop`/`volume`/`GET time` dispatch to whichever backend owns the current session; `POST /vlc/seek` keeps the session gating; time = frames written minus `delay_frames()`; `volume` clamps to 100 and is a no-op in the direct backends. Read-only report: `GET /api/v1/audio/output` (6.1); `/status` and `/capabilities` stay byte-identical.
- Fallback rules: (1) DSP, Atmos/binaural, AutoEQ, crossfade, volume != 100 or mute-as-gain active: direct path is off for that track, VLC plays it, report `reason: "dsp"`; (2) `open` refused (EBUSY, unsupported format/rate, exclusive not allowed): VLC plays the track and the report names the cause and, for EBUSY, shows instructions; (3) device rate or depth changes between tracks: `drain`, `close`, reopen with the new format (a gap is accepted); (4) mid-track `Unplugged/Invalidated`: stop with an error status event, fall back to VLC for the next load; never reroute silently.
- Honest telemetry strings (never "bit-perfect"; this plan cannot prove the DAC stage): `exclusive, integer, native rate` (WASAPI exclusive); `direct hw, integer, native rate` (ALSA `hw:` with the granted format read back from `hw_params`); `PipeWire native, integer, native rate (server stage unverified)`; and when anything is transformed `... (mono duplicated to stereo)`, `... (channels permuted)`, `... (S16 fallback)`, `... (rate substituted: 44100 -> 48000)` (the last one must also flip `exact: false`).

### 12.6 Hardware spike plan: `examples/dac_spike` (to be run by the user on a real DAC after Phase 7; not built here)

One command per backend, nothing written to the repo or the profile; prints one line per case and a summary; exit status non-zero if any "must" case fails.

- Inputs: generated 10 s test signals (no network, no account): 16-bit/44.1k and 24-bit/96k LFSR/ramp patterns from 7.5, a 24-bit/192k pattern, a mono 16-bit/44.1k file, a 1 kHz tone at -3 dBFS. The same decoder path as production (Symphonia on packets from our own mp4 crate).
- Matrix: formats {16/44.1, 16/48, 24/44.1, 24/88.2, 24/96, 24/176.4, 24/192} x backends {ALSA `hw:` S32_LE, ALSA `hw:` S24_3LE (if offered), ALSA `hw:` S24_LE (if offered), PipeWire native with `node.force-rate`, WASAPI exclusive events (Windows), WASAPI exclusive polling (fallback)} x {stereo, mono-duplicated} plus these edge cases: open while another app plays (expect EBUSY / `AUDCLNT_E_DEVICE_IN_USE`), unsupported rate (expect refusal, no substitution), unplug during playback, rate change between two tracks (drain-close-reopen), pause/resume/seek x 20, 1 h soak.
- Printed per case: device id and card name; requested vs granted format, container and rate; ALSA `hw_params` readback and `/proc/asound/.../hw_params` text, or the PipeWire `Format`/`PortConfig` from `pw-dump`, or the WASAPI `WAVEFORMATEXTENSIBLE` accepted and mask; period/buffer frames; first-write latency; `delay_frames()` versus wall clock error; underrun/xrun counts; time to reopen; the telemetry string (12.5).
- Pass criteria (all must hold): granted rate == requested rate and granted valid bits >= source bits, else the case must **refuse** and say so (a silent substitution is a failure); no xruns in the soak; position drift under 1 frame per minute after the first second; reopen gap under 1.5 s; EBUSY and device-in-use are reported as such; no case prints the word "bit-perfect".
- Proof of what reached the DAC, only if the user has the hardware: a digital loopback (S/PDIF or USB DAC digital out into an audio interface recording at the same rate), compare the recording with the generated pattern after aligning on a sync burst; pass = identical samples. Without it the spike proves negotiation and stability only. Analog or microphone capture proves nothing here.
- PipeWire special case: run it twice, `hw:` direct (card released from the server) and native stream, and report both `PortConfig` formats and the sink node `Format` so the float stage is visible.

### 12.7 What is proven, read, and open (section 12)
- Proven by compiling or running: Symphonia 0.6.1 `try_new`/`decode_ref`/`PacketRef` signatures, `alac` 0.5.0 signatures, the four cookie variants, mono/3.0/5.1/6.1 decode correctness and channel orders, the `alac` zero-block failure, `cargo deny` rejection of MPL-2.0, `pipewire` 0.10.1 stream/format/property code against libpipewire 1.6.12, PipeWire negotiation of S16/S24/S24_32/S32 and rate against a null sink with the float `F32P` graph observed, `alsa` 0.12.1 probing and EBUSY surfacing, S24_3LE packing.
- Only read: all `wasapi` 0.28.0 names and behaviours, HRESULT handling, MMCSS requirement, USB-audio format mapping, ALSA format definitions, PipeWire property semantics.
- UNVERIFIED: anything on a real hardware stage (ALSA sink conversion inside PipeWire, dither, DAC acceptance), real PipeWire-held EBUSY, Windows compile of the sink, Apple's real file features (priming, `elst`, `shift` bytes), why the `alac` crate fails on that 6.1 stream, whether `S24_32LE` in PipeWire is LSB- or MSB-aligned (not seen through a null sink).

### 12.8 Audit log additions (section 12 pass)
- **Changed**: Option R decoder choice is now conditional on the MPL-2.0 licence decision (repo `deny.toml` rejects it); wasapi API names corrected (`write_to_device`, no `new_extensible`, no HRESULT mapping in the crate, `initialize_client` takes a `GUID` option); PipeWire native is **not** "integers untouched": the graph is F32P (observed); the pipewire crate needs cargo features for the rate keys; the earlier statement that cpal's I24 is S24_LE-only is confirmed; section 7.4's "own mp4 parsing into a bare decoder" is now the recommended path with elst trimming as an explicit engine task.
- **Confirmed**: both decoders MSB-align 24-bit in `i32`; Symphonia ignores `tfdt` (bare-packet path makes that moot); EBUSY surfaces as `alsa::Error` errno 16 from `snd_pcm_open`; USB DACs expose S24_3LE or S32_LE, HDA exposes S24_LE and S32_LE.
- **Newly found wrong or missing in the earlier draft**: no cookie/`chan` handling description; no mention that Symphonia's own track parameters lack the bit depth; no licence-policy check; assumed PipeWire could pass integers to the sink.
- Search tools: the Exa connector was not needed this pass; direct `curl` of crates.io, GitHub, kernel and PipeWire sources and `docs.pipewire.org` pages already fetched earlier covered it. No audible output was produced, the temporary null sink was removed, and no repo or profile file was touched.
