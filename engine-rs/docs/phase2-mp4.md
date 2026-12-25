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

## Leaf boxes and the two decode paths

The fork decodes each leaf box by what it understands and walks on from there, and it has two ways to read a
container: from memory (`moov`, `moof`, and everything inside them) and child by child from the stream (a
top-level `trak`, `sinf`, `traf`, and so on, and the children of a top-level sample entry). Both are ported:

- the init segment's leaf boxes are typed (`hdlr`, `smhd`, `vmhd`, `nmhd`, `sthd`, `dinf`, `dref`, `url `, `stts`,
  `stsc`, `stsz`, `stco`), and the oracle damages them too, so a corrupt header inside one reads as Go reads it;
- the stream path is ported for `trak`, `mdia`, `minf`, `stbl`, `stsd`, `mvex`, `sinf`, `schi`, `traf`, `dinf`,
  `dref` and top-level sample entries, and 14,080 box streams (including whole top-level `trak` trees) agree.

Also typed now: `btrt`, `edts`/`elst`, `stss`, `ctts`, `co64`, `mehd`, and the visual sample entries (`avc1`, `hvc1`,
`encv`, ...). Leaf boxes with no typed port stay raw bytes, sized by their header: the codec configuration boxes
(`esds`, `dac3`, `dec3`, `dac4`, `dOps`, `mhaC`, `avcC`, `hvcC`, `av1C`, `vpcC`, `vvcC`), the picture boxes (`pasp`,
`clap`, `colr`, `SmDm`, `CoLL`) and the metadata and index boxes (`udta`, `meta`, `ilst`, `ludt`, `tref`, `mfra`,
`sidx`, `styp`, `elng`, `sdtp`, `subs`, `emsg`, `prft`, `uuid`). For well-formed input they re-encode identically
(checked on the real file); inside a corrupt one this port and the fork could read differently, and the oracle does
not damage them. The engine copies them and never reads their contents.

## Reading past the end of an `mdat`, and where the fork panics

- A sample that reaches past the end of the `mdat` data: the fork slices `data[lo:hi]`, which Go allows up to the
  slice's capacity, and the bytes between length and capacity are zeros. That capacity follows from how the body
  was read (`io.ReadAll`, which since Go 1.26 returns a slice sized by the allocator's size classes), so it is
  computed here (`goalloc.rs`: 512 bytes for a body up to 480, else the size class, or a whole number of 8 KiB
  pages above 32 KiB). Such samples read as the fork reads them, zeros included, and decrypt in place the way the
  fork does (the zeros take part in the exchange with the key service). 851 recorded cases agree. This depends on
  the Go version the engine is built with; the oracle will show it if a newer one changes the allocation.
- Where the fork panics (a `trun` with the data-offset flag and a zero offset, a `moof` without a `traf`, a `sinf`
  without `frma` or `schm`, a track with no sample entry where `IsEncrypted` indexes `Children[0]`) this port
  returns an error. A panic ends the Go process (nothing in these paths recovers), so it is not behaviour a
  client can depend on, and the Rust pipeline turns a panic into an error anyway. The oracle records such cases
  as errors and they agree.

## Chunk 4 notes: fragments

- `uuid`, `emsg` and `prft` boxes stay raw bytes (no engine path reads them); a PIFF `senc` inside a `uuid` box is
  not recognised.
- `Fragment::encode` sets a single run's data offset to the size of the `moof` plus the `mdat` header, and leaves
  several runs (the 11-run ALAC shape) alone, as the fork does.

## Status: chunks 0-7 done

All eight chunks are in. `adam-mp4` ports the boxes below; `adam-alacstream` ports all of `utils/alacstream`
(27 of 27 ledger rows closed). The oracle (`utils/alacstream/mp4_compat_test.go`) records 4,812 framing streams,
2,100 init segments (with the second-tier leaf boxes), 14,080 box streams (encryption boxes and whole top-level trees), 1,800 encrypted init transforms, 1,800 fragments, 4,050 decrypted
fragments 900 local-key decryptions, and 150 streams the fork encrypted itself (`InitProtect`, `EncryptFragment`) that decrypt back to the clear
samples in both engines; every one agrees. A real 9.8 MB fMP4 from the local cache (init plus 30 fragments) also agrees, checked
with `TestRealMP4Summary` and the ignored `real_mp4_matches_go` (never run in CI; no file is committed). A
`cargo-fuzz` target, `mp4_streams`, drives the whole path (about 280,000 runs, no crash).

Modelled boxes: ftyp, free, skip, mdat, moov, mvhd, trak, tkhd, mdia, mdhd, minf, hdlr, smhd, vmhd, nmhd, sthd, dinf,
dref, url, stts, stsc, stsz, stco, stbl, stsd, the audio sample
entries (mp4a, ec-3, ac-3, ac-4, enca, Opus, mha1/2, mhm1/2), mvex, trex, sinf, frma, schm, schi, tenc, pssh, sbgp,
sgpd (seig, roll, rap, alst, unknown entries), saiz, saio, senc, moof, mfhd, traf, tfhd, tfdt, trun. Everything
else is raw bytes.

## Phase 4 pieces that are in

- `VisualSampleEntry` and `DecryptInit` for `encv` tracks.
- Decryption with a key held here: `crypt_sample_cenc` (AES-CTR), `decrypt_sample_cbcs`, `Traf::parse_read_senc`
  and `decrypt_fragment`, for the AAC and music-video path. 900 generated protected init segments (audio and video,
  cenc, cbcs and an unsupported scheme, IVs and subsamples, a short key now and then) agree with the fork.

## Whole files

`decode_file`, `decode_file_lazy` (an `mdat` keeps only its size; `Mdat::read_data` and `copy_data` fetch bytes
from the reader), `File`, `MediaSegment`, the start-on-moof flag, and encoding in both modes (segments, or the
boxes in file order) are ported; 1,980 generated and damaged files agree, including which box lives where (the
fork shares one box between a file's list and its fragment, so encoding a fragment changes what the list
writes). `sidx` and `mfra` boxes (DASH on-demand and ISM files) and the ISM decode flag are not ported: a file
that has one is refused. The engine reads boxes one at a time (`ReadInitSegment`, `ReadNextFragment`) and does
not call `DecodeFile`; only its tests do.

## Not ported

- `OptimizeTfhdTrun`, `AddFullSampleToTrack`, `GetSampleInterval`, the sample-flag helpers and the test-only
  builders (`InitProtect`, `EncryptFragment`, `EncryptSampleCbcs`).
