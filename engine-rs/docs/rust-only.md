# What the Rust engine has that the Go engine does not

None of this is in the Go contract (`contract/routes.json`); the route inventory tests set these routes aside
(`RUST_ONLY_ROUTES` in `crates/server/src/handlers/mod.rs`) and the differential harness never sends them to Go.

## Routes
- `GET|PUT|DELETE /api/v1/eq`: the stored headphone EQ (`~/.config/adam/eq.json`). `PUT` validates (type PK/LSC/HSC, 10 to
  24000 Hz, ±40 dB, Q 0.05 to 100, at most 32 bands, preamp −60 to 20 dB).
- `GET /api/v1/eq/models?q=&limit=`, `/eq/targets`, `/eq/bands?name=&source=&form=&rig=&target=`, `/eq/response?...`: AutoEQ
  lookups (autoeq.app, cached under `~/.cache/adam/autoeq`). `POST /eq/apply` fetches a model's bands and stores them.
- `GET /api/v1/eq/export` and `POST /api/v1/eq/import`: EqualizerAPO text.
- `GET /api/v1/spatial`: which binaural renderer an Atmos track would get (`binaural-lossless`, `binaural` or null).
- With `ADAM_DEBUG=1`: `GET /debug/pprof/` (index), `cmdline`, `symbol`, `trace` (501) and `profile?seconds=N` (a sampled CPU
  flamegraph as SVG; the Go routes return pprof protobuf, and there is no heap or goroutine profile).

## Atmos binaural rendering
An Atmos request (`capabilities.atmos`) on a track with an Atmos rendition is rendered to stereo when a renderer exists:
CavernPipeServer (`$ADAM_CAVERN` or `PATH`) gives lossless float32 PCM in a streaming WAV (`spatialAudio:
"binaural-lossless"`, `audio/wav`); otherwise `ffmpeg` gives AAC fMP4 (`"binaural"`, served as AAC) using the saved EQ and an
HRTF. With neither, the track stays EC-3. The render is made live: it is not cached on disk and cannot be seeked into.
The Electron renderer sends `atmos: false` today, so nothing asks for this until a Settings toggle does.
