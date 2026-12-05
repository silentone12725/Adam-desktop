# Phase 2b: the MP4 layer and alacstream, in chunks

`alacstream` (and later `fairplay/cbcs.go` and `aacstream`) sit on a fork of mp4ff
(`github.com/itouakirai/mp4ff`). It re-encodes every box it parses, so output bytes depend on its encoder, not
only on the input. The port covers the boxes the engine touches and passes everything else through as raw
bytes; Go's own output is the oracle at every step.

Each chunk below ends green (`cargo fmt`, `clippy -D warnings`, `cargo test`, `scripts/lint.sh`), is committed on
its own, and closes its ledger rows. A chunk never depends on a later one. Read the Go source only for the boxes
named in the chunk.

| # | Chunk | Builds | Go source to read | Done when |
|---|---|---|---|---|
| 0 | **Oracle** | A Go test (`utils/alacstream/mp4_compat_test.go`, env-gated like the others) that builds streams with the fork's own helpers (empty init, audio entries, fragments, encrypted fragments, senc subsamples) with seeded variation, and records for each: the bytes, decode→encode bytes, and the fields Rust must read back. Writes one gzipped fixture. | the fork's `Create*` helpers | fixture checked in (under 1 MB), a Rust test loads it and fails on every case until the chunks below land |
| 1 | **Framing** | `crates/mp4`: box header (size, largesize, size 0 refused), the generic container walk with the fork's size checks, `Unknown` pass-through, `ftyp`, `free`/`skip`, `mdat`, encode, `Box::size` | `box.go`, `container.go`, `unknown.go`, `ftyp.go`, `free.go`, `mdat.go` | arbitrary box streams decode and re-encode like Go, including its error cases; `TestReadInitSegment_*` and `TestReadNextFragment_*` rows ported against raw boxes |
| 2 | **Init boxes** | `moov`, `mvhd`, `trak`, `tkhd`, `mdia`, `mdhd`, `minf`, `stbl`, `stsd`, audio sample entries, `mvex`, `trex`; `InitSegment` with `create_empty`, `add_empty_track`, `create_audio_sample_entry` | the matching files plus `initsegment.go`, `audiosamplentry.go` | init segments round-trip byte for byte; `SanitizeInit` ported with its seven `init_fragment_test.go` cases |
| 3 | **Encryption boxes** | `sinf`, `frma`, `schm`, `schi`, `tenc`, `pssh`, `sbgp`, `sgpd`, `saiz`, `saio`, `senc` (IV size and `saiz` driven parse, subsamples) | those files plus `crypto.go`'s `DecryptInit` | boxes round-trip; `DecryptInit` returns the same track infos as Go; `FilterSbgpSgpd` and `TransformInit` ported |
| 4 | **Fragments** | `moof`, `mfhd`, `traf`, `tfhd`, `tfdt`, `trun` (flags, per-sample fields, `data_offset`), `Fragment` with `create`, `add_full_sample`, `get_full_samples`, `remove_encryption_boxes`, `remove_psshs`, `contains_senc_box`, encode | those files plus `fragment.go`, `sample.go`, `sampleflags.go` | fragments round-trip and sample extraction equals Go on the oracle set, including the 11-trun ALAC moof shape |
| 5 | **Stream plumbing** | `alacstream`: `read_init_segment`, `read_next_fragment` (EOF and cut-stream rules), the wire helpers `close`, `switch_keys`, `send_string` | `alacstream.go` lines 1-250 | `alacstream_test.go` (14 tests) ported |
| 6 | **CBCS decrypt** | `alacstream`: full-subsample and stripe decrypt over a `Read + Write` pipe, `decrypt_fragment`, bounds checks; an in-memory fake decryptor as in the Go tests | `alacstream.go` lines 250-424 | `decrypt_sample_test.go` and `decrypt_bounds_test.go` ported; decrypted fragments equal Go's bytes on the oracle set |
| 7 | **Close-out** | A local-only check against a real ALAC file from the cache (never committed), a `cargo-fuzz` target for box decoding, the Windows run, the ledger, the list of mp4 features still missing for `fairplay` and `aacstream` (CENC CTR decrypt, `DecodeFile`, lazy mdat, `InitProtect`, `EncryptFragment`) | none | all 26 `alacstream` rows closed; the deferred list is written down |

Order: 0, 1, 2, 3, 4, 5, 6, 7. Chunks 2 and 3 are independent and either can go first. A chunk is small enough
to finish in one sitting: 1 and 5 are the lightest, 4 is the heaviest (trun alone is about 300 lines of Go).

