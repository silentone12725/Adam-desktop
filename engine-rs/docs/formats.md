# Persistent file formats of the Go engine

Specification for the Rust port: the Rust engine must read and write every on-disk file exactly as the Go engine
does. Everything below is derived from reading the Go code; each claim cites `file:line`. All paths in citations are
relative to `engine/` unless they start with `electron/` or `drm/`. Line numbers refer to commit `5fee749` (tip of
`rust-engine`, equal to `nightly`).

Important base-branch note: `main` does **not** contain the device-identity feature (`core/drm/identity*.go`,
`cmd/handlers_identity.go`) or the loopback-cert publishing; they exist on `nightly`/`rust-engine`. This document
describes `nightly`.

Where the Go code is ambiguous or only a comment says something, this document says so ("Ambiguity"). Section 15
collects them. Where a file is written by something that is not Go (the C DRM wrapper, Apple's Android libraries,
Electron main), the Go side's view of it is specified and the other writer is named; the C/JS code was only read to
name the writer, not to specify the format.

Conventions: "0600" etc. are the mode arguments passed to the Go call (subject to umask on creation; on Windows
file modes are not enforced, see section 12). "Atomic" means temp file in the same directory plus `rename`.
"Opaque" means the Go engine never parses the content.

---

## 0. Overview tree

```
$CONFIG = appdir.Config()   (Linux: $XDG_CONFIG_HOME|~/.config  + /adam;  Windows: %AppData%\adam)
$CACHE  = appdir.Cache()    (Linux: $XDG_CACHE_HOME |~/.cache   + /adam;  Windows: %LocalAppData%\adam)

$CONFIG/eq.json                         AutoEQ settings (reader only reachable from unwired core/ffmpeg)   §8
$CONFIG/hrtf.wav                        optional user HRTF (read only)                                       §8
$CONFIG/adamplay/device_private_key     Widevine identity (PEM)                                              §11
$CONFIG/adamplay/device_client_id_blob  Widevine identity (protobuf)                                         §11
$CONFIG/widevine/..., $CONFIG/../musickit-sdk-linux/widevine/...  legacy identities (read only)             §11
$CONFIG/export-folders.txt              written by Electron, read by engine (ADAM_EXPORT_PICKED)             §9
$CONFIG/engine-data/config.yaml         engine cwd + config (Electron writes it)                             §7
$CONFIG/engine-data/loopback-cert.{pem,sha256}   written by engine (ADAM_LOOPBACK_CERT_DIR)                 §10
$CONFIG/drm/files/   = DRM "baseDir" (config.yaml: drm-base-dir)                                             §3-4
$CONFIG/drm/identities/<16hex>/...      saved identities (sibling of baseDir)                                §3
$CONFIG/drm/rootfs/system/lib64         Apple libs (sibling of baseDir; not a Go-written format)

$CACHE/library.enc, library.key         library cache                                                        §2
$CACHE/playback/{asset}-{qual}.m4a(.tmp), .alac_ver                                                          §5
$CACHE/engine/segments/xx/<64hex>       AAC segment cache                                                    §6
$CACHE/engine/mv-segments/xx/<64hex>    MV segment cache                                                     §6
$CACHE/engine/mv-dec/*.enc              legacy, nothing writes it                                            §6
$CACHE/engine/mv-prefs.json             MV cache prefs                                                       §6
$CACHE/autoeq/*.json, $CACHE/hrtf/*     (unwired)                                                            §8
```

The paths outside `$CONFIG/$CACHE` (config.yaml in cwd, DRM base dir, export dirs, Cavern `Save.dat`) are explained in
the respective sections.

---

## 1. Directory resolution (`internal/appdir`)

### 1.1 Roots

`appdir.Config()` / `appdir.Cache()` (`internal/appdir/appdir.go:22,25`) are memoised per process (`appdir.go:16-19,
51-64`) and return `<root>/adam` (`Name = "adam"`, `appdir.go:12`).

`root(cache)` (`appdir.go:27-49`):
1. `os.UserCacheDir()` / `os.UserConfigDir()`. Per the Go standard library (`os/file.go`, Go 1.27 toolchain here;
   `go.mod` says `go 1.26.0`, `go.mod:3`):
   - Linux/Unix: `$XDG_CACHE_HOME` / `$XDG_CONFIG_HOME` if non-empty **and absolute** (relative value is an error);
     else `$HOME/.cache` / `$HOME/.config`; error if `$HOME` empty.
   - Windows: `%LocalAppData%` (cache) / `%AppData%` (config); error if empty.
   - macOS: `$HOME/Library/Caches` / `$HOME/Library/Application Support`.
2. If that errors or yields `""`: `os.UserHomeDir()` then `<home>/.cache` or `<home>/.config` (`appdir.go:38-48`).
3. If there is no home either: `appdir.PrivateTemp()` (the root itself becomes that directory), else
   `<os.TempDir()>/adam-unavailable` (`appdir.go:39-43`).

`PrivateTemp()` (`internal/appdir/private.go:14-26`): `<os.TempDir()>/adam-<os.Getuid()>`; `mkdir 0700`; used only if it
is a real directory (Lstat, not a symlink), `perm&0o077 == 0`, and owned by the current uid
(`private.go:27-30`, `private_unix.go`; on Windows `ownedByUser` is always true, `private_windows.go`); otherwise
`os.MkdirTemp("", "adam-")` (random name, 0700). **Windows: `os.Getuid()` returns -1, so the name is `adam--1`.**

### 1.2 Legacy directory merge (first call of `Config()`/`Cache()` per kind)

`resolve()` (`appdir.go:51-64`): `dir = root/adam`; then for each legacy name **in order** `["apple-music-linux", "aml"]`
(`appdir.go:14`) calls `merge(root/<old>, dir)`. This runs once per process per kind (config and cache separately),
under the mutex, on first use.

`merge(src, dst)` (`appdir.go:69-95`):
1. `Lstat(src)`; stop unless it exists and is a directory (a symlink to a directory is **not** a directory for Lstat:
   `fi.IsDir()` is false for symlinks, so legacy symlinks are ignored).
2. If `Lstat(dst)` says not-exists: `MkdirAll(parent(dst), 0700)` then `Rename(src, dst)`; if both succeed, done.
3. Else/fallback: `MkdirAll(dst, 0700)` (stop on error); `ReadDir(src)`; for each entry: if `Lstat(dst/<name>)` is
   not-exists → `Rename(src/<name>, dst/<name>)` (error ignored); else if the entry is a directory → recurse
   `merge(src/<name>, dst/<name>)`. Files existing on both sides: **the dst copy wins, the src copy stays**.
4. Finally `os.Remove(src)` (succeeds only if empty).

`appdir.MoveInto(old, new)` (`appdir.go:99-109`): no-op if `new` exists (Lstat) or `old` does not; else
`MkdirAll(parent(new), 0700)` then `Rename(old, new)` (error ignored). Used for relocating caches that used to live
directly under the OS cache root: `engine/segments`, `engine/mv-segments` (`utils/aacstream/cache.go:58-62`) and
`engine/mv-dec` (`utils/aacstream/mvcache_dec.go:36-38`). Those calls use `os.UserCacheDir()` **directly** (not the
appdir fallback), skipped if it errors.

Rust must replicate: names, order, no-overwrite semantics, rename-whole-dir fast path, errors ignored.

### 1.3 Locations not under appdir

| Item | Resolution | Cite |
|---|---|---|
| `config.yaml` | relative path `"config.yaml"` = engine **working directory** (Electron sets `cwd: ENGINE_DATA_DIR = $CONFIG/engine-data`, `electron/main.mjs:368,497`) | `cmd/main.go:26` |
| DRM `baseDir` | `cfg.DRMBaseDir` (yaml `drm-base-dir`) else `<drmBinaryPath>/files` else `<PrivateTemp>/adam-drm/files`; `drmBinaryPath` = yaml `drm-binary-path`, else `abs("drm")` relative to cwd if it exists | `cmd/apiserver.go:550-584` |
| DRM `drmDir` (libdrm_client.so dir; `files/` default) | `drmBinaryPath` else `<PrivateTemp>/adam-drm` | `cmd/apiserver.go:578-584`, `core/drm/adamplay_backend.go:206-210` |
| Apple libs `lib64Dir` | `parent(baseDir)/rootfs/system/lib64` | `adamplay_backend.go:288,561` |
| Saved identities dir | `parent(baseDir)/identities` | `core/drm/identity.go:132` |
| Export folder allow-list | env `ADAM_EXPORT_ROOTS`, `ADAM_EXPORT_PICKED` | `cmd/apiserver.go:1105-1137` |
| Loopback cert dir | env `ADAM_LOOPBACK_CERT_DIR` | `cmd/tlslocal.go:23`, `cmd/apiserver.go:836` |
| Widevine identity | env `ADAM_ADAMPLAY_DIR`, else `$CONFIG/adamplay` | `utils/aacstream/cdm/identity.go:28-33` |
| Cavern `Save.dat` | `$HOME/.config/Cavern/Save.dat` (literal `.config`, ignores XDG and appdir) | `core/cavern/cavern.go:37,72-75` |
| Default export dir | `$XDG_MUSIC_DIR/Adam-Downloads`, else `<home>/Music/Adam-Downloads` (`home` = `os.UserHomeDir()`, else `user.Current().HomeDir`, else `os.TempDir()`) | `core/export/template.go:220-241`, `core/export/fs.go:20-29` |
| SOFA input | `/usr/share/libmysofa/MIT_KEMAR_normal_pinna.sofa` (read only) | `core/ffmpeg/hrtf.go:32` |

---

## 2. Library cache: `library.enc` / `library.key` (`core/library`)

Directory: **`$CACHE` itself** (`~/.cache/adam`), not `playback/`. The server does `MkdirAll($CACHE, 0700)` then
`library.New($CACHE)` (`cmd/apiserver.go:679,702-704`). `New` sets `keyPath = <dir>/library.key`,
`encPath = <dir>/library.enc` (`core/library/library.go:81-102`). Writer/reader: only `core/library`
(`Ingest`/`SetPlaylistTracks` call `saveAsync`, `core/library/ingest.go:83`, `queries.go:268`; `New` calls `load`).
In-memory SQLite is **not** persistent (`library.go:81-98`); only the encrypted dump is.

### 2.1 `library.key`

- Exactly **32 raw random bytes** (`crypto/rand`), no newline, no encoding (`library.go:136-190`).
- Read: `os.ReadFile`; length must be exactly 32, otherwise error "key file wrong length … delete … to reset" and the
  key is **not** regenerated (`library.go:145-153`). Any read error other than not-exist is fatal for the store and
  never mints a key (`library.go:163-166`).
- Create (only when `ErrNotExist`): write to `os.CreateTemp(dir, ".library.key.*")` (mode 0600 by `CreateTemp`),
  close, then `os.Link(tmp, library.key)` (hard link, `library.go:169-190`); `defer os.Remove(tmp)`. If `Link` fails
  (typically because another process created it first) it re-reads the file and uses that; if re-read also fails
  returns error. **There is no rename fallback** (unlike `device-id`). No fsync.
- The key is cached in memory after first load (`keyMu`).
- When the key is loaded lazily: on first `encrypt`/`decrypt`, i.e. at `load()` only if `library.enc` exists,
  else at first save.

### 2.2 `library.enc`

Byte layout: `nonce(12) || AES-256-GCM ciphertext || tag(16)`, key = `library.key`, **AAD = none (nil)**
(`library.go:192-231`; `gcm.Seal(nonce, nonce, plain, nil)` with standard 12-byte nonce from `crypto/rand`; minimum
length check `len(data) < NonceSize` only, `library.go:225-227`).

