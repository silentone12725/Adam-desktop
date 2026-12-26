# Local files Adam plays

Every row is made and played by a test (`crates/localmedia/tests/formats.rs`, `video.rs`, `sources.rs`), with the
system's FFmpeg 9 on Linux. A format not listed may still play; it is not promised. Discs, network streams and
copy-protected files are not supported.

## Sound

| Files | Codecs | Read by |
|---|---|---|
| `.flac`, `.oga` | FLAC | Adam |
| `.mp3` | MP3 | Adam |
| `.m4a`, `.m4b`, `.aac` | AAC, ALAC | Adam (AAC in MP4: FFmpeg when present) |
| `.ogg` | Vorbis | Adam |
| `.wav`, `.aif`, `.aiff`, `.caf` | PCM 16/24-bit, 32-bit float, ALAC | Adam |
| `.opus` | Opus | FFmpeg |
| `.wma` | WMA 2 | FFmpeg |
| `.wv`, `.tta` | WavPack, True Audio | FFmpeg |
| `.ac3` | Dolby Digital | FFmpeg |

`.ape` (Monkey's Audio) is offered to FFmpeg but has no test: FFmpeg cannot write one to test with.

Lossless files play bit for bit at 1x speed on a device that takes their rate and depth.

## Video (needs FFmpeg)

| Files | Picture | Sound |
|---|---|---|
| `.mp4`, `.m4v` | H.264, HEVC, AV1 | AAC |
| `.mov` | H.264, ProRes | PCM |
| `.mkv` | H.264, HEVC, AV1, VP9 | FLAC, AC-3, E-AC-3, DTS, TrueHD, Opus, Vorbis |
| `.webm` | VP8, VP9 | Vorbis, Opus |
| `.avi` | MPEG-4 | MP3 |
| `.wmv` | WMV 8 | WMA 2 |
| `.mpg`, `.mpeg` | MPEG-1, MPEG-2 | MP2 |
| `.ts`, `.m2ts` | H.264, MPEG-2 | AAC, AC-3 |
| `.ogv` | Theora | Vorbis |

Pictures are decoded at up to 1080 lines and 60 a second, on the graphics chip where it can, otherwise on the
processor. HDR is not tone-mapped.

## Subtitles

| Kind | Beside the video | Inside it | Shown |
|---|---|---|---|
| SRT | `.srt` | MKV | in your style |
| WebVTT | `.vtt` | MKV | in your style |
| MP4 timed text | | MP4 | in your style |
| ASS / SSA | `.ass` | MKV | as authored, or in your style |
| Blu-ray pictures (PGS) | | MKV | drawn into the video |
| DVD pictures | | MKV | drawn into the video |

## Not checked

Windows playback with these files, and the packaged FFmpeg builds against this list (`scripts/check-ffmpeg.sh` covers
their decoders, not every row).
