# Phase 3: the Apple clients

`ampapi`, `lyrics` and `apple` are ported, with the Go engine recording what it does and the Rust tests replaying it
(`testdata/compat/{ampapi,lyrics,apple}`). Each fixture is written by a Go test:

```sh
ADAM_COMPAT_WRITE=/tmp/fixtures go test ./utils/ampapi ./utils/lyrics ./core/apple -run TestCompatWrite
```

| Crate | Fixtures | What they pin |
|---|---|---|
| `ampapi` | `decode` (2,800 random documents), `calls` (3,000 calls with scripted replies) | every response type's JSON in and out; the URL, query and headers of every fetcher; pagination and its errors |
| `lyrics` | `convert` (5,000 documents), `soup` (30,000 malformed ones), `reply` (30,000 JSON replies), `times`, `fetch` (600 calls) | the TTML to LRC/SRT/VTT conversion with etree's own parsing, Go's XML and JSON error text, the request |
| `apple` | `web` (4,000 webplayback replies), `fmt` | the webplayback request and reply handling, the log lines, the duration and variant helpers |

## How it is built

- **`ampapi` types are generated.** `scripts/gostructs.go` reads the Go structs and writes `crates/ampapi/src/types.rs`
  (tag names and order kept, nested anonymous structs named by path, `null` and a missing key giving the zero value,
  a nil slice writing `null`). Run it again when a Go struct changes; do not edit the output.
- **`core::jsontree`** is a reader for Go's `json.Unmarshal` where the engine depends on it: a port of the scanner's
  state machine for its error text (the toolchain's `encoding/json` reports string and escape errors in the
  `jsonwire` wording, and the fixtures say so), Go's unquoting, and Go's field matching (exact name or case-insensitive).
- **`lyrics` has its own XML reader.** `crates/lyrics/src/xml.rs` ports `encoding/xml`'s `RawToken` (Strict, no
  entities, any declared encoding accepted as it is) and etree v1.3.0's tree, and the handful of etree queries the
  conversion makes (`FindElements("//p")` is breadth first, `.//text[@for='k']` too). The name tables are generated
  from Go's source, and `unicode.IsDigit` from Go's tables.
- **`apple` depends on FairPlay only through the `fairplay::FairPlay` trait.** The licence, the segment sources and
  the CBCS key warm-up belong to the DRM phase; their crate implements the trait. The tests use a fake.
- **`adam-http` gained `HttpClient::post`** (the webplayback call), with Go's redirect rules for a POST (301 to 303
  become a GET without the body headers, 307 and 308 keep the POST).
- **`core::wrap`** is `fmt.Errorf("...: %w", err)`: the text reads like Go's and `core::is` still finds the cause.

## Differences from Go, on purpose

- A reply that is the JSON text `null` is an error where Go dereferences a nil pointer and panics (`GetAlbumResp`,
  `GetPlaylistResp`) or returns `nil, nil` (`GetSongRespContext`, `GetMusicVideoRespContext`, `GetContext`).
- Duplicate keys in one JSON object keep the last value; Go merges arrays element by element.
- A string with invalid UTF-8 in a JSON document: Go decodes it with U+FFFD (the lyrics reply does the same);
  `ampapi` reads its bodies with `serde_json`, which refuses them, and a lone UTF-16 surrogate escape is refused too.
  Apple's replies hold neither.
- `ampapi` matches object keys case-sensitively; Go also matches other letter cases.
- `%q` in `invalid TTML time` and the XML version error treats a few unassigned or format characters as printable
  that Go escapes (`core::goquote::is_print` lists what is handled).
- `describeVariants` sorts stably; Go's `sort.Slice` is only stable up to twelve entries.
- Logging goes to stderr without Go's timestamp.
- The lyrics client sends `User-Agent: Go-http-client/1.1` itself, since Go's transport adds it when a request sets
  none and `adam-http` would otherwise send its own.

## Left for later phases

- `GetToken`, the catalog fetchers and the webplayback call run on `adam-http`'s worker-thread client. The server
  phase gives them the same `Context` the request carries.
- The real FairPlay seam: `LicenseProvider`, `HLSSeekableSource`, `HLSMVVideoSource`, `CBCSSeekableSource`,
  `WarmCBCSKey`, `FirstAudioKeyURI`. Their Go tests count against the DRM phase.