Plaintext = `json.Marshal(diskCache)` (compact, `library.go:377`):

```go
type diskCache struct {                       // library.go:237-245
    Version   int                        `json:"version,omitempty"`
    Songs     []SongInfo                 `json:"songs"`
    Albums    []AlbumInfo                `json:"albums"`
    Playlists []PlaylistInfo             `json:"playlists"`
    PlTracks  map[string][]PlaylistTrack `json:"playlistTracks"`
    SyncedAt  time.Time                  `json:"syncedAt"`
    Revision  string                     `json:"revision,omitempty"`
}
SongInfo     {lid, cid?(omitempty), name, artist, album, albumId?(omitempty), ms, track?(omitempty), disc?(omitempty)}   // library.go:30-40
AlbumInfo    {lid, cid?, name, artist, trackCount}                                                                        // :43-49
PlaylistInfo {lid, name, trackCount}                                                                                      // :52-56
PlaylistTrack{lid, cid?}                                                                                                  // :59-62
```

Field order in the JSON object is the struct order. Facts the Rust reader/writer must honour:
- Go `json.Marshal` emits `null` for a nil slice (`"songs":null`) and `{}` for the always-non-nil playlist-tracks map
  (`queries.go:112-135`). Go's decoder accepts `null`, `[]` or absent for every array. The Rust reader must accept all
  three; the Rust writer may emit `[]` (Go accepts it).
- Go `json.Marshal` HTML-escapes `<`, `>`, `&`, U+2028, U+2029 as `<` etc. Not required for compatibility (Go's
  reader accepts any valid JSON); plaintext need not be byte-identical because the nonce is random anyway.
- `syncedAt` is `time.Time`: marshalled as RFC 3339 with nanoseconds if non-zero (the value comes from parsing the
  `synced_at` meta string, which has second precision, so no fraction in practice), zero value `"0001-01-01T00:00:00Z"`.
  The meta string itself is `time.Now().Format(time.RFC3339)` in the **local zone** (`ingest.go:66`, `queries.go:139-150`),
  so offsets like `+01:00` occur. Reader must parse RFC 3339 with offsets (and fractional seconds).
- `playlistTracks` map key = playlist id; value order = position order (`ORDER BY playlist_id,position`,
  `queries.go:116`); position on reload is the slice index (`library.go:314-320`).
- `songs`/`albums`/`playlists` arrays have **no ORDER BY** (`queries.go:37-62,63-83,86-110`): order is SQLite rowid
  order. Order is semantically relevant in one place: `SongsByAlbum` orders by `disc_number, track_number, rowid`
  (`queries.go:205`), so file order is the tiebreak. The Rust loader must preserve array order when it builds its
  tables. Duplicate `lid`s collapse (`INSERT OR REPLACE`, `library.go:287-326`): last one wins.
- `revision` is only restored into meta when non-empty (`library.go:316-322`).

### 2.3 Versioning

`cacheFormatVersion = 1` (`library.go:235`). Written as `"version":1`. On load: `Version > 1` → log and **ignore the
file** (no deletion, no rewrite until the next save, which will overwrite it) (`library.go:265-268`). `Version` 0 or
absent (older files) is accepted. Unknown JSON fields are ignored (default decoder).

### 2.4 Load / failure behaviour (to reproduce)

`load()` (`library.go:247-285`): missing file → silently empty; decrypt error → log, **ignore (file stays)**; JSON error →
log, ignore; transaction error → ignore. A wrong/regenerated key therefore leaves an unreadable `library.enc` that is
replaced at the next successful save.

### 2.5 Save

`save()` (`library.go:335-396`): serialised by `saveMu` (in-process only; **no cross-process lock**; the session lock of
§4 only protects the DRM dir). Refuses to write if any table's dumped row count differs from `COUNT(*)` inside the
same read transaction (`library.go:359-376`). Then `tmp = library.enc + ".tmp"` (fixed name), `os.WriteFile(tmp, enc, 0600)`
(no fsync), `os.Rename(tmp, encPath)`, remove tmp on rename error. `saveAsync` runs it in a goroutine (`library.go:327-333`).

Windows: `os.Rename` replaces; `os.Link` works on NTFS (no fallback if the filesystem has no hard links).

---

## 3. Device identity

All under the DRM `baseDir` (`$CONFIG/drm/files` when launched by Electron, §1.3). Source: `core/drm/deviceid.go`,
`core/drm/identity.go`, `core/drm/identity_bundle.go`, `core/drm/identity_change.go`, `cmd/handlers_identity.go`.

### 3.1 `device-id`

- Content: 16 lowercase hex digits + `"\n"`. Validation regexp `^[0-9a-f]{16}$` after `strings.TrimSpace`
  (`deviceid.go:77,102`). So a file with trailing spaces/CRLF is valid; uppercase is **not** (treated as absent).
- Generation (`androidID`, `deviceid.go:99-148`): read; if valid return it. Otherwise:
  - if `<baseDir>/session-ready` exists (`Stat` ok): the id is the fixed legacy id `dc28071e981c439e` (`deviceid.go:20,106-108`)
    — an existing session keeps the shared old Android ID;
  - else 8 bytes from `crypto/rand`, hex-encoded.
  - `MkdirAll(baseDir, 0700)`; `os.CreateTemp(baseDir, "device-id.tmp-*")`; write `id+"\n"`; `Chmod(0600)`; close; then
    **`os.Link(tmp, path)`**: if link fails and the existing file is valid, return the existing id (race loser adopts the
    winner); if no hard links / file unusable → `os.Rename(tmp, path)` fallback; `defer os.Remove(tmp)`. No fsync.
- Deleted by sign-out scope `device` ("Forget This Device"), not by `account` (`logout_files.go:147-154`).
- Used in the device string: `Music/4.9/Android/<release>/<model>/7663313/en-US/en-US/<androidID>`
  (`deviceid.go:19,87-97`). The default-profile prefix is literal `Music/4.9/Android/10/Samsung S9/7663313/en-US/en-US/`.

### 3.2 `device-profile`

- Content: one line, a preset name (lowercase) or a free model text, written with trailing `"\n"` by `SetPreset` and by
  `restore` (`identity.go:500,526`) via `writePrivate` (§3.3.4: temp `.w-*`, chmod 0600, fsync, rename).
- Resolution (`deviceProfileValue`/`deviceProfileOf`, `deviceid.go:53-75`): env `ADAM_DEVICE_PROFILE` (`TrimSpace`,
  non-empty) wins and is flagged `fromEnv`; else `TrimSpace(file content)`. Then: `deviceProfiles[strings.ToLower(v)]` →
  preset; else if `modelRe` matches `v` (`^[A-Za-z0-9][A-Za-z0-9 ._-]{0,39}$`, `deviceid.go:50`) → `{release "10", model v}`;
  else default `{10, "Samsung S9"}`.
- Presets (`deviceid.go:40-47`): `samsung-s9 {10,"Samsung S9"}`, `pixel-8 {14,"Google Pixel 8"}`,
  `oneplus-11 {14,"OnePlus CPH2449"}`, `moto-edge-40 {14,"motorola edge 40"}`, `xiaomi-13 {13,"Xiaomi 2211133G"}`,
  `nothing-2 {13,"Nothing A065"}`. `PresetNames()` = sorted, with `samsung-s9` swapped to index 0 (`identity.go:148-161`).
- Not removed by any sign-out ("not a device file", `deviceid.go:23-25`).
- When the profile is the default (release 10, model Samsung S9) the string uses the constant prefix; otherwise
  `"Music/4.9/Android/" + release + "/" + model + "/7663313/en-US/en-US/" + id` (`deviceid.go:92-96`). Same output either way.

### 3.3 Saved identities `identities/<id>/`

Directory: `filepath.Join(filepath.Dir(baseDir), "identities")` (`identity.go:132`); created `MkdirAll 0700` on first save
(`identity.go:396`). Constants (`identity.go:27-39`): `MaxSavedIdentities = 10`, `maxIdentityLabel = 40`,
`maxIdentityFile = 64 KiB (65536)`, `maxMetaBytes = 4 KiB (4096)`, `copyAttempts = 5`.

#### 3.3.1 Layout

`identities/<id>/` with `<id>` = 16 lowercase hex (8 random bytes, `identity.go:399`; validated `^[0-9a-f]{16}$`,
`identity.go:59`). Contents: `meta.json` plus any of the identity files that existed: `device-id` (required),
`adi.pb`, `IC-Info.sids`, `fsi.pdat` (`identityFileNames`, fixed order, `identity.go:55`). Every file 0600; each file
≤ 65536 bytes and must be a regular file (`readLimited`, `identity.go:262-283`). Directory created by
`os.MkdirTemp(identities, ".tmp-")` (0700), populated, then **`os.Rename(tmp, identities/<id>)`** (`identity.go:403-421`);
`defer os.RemoveAll(tmp)`. Leftover `.tmp-*` dirs after a crash are ignored by `List` (name regexp) and **never swept**.
Files are written with `writePrivate` (temp `.w-*` in the same dir, `Chmod 0600`, `Write`, `Sync`, `Close`, `Rename`,
`identity.go:429-452`; no directory fsync).

#### 3.3.2 `meta.json`

`json.Marshal(savedMeta{Format:1, Label, Profile, Created})` → compact, field order:
`{"format":1,"label":"…","profile":"…","created":"2026-12-05T10:11:12Z"}` (`identity.go:114-119,417`). `created` =
`time.Now().UTC().Format(RFC3339)`.

Reader `readSavedMeta` (`identity.go:242-259`): file ≤ 4096 bytes regular file; `json.Unmarshal` (unknown fields
ignored, duplicate keys last-wins); then **`format` must be exactly 1** (a newer or missing format makes the folder
"damaged": `List` skips it silently, `loadSaved` returns `ErrIdentityInvalid`); `label` must satisfy
`ValidateIdentityLabel` and equal itself (already trimmed); `profile` must satisfy `profileInfo` (preset name — case
insensitive on read — or model regexp). `created` is **not validated** on read (any string; used only for ordering).

`List()` (`identity.go:216-240`): for each entry that is a directory and matches the id regexp and reads OK; sorted by
`created` descending (string comparison), then `id` ascending. Display profile = `profileInfo(meta.Profile)` (lowercased
preset name, or model text).

#### 3.3.3 Label validation (`ValidateIdentityLabel`, `identity.go:73-95`)

`TrimSpace`; non-empty; `utf8.RuneCountInString ≤ 40`; valid UTF-8; every rune is: a single space (no two in a row), or
`unicode.IsLetter`, or `unicode.IsDigit`, or an ASCII character in `._-()'&+#@:`. Anything else (controls, format
characters, other punctuation) → `ErrIdentityLabel`. Uniqueness among saved identities is case-insensitive
(`strings.EqualFold`, `identity.go:389`). `add` also rejects an identity whose `device-id` content (trimmed) equals an
existing saved one → `ErrIdentityDuplicate` (`identity.go:392`) and a 11th identity → `ErrIdentityLimit`.

#### 3.3.4 Copying the active identity (`snapshotActive`, `identity.go:317-339`)

Ensures `device-id` exists (`androidID(base)`), then up to 5 times: read all four files twice (each file optional,
bounded to 64 KiB); accept only when both reads have equal digest; sleep 80 ms between attempts; else
`ErrIdentityChanged`. Digest = SHA-256 over, per name in fixed order, `"<name>:<present true|false>:<len>:"` + bytes
(`identity.go:303-313`).

#### 3.3.5 Restore (`identity.go:505-527`)

