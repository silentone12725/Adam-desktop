# What the Rust engine has that the Go engine does not

None of this is in the Go contract (`contract/routes.json`); the route inventory tests set these routes aside
(`RUST_ONLY_ROUTES` in `crates/server/src/handlers/mod.rs`) and the differential harness never sends them to Go.

## Routes
- `GET|PUT|DELETE /api/v1/eq`: the stored headphone EQ (`~/.config/adam/eq.json`). `PUT` validates (type PK/LSC/HSC, 10 to
  24000 Hz, ±40 dB, Q 0.05 to 100, at most 32 bands, preamp −60 to 20 dB).
- `GET /api/v1/eq/models?q=&limit=`, `/eq/targets`, `/eq/bands?name=&source=&form=&rig=&target=`, `/eq/response?...`: AutoEQ
  lookups (autoeq.app, cached under `~/.cache/adam/autoeq`). `POST /eq/apply` fetches a model's bands and stores them.
- `GET /api/v1/eq/export` and `POST /api/v1/eq/import`: EqualizerAPO text.
- `GET /api/v1/spatial`: the renderer an Atmos track would get now (`speakers-<layout>`, `binaural-lossless`, `binaural` or null),
  the chosen output layout and the list of layouts. `PUT /api/v1/spatial {"layout": "binaural"|"5.1"|"7.1"|"7.1.2"|"7.1.4"}`
  chooses the layout for tracks opened afterwards (`~/.config/adam/spatial.json`).
- With `ADAM_DEBUG=1`: `GET /debug/pprof/` (index), `cmdline`, `symbol`, `trace` (501) and `profile?seconds=N` (a sampled CPU
  flamegraph as SVG; the Go routes return pprof protobuf, and there is no heap or goroutine profile).

## Atmos binaural rendering
An Atmos request (`capabilities.atmos`) on a track with an Atmos rendition is rendered to stereo when a renderer exists:
CavernPipeServer (`$ADAM_CAVERN` or `PATH`) gives lossless float32 PCM in a streaming WAV (`spatialAudio:
"binaural-lossless"`, `audio/wav`); otherwise `ffmpeg` gives AAC fMP4 (`"binaural"`, served as AAC) using the saved EQ and an
HRTF. With neither, the track stays EC-3. The render is made live: it is not cached on disk and cannot be seeked into.

A speaker layout sends CavernPipeServer the channel count of the layout and Cavern's recommended E-AC-3 rendering detail (24
mandatory frames, update rate 64) instead of the binaural 1 and 1024, writes the layout as a `Save.dat` in a private
`XDG_CONFIG_HOME` (the user's own Cavern configuration is not touched), and streams a `WAVE_FORMAT_EXTENSIBLE` float WAV with the
channel mask: 5.1 (FL FR FC LFE SL SR), 7.1 (FL FR FC LFE RL RR SL SR), 7.1.2 (+ TFL TFR), 7.1.4 (+ TRL TRR). It needs Cavern;
without it a speaker choice falls back to the FFmpeg headphone render. The layouts are Cavern's own standard matrices read from
its source at the pinned commit, not tried against a running server.

The Electron renderer sends `atmos: false` today, so nothing asks for this until a Settings toggle does.

## Cavern install and EQ on every path

- `GET /api/v1/cavern`: whether Cavern rendering is available (`installed`, `path`, `supported`), whether `git` and the .NET SDK
  needed to build it exist, the pinned commit, and the progress of a running install (`install.phase`: idle, running, done,
  failed). `POST /api/v1/cavern/install` builds CavernPipeServer from that commit in the background into
  `~/.config/adam/cavern/` (no root); the app calls it only after the user accepted Cavern's licence in Settings. The engine
  finds the built server after `$ADAM_CAVERN` and `PATH`.
- The saved AutoEQ applies on all three paths: FFmpeg (binaural) as biquads, the MSE path in the renderer as WebAudio biquads
  (`_eqSync`), and the libvlc (lossless) path through libvlc's equalizer, which has only ten fixed bands, so the engine samples
  the parametric response at those bands (`Settings::vlc_equalizer`): an approximation, not the exact curve. No bands, no change
  to any path.