Known traps, from reading the fork:
- encoders write fixed sizes (mvhd 108 or 120 bytes, tkhd 92 or 104, mdhd 32 or 44) whatever the input held;
- a container's children are read until the size matches and an overshoot is an error, not a truncation;
- `senc` cannot be parsed without the IV size from `tenc` and the `saiz` box, so it is parsed lazily;
- `trun.data_offset` is adjusted by the bytes removed when encryption boxes are dropped;
- Rust's empty `f64` sum is -0.0 (Go's is 0), which bit `hls` once already.

## Known limit: leaf boxes the engine never touches

The fork decodes dozens of leaf boxes (hdlr, smhd, dinf, stts, stsc, stsz, stco, ...) into typed structs, reads
only what it understands from each, and walks the next box from there. This port keeps the ones it does not
modify as raw bytes sized by their header. For well-formed input the two agree byte for byte (checked on 700
generated init segments); for a corrupt header or body *inside* such a leaf they can read a damaged file
differently, one erroring where the other carries on. The oracle therefore damages only boxes the port models.
Apple's streams are well formed, and a damaged stream fails in either engine; a leaf gains a typed decoder here
only if a later chunk needs to modify it.

## Known limit: two decode paths in the fork

`DecodeBox` reads a top-level `moov` and a sample entry's body into memory and decodes boxes from that slice, with
strict size checks. For a top-level `trak`, `mdia`, `minf`, `stbl`, `stsd`, `mvex`, `sinf`, `schi` (and the
children of a top-level sample entry) it instead reads children straight from the stream, which is more forgiving
about a short or oversized body. The engine meets those boxes only inside `moov` (or `moof`, checked in chunk 4),
so this port has the strict slice path only, and the oracle wraps `sinf` the way a stream has it.

## Chunk 4 notes: fragments

- `uuid`, `emsg` and `prft` boxes stay raw bytes (no engine path reads them); a PIFF `senc` inside a `uuid` box is
  not recognised.
- The fork slices sample data with `mdat.Data[lo:hi]`, which Go allows up to the slice's *capacity*, so a sample
  that runs past the end of the `mdat` data reads spare zeroed capacity instead of failing. This port fails.
  The oracle marks such cases and the test skips them.
- `trun` and `moof` encoding where the fork panics (a `trun` with a data-offset flag and a zero offset, a `moof`
  without a `traf`) return an error here.
- `Fragment::encode` sets a single run's data offset to the size of the `moof` plus the `mdat` header, and leaves
  several runs (the 11-run ALAC shape) alone, as the fork does.

## Status: chunks 0-7 done

All eight chunks are in. `adam-mp4` ports the boxes below; `adam-alacstream` ports all of `utils/alacstream`
(27 of 27 ledger rows closed). The oracle (`utils/alacstream/mp4_compat_test.go`) records 4,812 framing streams,
2,100 init segments, 8,800 encryption boxes, 1,800 encrypted init transforms, 1,800 fragments and 4,050 decrypted
fragments; every one agrees. A real 9.8 MB fMP4 from the local cache (init plus 30 fragments) also agrees, checked
with `TestRealMP4Summary` and the ignored `real_mp4_matches_go` (never run in CI; no file is committed). A
`cargo-fuzz` target, `mp4_streams`, drives the whole path (about 280,000 runs, no crash).

Modelled boxes: ftyp, free, skip, mdat, moov, mvhd, trak, tkhd, mdia, mdhd, minf, stbl, stsd, the audio sample
entries (mp4a, ec-3, ac-3, ac-4, enca, Opus, mha1/2, mhm1/2), mvex, trex, sinf, frma, schm, schi, tenc, pssh, sbgp,
sgpd (seig, roll, rap, alst, unknown entries), saiz, saio, senc, moof, mfhd, traf, tfhd, tfdt, trun. Everything
else is raw bytes.

## Not ported yet (needed by `fairplay` and `aacstream`, so by Phase 4)

- `VisualSampleEntry` (`encv`, `avc1`, `hvc1`, ...) and `DecryptInit` for video tracks; today `decrypt_init`
  returns an error on an `encv` entry.
- CENC CTR decryption (`CryptSampleCenc`, `DecryptFragment` in `mp4`) used by the AAC and music-video path.
- `DecodeFile`, `File`, `MediaSegment`, lazy `mdat` decoding and `ReadData`/`CopyData`.
- `emsg`, `prft` and `uuid` (PIFF `senc`) as typed boxes; `ParseReadSenc`; `OptimizeTfhdTrun`;
  `AddFullSampleToTrack`, `GetSampleInterval`; the sample-flag helpers.
- Builders used only by tests: `InitProtect`, `EncryptFragment`, `EncryptSampleCbcs`, `CreateTrun`-based
  multi-track fragments (single-track `Fragment::create` is in).