Used by `ChangeIdentity` after the wipe: `MkdirAll(base, 0700)`; for each of the four names: if present in the saved set
`writePrivate(base/<name>, bytes)` else `Remove` (ignore not-exist). Then, unless `ADAM_DEVICE_PROFILE` is set,
`writePrivate(base/device-profile, meta.Profile + "\n")`. `SetPreset(name)`: name must be an exact key of `deviceProfiles`
(lowercase), refused if env set; writes `device-profile` = `name+"\n"` (`identity.go:493-501`).

`Active()` (`identity.go:173-196`): `Registered` = any of `adi.pb`, `IC-Info.sids`, `fsi.pdat` exists (`Stat`);
`SavedAs` = id of the saved identity whose `device-id` (trimmed) equals the active one.

`Delete(id)` = `RemoveAll(identities/<id>)` after the id regexp check and `Stat` (`identity.go:455-466`).

### 3.4 Export bundle (`identity_bundle.go`)

A **zip file** (HTTP: raw bytes returned as `application/zip`; import takes base64, `cmd/handlers_identity.go:160-185`).

Constants (`identity_bundle.go:33-53`): `bundleManifestName = "manifest.json"`, `bundleCipherName = "identity.enc"`,
`MaxBundleBytes = 256<<10 = 262144`, `maxManifestBytes = 16<<10 = 16384`, `maxCipherBytes = 192<<10 = 196608`,
`MinPassphraseRunes = 10`, `maxPassphraseBytes = 256`, `kdfIterations = 600000`, `minKDFIterations = 200000`,
`maxKDFIterations = 2000000`, `saltBytes = 16`, `nonceBytes = 12`, `maxZipRatio = 200`.

#### 3.4.1 Writing (`buildBundle`, `identity_bundle.go:125-175`)

1. Passphrase check (`checkPassphrase`, :90-95): `RuneCount ≥ 10`, `len(bytes) ≤ 256`, valid UTF-8; else `ErrPassphrase`.
2. `profileInfo(profile)` must be ok; the manifest stores the **normalised** profile (lowercase preset name, or the model text),
   `model`, `release` (`profileInfo` returns `release "10"` for model text).
3. **Inner zip** = `writeZip(identityFileNames, files)`: entries in order `device-id`, `adi.pb`, `IC-Info.sids`, `fsi.pdat`
   (only those present), each **Deflate**.
4. `files` map in the manifest: for each present file, lowercase hex SHA-256 of its bytes.
5. Random 16-byte salt and 12-byte nonce (`crypto/rand`).
6. Manifest = `json.MarshalIndent(m, "", "  ")` — **2-space indented, no trailing newline**, fields in struct order
   (:62-83): `format`(1), `label`, `profile`, `model`, `release`, `created` (`time.Now().UTC().Format(RFC3339)`),
   `files` (object, **keys sorted** as Go sorts map keys), `kdf` {`name`:"pbkdf2-sha256", `iterations`:600000,
   `salt`: std base64 **with padding**}, `cipher` {`name`:"aes-256-gcm", `nonce`: std base64 with padding}.
7. Key = PBKDF2-HMAC-SHA256(password = passphrase bytes, salt, 600000 iterations, 32 bytes) (`pbkdf2.Key(sha256.New,…)`, :97-99).
8. `sealed = AES-256-GCM.Seal(nil, nonce, innerZip, AAD = the exact manifest bytes)` → ciphertext||tag(16) (:168).
9. **Outer zip** = entries `manifest.json` (Deflate) then `identity.enc` (**Store**; the ciphertext) (:169-174, :195-198).

`writeZip` (:187-211) uses `zip.FileHeader{Name, Method}` only. Verified by generating a sample with Go's `archive/zip`:
local header version-needed `0x0014` (20), general-purpose flags `0x0008` (data-descriptor bit; bit 11/UTF-8 not set for
ASCII names), method 8 or 0, DOS time/date **0**, CRC/sizes zero in the local header with a data descriptor
(`PK\x07\x08` + crc32 + compressed size + uncompressed size, 32-bit) after each entry, no extra fields, no comments;
central directory `version made by = 0x0014` (system 0 = FAT), external attributes 0; EOCD 22 bytes, no comment, no zip64.
The Rust writer must produce an archive the strict reader below accepts (it does not require the data-descriptor flag; it
only forbids bit 0 "encrypted" and non-UTF8 flag, extras, comments).

#### 3.4.2 Reading (`openBundle`, `identity_bundle.go:387-439`)

Every failure returns the single `ErrBundleInvalid`. Import first checks throttling (`Import`, :443-465): 5 failures within
1 minute (in-memory, per process, `identity.go:530-548`) → `ErrThrottled`; every `openBundle` failure counts.

`openBundle`:
1. Passphrase: `len(pass) == 0 || len(pass) > 256` → invalid. (**No minimum-length or UTF-8 check on import.**)
2. `readStrictZip(data, {manifest.json: 16384, identity.enc: 196608}, required both)`.
3. `parseManifest(raw)` (:337-384): `len(raw) ≤ 16384`; `rejectDuplicateKeys` (token-walk; any repeated key in any object
   or trailing data after the object → invalid); `json.Decoder` with **`DisallowUnknownFields`**; `format == 1`; `label` valid
   and unchanged by `ValidateIdentityLabel`; `profileInfo(profile)` ok **and returned profile == m.profile, model == m.model,
   release == m.release, release matches `^[0-9]{1,2}$`**; `created` parses as RFC 3339 (`time.Parse`); `kdf.name ==
   "pbkdf2-sha256"`, `200000 ≤ iterations ≤ 2000000`, `cipher.name == "aes-256-gcm"`; `salt`/`nonce` decode with
   `base64.StdEncoding.Strict()` to exactly 16 / 12 bytes; `files` has 1..4 entries, contains `device-id`, every key one of the four
   names, every value `^[0-9a-f]{64}$`.
4. Key derivation with the stored iteration count; `aead.Open(nil, nonce, outer["identity.enc"], manifestBytes)`; failure →
   invalid.
5. Inner `readStrictZip(inner, {each of 4 names: 65536}, required [device-id])`; number of inner entries must equal
   `len(manifest.files)`; for each entry the manifest must list it and `SHA-256` hex must match (constant-time compare);
   `device-id` content (trimmed) must match `^[0-9a-f]{16}$`.

`readStrictZip` (:215-282): total length `≥ 26` and `≤ MaxBundleBytes` (this limit also applies to the inner zip);
starts with `PK\x03\x04`; the last 22 bytes start with `PK\x05\x06` and bytes 20..21 (comment length) are 0; a zip64
locator signature `PK\x06\x07` 20 bytes before the EOCD → invalid; `zip.NewReader` must succeed; archive comment empty;
`len(files) ≤ len(limits)` and `≥ len(required)`. Per entry: name in the allowed set, valid UTF-8 and not `NonUTF8`;
no duplicates; regular file only (no dir/symlink); method Store or Deflate; flag bit 0 (encrypted) clear; **no extra field;
no comment**; `UncompressedSize64 ≤ limit` and `CompressedSize64 ≤ limit+1024`; ratio `uncompressed/compressed ≤ 200` when
compressed > 0; entries must not overlap (`DataOffset() ≥ previous end`); decompressed length (read with a `limit+1` cap)
must equal the header's uncompressed size. All required entries must be present.

`Import` then picks a label: if taken (case-insensitive) tries `"<label> (n)"` for `n = 2..99` (label truncated by runes
so the result ≤ 40 runes, `TrimSpace`d before the suffix); then `add(label, m.Profile, files)` (§3.3, includes the limit
and duplicate-id checks) (:452-464).

### 3.5 `identity_change.go`

No file format of its own. `ChangeIdentity(ctx, apply)` (`identity_change.go:36-52`) requires signed-out state, sets the
signing-in guard, and calls `signOutWith(scopeDevice, apply)` (`signout.go:173-270`): it records a **device**-scope
logout marker (§4.3), stops the backend, deletes account+device files, then runs `apply` (restore or set-preset) **before**
the gate reopens, so no session can start between the wipe and the new identity. `ADAM_DEVICE_PROFILE` makes presets
refuse (`ErrIdentityEnv`, `identity.go:497-499`).

---

## 4. DRM base directory (`baseDir`)

All names are in the directory returned by `DRMManager.BaseDir()`. Created `MkdirAll 0700` at several points
(`logout_files.go:122`, `adamplay_backend.go:215`, `sessionlock.go:37`, `deviceid.go:114`). The session lock additionally
`Chmod(dir, 0700)` on unix (`sessionlock.go:40`).

| File / dir | Writer | Go reader/deleter | Format and rules |
|---|---|---|---|
| `adi.pb`, `IC-Info.sids`, `fsi.pdat` | Apple's Android libs (via hybris) at sign-in | Go: `Stat` (identity `Registered`), read ≤64 KiB for save/export, delete on `device` scope, restore | Opaque binary. Listed in `deviceFiles` (`logout_files.go:147-154`) and `identityFileNames` (`identity.go:55`). |
| `device-id` | Go (§3.1) | Go | 16 hex + `\n` |
| `device-profile` | Go (§3.2) | Go | one line |
| `MUSIC_TOKEN` | C wrapper (`drm/private_file.h` open 0600, `O_TRUNC`, fchmod 0600; `drm/native/main.c:867`) and Go `RetryFairPlay` (`adamplay_backend.go:558`: raw token, **no newline**, `os.WriteFile 0600`, non-atomic) | `readFile` = `TrimSpace(content)` (`session.go:250-266`); removed on sign-out (`logout_files.go:139`) and at backend start if `session-ready` is missing (`adamplay_backend.go:378-381`) | Media-User-Token text. Reader falls back to the web token when empty/missing (`session.go:250-256`). |
| `STOREFRONT_ID` | C wrapper (`drm/native/main.c:723`) | `readFile` trimmed; `NormalizeStorefrontID` keeps the part before the first `-` (`session.go:220-243`) | e.g. `143467-2,31` → `143467`. Removed on sign-out. |
| `session-ready` | Go (`adamplay_backend.go:418`: `[]byte("1")`, 0600, non-atomic, no newline) | Only **existence** matters (`session.go:91`, `deviceid.go:107`, `adamplay_backend.go:378,552`) | Marker of a successful FairPlay sign-in; not written if the backend was stopped during init (epoch check, :413-417). Removed on sign-out. |
| `drm-state` | C wrapper writes `"<STATE>\n"` (`drm/native/main.c:86-95`; states `STARTING LOGIN WAITING_2FA WAITING_DIALOG INITIALIZING_FAIRPLAY RUNNING RECOVERY FAILED STOPPED`, `state.go:471-481`) | **No Go reader of the file in production** (`StateFilePath` has no caller; states reach Go through a callback). Deleted on sign-out. | Single word + newline. Ambiguity A8. |
| `2fa.txt` | **no writer found** in Go or `drm/` | Deleted on sign-out only (`logout_files.go:142`; `TwoFAFilePath` unused) | Legacy `--code-from-file` input (`session.go:214-218`). |
| `mpl_db/` | Apple's lib (SQLite: `accounts.sqlitedb`, `cookies.sqlitedb`, `httpcache.sqlitedb`, `kvs.sqlitedb` per comments `adamplay_backend.go:219-232`) | Go creates the dir `0700` (:215) and, at **every backend start**, removes `kvs.sqlitedb`, `-wal`, `-shm`, `kvs.db`, `httpcache.sqlitedb`, `-wal`, `-shm` (:225-238); whole dir removed on sign-out | Opaque. `accounts.sqlitedb`/`cookies.sqlitedb` are kept across starts. |
| 40-hex FairPlay key files | Apple's lib | enumerated by `fairPlayKeyFiles`: regular files directly in baseDir whose name is exactly 40 chars of `[0-9A-F]` (`session.go:172-195`); deleted on any sign-out | Opaque. |
| `signin-pause` | Go (`signin_failure.go:146`) | Go | §4.4 |
| `logout-pending` | Go | Go | §4.3 |
| `logout-pending.backstop-<32hex>` | Electron main (`electron/drm-signout.mjs:16-31`) | Go | §4.3 |
| `engine-session.lock` | Go | Go | §4.5 |

### 4.1 Sign-out file sets (`logout_files.go:132-173`)

`accountFiles` (deleted by scope `account` **and** `device`), in order: `mpl_db`, `STOREFRONT_ID`, `MUSIC_TOKEN`, `drm-state`,
`session-ready`, `2fa.txt`, then every 40-hex key file. `deviceFiles` (added by scope `device`): `device-id`, `adi.pb`,
`IC-Info.sids`, `fsi.pdat`. Each with `os.RemoveAll`; every file is tried, first non-not-exist error returned; deleting is
idempotent. **Never deleted**: `device-profile`, `signin-pause`, `engine-session.lock`, `identities/`, marker files (those are
removed by name after the pass, §4.3).

### 4.2 Scopes

`logoutScope` ints 0 none, 1 account, 2 device; string forms `"none"`, `"account"`, `"device"` (`logout_files.go:20-34`).
Marker content is the scope string with **no newline**.

### 4.3 Logout-pending marker and backstops

- Engine marker: `<baseDir>/logout-pending`; content `account` or `device` (`MarkLogoutPending`, `logout_files.go:121-130`):
  `MkdirAll(baseDir, 0700)`, read any existing marker and merge (**device wins**), then `writeDurable` (`:271-296`):
  `path+".tmp"` opened `O_WRONLY|O_CREATE|O_TRUNC 0600`, write, **fsync**, close, rename, then fsync the directory
  (`syncDirectory`, **no-op on Windows**, `:301-311`). On any error the temp file is removed. Error → the sign-out must
  not start.
- Backstop requests from Electron: `logout-pending.backstop-<32 lowercase hex>` (16 random bytes), content = `account` or
  `device`, no newline; written to `<final>.tmp` with `wx` mode 0600, fsync, rename, directory fsync except on Windows
  (`electron/drm-signout.mjs:14-48`). Regexps: `^logout-pending\.backstop-[0-9a-f]{32}$` (request) and the same with
  `\.tmp$` (uncommitted write) (`logout_files.go:64-65`).
- Parsing (`parseScope`, :40-45): `TrimSpace(content) == "device"` → device; **anything else** (empty, `1`, unreadable,
  garbage) → account. Merge = max. `pending()` (:83-103) lists the directory each time: non-directory entries named exactly
  `logout-pending` or matching the backstop regexp; unreadable content counts as account.
- `hasPending()` = unsynced flag set (a prior directory sync failed) or error reading the dir or any request present
  (`:107-116`); `HasSession()` is false while pending (`session.go:90-95`).
- `runPendingPass` (:221-244): up to 8 rounds: `pending()`; if none, finish (resync if `unsynced`); else
  `deleteScope(merged)`, then remove exactly the consumed request files by name, then `syncDirectory(baseDir)`; failure to
  sync sets `unsynced` (:178-203). After a successful sync, `removeStaleTmp` deletes `*.backstop-<hex>.tmp` older than **5 min**
  (`staleTmpAge`, :70,206-216). More than 8 rounds → error "sign-out requests keep arriving".
- When it runs: on any session start that finds a pending request (`awaitClearGate`, `signout.go:119-150`), on sign-out
  (`ClearSession`, `session.go:165-170`), and from `signOutWith`.

### 4.4 `signin-pause`

JSON (`json.Marshal`, compact), `0600`, non-atomic `os.WriteFile` (`signin_failure.go:88-92,142-147`):
`{"failures":N,"last":"<RFC3339Nano>","until":"<RFC3339Nano>"}` (`time.Time` values; zero = `"0001-01-01T00:00:00Z"`).
Rules: only `FailInvalidCredentials` and `FailLocked` count (`:130-132`); state resets if `time.Since(last) > 24h` or
`until` is non-zero and past (`:134-136`); `failures++`, `last = now`; if `FailLocked` → `until = now+30 min`, else if
`failures >= 2` → `until = now+15 min` (`:80-86,139-144`). Success removes the file (`:127`). Read: unparseable/missing =
zero state (`:107-113`). Paused while `now < until` (`:116-121`). Survives sign-out.

### 4.5 `engine-session.lock`

Held by the engine for its whole life when a DRM layer is present (`cmd/apiserver.go:770-778`, `s.drmReady`); released on
stop (`:897`). Created `O_CREATE|O_RDWR 0600` in baseDir; content after acquisition: decimal pid + `"\n"`
(`sessionlock.go:60-61`: `Truncate(0)` then `Fprintf("%d\n")`; **no seek** is performed after truncate on the same
descriptor, but it is a fresh descriptor at offset 0). The file is **not deleted** on release.
- Unix (`!windows`): `flock(LOCK_EX|LOCK_NB)` on the whole file (`sessionlock.go:46`); failure → error naming the pid read from
  the file (`:47-57`). Advisory; released on process death.
- Windows (`sessionlock_windows.go:105-136`): `LockFileEx(EXCLUSIVE|FAIL_IMMEDIATELY)` on **one byte at offset 2^32**
  (`Overlapped{OffsetHigh: 1}`, length 1) so the pid text at byte 0 stays readable by other processes (Windows locks are
  mandatory); the file is opened with Go's `os.OpenFile` (shares read/write); `Truncate(0)` then pid text; closing the
  handle drops the lock. No `Chmod` on Windows.
- Failure to lock aborts `Start()` ("session already owned by another engine instance").

---

## 5. Playback disk cache (`core/diskcache`)

Directory: `$CACHE/playback` (`cmd/apiserver.go:679-683`). `New` does `MkdirAll(dir, 0700)` (`diskcache.go:60-65`).

### 5.1 Names

`filename(assetID, qualifier) = safe(assetID) + "-" + safe(qualifier) + ".m4a"` where
`safe` replaces **each Unicode code point** not in `[a-zA-Z0-9_-]` by a single `_` (regexp `[^a-zA-Z0-9_\-]`,
`diskcache.go:33,78-81`; an invalid UTF-8 byte is also replaced by one `_`). Examples: qualifier `mv-vseg-seek-12.345` →
`mv-vseg-seek-12_345` (cmd/handlers_vseg.go:398). In-flight file = final name + `".tmp"` (`diskcache.go:154`). Rust only: a resumable partial also has `<tmp>.resume` = `<good bytes>\n<state>`; Go has no such file and sweeps every `.tmp`.

Qualifiers in use: the codec string `aac`, `alac`, `atmos` (`core/pipeline/pipeline.go:56-59`), and for ALAC with
`SampleRate > 48000` `alac-hires` (`cmd/quality_clamp.go:39-46`); video qualifiers `mv-dl` (`handlers_playback.go:476`),
`mv-vseg`, `mv-vseg-dup-<unixnano>`, `mv-vseg-seek-%.3f`, `mv-vseg-seek-eph-<unixnano>`, `mv-vseg-direct-<unixnano>`
(`cmd/handlers_vseg.go:136,152,398,418,470`). Export reuse looks up the **codec-only** qualifier
(`exportAudioQualifier`, `core/export/manager_execute.go:312-322`), so a hi-res ALAC export never hits `alac-hires`
(observation, not a bug fix).

File content: the decrypted fragmented MP4 as streamed by the pipeline (media bytes, not specified here).

### 5.2 Writing

`BeginPut`/`BeginStreamingPut` (`diskcache.go:151,392`): an in-flight map (per process) refuses a second writer for the same
key (returns nil); open `<final>.tmp` with `O_CREATE|O_WRONLY|O_TRUNC` (resp. `O_RDWR`) `0600` via `openShared`. `Commit`:
`fsync`, close, rename to final (`commitRename`, `:174-185`), on error remove tmp, release the in-flight marker **after** the
rename, then `go Evict()` (`:187-207`, `:463-494`). `Discard` closes and removes tmp. On Windows, a failed rename where the
destination already exists as a regular file is treated as success and the tmp is dropped (`:174-185`).

### 5.3 Reads / TTL / LRU touch

`Path`/`Get`: `Stat`; if `ttlDays > 0` and `now - mtime > ttl*24h` → delete + miss (`diskcache.go:85-140`). A hit
refreshes mtime (`Chtimes(now, now)`) **at most once per hour** (`touchIfStale`, `:103-108`). Limits are **not persisted by the
engine**: they arrive via `PUT /api/v1/cache/config` (`cmd/handlers_cache.go:34`, `SetConfig(limitMB, ttlDays)`,
`diskcache.go:67-70`); until then 0 = unlimited/never.

### 5.4 Eviction

`Evict()` (`:291-309`) is coalesced (a running pass is asked to loop once more); it first calls `sweepStaleTmp()` (removes `.tmp`
files with `mtime` older than **24 h**, `:257-277`), then `evictOnce()` (`:311-358`): no-op if `limit == 0`; lists the directory
**skipping directories and names ending in `.tmp`**, sums sizes; if over the limit sorts by mtime ascending (`sort.Slice`, not
stable) and removes oldest until `total ≤ limit`. `EvictExpired()` (`:717-736`, run hourly from `apiserver.go:687-700`): if
`ttlDays == 0` return; remove every non-dir, non-`.tmp` entry with `mtime < now - ttl`. `Stats()` and `Clear()` (`:228-255`)
count/remove every non-dir, non-`.tmp` entry. **These all also see the hidden `.alac_ver` marker** (it is a plain file):
LRU eviction, TTL expiry and `Clear` can delete it, `Stats` counts it. Rust must reproduce that or the observable behaviour
differs (it merely forces a re-scan of `*-alac.m4a` at next start). Ambiguity A5.

### 5.5 Start-up and shutdown sweeps

At start (`cmd/apiserver.go:679-686`): `RemoveInFlight()` deletes **every** `*.tmp` in the directory (`diskcache.go:280-288`),
then `invalidateALACCacheIfStale`. Hourly `EvictExpired`. At shutdown after the servers stop: `RemoveInFlight()` again
(`apiserver.go:893`). `ClearSegmentCache` etc. are in §6.

### 5.6 ALAC version marker

Constant `alacCacheVersion = "cbcs-fairplay-upstream-v11"` (`cmd/handlers_vlc.go:31`). Marker file `<playback>/.alac_ver`
(`handlers_vlc.go:36`), content = that string, **no newline**, `os.WriteFile 0600` (non-atomic, `:56`). `invalidate…`
(`handlers_vlc.go:35-57`): read the file; if `TrimSpace(content) == alacCacheVersion` do nothing. Else `ReadDir(cacheDir)`
(on error return without writing); delete every non-directory whose name ends with `-alac.m4a` or `-alac-hires.m4a`
(`hiResQualifierSuffix = "-hires"`, `quality_clamp.go:46`); log the count; **write the marker** (even if nothing was deleted).
`.tmp` files are not matched (they end in `.m4a.tmp`). Newer-than-known marker values are treated like any mismatch
(everything ALAC is deleted and the marker is overwritten with the old string): there is no forward-compat rule.

Windows: `openShared` (`core/diskcache/open_windows.go:11-44`) opens with `CreateFile` and
`FILE_SHARE_READ|WRITE|DELETE`, dispositions from the Go flags, so an open file can be renamed or deleted like on POSIX; the
non-Windows version is plain `os.OpenFile` (`open_other.go:8-10`). A Rust implementation on Windows must open cache files
with `FILE_SHARE_DELETE` for the same reason.

---

## 6. AAC / MV caches (`utils/aacstream`)

### 6.1 Segment caches (`cache.go`)

Two instances: audio `$CACHE/engine/segments`, max 512 MiB (`CacheMaxBytes`, `:27-28,41`) and MV video
`$CACHE/engine/mv-segments`, default max 2 GiB (`DefaultMVCacheMaxBytes`, `:30-31`). Directories created lazily
(`ensureCacheDirs`, `:53-73`, `MkdirAll 0700`) after the legacy `MoveInto` of `<os.UserCacheDir()>/engine/{segments,mv-segments}`.

- Key = lowercase hex SHA-256 of the **full URL string** (bytes of the Go string, `cache.go:93-96`).
- Path = `<dir>/<key[0:2]>/<key>` (`:98-100`), subdir `MkdirAll 0700` on put (`:173`).
- File content = `SHA-256(content)` (32 raw bytes) `||` content (`:102-106,170-182`). Read: file shorter than 32 → delete, miss;
  hash mismatch → delete, miss (`:122-148`). A hit does `Chtimes(now, now)` (`:155`). Empty data is never stored (`:166`);
  `maxBytes == 0` disables get and put (`:117,166`).
- Put: `os.CreateTemp(dir, key[:8]+".*.tmp")` (random decimal in place of `*`, mode 0600), write, close, `Rename` (no fsync)
  (`:184-199`).
- In-memory LRU rebuilt at start by `WarmFromDisk` (async goroutine, `:252-310`, started from `cmd/main.go:91`): walks the
  directory; **removes `*.tmp` files older than 1 h** (`:264`); for files whose name is exactly **64 chars** it records
  size `info.Size()-32` (min 0) and `mtime` as access time; sorted ascending, pushed to front. **It does not evict** if the
  cache is already over the limit; eviction only happens on the next `Put` (`evictIfNeeded`, `:206-228`, removes LRU
  entries until `totalSz ≤ limit`).
- `ClearSegmentCache`/`ClearMVCache`: `RemoveAll(dir)` then `MkdirAll(dir, 0700)`; `ClearMVCache` also `ClearMVDecCache`
  (`:344-380`). HTTP: `DELETE /api/v1/cache/playback?what=segments|…` (`cmd/handlers_cache.go:117-133`).

### 6.2 MV prefs `engine/mv-prefs.json` (`cmd/mvcache.go`)

Path `$CACHE/engine/mv-prefs.json` (`mvcache.go:25-27`). Content `json.Marshal(mvCachePrefs{Enabled, MaxBytes})` →
`{"enabled":true,"maxBytes":2147483648}` (compact, no newline) (`:20-23,59`). Written via fixed temp name `mv-prefs.json.tmp`
(`os.WriteFile 0600`, no fsync) + `Rename` (`:63-74`); `MkdirAll(dir, 0700)` first. Read at startup (`:29-47`): missing file →
defaults (enabled, max 2 GiB, `initMVPrefs` `:82-87`); parse error → logged, defaults; `maxBytes > 0` becomes the remembered
preference; `enabled == false` → cache max set to 0 (disabled); `enabled == true && maxBytes > 0` → max = maxBytes;
`enabled == true && maxBytes <= 0` → default max stays. Saved values: `enabled = (current max > 0)`, `maxBytes = remembered
preference` (not the current max) (`:51-60`); triggered by `PUT /api/v1/cache/mv` (`handlers_cache.go:90-113`).

### 6.3 Decrypted-MV cache `engine/mv-dec/*.enc` and `mv-dec.key`

**No key file `mv-dec.key` and no encryption code exist in this tree.** `mvcache_dec.go:3-5` says "Nothing writes it any more; its
size is still reported and Clear still removes what earlier versions left on disk." Current behaviour (`mvcache_dec.go:31-85`):
- path `$CACHE/engine/mv-dec` (after legacy `MoveInto`), `MkdirAll 0700` on first use;
- total = sum of sizes of files ending in `.enc` found by `filepath.Walk` (`:45-50`), reported by `MVCacheTotalBytes()` together with
  the MV segment cache total (`cache.go:342-348`);
- `ClearMVDecCache`: remove any stale `<dir>.clearing`, `Rename(dir, dir+".clearing")` (ignore not-exist), recreate `dir` 0700,
  `go RemoveAll(old)` (`:65-85`).
The earlier AES-256-CTR format (git history only, commits `93ca193`, `eae0ac9`) is **not specified here**: no reader exists, so a
Rust engine needs only the size accounting and the clear operation. Ambiguity A3.

---

## 7. `config.yaml` (`utils/config`, `cmd/main.go`)

Path: `./config.yaml` relative to the engine's working directory (`cmd/main.go:26`). Electron creates/patches it
(`electron/main.mjs:399-448`: stub `storefront: us`, `media-user-token: ""`, `authorization-token: ""`, `get-m3u8-from-device: true`,
`get-m3u8-mode: hires`, `aac-type: aac-lc`, `alac-max: 192000`, `drm-base-dir: "<…>"`; it also strips a `drm-binary-path:` line).
Parsed with `gopkg.in/yaml.v2` `Unmarshal` into `ConfigSet` (`main.go:30`) — non-strict: unknown keys ignored.

Behaviour (`main.go:25-37, 53-88`):
- file unreadable or YAML invalid → log "load config failed", and a **full set of defaults** is applied (below);
- file parsed OK → **only** `storefront` is defaulted: `if len(Storefront) != 2 { Storefront = "us" }`; every other key keeps the
  zero value if absent (the defaults table does **not** apply). Ambiguity A2.
- **Only three keys are consumed by the engine** (`cmd/main.go:93-97`): `drm-binary-path`, `drm-base-dir`,
  `export-throttle-floor-kbps` (→ `ExportFloorKbps`; 0 = package default). No other `Config.*` is read anywhere in `engine/`
  (`grep` of `Config.` in `cmd core utils` finds nothing but `main.go`). All other keys are inert legacy.

Keys (yaml tag → Go type; `utils/config/config.go:3-65`) and the fallback-default value used only on parse failure
(`main.go:54-88`):

| yaml key | type | default on parse failure |
|---|---|---|
| `storefront` | string | `us` (also when file parses but len != 2) |
| `media-user-token`, `authorization-token` | string | `""` |
| `language` | string | `en-US` |
| `save-lrc-file`, `emby-animated-artwork`, `save-animated-artwork`, `save-artist-cover`, `tag-sort-order`, `tag-itunes-id` | bool | false |
| `lrc-type` | string | `lyrics` |
| `lrc-format` | string | `lrc` |
| `embed-lrc`, `embed-cover` | bool | true |
| `cover-size` | string | `5000x5000` |
| `cover-format` | string | `original` |
| `alac-save-folder` / `atmos-save-folder` / `aac-save-folder` / `mv-save-folder` | string | `AM-DL downloads` / `AM-DL-Atmos downloads` / `AM-DL-AAC downloads` / `AM-DL-MV downloads` |
| `alac-stream-folder` / `atmos-stream-folder` / `aac-stream-folder` | string | `AM-Stream-ALAC` / `AM-Stream-Atmos` / `AM-Stream-AAC` |
| `album-folder-format` | string | `{AlbumName}` |
| `playlist-folder-format` | string | `{PlaylistName}` |
| `artist-folder-format` | string | `{UrlArtistName}` |
| `song-file-format` | string | `{SongNumer}. {SongName}` |
| `explicit-choice` / `clean-choice` / `apple-master-choice` | string | `[E]` / `[C]` / `[M]` |
| `max-memory-limit` | int | 4096 |
| `drm-binary-path` | string | `""` (consumed) |
| `drm-base-dir` | string | `""` (consumed) |
| `get-m3u8-mode` | string | `hires` |
| `get-m3u8-from-device` | bool | true |
| `aac-type` | string | `aac-lc` |
| `alac-max` / `atmos-max` / `limit-max` | int | 192000 / 2768 / 2000 |
| `use-songinfo-for-playlist`, `dl-albumcover-for-playlist` | bool | false |
| `mv-audio-type` | string | `atmos` |
| `mv-max` | int | 2160 |
| `convert-after-download`, `convert-keep-original`, `convert-skip-if-source-matches`, `convert-with-metadata`, `convert-warn-lossy-to-lossless`, `convert-skip-lossy-to-lossless`, `convert-check-bad-alac`, `convert-delete-bad-alac`, `alac-fix`, `exit-on-error` | bool | false |
| `convert-format`, `convert-extra-args` | string | `""` |
| `ffmpeg-path` | string | `ffmpeg` |
| `export-throttle-floor-kbps` | int | 0 (consumed) |
| `stream-cache-size` | int (MB, 0 = unlimited) | 500 |

`engine/config.yaml.example` shows the human-oriented key set (it uses `limit-max: 200`, `max-memory-limit: 256`,
`cover-format: jpg`, which differ from the failure defaults above). yaml.v2 specifics a Rust parser must accept: scalars
unquoted/quoted, `#` comments, bools (`true/false`, and yaml 1.1 `yes/no/on/off`), ints.

---

## 8. AutoEQ, HRTF, Cavern (all currently **unwired** in `cmd`)

`core/autoeq`, `core/ffmpeg`, `core/cavern` are not imported by `cmd/` or `core/apple`/`core/playback` (grep of imports:
only `core/ffmpeg/binaural.go` imports `autoeq`; nothing imports `ffmpeg`/`cavern`; `CLAUDE.md` agrees). `autoeq.SaveSettings`
has **no production caller**. They are specified because the files exist and the port may wire them later.

### 8.1 `$CONFIG/eq.json` (`core/autoeq/autoeq.go:57-110`)

`json.MarshalIndent(Settings, "", "  ")`:
`{"preamp": <float>, "bands": [{"type":"PK|LSC|HSC","freq":<float>,"gain":<float>,"q":<float>,"enabled":<bool>}, …]}`; a nil
`Bands` slice marshals as `null`. Written by `os.WriteFile(…, 0600)` (non-atomic; mode applies only when created). Read by
`LoadSettings`: missing → empty `Settings` (no error); read error → error; invalid JSON → error. `configDir()` does
`MkdirAll($CONFIG, 0700)` as a side effect of every load/save (`:65-68`). `FFmpegChain` semantics (`:112-151`): `volume=%.2fdB`
if preamp ≠ 0; per enabled band with `freq>0 && q>0`: `equalizer|lowshelf|highshelf=f=%.0f:t=q:w=%.4f:g=%.2f` joined by `,`.

### 8.2 `$CACHE/autoeq/` (`autoeq.go:71-74`, dir `MkdirAll 0700`)

All written non-atomically with `os.WriteFile(…, 0600)`, errors ignored:
- `targets.json` — `[]TargetEntry{label, compatible:[{source,form,rig?}]}`; TTL 24 h by mtime; accepted only if non-empty (`FetchTargets` `:178-229`).
- `index.json` — `[]Model{name,source,rig,form}` (flattened from a Go map, so **order is random**); TTL 24 h; accepted only if
  non-empty (`FetchIndex` `:232-290`).
- `<slug>_bands.json` — `Settings` as above compact; valid only with `len(bands) > 0` (`FetchBands` `:311-380`).
- `<slug>_fr.json` — `{"original":[{"freq","gain"}…],"corrected":[…]}`; valid only with `len(original) > 0` (`FRData` `:434-438`, `FetchFR` `:546-620`).
`slug = slugify(source + "_" + name + "_" + target) + "_bands.json"|"_fr.json"`; `slugify` lowercases, and every rune not in
`[a-z0-9]` becomes `_` (`autoeq.go:686-696`).

### 8.3 `$CACHE/hrtf/` and `$CONFIG/hrtf.wav` (`core/ffmpeg/hrtf.go`)

`$CONFIG/hrtf.wav`: user-supplied 14-channel HeSuVi WAV, read-only; sample rate read from bytes 24..27 (`hrtf.go:111-136`).
`$CACHE/hrtf/{FL,FR,FC,BL,BR,SL,SR,LFE}.wav` (`:34-49,138-141`): stereo IEEE-float-32 WAV built in memory
(`writeStereoWAV`, `:344-388`): `RIFF`, `uint32 LE (4 + (8+18) + (8+dataLen))`, `WAVE`, `fmt ` chunk size 18 (format 3, 2 ch,
sample rate, byte rate `sr*8`, block align 8, 32 bits, extension size 0), `data` chunk of interleaved L/R float32 LE; written to
`<name>.wav.tmp` (`0600`, no fsync) then renamed. `stamp.json` (`:152-198`): `{"sofa_path":"…","mod_ns":<int64>,"sample_rate":<int>}`
compact; written last (`0600`, non-atomic); extraction is skipped only if the path and `mod_ns` (`ModTime().UnixNano()`) match
and all 8 wavs exist. The SOFA blob (`"SOFA"`, int32 LE M, N, SR, float64 data) is a Python-subprocess pipe format, not stored.
Python helper is a `CreateTemp("", "adam_sofa_*.py")` in the system temp dir (`:251`), removed after use.

### 8.4 Cavern `~/.config/Cavern/Save.dat` (`core/cavern/cavern.go:37-93`)

Constant content `"2\n0\n-30\nFalse\n0\n30\nFalse\n0\n10\n7\n10\nTrue\n"` (0644, dir 0755), written only when the file is absent or
its last non-empty line is not `True`. Socket directory: `<PrivateTemp>/cavern-*` (`MkdirTemp`, removed after the stream).

---

## 9. Export (`core/export`, `cmd/apiserver.go`)

### 9.1 Allowed roots

`exportRoots()` (`cmd/apiserver.go:1105-1115`): env `ADAM_EXPORT_ROOTS` split with `filepath.SplitList` (`:` on Unix, **`;`
on Windows**) if non-empty; else `[os.UserHomeDir()]`; else `["/nonexistent"]`. `pickedExportRoots()` (`:1118-1137`), called on **every**
check (`Options.MoreRoots`, `core/export/fs.go:74-80`): path = env `ADAM_EXPORT_PICKED` (Electron: `$CONFIG/export-folders.txt`,
`electron/main.mjs:373,504`); not set/unreadable → none; content split on `"\n"`, each line `TrimSpace`d, kept only if non-empty
**and `filepath.IsAbs`**. No comment syntax; CRLF is tolerated by the trim. Written by Electron (`writeFileAtomicSync`,
`electron/main.mjs:1929`); never by Go. Confinement (`checkOutputDir`, `fs.go:65-87`): the output dir is made absolute and symlink
resolved on its longest existing prefix (`resolveExisting`, `:39-56`), roots resolved the same way, allowed if
`pathWithin(real, root)` for any root. Checked again right before the final move (`manager_postprocess.go:111-119`).

### 9.2 Naming template (`core/export/template.go`)

Default template (empty) `{album_artist}/{album}/{track_number:02d} - {title}` (`template.go:54-56`). Variable regexp
`\{([^}:]+)(?::([^}]+))?\}`; the name is matched case-insensitively (`ToLower`):

| name(s) | value |
|---|---|
| `title`, `song` | Title |
| `artist` | Artist |
| `album_artist` | AlbumArtist, else Artist |
| `album` | Album |
| `track_number`, `track` | number; with format → `formatNumber` |
| `disc_number`, `disc` | likewise |
| `year` | `Year` if > 0 else empty |
| `genre`, `codec`, `ext` | Genre, Codec (`alac aac atmos mv`), Ext (`m4a flac mp4`) |
| `quality` | `MV`, `Atmos`, `Hi-Res Lossless`, `Lossless`, `AAC` (`manager_resolve.go:140-159`) |
| `tag` | ContentRating `explicit`→`ExplicitChoice`, `clean`→`CleanChoice`, then `+MasterChoice` if Apple Digital Master (`manager_execute.go:103-114`); options default empty unless the request sets them |
| `release_date`, `releasedate` | `YYYY-MM-DD` |
| `isrc`; `id`,`song_id`; `url_artist`,`urlartist` | Isrc; request AssetID; `slugify(artist)` |
| unknown | the original `{…}` text is left as is |

`formatNumber(format, n)`: if `^0?[0-9]{0,2}d$` then Go `fmt.Sprintf("%"+format, n)` (`d` plain, `2d` space-padded width 2, `02d`
zero-padded; a leading `0` is the zero flag) else decimal (`:128-140`).
Each **substituted value** (not the literal template text) goes through `sanitizePathComponent` (`:166-191`): replacements
`: → U+A789`, `/ → U+2044`, `\ → U+29F5`, `? → U+FF1F`, `* → U+FF0A`, `" → U+FF02`, `< → U+FF1C`, `> → U+FF1E`, `| → U+FF5C`
(single pass `strings.NewReplacer`); `TrimFunc(unicode.IsSpace)`; a value that is only dots becomes full-width dots
(`. → U+FF0E`); on Windows additionally `windowsSafeName` (trailing dots/spaces trimmed, device names CON PRN AUX NUL COM1-9 LPT1-9
prefixed with `_`, `:193-216`). Then `filepath.Clean(result)`; extension: append `"." + Ext` unless the cleaned path already ends
with `"."+ext` (case-insensitive) (`:118-125`). `slugify` for `url_artist`: lowercase, keep `a-z0-9`, space/`_`/`.` → `-`, drop the
rest, collapse `--`, trim `-` (`:144-161`; note: a different function than autoeq's).
Path guard: `outPath = Join(OutputDir, rel)`; must have prefix `Clean(OutputDir) + separator` else the job fails
(`manager_execute.go:135-144`). `OutputDir` default as §1.3, made absolute (`normalizeOutputDir`, `fs.go:149-158`, NUL rejected).

### 9.3 Overwrite policy and file operations

`OverwritePolicy` default `"skip"` (`manager_queue.go:43`). Early check `overwritePath` (`template.go:247-267`): exists (regular file)
→ `overwrite` proceeds, `rename` picks `"<base> (N)<ext>"` N = 1.. first free, otherwise (skip/empty/unknown) the job completes without writing.
Final placement `moveNoClobber` (`fs.go:104-145`): `overwrite` → `moveFile` (rename, else copy via temp + rename); else loop
`i = 0..9999`: `dest = final` (i=0) or `"<base> (i)<ext>"`; claim by `os.Link(tmp, dest)` (+ remove tmp); on non-exist errors fall back to
`moveNoReplace` (Linux `renameat2(RENAME_NOREPLACE)`; if unsupported (`EINVAL ENOSYS EXDEV EPERM EOPNOTSUPP`) or on non-Linux:
`O_CREATE|O_EXCL|O_WRONLY 0644` claim + copy + fsync + remove src, `noreplace.go`, `noreplace_linux.go`, `noreplace_other.go`);
if the name exists: policy `rename` continues to the next number, any other policy keeps the existing file and drops tmp.
`ext` for numbering = `filepath.Ext(final)`.

Temp / auxiliary files (all in the destination directory unless noted; in-flight names are not durable state):
`.<jobID>.am-export.tmp` (`<jobID>` = 12 hex, `newExportID`, `manager_queue.go:210-214`; `O_CREATE|O_WRONLY|O_TRUNC 0644`,
`manager_execute.go:186,227,367`) plus `.video`/`.audio` suffixes for MV (`:252-299`), `.srt` (`manager_postprocess.go:24`), `.sub.mp4`
(`ffmpeg.go:192-208`), `.flac`, `.flac.raw.flac`, `.flac.raw.flac.art.jpg` (`manager_postprocess.go:188-252`), `.am-copy-*` (`copyFile`, `manager.go:177-192`,
chmod 0644 then rename). Sidecar lyrics: `TrimSuffix(finalPath, ext) + "." + lrcFormat` (default `lrc`), `0644`, direct `os.WriteFile`
(`manager_postprocess.go:98`; not atomic, ignores errors, **overwrites** an existing sidecar). Tagging edits the temp file in place
through `mp4tag` (`core/export/tagger.go:102-108`).
Extension/codec: `aac/m4a`, `atmos/m4a`, `alac/m4a`, `mv/mp4`; `ConvertToFLAC && Lossless && !Video` → `flac` (`manager_resolve.go:123-137`);
a failed FLAC conversion renames the final to `.m4a` (`manager_postprocess.go:229-230`).

---

## 10. Loopback TLS certificate (`cmd/tlslocal.go`)

Regenerated on **every start**; the private key is never written. Files are published only when env `ADAM_LOOPBACK_CERT_DIR` is
set (Electron: `$CONFIG/engine-data`, `electron/main.mjs:504`); failure to publish aborts `Start` (`cmd/apiserver.go:836-846`) and
happens before the first handshake is served.

- `loopback-cert.pem`: `pem.EncodeToMemory({Type:"CERTIFICATE", Bytes: der})` (standard Go PEM: 64-column base64, trailing `\n`).
- `loopback-cert.sha256`: lowercase hex of `SHA-256(der)` + `"\n"` (`tlslocal.go:113-118`). Consumer: `electron/loopback-pin.mjs:9-34`
  (regexp `^[0-9a-f]{64}$` after trim).
- Write order: PEM first, then fingerprint (`:115-118`), so a reader seeing the new fingerprint also sees the matching PEM.
- `writeFileAtomic` (`:121-151`): `os.CreateTemp(dir, "<name>.tmp*")`, `Chmod(perm 0600)`, write, fsync, close, rename; temp removed
  on failure. No directory fsync.

Certificate (`tlslocal.go:41-76`; extension list verified by generating one with the same template and dumping with `openssl`):
ECDSA P-256 key (`crypto/ecdsa`, `elliptic.P256()`), signature `ecdsa-with-SHA256`; X.509 v3; serial = random 128-bit
non-negative integer; Subject = Issuer = `CN=adam engine (loopback)` (self-signed); `NotBefore = now − 1 h`, `NotAfter = now + 1 year`
(`AddDate(1,0,0)`); extensions: KeyUsage **critical** {digitalSignature, keyCertSign}; ExtendedKeyUsage {serverAuth};
BasicConstraints **critical** {CA:TRUE, pathlen:0}; SubjectKeyId (auto-generated by Go for CA certs; value depends on the Go
version — SHA-256 left 160 bits in the current stdlib — and is not consumed by anyone); SubjectAltName {DNS:localhost, IP:127.0.0.1,
IP:::1}; NameConstraints **critical** permitted {DNS:`localhost`, IP:`127.0.0.0/8`, IP:`::1/128`}. No AuthorityKeyId (self-signed).
TLS config: min TLS 1.2, listed suites are TLS 1.3 + three ECDHE-ECDSA suites (effectively 1.3 only per the comment, `:84-93`).
The consumer pins by fingerprint, so only the DER digest and the PEM must be consistent; the exact extension set matters for
Electron's chain validation (hence the name constraints and the CA flag, comment `:57-62`).

---

## 11. Widevine device identity (`utils/aacstream/cdm/identity.go`)

Directory: env `ADAM_ADAMPLAY_DIR`, else `$CONFIG/adamplay` (`identity.go:28-33`). Files: `device_private_key` (PEM text; PKCS#1
`RSA PRIVATE KEY` or PKCS#8 RSA; validated by `validKey`, `:39-49`) and `device_client_id_blob` (raw protobuf
`ClientIdentification`, non-empty). Both must exist and the key must parse or the pair is ignored with a warning (`readIdentity`,
`:51-64`). Persist (`persistIdentity`, `:68-76`): `MkdirAll 0700`; client-id blob first, key last, each via `writeFileAtomic`
(`CreateTemp(dir, "<name>.tmp-*")`, `Chmod(0600)`, write, **fsync**, close, rename, `:253-285`) so the pair only counts once the key exists.
Selection order (`InitConstants`, `:87-137`): (1) the identity in `IdentityDir`; (2) unless `ADAM_ADAMPLAY_DIR` is set, the first valid
legacy identity in `$CONFIG/widevine`, then `dirname($CONFIG)/musickit-sdk-linux/widevine`, which is **copied** into `IdentityDir`
(legacy dirs are read-only; never write or delete them — they belong to another project); (3) generate a new RSA-2048 identity only
if `ADAM_GENERATE_IDENTITY=1` (self-made identities are rejected by the license server, code -42585); (4) the embedded default
(`loadEmbedded`). Generation details (`:141-247`) only matter if the port keeps that opt-in path: PKCS#1 PEM `RSA PRIVATE KEY`, a
`DeviceCertificate` (type USER_DEVICE, 16-byte random serial, creation time, PKCS#1 public key DER, system id 0x1000) signed RSA-PSS
SHA-256 (salt = hash length), wrapped in `ClientIdentification` with eight name/value client-info entries.

---

## 12. Windows differences (consolidated)

| Topic | Go behaviour | Cite |
|---|---|---|
| Roots | `%AppData%\adam` (config), `%LocalAppData%\adam` (cache) | stdlib via `appdir.go:27` |
| `PrivateTemp` | `%TEMP%\adam-<Getuid()>` = `adam--1`; ownership check always true | `private.go:14-26`, `private_windows.go` |
| Session lock | `LockFileEx` one byte at offset 2^32, fail-immediately; pid text in byte range 0; no `Chmod` | `sessionlock_windows.go:105-136` |
| Directory fsync | no-op | `logout_files.go:301-304`, `electron/drm-signout.mjs:35-37` |
| File modes | `0600`/`0700` arguments are not enforced; `File.Chmod` only toggles read-only | Go stdlib |
| Disk-cache open | `CreateFile` with `FILE_SHARE_READ|WRITE|DELETE`; commit rename tolerant of an existing open destination | `open_windows.go:11-44`, `diskcache.go:174-185` |
| Hard links | `os.Link` used for `device-id`, `library.key`, export claim; fall back only where coded (`device-id`: rename; export: `moveNoReplace` copy) | `deviceid.go:136-146`, `library.go:181`, `fs.go:122-135` |
| Rename onto existing | Go `os.Rename` replaces the destination; fails if the destination is open without share-delete | n/a |
| Export names | `windowsSafeName`; root list separator `;` | `template.go:187-216`, `apiserver.go:1107` |
| DRM comment | comments say "Adam has no DRM sign-in on Windows" although `CLAUDE.md` says every Windows build has DRM | `logout_files.go:298-300`, `electron/drm-signout.mjs:35`. Ambiguity A4. |
| Cavern | disabled on Windows (`cavernBinary` returns ""), Unix socket | `cavern.go:59-61` |
| `peercred_windows.go`, `tooltrust_windows.go` | not storage formats | — |

---

## 13. Start-up, runtime and shutdown sweeps (summary)

| When | What | Cite |
|---|---|---|
| first `Config()`/`Cache()` use | legacy dir merge `apple-music-linux`, `aml` | §1.2 |
| `aacstream.WarmCache()` (start) | remove `.tmp` older than 1 h under segment dirs; index files | `cache.go:252-310`, `main.go:91` |
| `NewAPIServer` | `initMVPrefs` (read `mv-prefs.json`) | `apiserver.go:529`, `mvcache.go:82-87` |
| disk cache init | `RemoveInFlight` (all `*.tmp`), ALAC marker check; hourly `EvictExpired` | §5.5 |
| `Start()` | session lock; loopback cert publish | §4.5, §10 |
| any DRM start | pending logout pass (§4.3); backend start removes `kvs*`/`httpcache*` | `adamplay_backend.go:225-238` |
| each `Commit`/`Evict` | `sweepStaleTmp` (24 h), LRU | §5.4 |
| each `syncRemovals` | stale backstop `.tmp` (5 min) | §4.3 |
| shutdown | `dm.Shutdown` (session files kept), `RemoveInFlight`, release lock | `apiserver.go:880-900` |

---

## 14. Accounting of every production write call site

Sweep command used: `grep -rnE 'WriteFile|os\.Create\(|CreateTemp|Rename\(|OpenFile|\.Link\(|os\.Symlink|MkdirTemp|Truncate\(|Chmod\(|Flock|LockFileEx|zip\.NewWriter' --include='*.go' engine | grep -v _test.go`
(79 matching lines; below, each is mapped; plus `MkdirAll`, `Remove`, `RemoveAll`, `Chtimes` sites listed separately). Test files excluded.
Non-Go writers (Electron, C) are listed in §14.3.

### 14.1 File-creating / replacing call sites (53)

| # | Site | Writes | Section |
|---|---|---|---|
| 1 | `core/library/library.go:169` `CreateTemp` | `.library.key.*` | §2.1 |
| 2 | `library.go:181` `Link` | `library.key` | §2.1 |
| 3 | `library.go:389` `WriteFile` | `library.enc.tmp` | §2.5 |
| 4 | `library.go:393` `Rename` | `library.enc` | §2.5 |
| 5 | `core/drm/deviceid.go:119` `CreateTemp` | `device-id.tmp-*` | §3.1 |
| 6 | `deviceid.go:136` `Link` | `device-id` | §3.1 |
| 7 | `deviceid.go:143` `Rename` (fallback) | `device-id` | §3.1 |
| 8 | `core/drm/identity.go:403` `MkdirTemp` | `identities/.tmp-*` | §3.3 |
| 9 | `identity.go:421` `Rename` (dir) | `identities/<id>` | §3.3 |
| 10 | `identity.go:430` `CreateTemp` | `.w-*` (writePrivate) | §3.3 |
| 11 | `identity.go:451` `Rename` | any file written by `writePrivate`: saved files, `meta.json`, `device-profile`, restored files | §3.3, §3.2 |
| 12 | `core/drm/identity_bundle.go:189` `zip.NewWriter` | in-memory export bundle (returned to the HTTP client, never on disk by Go) | §3.4 |
| 13 | `core/drm/logout_files.go:273` `OpenFile` | `logout-pending.tmp` | §4.3 |
| 14 | `logout_files.go:291` `Rename` | `logout-pending` | §4.3 |
| 15 | `core/drm/signin_failure.go:146` `WriteFile` | `signin-pause` | §4.4 |
| 16 | `core/drm/adamplay_backend.go:418` `WriteFile` | `session-ready` | §4 |
| 17 | `adamplay_backend.go:558` `WriteFile` | `MUSIC_TOKEN` | §4 |
| 18 | `core/drm/sessionlock.go:42` `OpenFile` (+`:60` `Truncate`) | `engine-session.lock` (unix) | §4.5 |
| 19 | `core/drm/sessionlock_windows.go:40` `OpenFile` (+`:59` `Truncate`) | `engine-session.lock` (Windows) | §4.5 |
| 20 | `core/diskcache/diskcache.go:158` (`openShared` `O_CREATE|O_WRONLY|O_TRUNC`) | `<key>.tmp` | §5.2 |
| 21 | `diskcache.go:398` (`openShared` `O_CREATE|O_RDWR|O_TRUNC`) | `<key>.tmp` (streaming) | §5.2 |
| 22 | `diskcache.go:175` `Rename` via `commitRename` (called at `:197`, `:473`) | `<key>` | §5.2 |
| 23 | `core/diskcache/open_other.go:9` `OpenFile` | non-Windows `openShared` | §5 |
| 24 | `core/diskcache/open_windows.go:40` `CreateFile` | Windows `openShared` | §5 |
| 25 | `cmd/handlers_vlc.go:56` `WriteFile` | `playback/.alac_ver` | §5.6 |
| 26 | `utils/aacstream/cache.go:184` `CreateTemp` | `<key8>.<rand>.tmp` | §6.1 |
| 27 | `cache.go:198` `Rename` | `<dir>/xx/<key>` | §6.1 |
| 28 | `cmd/mvcache.go:67` `WriteFile` | `mv-prefs.json.tmp` | §6.2 |
| 29 | `mvcache.go:71` `Rename` | `mv-prefs.json` | §6.2 |
| 30 | `utils/aacstream/mvcache_dec.go:74` `Rename` | `mv-dec` → `mv-dec.clearing` | §6.3 |
| 31 | `utils/aacstream/cdm/identity.go:256` `CreateTemp` | `<name>.tmp-*` | §11 |
| 32 | `cdm/identity.go:275` `Rename` | `device_client_id_blob`, `device_private_key` | §11 |
| 33 | `cmd/tlslocal.go:122` `CreateTemp` | `loopback-cert.{pem,sha256}.tmp*` | §10 |
| 34 | `tlslocal.go:146` `Rename` | `loopback-cert.pem`, `loopback-cert.sha256` | §10 |
| 35 | `internal/appdir/appdir.go:75` `Rename` | legacy dir → new dir | §1.2 |
| 36 | `appdir.go:89` `Rename` | legacy entries | §1.2 |
| 37 | `appdir.go:107` `Rename` (`MoveInto`) | relocated cache dirs | §1.2 |
| 38 | `internal/appdir/private.go:23` `MkdirTemp` | `adam-*` private dir | §1.1 |
| 39 | `core/autoeq/autoeq.go:107` `WriteFile` | `eq.json` | §8.1 |
| 40 | `autoeq.go:225` `WriteFile` | `targets.json` | §8.2 |
| 41 | `autoeq.go:281` `WriteFile` | `index.json` | §8.2 |
| 42 | `autoeq.go:376` `WriteFile` | `<slug>_bands.json` | §8.2 |
| 43 | `autoeq.go:618` `WriteFile` | `<slug>_fr.json` | §8.2 |
| 44 | `core/ffmpeg/hrtf.go:198` `WriteFile` | `stamp.json` | §8.3 |
| 45 | `hrtf.go:251` `CreateTemp` | `adam_sofa_*.py` (system temp, removed) | §8.3 |
| 46 | `hrtf.go:381`/`:384` `WriteFile`+`Rename` | `<name>.wav` | §8.3 |
| 47 | `core/cavern/cavern.go:90` `WriteFile` | `~/.config/Cavern/Save.dat` | §8.4 |
| 48 | `cavern.go:126` `MkdirTemp` | `<PrivateTemp>/cavern-*` | §8.4 |
| 49 | `core/export/manager.go:177` `CreateTemp` / `:189` `Chmod` / `:192` `Rename` | `.am-copy-*` → dst | §9.3 |
| 50 | `export/manager_execute.go:227,253,270,367` `OpenFile`/`Create` | `.<job>.am-export.tmp[.video|.audio]` | §9.3 |
| 51 | `export/manager_postprocess.go:24,98,208,252` `WriteFile`/`Rename` | `.srt`, lyrics sidecar, `.flac` renames, `.art.jpg` | §9.3 |
| 52 | `export/ffmpeg.go:208` `Rename` (+ ffmpeg `-y` outputs at `:149,175,200,300`) | `.sub.mp4` → input; flac/mux outputs | §9.3 |
| 53 | `export/fs.go:91` `Rename`, `:122` `Link`; `noreplace.go:32` `OpenFile O_EXCL` | final export file | §9.3 |

In-place edits not caught by the grep: `core/export/tagger.go` (`mp4tag.Open`/`Write` on the temp file, §9.3).

Directory creations (`MkdirAll`): `appdir.go:72,79,106`; `library` dir `cmd/apiserver.go:703`; `diskcache.go:61`; `cache.go:70,71,173,361,376`;
`mvcache_dec.go:40,78`; `cmd/mvcache.go:64`; `deviceid.go:114`; `identity.go:396,510`; `logout_files.go:122`; `adamplay_backend.go:215`;
`sessionlock.go:37`; `sessionlock_windows.go:35`; `cdm/identity.go:69`; `autoeq.go:67,73`; `hrtf.go:140`; `cavern.go:85`; `export/fs.go:33`.
Removals (`Remove`/`RemoveAll`): see the section on each file; the complete list is `diskcache.go` (Get/Path TTL, `Remove`, `Clear`, `sweepStaleTmp`,
`RemoveInFlight`, `evictOnce`, `EvictExpired`, `Discard`, commit error paths), `cache.go:131,142,246,264,358,373`, `mvcache_dec.go:73,83`,
`logout_files.go:165,181,213` (via `removeAll` hook = `os.RemoveAll`), `identity.go:407,435,465,519`, `deviceid.go:124`,
`signin_failure.go:127`, `adamplay_backend.go:235,380`, `handlers_vlc.go:48`, `library.go:173,394`, `export/*` temps.

### 14.2 Count

53 numbered file-creating/replacing call-site groups covering all 79 grep-matched lines (several lines are comments or two lines of one
group, e.g. `open_windows.go:11` is a comment line of site 24), plus the 1 in-place `mp4tag` edit, 26 `MkdirAll` call sites and the removal
sites above. Reads that define formats (not writes) are covered in each section.

### 14.3 Writers outside Go that produce files the engine reads

| File | Writer | Cite |
|---|---|---|
| `config.yaml` | Electron `writeFileAtomicSync` | `electron/main.mjs:399-448` |
| `export-folders.txt` | Electron `writeFileAtomicSync` | `electron/main.mjs:373,1929` |
| `logout-pending.backstop-*` | Electron | `electron/drm-signout.mjs:14-48` |
| `MUSIC_TOKEN`, `STOREFRONT_ID`, `drm-state` | C wrapper | `drm/private_file.h`, `drm/native/main.c` |
| `adi.pb`, `IC-Info.sids`, `fsi.pdat`, `mpl_db/*`, 40-hex key files | Apple's Android libraries | `core/drm/identity.go:55`, `adamplay_backend.go:219-232` |

---

## 15. Ambiguities and gotchas found

- **A1. Base branch.** The identity bundle, saved identities, `identity_change.go` and loopback-cert publishing exist only on
  `nightly`/`rust-engine` (`5fee749`), not `main`. This document describes `nightly`.
- **A2. `config.yaml` defaults.** The full default set applies only when the file cannot be loaded/parsed; if it parses, only `storefront`
  gets a default (`cmd/main.go:25-37` vs `:53-88`). Moreover only 3 keys are consumed. A Rust engine should port exactly these semantics.
- **A3. `mv-dec.key`.** The task describes `mv-dec.key` (AES-256-CTR); no such file or code exists here. The decrypted-MV cache has no
  writer (`mvcache_dec.go:3-5`). Only size accounting and clearing remain.
- **A4. Windows DRM.** Comments claim "Adam has no DRM sign-in on Windows" (`logout_files.go:299`, `electron/drm-signout.mjs:35`) while the
  project says every Windows build has DRM. Directory-entry durability on Windows is therefore unspecified; Go does nothing.
- **A5. `.alac_ver` is an ordinary cache file** for `Stats`, `Clear`, LRU `Evict` and `EvictExpired` (§5.4); it can be deleted by eviction.
  Also `.alac_ver` has no trailing newline while most other markers do.
- **A6. Eviction ties.** `sort.Slice` by mtime is unstable; equal mtimes evict in unspecified order. No test can depend on it.
- **A7. Library array order.** No `ORDER BY` for songs/albums/playlists; order is SQLite rowid order after loading, which matters as a tiebreak in
  `SongsByAlbum`. A Rust implementation should preserve load order.
- **A8. `drm-state` and `2fa.txt`.** No Go reader/writer in production; only deletion. The `drm-state` comment ("read via inotify", `main.c:73`)
  is stale relative to the Go code.
- **A9. Import passphrase asymmetry.** Export enforces ≥ 10 runes and valid UTF-8; import only enforces 1..256 bytes (`identity_bundle.go:388`).
- **A10. `.tmp-*` identity temp dirs** and `.w-*` files left by a crash are never swept (`identity.go:403,430`).
- **A11. `meta.json` `created`** is not validated on read; ordering is string comparison.
- **A12. `library.key` creation has no non-hard-link fallback** (`library.go:181-189`), unlike `device-id`; on a filesystem without hard links the
  cache can never be saved or loaded.
- **A13. `WarmFromDisk` does not evict** an over-limit segment cache (`cache.go:252-310`).
- **A14. Timestamps.** `synced_at` is local-zone RFC 3339; `syncedAt` in JSON and `signin-pause` times marshal as RFC 3339 with up to nanosecond
  precision and zone as stored by Go. Rust must parse offsets and fractions.
- **A15. Go JSON output details** (`null` for nil slices, HTML escaping, sorted map keys, `MarshalIndent` two-space without trailing newline) are
  all accepted by the Go readers regardless, except where the manifest bytes are the AES-GCM AAD (bundle): there the Rust writer may choose its
  own bytes, because the reader authenticates whatever bytes are in the file, but it must parse under `DisallowUnknownFields` rules.
- **A16. `os.UserConfigDir` semantics** come from the Go standard library, not this repo; the Go toolchain version can change them (relative
  `$XDG_*` rejected).
- **A17. Cavern `Save.dat`** uses `$HOME/.config` directly, not `$XDG_CONFIG_HOME`.
- **A18. Loopback cert SubjectKeyId** is stdlib-version dependent; irrelevant to consumers.
- **A19. Export reuse qualifier.** `exportAudioQualifier` never selects `alac-hires`, so hi-res ALAC downloads fetch from the network even when a
  hi-res cache file exists (inferred from `manager_execute.go` helper and `quality_clamp.go`).
- **A20. `PrivateTemp` on Windows** yields `adam--1` (Go `os.Getuid` returns -1).

---

## 16. Compatibility fixtures to generate (Phase 1)

Generate with the Go engine's own code (small Go programs/tests in a scratch module that import the packages, or the packages' internal
test helpers), commit the outputs as binary fixtures with a `README` stating the key/passphrase/seed used, and add the inverse direction
(files written by Rust, read by Go) as Go tests.

1. **appdir**: a directory tree with `$XDG_CONFIG_HOME/{apple-music-linux,aml,adam}` combinations (dst absent; dst present with conflicting
   files; nested dir in both; symlinked legacy dir) and the expected tree after `Config()`; `MoveInto` cases; env cases (relative XDG, no HOME).
2. **library**: `library.key` (32 bytes, fixed), `library.enc` containing: empty store; small library with `null` and `[]` arrays; duplicate `lid`;
   `version` 0, 1, 2; `syncedAt` with `Z`, `+05:30`, zero value; revision present/absent; plus negative fixtures (31-byte key, wrong key, truncated
   ciphertext, invalid JSON). Expected: row set/order and behaviour (ignored vs loaded).
3. **device-id / device-profile**: files with `\n`, `\r\n`, trailing spaces, uppercase hex (invalid), 15/17 chars; profile values: each preset in
   mixed case, model text at the 40-char limit, text with `/`, empty, env override; expected device strings.
4. **saved identities**: an `identities/` tree with 3 valid identities (full and device-id-only), one with `format: 2`, one with bad label, one with
   unknown extra field, a `.tmp-` dir, an oversize file; expected `List()` order and `Active()` output.
5. **export bundle**: bundles generated by `buildBundle` for (a) all four files, (b) device-id only, (c) preset profile and model-text profile, (d) a
   non-ASCII label; plus the passphrase; plus malformed variants: wrong passphrase, edited manifest byte, extra zip entry, extra field, comment in EOCD,
   zip64 locator, ratio bomb, trailing garbage, duplicate JSON key, unknown manifest field, iterations 199999/200000/2000001, 15-byte salt, bad base64
   padding, hash mismatch, entry count mismatch. Include the raw manifest bytes, inner zip bytes and a hexdump of the outer zip headers.
6. **DRM baseDir**: a tree with all files of §4 (opaque bytes for Apple files, 40-hex key files, `mpl_db` with the removable `kvs*`/`httpcache*` names) and
   the expected tree after sign-out scope `account` and `device`; logout markers: `account`, `device`, empty, `1`, garbage, CRLF, plus backstop and `.tmp`
   backstops (fresh and 6 min old); expected merged scope and consumed files.
7. **signin-pause**: JSON in the states: fresh, 1 failure, 2 failures (paused), locked, expired, >24 h old, corrupt; expected transitions on each outcome kind.
8. **engine-session.lock**: two-process test contents (pid + `\n`); lock behaviour on Linux (flock) and Windows (offset 2^32).
9. **diskcache**: a directory with committed files, `.tmp`, `.alac_ver` (current, old, missing, with newline), `*-alac.m4a`, `*-alac-hires.m4a`, names with
   Unicode/`.`/space (to prove per-code-point `_` replacement), files with various mtimes; expected results of `invalidateALAC…`, `RemoveInFlight`,
   `Evict` (limit), `EvictExpired` (ttl), `Clear`, `Stats`.
10. **segment cache**: files at `engine/segments/xx/<sha256(url)>` with correct/incorrect/short hash prefix and `.tmp` leftovers (young/old); expected hit/miss
    and warm-up index.
11. **mv-prefs.json** variants (missing, valid, `enabled:false`, `maxBytes:0`, corrupt) and `mv-dec` dir with `.enc` and non-`.enc` files for the size accounting.
12. **eq.json / autoeq caches / hrtf stamp** (even if unwired): `bands:null`, normal; each cache file kind; WAV and `stamp.json` bytes for a synthetic SOFA blob.
13. **config.yaml**: parse-ok minimal (only storefront), full example (`engine/config.yaml.example`), invalid YAML, `storefront` of wrong length, unknown keys; expected
    effective `drm-base-dir`, `drm-binary-path`, `export-throttle-floor-kbps` and Storefront.
14. **export**: a table of (template, variable set, OS) → relative path (Unicode, dots-only values, unknown vars, `:02d`, `:3d`, `:002d`, Windows reserved names), the
    overwrite-policy matrix on a directory with existing files, `export-folders.txt` variants (blank lines, relative lines, CRLF), `ADAM_EXPORT_ROOTS` splitting.
15. **loopback cert**: a generated `loopback-cert.pem` + `.sha256` and an `openssl x509 -text` dump to assert the extension set; Rust-generated cert must verify under
    Electron's pinning logic and carry the same extensions and name constraints.
16. **Widevine identity**: dir with valid PKCS#1 key + blob, PKCS#8 key, truncated key, empty blob, legacy dirs; expected selection order.
