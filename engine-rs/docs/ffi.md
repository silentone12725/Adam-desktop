# C boundary specification for the Rust `drm-sys` and `vlc-sys` crates

Source of truth: the code at the commit this document was written against. Every claim carries a
`file:line` reference (paths relative to the repository root). Where a claim could not be verified from
code it is marked **unverified**. Nothing here was changed in the code.

Contents

1. Summary and surprises
2. Libraries, link names, symbols the Go engine calls
3. `struct drm_config` layout (computed)
4. Symbol reference (`drm-sys`)
5. Callbacks
6. Locks, threads, static buffers inside the C library
7. What the Go backend does around the calls
8. Stub symbols and the errors the backend returns for them
9. The CBCS in-process protocol (the consumer of key open and decrypt)
10. libvlc boundary (`vlc-sys`)
11. Rules the Rust wrapper must reproduce (with test ideas)

---

## 1. Summary and surprises

The Go engine calls exactly 11 C functions and exports 2 Go functions to C (section 2). Only 4 of the 11
do real work (`hybris_backend_init`, `hybris_fairplay_init`, `hybris_open_kd_ctx_from_uri`,
`hybris_backend_decrypt`); `drm_init`/`drm_shutdown`/`drm_get_account` are a thin file-based shim; the other
three are fixed-failure stubs.

Things in the code that differ from what one would assume from the header comments:

* **The Go state callback only ever receives `"RUNNING"`.** `drm_init` fires it once, synchronously
  (`drm/drm_linux.c:83-84`). The wrapper's own state transitions (`STARTING`, `WAITING_2FA`,
  `WAITING_DIALOG`, `FAILED`, ...) go to the callback the *wrapper* was configured with, and
  `hybris_fairplay_init` always installs a stderr logger there (`drm/drm_hybris.c:635-639,661`), not the Go
  callback. The nine strings `engine/core/drm/state.go:162-172` can map are therefore mostly unreachable
  in this build.
* **`"credentials"` challenges are never issued.** The header documents it (`drm/drm_types.h:19-20`,
  `drm/native/drm_lib.h:14-15`) but nothing in `drm/native/*.c|cpp` or `drm/*.c` calls the auth callback
  with that string (grep of `"credentials"` finds no C use). Credentials travel in the init arguments.
* **`drm_init` ignores most of `drm_config`.** It copies `base_directory` and the state callback only
  (`drm/drm_linux.c:65-75`); `username`, `password`, `lib64_directory`, `device_info`, `offline_only`,
  `auth_callback`, `auth_user_data` are never read. It always returns 0 (`:86`). The Go backend passes
  `auth_user_data = NULL` there (`engine/core/drm/adamplay_backend.go:234`). Credentials reach the wrapper
  only through `hybris_fairplay_init`.
* **`drm_get_account` is not the wrapper's account call.** It reads `MUSIC_TOKEN` and `STOREFRONT_ID` from
  `base_dir` and always emits `"dev_token":""` (`drm/drm_linux.c:129-168`). The wrapper's
  `drm_lib_get_account` (`drm/native/drm_lib.c:465-480`) is never called from Go.
* **`drm_lib_shutdown` is never called.** `drm_shutdown` only clears the shim's globals
  (`drm/drm_linux.c:89-97`); the hybris runtime, the Apple libraries and the C++ recovery thread live to
  process exit (`drm/native/main.cpp:229-232` starts a detached thread, nothing stops it).
* **`hybris_backend_decrypt` is not gated by lease recovery**, only by the context epoch under
  `g_fp_call_mutex` (`drm/drm_hybris.c:705-718`); `hybris_open_kd_ctx_from_uri` is gated by
  `drm_lib_is_recovery_active()` (`:688-691`).
* **No "stop epoch" exists.** The Go backend has a `running` flag plus a monotonically increasing `gen`
  (generation) incremented by each successful `Start` (`adamplay_backend.go:93-95,270-271`). The C-side
  "epoch" is a different thing: `g_decrypt_epoch`, bumped by each lease refresh (`drm/native/main.c:901,911`).
* **PKCS#1/PKCS#8 and several buffer sizes are tighter than they look**, see section 6.3 for two latent
  buffer overflows in the C code that a Rust wrapper must not make reachable.
* **The Windows DLL does not link libcrypto** according to the Makefile (`drm/Makefile:72` sets
  `WINDOWS_LIBS ?= -lws2_32 -lwinpthread`; the only `-lcrypto` is `LDFLAGS_LIB` for the Linux `.so`,
  `drm/Makefile:15`). `CLAUDE.md` says the DLL is "`drm_linux.c` + libcrypto only". This matters for the
  Widevine document (RSA backend choice).
* **Version strings are stale:** `libvlc_set_user_agent` is given `"Adam/1.4.1"` and `"1.4.1"`
  (`engine/core/vlc/player.go:46,48`) although the repository is at v1.5.0.

---

## 2. Libraries, link names, symbols the Go engine calls

### 2.1 Link configuration

* DRM: `#cgo linux LDFLAGS: -ldrm_client -lcrypto -lssl -ldl`, `#cgo linux CFLAGS: -D_GNU_SOURCE`,
  `#cgo windows LDFLAGS: -ldrm_client` (`engine/core/drm/adamplay_backend.go:6-8`). `libdrm_client.so`
  itself is linked with `-lpthread -lcrypto -lssl -ldl -lm -lstdc++ -lcurl` (`drm/Makefile:15`); on Windows
  the DLL is `libdrm_client.dll` linked with `-lws2_32 -lwinpthread` (`drm/Makefile:72-73,298`).
* libvlc: `#cgo LDFLAGS: -lvlc` (`engine/core/vlc/player.go:5`). Headers present on this machine are
  libvlc 3.0.24 (`pkg-config --modversion libvlc`); the API used is the 3.0 ABI (see section 10).
* Build tags: the DRM backend exists only with `adamplay_backend` on linux/windows
  (`adamplay_backend.go:1`); otherwise `AdamplayBackend()` returns `nil`
  (`engine/core/drm/adamplay_backend_stub.go:1-10`). libvlc exists only with cgo; with cgo off a stub whose
  `New()` always fails is compiled (`engine/core/vlc/player_nocgo.go:1-27`).

### 2.2 C functions called from Go (all in `adamplay_backend.go`)

| C symbol | Declared (Go preamble) | Defined | Go call sites |
|---|---|---|---|
| `drm_init` | `:33` | `drm/drm_linux.c:61` | `:247` |
| `drm_shutdown` | `:34` | `drm_linux.c:89` | `:291`, `:539` |
| `drm_get_account` | `:35` | `drm_linux.c:129` | `:588` |
| `drm_get_hls_url` | `:36` | `drm_linux.c:172` | `:565` |
| `drm_get_progressive_url` | `:37` | `drm_linux.c:178` | `:622` |
| `drm_decrypt_itun` | `:38` | `drm_linux.c:189` | `:668` |
| `hybris_backend_init` | `:41` | `drm/drm_hybris.c:468` | `:334` |
| `hybris_fairplay_init` | `:42` | `drm_hybris.c:641` | `:361`, `:516` |
| `hybris_last_error` | `:45` | `drm_hybris.c:671` | `:370` |
| `hybris_open_kd_ctx_from_uri` | `:46` | `drm_hybris.c:681` | `:706`, `:760` |
| `hybris_backend_decrypt` | `:47` | `drm_hybris.c:705` | `:778` |

Also used: `C.malloc`/`C.free` (libc), `C.memset` (`adamplay_cgo_bridge.go:25`), `C.CString`/`C.GoString`.

### 2.3 Go functions exported to C (`engine/core/drm/adamplay_cgo_bridge.go`)

* `adamplayBridgeAuth(char*, char*, int, void*)` (`:20-38`), registered as the auth callback
  (`adamplay_backend.go:233,361,516`).
* `adamplayBridgeState(char*, void*)` (`:40-66`), registered as the state callback (`:235`).

The Go preamble declares the callbacks with non-const `char*` (`adamplay_backend.go:50-51`); the header
uses `const char*` for the challenge/state string (`drm/drm_types.h:21-30`). The Rust side should use
`*const c_char`.

---

## 3. `struct drm_config` layout

`drm/drm_types.h:32-43`. The Go preamble re-declares it as an anonymous typedef with the same fields in the
same order (`adamplay_backend.go:18-29`), so both share one layout. Test program:
`engine-rs/crates/drm-sys/tests/layout.c` (built against the real header).

Output on this machine (Linux x86-64, LP64, `cc -I drm`):

```
sizeof(void*)               = 8
sizeof(int)                 = 4
sizeof(long)                = 8
sizeof(unsigned)            = 4
sizeof(size_t)              = 8
sizeof(struct drm_config)   = 80
alignof(struct drm_config)  = 8
offsetof(drm_config, base_directory  ) = 0
offsetof(drm_config, lib64_directory ) = 8
offsetof(drm_config, username        ) = 16
offsetof(drm_config, password        ) = 24
offsetof(drm_config, device_info     ) = 32
offsetof(drm_config, offline_only    ) = 40
offsetof(drm_config, auth_callback   ) = 48
offsetof(drm_config, auth_user_data  ) = 56
offsetof(drm_config, state_callback  ) = 64
offsetof(drm_config, state_user_data ) = 72
```

Layout notes: `offline_only` (int, 4 bytes) at 40 is followed by 4 bytes of padding, so
`auth_callback` starts at 48. The struct is 80 bytes with 8-byte alignment.

**Windows x64 (LLP64).** No mingw or wine is installed here, so the program could not be built for
Windows. Instead the same struct (same member types and order, no `long` members) was checked with
`clang --target=x86_64-pc-windows-gnu -fsyntax-only` using `_Static_assert` on `sizeof == 80`,
`sizeof(long) == 4`, and `offsetof` of `offline_only/auth_callback/auth_user_data/state_callback/
state_user_data == 40/48/56/64/72`; all assertions held. The layout is identical to Linux because the
struct contains only pointers (8 bytes on both) and one 4-byte `int`; the only LP64/LLP64 difference
(`long`) does not appear. **Verified by compiler for the struct shape, not by compiling the real header with
a Windows toolchain.** The `layout.c` file also compiles with `x86_64-w64-mingw32-gcc` when available.

Other ABI types used on the boundary: `uint64_t` for adam IDs (`drm_adam_id_t`, `adamplay_backend.go:31`),
`unsigned` (4 bytes on both platforms) for the epoch (`drm_hybris.h:61,69`), `uint32_t` for lengths,
`int` for return codes and buffer sizes. `hybris_backend_decrypt`'s `len` is `uint32_t`.

Rust: `#[repr(C)] struct DrmConfig { 5 x *const c_char, offline_only: c_int, auth_callback: Option<...>,
auth_user_data: *mut c_void, state_callback: Option<...>, state_user_data: *mut c_void }`, with
`size_of == 80` and the offsets above asserted in a test (rule R1).

---

## 4. Symbol reference (`drm-sys`)

Conventions: "borrowed" = the C side only reads the pointer during the call and copies anything it keeps;
"retained" = the C side keeps the pointer or a derived pointer after the call returns.

### 4.1 `int drm_init(const struct drm_config *cfg)`

`drm/drm_linux.c:61-87`.

* Takes `g_init_lock` (`:63`), copies `cfg->base_directory` into the static `g_base_dir[4096]`
  (truncated at 4095, `:65-67`; cleared if `cfg` or the field is NULL/empty, `:69`), stores the state
  callback and its user data in statics when `cfg != NULL` (`:72-75`; **a NULL `cfg` leaves the old
  callback in place**), sets `g_initialized`, copies the callback under the lock, unlocks, then **calls the
  state callback synchronously on the calling thread with `"RUNNING"`** (`:77-84`).
* Always returns 0 (`:86`). Go still checks `ret != 0` (`adamplay_backend.go:259-261`).
* Borrowed: `cfg` and all strings in it (Go frees them right after the call, `:249-257`).
  **Retained:** the state callback pointer and `state_user_data` until the next `drm_init` or
  `drm_shutdown` (`:73-74,93-95`). Go passes a C-malloc'd cell that is never freed (`:149-150`).
* Blocking: no. Thread: any.

### 4.2 `void drm_shutdown(void)`

`drm_linux.c:89-97`. Under `g_init_lock`: `g_initialized = 0`, clears `g_base_dir`, state callback and user
data. Does not touch the hybris/wrapper state (no teardown, section 1). Idempotent.
After it returns, no *new* state callback will start, but one already copied under the lock in `drm_init`
(`:79-80`) may still run (the copy is taken precisely so shutdown can race, `:78`).

### 4.3 `char *drm_get_account(void)`

`drm_linux.c:129-168`.

* Builds `"%s/MUSIC_TOKEN"` and `"%s/STOREFRONT_ID"` from `g_base_dir` under the lock (`:133-136`) and
  reads each with `read_file_trimmed` (`:32-57`): file size must be `1..=65536` bytes, trailing `\n`, `\r`
  and space stripped (`:41,54-55`).
* Returns `NULL` when `MUSIC_TOKEN` is missing/empty (`:141-145`); a missing `STOREFRONT_ID` becomes `""`
  (`:150`). Also `NULL` on allocation failure.
* Returns a `malloc`'d NUL-terminated JSON string
  `{"storefront_id":"<sf>","dev_token":"","music_token":"<mt>"}` (`:162-164`); values are escaped with
  `json_escape` (`:109-127`: `"` and `\` get a backslash, bytes < 0x20 become `\u%04x`; everything else,
  including non-ASCII bytes, is copied raw).
* **Caller frees with `free()`** (Go: `C.free`, `adamplay_backend.go:601`). The C runtime that allocated it
  must free it (Windows note in R6).
* Not blocking (file I/O only). Thread: any (takes `g_init_lock` briefly).

### 4.4 `int hybris_backend_init(const char *linker_dir, const char *lib64_dir, const char *core_path)`

`drm/drm_hybris.h:23-26`, `drm_hybris.c:468-622`.

* Sets process environment (`setenv`, so the strings are copied): `HYBRIS_LINKER_DIR=linker_dir` if
  non-empty (`:476-477`); `HYBRIS_LD_LIBRARY_PATH` and `HYBRIS_ANDROID_LIB64 = lib64_dir`, plus
  `ANDROID_ROOT=<lib64>/..` and `ANDROID_DATA=<lib64>/../../data` only if unset (`:480-492`). **This happens
  before taking the lock**, so a concurrent second caller races `setenv` with the first caller's loader.
* Takes the module lock `g_hybris.lock` for the whole load (`:494`, released `:533,595,620`): loads the
  embedded hybris core, `libCoreFP.so`, `libstoreservicescore.so`, `libandroidappmusic.so`, resolves
  `NfcRKVnxuKZy04KWbdFu71Ou` (`:529-586`), patches Android libcurl (Linux only, `:612`). Returns `0` on
  success, `-1` when the loader fails (`:531-535`) or the decrypt symbol is missing (`:593-597`).
* Idempotent: when already initialised it returns 0 immediately (`:495-498`).
* `core_path` is **ignored on Linux** (`:528`); on Windows it selects the core DLL (`:526`; NULL falls back
  to `HYBRIS_CORE_PATH` env then `libhybris-core.dll`, `drm/embedded_loader.c:175`, `drm/WINDOWS.md`).
  Go always passes `NULL` (`adamplay_backend.go:334`).
* Blocking: long (about 11 s per Go's comment, `:297-298`). Not interruptible.
* **Hard exit hazard:** `libhybris-core.so` calls `exit(1)` if `<linker_dir>/q.so` is missing
  (`adamplay_backend.go:323`). Go guards with `os.Stat` on `q.so` and on `lib64_dir` before calling
  (`:324-330`); the Rust wrapper must do the same (R16).
* Paths: Go passes `linker_dir = <dir of the engine executable>/hybris-linker` and
  `lib64_dir = <parent of baseDir>/rootfs/system/lib64` (`:264-268`).

### 4.5 `int hybris_fairplay_init(base_dir, device_info, lib64_dir, username, password, auth_cb, auth_ud)`

`drm/drm_hybris.h:40-43`, `drm_hybris.c:641-668`, `drm/native/drm_lib.c:196-363`.

* Returns `-1` if hybris is not initialised or the decrypt symbol is missing (`:646`).
* If FairPlay was already initialised (`fairplay_inited`): with both `username` and `password` non-NULL it
  logs in via `aml_lib_login_guarded` (`:647-651`, defined `drm/native/guard.cpp:98-120`, returns
  `drm_lib_login`'s 0/-1); otherwise returns 0 and **ignores** every other argument (including new
  `base_dir`/`device_info`).
* First init: builds a `drm_lib_config_t` on its stack with the wrapper state callback (stderr logger) and
  the supplied `auth_cb`/`auth_ud` (`:654-663`) and calls `aml_lib_init_guarded` (`:665`), which runs
  `drm_lib_init` and, on a C++ exception or a SIGABRT recovered by `siglongjmp`, calls
  `drm_lib_abort_init` and returns -1 (`guard.cpp:124-152`). `fairplay_inited = 1` only on rc 0 (`:666`), so
  a failed init can be retried and re-runs the whole sequence.
* What `drm_lib_init_impl` does (`drm_lib.c:196-356`), all under `g_init_mutex` (`:198`):
  stores callbacks globally (`:201-204`); sets `HYBRIS_ANDROID_LIB64` and calls `hybris_init_libs`
  (`:209-216`); copies `base_dir` into `g_base_dir_copy[1024]`, `device_info` (default
  `Music/4.9/Android/10/Samsung S9/7663313/en-US/en-US/dc28071e981c439e`) into `g_device_info_copy[512]`
  and splits it on `/` into `device_infos[9]` (`:220-242`); copies `username` into `g_username_copy[320]`
  and `password` into `g_pw_buf[256]` (`:246-253`); creates the request context (`:270`); signs in when
  credentials were given (`:281-293`); requests the playback lease and starts the recovery thread
  (`:295-310`); fetches storefront, dev token and music token (`fetch_account_tokens`, `:122-194`; on
  failure with no password it tries a silent sign-in, `:316-328`); writes `STOREFRONT_ID` and `MUSIC_TOKEN`
  under `base_dir` (`:339-344`); fires the wrapper state callback `"RUNNING"` (`:347-348`). On exit
  `forget_credentials()` zeroes the password and username copies (`:358-363`).
* Strings: **borrowed**, copied into fixed statics (truncating: base_dir 1023, device_info 511, username
  319, password 255 bytes; `snprintf`/`strncpy`, `:221,230,247,250`).
  **Retained:** `auth_cb` and `auth_ud` in `g_drm_auth_cb`/`g_drm_auth_ud` for the life of the process (they
  are only cleared by `drm_lib_shutdown`, which Go never calls; `drm_lib.c:436-444`), and they are called
  again by later sign-ins and by dialogs. `auth_ud` must therefore stay valid forever. `lib64_dir` is
  copied by `setenv`.
* Blocking: very long and unbounded: model-load plus network, plus every call of `auth_cb` blocks this
  thread until the user answers (Go waits up to 5 minutes per challenge, `adamplay_backend.go:854,878,896`).
  Not cancellable (Go comment, `:385-386`).
* Failure detail: `hybris_last_error()` (4.6). Thread: whichever thread calls it; the wrapper serialises
  init under `g_init_mutex` but **`drm_lib_login` (the already-initialised path) takes no lock**
  (`drm_lib.c:367-414`) and does not hold `g_fp_call_mutex`.

### 4.6 `const char *hybris_last_error(void)`

`drm_hybris.h:47`, `drm_hybris.c:670-674` returns `g_last_auth_error` (`drm/native/main.c:97`), a
`char[256]`.

* Static buffer, **no synchronisation of any kind**. Written by `login()` (clears `[0]` at start,
  `main.c:715`; fills from Apple's customer message, the last dialog, or fixed texts, `:722-762`) and by
  `snprintf(g_last_auth_error, 256, ...)` in `drm_lib.c:127,154,164,190,327,390,397`.
* "Valid until the next sign-in" (`drm_hybris.h:46`). Never freed. Always NUL-terminated within 256 bytes
  (all writers use `snprintf` with size 255/256). Truncation can cut a multi-byte UTF-8 sequence, so the
  Rust side must copy and decode **lossily**.
* Go reads it only after `hybris_fairplay_init` returned non-zero, on the same goroutine (`:368-376`).
  A non-empty value is returned as the error text; the exact string `"Sign-in cancelled"` (`main.c:762`) is
  mapped to `ErrSignInCancelled` (`:371-373`); empty gives
  `"Apple's sign-in did not complete (code N)"` (`:376`).
* Known writers' texts: `"Apple did not answer the sign-in request"`, Apple's `customerMessage`, the last
  dialog `"<title>: <message>"` (`main.c:722-740`), `"Apple rejected the sign-in"` (`:752,758`),
  `"Sign-in cancelled"` (`:762`), `"Signed in, but Apple returned no storefront ID | no dev token | no music
  token | no storefront"` (`drm_lib.c:127,154,164,190,390,397`), `"Your Apple session has expired. Sign in
  again."` (`:327`).

### 4.7 `void *hybris_open_kd_ctx_from_uri(const char *adam, const char *uri, unsigned *epoch)`

`drm_hybris.h:61`, `drm_hybris.c:681-701`.

* Returns `NULL` when hybris or FairPlay is not initialised (`:683-686`), when `adam` or `uri` is NULL
  (`:687`), when lease recovery is active (`:688-691`), or when the key context cannot be opened (the
  guard catches C++ exceptions and recovers a SIGABRT by `siglongjmp`, returning NULL,
  `guard.cpp:59-95`). **No error code or message is available**; details go to stderr only.
* Under `g_fp_call_mutex` it stores `*epoch = g_decrypt_epoch` (only if `epoch != NULL`, `:692-693`),
  then calls `aml_open_kd_ctx_guarded` -> `drm_lib_open_kd_ctx` -> `getKdContext(adam, uri)`
  (`drm_lib.c:509-512`). On NULL the epoch is still written.
* `adam == "0"` is the shared prefetch key: its context is cached in `preshareCtx` and returned directly
  on later calls (`main.c:821-836,880-891`); other keys are re-derived on each call ("contentKey changes
  per session", `main.c:818` comment). The cached prefetch value is invalidated and rebuilt by every
  lease refresh (`main.c:908-931`).
* Strings: **borrowed**; both are copied into libc++ strings inside `getKdContext` (`main.c:856-863`).
  Go frees them immediately after the call (`adamplay_backend.go:761-762`).
* Return value: an **opaque handle owned by `libandroidappmusic.so`; never free it.** `drm_lib_decrypt`
  dereferences it once more (`ctx = *(void **)kd_ctx`, `drm_lib.c:524`), so it is a pointer to the context
  slot, not the context. It becomes invalid when a lease refresh runs (`g_decrypt_epoch` changes,
  `resetAllContexts()` frees the contexts, `main.c:908-931`) and must only be used with the epoch returned
  alongside it.
* Blocking: network (FPS key fetch). The first call pays about 5 s of Android class loading
  (`adamplay_backend.go:691-694`). Holds `g_fp_call_mutex` for the whole call, so it serialises with every
  decrypt and with lease refresh.

### 4.8 `int hybris_backend_decrypt(void *ctx, unsigned epoch, uint8_t *data, uint32_t len)`

`drm_hybris.h:69`, `drm_hybris.c:705-718`.

* `-1` if `ctx` or `data` is NULL or FairPlay is not initialised (`:707`); `0` if `len < 16`
  (`whole = len & ~0xF == 0`, `:708-709`).
* Takes `g_fp_call_mutex` (`:710`). If `epoch != g_decrypt_epoch` returns **`HYBRIS_ERR_STALE_CONTEXT`
  (`-2`)** without touching `ctx` (`:712-713`); otherwise `drm_lib_decrypt(ctx, data, whole)` which calls
  `NfcRKVnxuKZy04KWbdFu71Ou(*(void**)ctx, 5, sample, sample, whole)` in place and returns 0
  (`drm_lib.c:516-529`; `-1` if `*ctx == NULL`, `:525`).
* **Only whole 16-byte blocks are decrypted**; the trailing `len % 16` bytes are left untouched
  (`:708,715`). The buffer is modified in place and must be writable for `len` bytes. Borrowed for the
  duration of the call; not retained.
* Return codes: `0` ok, `-2` stale (re-open the key), `-1` any other failure.
* Blocking: serialised behind `g_fp_call_mutex` (can wait for a key fetch or a lease refresh of seconds).

### 4.9 Stub symbols

`drm_get_hls_url`, `drm_get_progressive_url`, `drm_decrypt_itun`: section 8.

---

## 5. Callbacks

### 5.1 Auth callback

Type: `void (*)(const char *challenge_type, char *out_buf, int out_size, void *user_data)`
(`drm/drm_types.h:21-25`; `drm_auth_cb_t` in `drm/native/drm_lib.h:30`).

Callers (both inside `login()` under `g_init_mutex` when called from init; `credentialHandler` and
`dialogHandler` are invoked by Apple's authenticate flow on a library-chosen thread, which **blocks until
the callback returns**):

1. **`"2fa"`** (`main.c:481-502`). Buffer: `char code[32]` zero-filled, passed with `out_size = 32`
   (`:484-485`). Interpretation of the reply:
   * empty (`code[0] == 0`): no code; the request is **cancelled** and `g_auth_cancelled = 1`, which later
     makes `g_last_auth_error = "Sign-in cancelled"` (`:488-490`, `:761-762`);
   * begins with `__resend__` (`strncmp(code, "__resend__", 10)`): response type 1 (Apple re-sends the
     notification), password unchanged (`:491-495`);
   * begins with `__cant_devices__` (`strncmp(..., 16)`): response type 3 (phone-OTP sub-menu, which then
     arrives as a dialog), password unchanged (`:496-501`);
   * anything else: the first 6 bytes are `strncat`ed onto the password (`:502`).
   Before the callback, state `"WAITING_2FA"` is written (`:481`); and the password is first cut back to
   its original length (`amPasswordLen`, `:466-467`) so a second prompt does not send password+code1+code2.
   If `g_drm_auth_cb` is NULL the wrapper falls back to a code file (`args_info.code_from_file_flag`,
   `:508+`), which is not reachable in library mode.
2. **`"dialog_choice:<title>\n<button0>\n<button1>..."`** (`main.c:405-433`): raised for any dialog other
   than "Sign In" while a sign-in is in progress (`amUsername` set), with at least one button. The type
   string is built in `char type_buf[512]` (`:410-419`). Reply buffer `char choice[8]` zero-filled,
   `out_size = 8` (`:421-423`). Only the **first character** is read, and only if `'0'..'9'`; the index
   is clamped to `0` when `>= btn_count` (`:426-429`). State `"WAITING_DIALOG"` is written first (`:422`).
   Dialogs raised when no sign-in is in progress are auto-dismissed with the first button and never reach the
   callback (`:446-458`).
3. `"credentials"`: documented, never issued (section 1).

Go behaviour (`adamplay_cgo_bridge.go:21-38`): returns immediately with an unmodified buffer if
`size <= 0` or `buf == nil`; otherwise **zero-fills `size` bytes**, then returns (buffer all zero = "no
answer") if `ud == nil` or the handle value is not a `*adamplayBackend`; otherwise computes
`reply = b.answerChallenge(type)`, truncates it to `size-1` bytes and copies it (so the result is always
NUL-terminated). `answerChallenge` (`adamplay_backend.go:862-913`):

* no auth source registered -> `""`;
* `dialog_choice:` prefix -> split the rest at the first `\n` into title and button list, call
  `Challenge(ChallengeDialogChoice)` with a 5-minute timeout (`twoFactorTimeout`, `:854`); on error
  return `"0"`; else return the chosen index string;
* any other kind that is not `"2fa"` -> `""`;
* `"2fa"` -> `Challenge(ChallengeTwoFactor)` with a 5-minute timeout; on error `""`; the control values
  `"__resend__"` and `"__cant_devices__"` pass through unchanged; any other reply is filtered to its
  Unicode digit characters only (`verificationDigits`, `engine/core/drm/fairplay_setup.go:25-32`, which
  uses `unicode.IsDigit`, so non-ASCII digits are kept and would then fail in C).

User data: the Go backend passes `b.authBox`, a `C.malloc`'d `uintptr`-sized cell holding a `cgo.Handle` to
the backend (`adamplay_backend.go:150-152`); the callback reads the handle from the cell
(`adamplay_cgo_bridge.go:29`). The cell and handle are never freed.

### 5.2 State callback

Type: `void (*)(const char *state_name, void *user_data)` (`drm_types.h:28-30`).

Defined state strings (`drm_types.h:45-50`): `STARTING`, `LOGIN`, `WAITING_2FA`, `INITIALIZING_FAIRPLAY`,
`RUNNING`, `FAILED`. Strings that C code actually emits through a state callback: `RUNNING`
(`drm_linux.c:84`, `drm_lib.c:348`), `FAILED` (`drm_lib.c:431`, `main.c` main() only), `WAITING_2FA`
(`main.c:481`), `WAITING_DIALOG` (`main.c:422`), plus `STARTING`/`INITIALIZING_FAIRPLAY`/`FAILED` in
`main()` which is **not compiled** in library mode (`#ifndef DRM_LIB_BUILD`, `main.c:2246`;
`-DDRM_LIB_BUILD` in `drm/Makefile:103,104`). `RECOVERY` and `STOPPED` appear only in a comment
(`main.c:126`) and in Go's table. **The Go callback receives only `RUNNING`** (section 1).

The Go table that interprets them: `engine/core/drm/state.go:162-172`: `STARTING`, `LOGIN`,
`WAITING_2FA`, `WAITING_DIALOG`, `INITIALIZING_FAIRPLAY`, `RUNNING`, `RECOVERY`, `FAILED`, `STOPPED`;
unrecognised strings give a zero-valued result (`:176-178`).

Go callback behaviour (`adamplay_cgo_bridge.go:41-66`): `runtime.LockOSThread()` for the callback's
duration, resolves the channel from the handle in `ud`, converts the string, and does a **non-blocking
send** to `stateCh` (capacity 16, `adamplay_backend.go:143`); a full channel drops the state. It never
takes the backend mutex (it can run while `Start` holds it, since `drm_init` calls it synchronously from
inside `Start`, `:247` vs `:174`).

Threading of both callbacks: the C library may call them from a thread it created (cgo supports this),
and the state callback is called on the caller's own thread when it comes from `drm_init`. Rust callbacks
must be `extern "C"`, must catch panics (unwinding across the C frames is undefined behaviour), and must
not take any lock that `start`/`stop` hold.

---

## 6. Locks, threads, static buffers inside the C library

### 6.1 Locks

| Lock | Defined | Taken by | Notes |
|---|---|---|---|
| `g_init_lock` (shim) | `drm_linux.c:28` | `drm_init`, `drm_shutdown`, `drm_get_account` (only around reading `g_base_dir`) | Short holds. |
| `g_hybris.lock` | `drm_hybris.c:115` | `hybris_backend_init` for the entire library load | Re-entrant callers get 0 after the first finishes. |
| `g_init_mutex` | `drm_lib.c:117` | `drm_lib_init_impl` (whole init, including the auth callbacks), `drm_lib_shutdown`, `drm_lib_abort_init` | Not taken by `drm_lib_login`. `drm_lib_abort_init` force-unlocks it after an exception skipped the unlock (`:425-432`). |
| **`g_fp_call_mutex`** | `main.c:906` (`PTHREAD_MUTEX_INITIALIZER`, non-recursive) | `hybris_open_kd_ctx_from_uri` (`:692`), `hybris_backend_decrypt` (`:710`), `refresh_decrypt_ctx` (`main.c:910`, run by the C++ recovery thread) | "Serialises every call into Apple's FairPlay code" (`main.c:903-905`). Held across network I/O, so **all key opens and decrypts in the process are serialised**. `refresh_decrypt_ctx` calls `getKdContext` directly, not the locking wrapper, so it does not self-deadlock. |
| `g_ctx_mutex` | `main.c:140` | `getKdContext` around reads/writes of `preshareCtx`, never held over network calls (`:831-836,888-891`) | |
| `g_wp_lock` | `drm_hybris.c:186` | libcurl write-callback table for the phone-OTP hook | CLAUDE.md "Phone-OTP hook" rules apply; not part of the API surface. |
| `g_itun_mutex` | `main.c:112` | itun decryptor (unused from Go) | |

### 6.2 Threads

* The recovery thread is a detached C++ thread started by `start_recovery_thread` during init
  (`main.cpp:229-232`, `drm_lib.c:309`). It runs `refresh_decrypt_ctx()` (`main.cpp:191-195`) with
  exponential backoff (`kBackoffSecs`, `main.cpp:106`). While its state is not `Running`,
  `is_recovery_active()` returns 1 (`main.cpp:91-94`) and `hybris_open_kd_ctx_from_uri` returns NULL.
* The Go backend does **not** pin a goroutine to an OS thread for any C call. Calls run on:
  * `Start` (caller's goroutine): `drm_init` (`:247`);
  * login: `hybris_backend_init` + `hybris_fairplay_init` on a goroutine spawned by `signIn` (`:389`),
    abandoned (not cancelled) on timeout (`:394-401`);
  * session reuse: the same two calls on a background goroutine (`:302-312`);
  * `RetryFairPlay`: `hybris_fairplay_init` on the caller's goroutine (`:516`);
  * `warmDefaultKeyContext` goroutine (`:381,695-708`);
  * one goroutine per `DialCBCS` connection for key open and every decrypt (`:746-793`);
  * `GetAccount`, stubs, `drm_shutdown`: caller's goroutine.
  Each blocking cgo call occupies one OS thread for its duration.
* The only `runtime.LockOSThread` is inside the Go **state callback** for its own duration
  (`adamplay_cgo_bridge.go:42-43`), which has no effect on the C library.
* Signals: the C library installs a SIGABRT handler in a constructor (`guard.cpp:47-55`) and re-installs
  it (saving/restoring the previous one) around every `aml_open_kd_ctx_guarded` because "the Go runtime
  re-installs its own SIGABRT handler" (`guard.cpp:60-69,77,94`). `aml_lib_init_guarded` and
  `aml_lib_login_guarded` rely on the constructor-installed handler and do not re-install. The Rust
  wrapper and its dependencies must not claim SIGABRT. The recovery uses `thread_local` `sigjmp_buf`
  (`guard.cpp:34-35`). On Windows there is no SIGABRT recovery, only the C++ exception barrier
  (`guard.cpp:154-193`).
* Windows only: the wrapper swaps the FS base register per thread (`wrfsbase`, `drm_hybris.c:70-90`,
  restored by `hybris_guest_fs_leave`, `:618`, `drm_lib.c:265,275,288,332,352`). Go makes calls from
  arbitrary OS threads and (per CLAUDE.md) lossless works on Windows, so thread affinity is not required,
  but **unverified**: whether decrypt calls from threads other than the init thread are safe on Windows is
  not established by the code. A single dedicated DRM thread is the conservative design for the Rust
  wrapper if it is cheap (the C library serialises on `g_fp_call_mutex` anyway).

### 6.3 Static buffers (sizes, synchronisation) and two latent overflows

| Buffer | Size | Where | Synchronisation |
|---|---|---|---|
| `g_last_auth_error` | 256 | `main.c:97` | none (see 4.6) |
| `g_base_dir` (shim) | 4096 | `drm_linux.c:24` | `g_init_lock` |
| `g_base_dir_copy` | 1024 | `drm_lib.c:100` | `g_init_mutex` (init only) |
| `g_device_info_copy` | 512 | `drm_lib.c:101` | `g_init_mutex` |
| `g_username_copy` | 320 | `drm_lib.c:102` | init/login, wiped by `forget_credentials` |
| `g_pw_buf` | 256 | `drm_lib.c:103` | init/login, wiped by `forget_credentials` |
| `g_last_dialog` | 384 | `main.c:101` | none |
| `type_buf` (stack) | 512 | `main.c:410` | stack |

Latent overflows (C code, outside this task's remit to change, but the Rust wrapper must not make them
reachable):

* `dialogHandler` builds the `dialog_choice:` string with `pos += snprintf(type_buf + pos,
  sizeof(type_buf) - pos, ...)` (`main.c:411-419`). `snprintf` returns the length it *would* have
  written, so once `pos >= 512` the size argument underflows to a huge `size_t` and later appends write
  past the buffer. Reachable only with a dialog title plus buttons over ~500 bytes.
* `credentialHandler` does `strncat(amPassword, code, 6)` (`main.c:502`) into `g_pw_buf[256]`; the password
  is truncated to 255 bytes (`drm_lib.c:250-251`), so a password longer than 249 bytes overflows by up to
  6 bytes. The Rust wrapper should reject passwords longer than 249 bytes (and usernames over 319) before
  calling.

---

## 7. What the Go backend does around the calls

All in `engine/core/drm/adamplay_backend.go` unless noted.

### 7.1 State and accounting

Fields (`:74-104`): `mu`, `running`, `gen`, `active`, `drained`, `hybrisReady`, `hybrisInitDone`,
`stateCh` (16), `eventCh` (16), `authBox`/`stateBox` C cells, `authSrcV atomic.Value`, `loops sync.Once`,
`retrying atomic.Bool`.

* `enter(gen)` (`:111-119`): under `mu`; refuses with `errBackendStopped`
  (`"DRM backend is not running"`, `:106`) if `!running` **or** (`gen != 0 && gen != b.gen`); else
  `active++` and returns `leave`. `gen == 0` means "this call carries no key context" (account/stub
  calls). `leave` (`:121-129`) decrements and closes `drained` when it reaches zero while a stop waits.
* `currentGen()` (`:131-135`). `gen` is incremented once per successful `Start`, **after** `drm_init`
  succeeded and **before** hybris starts (`:270-271`). It is not reset by `Stop`.
* `quiesce(timeout)` (`:439-458`): sets `running = false` first (so new `enter` calls fail at once), then
  waits up to `timeout` for `active` to reach zero; returns whether it drained.
* **Not counted:** `hybris_backend_init` and `hybris_fairplay_init` do not call `enter`
  (`:334,361,516`); `Stop` does not wait for them or for the abandoned sign-in goroutine.

### 7.2 Start

`Start(ctx, cfg)` (`:157-316`):

1. With credentials: wait for any background hybris init (`hybrisInitDone`) or `ctx.Done()` first
   (`:158-171`) so a sign-in never runs concurrently with a session-reuse init. This runs **before**
   `mu` is taken.
2. Lock `mu` for the **rest of `Start`** (`:173-174`). `authSrcV` exists precisely so the auth callback can
   read the auth source while `Start` holds `mu` (`:84,555-556`).
3. Start the single process-wide `stateLoop` once (`loops.Do`, `:180`).
4. `baseDir = cfg.BaseDir` or `<drmDir>/files` (`:185-188`); `MkdirAll(baseDir/mpl_db, 0700)` (`:194`).
5. Delete stale FairPlay key/cache stores before init: `kvs.sqlitedb(-wal,-shm)`, `kvs.db`,
   `httpcache.sqlitedb(-wal,-shm)` under `mpl_db/` (`:209-217`). `accounts.sqlitedb` and
   `cookies.sqlitedb` are kept.
6. Build `drm_config` on the Go side: only `base_directory`, `device_info`, `offline_only = 0`,
   `auth_callback`, `state_callback`, `state_user_data = stateBox` are set; `username`/`password` only when
   both are non-empty; `lib64_directory = NULL`, `auth_user_data = NULL` (`:223-244`). Call `drm_init`;
   free all four C strings immediately (`:247-257`). Non-zero -> `"drm_init failed with code N"`
   (`:259-261`).
7. `lib64Dir = <parent of baseDir>/rootfs/system/lib64`; linker dir = `<exe dir>/hybris-linker`
   (`:264-268`). `running = true; gen++` (`:270-271`). Emit an initial `ProcessRunning/ManagerReady` event
   with message "native backend initialized (ALAC init pending)" (`:274-279`).
8. With credentials (login): **synchronously** `signIn` (runs `runHybrisInit` on its own goroutine, bounded
   by `ctx`) and on error set `running = false`, call `drm_shutdown`, return the error (`:288-293`); on
   success `hybrisReady = true` and emit FairPlayReady (`:294-295`). Without credentials and
   `!hybrisReady`: start the init on a background goroutine (`:296-313`) and return immediately
   ("AAC is ready while FairPlay loads").

`runHybrisInit` (`:322-383`): stat `q.so` and `lib64Dir` (setup errors are prefixed with
`SetupErrorPrefix`), `hybris_backend_init(linker, lib64, NULL)`; for session reuse require
`<baseDir>/session-ready` and **delete `MUSIC_TOKEN` when the marker is absent** (`:344-350`);
`hybris_fairplay_init(baseDir, deviceInfo, lib64Dir, user, pass, bridgeAuth, authBox)`
(`:352-361`, device string from `DeviceInfo(baseDir)`, `deviceid.go:30-64`); on failure translate
`hybris_last_error` (4.6); on success write `session-ready` containing `1` (0600) and start
`warmDefaultKeyContext` (`:378-381`).

`RetryFairPlay(mut)` (`:465-528`): single-flight via `retrying`; waits up to 30 s for a running init;
requires `session-ready`; writes the web token to `MUSIC_TOKEN` (0600); calls `hybris_fairplay_init` with
no credentials; on success sets `hybrisReady` and emits FairPlayReady.

### 7.3 Stop and shutdown order

`Stop()` (`:532-541`): (1) `quiesce(15 s)`: logs and continues if calls are still inside the library after
15 s (`:533-535`); (2) lock `mu`, `drm_shutdown()` (`:537-539`). `hybrisReady`, `hybrisInitDone` and the
hybris runtime are **not** reset, so a later `Start` without credentials skips hybris init
(`:296 !b.hybrisReady`). A later `Start` increments `gen` (key contexts from the previous run are refused
by `enter`, even though the C epoch has not changed).

Callers: `DRMManager.authenticate` stops a running backend then starts with credentials
(`engine/core/drm/manager.go:397-404`); `DRMManager.Shutdown` stops on process exit
(`manager.go:487-501`, skipped when a sign-out is pending, `:493-497`).

### 7.4 Key open and decrypt

`DialCBCS` (`:714-796`): creates a `net.Pipe`, captures `gen = currentGen()` at dial time (`:717`), reads
`hybrisReady` and waits up to 60 s for the background init if it is still running (`:719-740`), then
serves the pipe from a goroutine (`:746`) running `serveCBCS` (section 9). `hybrisReady` is captured
**by value** for the lifetime of the connection (`:720,749`).

Open (`:748-767`): `enter(gen)` -> `hybris_open_kd_ctx_from_uri(adam, uri, &epoch)` -> free the two strings
-> `leave()` (the in-flight window covers only the open call, `:752-763`). `NULL` ->
`"FairPlay key context failed for adamID=<id> uri=<uri>"`. If `!hybrisReady` ->
`"FairPlay is not ready: cannot open ALAC key <uri>"`.

Decrypt closure (`:768-788`): samples shorter than 16 bytes are returned without calling C (`:769-771`);
otherwise `enter(gen)` per sample -> `hybris_backend_decrypt(ctx, epoch, ptr, len)`:
`0` ok; `HYBRIS_ERR_STALE_CONTEXT` -> `"FairPlay key context invalidated by a lease refresh"`; anything else
-> `"FairPlay decrypt failed (size=N): ret=R"`. An error from the closure makes `serveCBCS` return
`"decrypt CBCS sample: ..."`, the goroutine logs it, `defer server.Close()` runs and the client sees the
pipe close. The client side (`engine/core/fairplay/cbcs.go`) then reconnects and reopens keys (the comment
at `adamplay_backend.go:781-782` states this; proactive reconnect logic is at `cbcs.go:144-180`; the exact
reactive path was not traced for this document).

Each connection captures one `(ctx, epoch, gen)` per key; a context is never reused across connections.

`warmDefaultKeyContext` (`:695-708`): `enter(currentGen())`, opens `("0", "skd://itunes.apple.com/P000000000/s1/e1")`
(`defaultKeyURI`, `:689`) with `epoch = NULL`, logs the duration. The result is discarded; it exists to
fill the C-side prefetch cache.

### 7.5 Events and state

`stateLoop` (`:804-839`): one goroutine for the process; for each string from `stateCh` runs
`ParseStateFile`, **caps `FairPlay` to `FairPlayUnknown` when `!hybrisReady`** (`:809-817`), builds a
snapshot and does a non-blocking send to `eventCh` (capacity 16; full means dropped, `:831-837`).
`emitState` is likewise non-blocking (`:405-411`).

### 7.6 `GetAccount`

`enter(0)`; `drm_get_account()`; on NULL falls back to `accountFallback` (web-session token) and accepts
it only if `MusicToken != ""` (`:582-600`); else `"failed to get account info"`; JSON parse errors ->
`"failed to parse account JSON: ..."` (`:604-606`).

---

## 8. Stub symbols and the Go errors they produce

All three go through `enter(0)` first, so a stopped backend returns `"DRM backend is not running"` before
any C call.

| C symbol | Behaviour | Go error | Callers |
|---|---|---|---|
| `char *drm_get_hls_url(uint64_t)` | always `NULL` ("Go provider builds the HLS URL", `drm_linux.c:172-176`) | `fmt.Errorf("failed to get HLS URL for asset %d", adamID)` (`adamplay_backend.go:566-567`) | `DRMManager.GetM3U8` (`manager.go:180-189`); no engine code outside `core/drm` calls it (grep of the module) |
| `int drm_get_progressive_url(uint64_t, char**, char**, int*)` | returns `-1`, **does not write any out-parameter** (`drm_linux.c:178-185`) | `"failed to get progressive URL for asset %d"` (`:629-631`) | MV open when `ADAM_MV_PROGRESSIVE=1`, non-fatal with a 5 s timeout (`engine/core/apple/provider.go:340-352`); the API adapter (`cmd/apiserver.go:103-105`) |
| `int drm_decrypt_itun(uint64_t, uint8_t*, uint32_t, uint32_t*)` | returns `-1`, does not touch buffers or `*out_size` (`drm_linux.c:189-196`) | for the first non-empty sample: `"itun decryption failed for sample %d with code %d"` with code `-1` (`:675-677`); empty samples are skipped (`:662-664`); a non-empty failure returns `nil, err` | `DRMManager.DecryptItunSamples` (`manager.go:207-212`), adapter (`apiserver.go:107-109`) |

The Go code that would consume a success (free of `url` and `dk` with `C.free`, `adamplay_backend.go:633-640`;
the "empty downloadKey and no decryptor" error, `:645-647`; the `outSize > len(sample)` check, `:679-681`)
is unreachable with the current C. The wrapper's real equivalents exist but are not exported through
`drm_linux.c` (`drm_lib_get_m3u8`, `drm_lib_get_mv`, `drm_lib_decrypt_itun`, `drm_lib.c:448-555`).
Recommendation for `drm-sys`: bind the six `drm_*` symbols, but implement the three stubs as pure Rust
returning the same errors (and keep the C call behind a feature if parity tests are wanted).

---

## 9. The CBCS in-process protocol (consumer of key open and decrypt)

`engine/core/drm/cbcs_serve.go:12-85` (Rust port must keep it because the fairplay client depends on it):

```
repeat:  [u8 len][adamID bytes] [u8 len][keyURI bytes]            select a key
         ( [u32 LE size][sample bytes] -> [same-size decrypted bytes] )*
         [u32 LE 0]                                               end of this key (NOT the connection)
```

* EOF where a header or size would start ends the connection cleanly; EOF inside a record is an error.
  An empty `adamID` ends the session (`:35-37`, mirrors `handle()` in `main.c:969`). A zero-length
  length byte is valid for the URI (`readShortBytes`, `:93-107`).
* Size limit 64 MiB per sample (`maxCBCSSample`, `:14,63-65`).
* The key is opened before the first sample; open errors terminate the connection (`:51-56`).
* The context is checked each loop (`ctx.Err()`, `:47-49,58-60`).
* Samples are decrypted in place and written back the same length (`:70-76`).

---

## 10. libvlc boundary (`vlc-sys`)

Files: `engine/core/vlc/player.go`, `callbacks.go`, `player_nocgo.go`. The binding target is the **libvlc 3.0
ABI** (headers here: 3.0.24, `/usr/include/vlc/`).

### 10.1 libvlc functions used (complete list)

| Function | Where | Notes |
|---|---|---|
| `libvlc_new(0, NULL)` | `player.go:35` | no arguments; NULL -> error "libvlc_new failed — is libvlc.so.5 in LD_LIBRARY_PATH?" (`:37`) |
| `libvlc_media_player_new(inst)` | `:39` | NULL -> `libvlc_release(inst)`, error (`:40-43`) |
| `libvlc_set_user_agent(inst, name, agent)` | `:50` | `"Adam"`, `"Adam/1.4.1"` |
| `libvlc_set_app_id(inst, id, version, icon)` | `:51` | `"io.github.silentone12725.Adam"`, `"1.4.1"`, `"adam"`; strings freed right after (`:52-54`), so libvlc copies them |
| `libvlc_media_new_location(inst, url)` | `:70` | URL loading fallback (loopback HTTP) |
| `libvlc_media_new_callbacks(inst, open, read, seek, close, opaque)` | `callbacks.go:54-59` | see 10.2 |
| `libvlc_media_release(media)` | `:74,102` | released immediately after `set_media` (player keeps its own reference) |
| `libvlc_media_player_set_media(mp, media or NULL)` | `:77,104,120` | NULL detaches |
| `libvlc_media_player_play(mp)` | `:127` | non-zero -> `"vlc: play failed (ret %d)"` |
| `libvlc_media_player_stop(mp)` | `:119,269,281` | joins the input thread (blocks while a read callback is blocked) |
| `libvlc_media_player_release(mp)`, `libvlc_release(inst)` | `:282,286` | in `Close` |
| `libvlc_media_player_get_state(mp)` | `:163,190,211` | polled, no events |
| `libvlc_media_player_set_time(mp, ms)` | `:168,192` | |
| `libvlc_media_player_get_time(mp)`, `libvlc_media_player_get_length(mp)` | `:209-210` | returned unmodified (libvlc returns `-1` when unknown) |
| `libvlc_media_player_set_pause(mp, 1|0)` | `:231,241` | |
| `libvlc_audio_get_volume`, `libvlc_audio_get_mute` | `:143,147` | volume `< 0` -> fall back to the last requested value |
| `libvlc_audio_set_mute(mp, 0)`, `libvlc_audio_set_volume(mp, v)` | `:258-259` | |

**There is no event-manager use** (no `libvlc_event_attach`, no `libvlc_media_add_option`, no audio
output or device selection, no rate/seek-by-position). "Event handling" is polling of
`libvlc_media_player_get_state` (including the 100 ms / 10 s poll in `SetTime`).

State mapping (`player.go:291-312`, enum `libvlc_state_t` values 0..7 in `/usr/include/vlc/libvlc_media.h:90-102`):
`NothingSpecial -> "stopped"`, `Opening -> "opening"`, `Buffering -> "buffering"`, `Playing -> "playing"`,
`Paused -> "paused"`, `Stopped -> "stopped"`, `Ended -> "ended"`, `Error -> "error"`, other `-> "unknown"`.
`Time()` returns `(0, 0, "stopped")` when the player is closed (`:204-207`).

### 10.2 `libvlc_media_new_callbacks` semantics

Signatures (3.0, `/usr/include/vlc/libvlc_media.h:~340-389`; Go declarations `callbacks.go:9-12`):

```
int     open (void *opaque, void **datap, uint64_t *sizep);   // 0 ok, non-zero error
ssize_t read (void *opaque, unsigned char *buf, size_t len);  // >0 bytes, 0 = EOF, -1 = error
int     seek (void *opaque, uint64_t offset);                 // absolute; 0 ok, -1 error
void    close(void *opaque);
```

Go implementation:

* `opaque` is a C-malloc'd cell holding a `cgo.Handle` to the `callbackMedia` (`callbacks.go:45-51`), so no
  Go pointer crosses into C. The cell is **owned by the Go side**: it is freed only in `release()` after
  libvlc is stopped and detached (`:62-67`).
* `open` (`:74-86`): sets `*datap = opaque` (so `read/seek/close` receive the same pointer), seeks the
  source to 0 (resets the EOF flag), writes `*sizep = Source.Size()` or `UINT64_MAX` when the size is
  negative/unknown, returns 0; returns -1 if the seek fails. libvlc may call `open` **more than once**
  for one media (probing, reopen); each call re-seeks to 0.
* `read` (`:89-112`): `len == 0` returns 0 immediately (`:90-92`, which libvlc would read as EOF; libvlc
  does not request zero-length reads in practice, **unverified**). Otherwise loops on `Source.Read`: returns
  the byte count when `> 0` (any accompanying error is dropped); on `io.EOF` with 0 bytes sets the
  `eof` flag and returns 0; on any other error returns -1; a `(0, nil)` result loops again.
* `seek` (`:115-126`): clears the `eof` flag, `Source.Seek(offset, io.SeekStart)`, 0 or -1. `offset` is
  `uint64` cast to `int64`.
* `close` is a **no-op** (`:129`): the opaque cell outlives every open.
* `Source` contract (`:27-32`): `io.ReadSeeker`, `Size() int64` (-1 unknown), `Abort()` (must unblock any
  blocked `Read`, after which reads return an error), `Close()`. `Read` may block until data arrives
  (download-in-progress readers) and `Seek` past the written length is allowed (the next read blocks):
  `engine/core/diskcache/diskcache.go:505-585`. Committed-file sources never block and have a no-op
  `Abort` (`cmd/handlers_vlc.go:243-254`).
* `SourceEnded()` (`player.go:215-222`) distinguishes a clean end of data from a failed/aborted read: the
  `eof` flag is set only by a clean EOF and cleared by `open`/`seek`.
* libvlc invokes the callbacks on its own input thread (a non-Go thread); the Go callbacks never take
  `Player.mu` (so a blocked read cannot deadlock `Stop`).

### 10.3 Ownership, abort and release order

`detachLocked()` (`player.go:114-123`), called with `mu` held by `LoadSource`, `Load`, `Stop`, `Close`:

1. `src.Abort()` (unblocks a read stuck on an in-progress download);
2. `libvlc_media_player_stop(mp)` (joins the input thread; would hang forever if step 1 did not unblock);
3. `libvlc_media_player_set_media(mp, NULL)` ("so nothing can re-invoke the open callback on a released
   source", `:111-113`);
4. `cm.release()`: `src.Close()`, `handle.Delete()`, `free(opaque)`;
5. `p.cur = nil`.

`LoadSource` (`:85-108`): if the player is closed it aborts and closes `src` and errors (`:89-93`). Else
detach the previous media, create the callback media; if `libvlc_media_new_callbacks` returns NULL it calls
`cm.release()` (which closes `src`) and errors (`:97-100`). Then `set_media`, `p.cur = cm`,
`lastURL = ""`, `play`. **The player owns `src` from the call on, on every path** (including errors).
`Load(url)` (`:59-80`) uses `media_new_location`, detaches any callback source first, `set_media`, `play`;
it does **not** call `libvlc_media_player_stop` before `set_media`.

`Stop()` (`:264-272`): detach, `libvlc_media_player_stop` again, `loadGen++`. `Close()` (`:275-289`):
`loadGen++`, detach, stop, `media_player_release`, `libvlc_release`, fields set to NULL; later calls are
no-ops or return `"vlc: player closed"`.

Volume: `SetVolume` clamps to 0..200, **unmutes then sets volume** (`:244-260`); `Load`/`LoadSource` never
reapply volume or mute (`:131-132`). `Volume()` reads live libvlc state (`:135-148`).

`SetTime(ms)` (`:154-199`): negative ignored; closed player ignored; if state is Playing or Paused apply
immediately; otherwise capture `loadGen` and spawn a goroutine polling every 100 ms for up to 10 s that
applies the seek when the state becomes Playing/Paused and drops it when `loadGen` changed or the player
closed (so `Stop`/`Load`/`Close` cancel it, `loadGen++` at `:126,270,278`).

Locking: every method takes `Player.mu`; the state read in `SetTime` releases it before re-taking it
(`:163-173`).

The `!cgo` stub (`player_nocgo.go`): `New()` returns `ErrUnavailable` (`"vlc: built without cgo, lossless
playback is unavailable"`); every method is a no-op; the engine treats a failed `New` as "no player".

---

## 11. Rules the Rust wrapper must reproduce

"Fake C library" means a small `cdylib`/static test library exporting the same symbols (a `drm_fake.c`),
linked in place of `libdrm_client` (or a trait object for the pure-Rust layers).

**R1. Struct layout.** `#[repr(C)] DrmConfig` is 80 bytes, align 8, offsets 0/8/16/24/32/40/48/56/64/72.
Ref: section 3, `drm/drm_types.h:32-43`, `adamplay_backend.go:18-29`. Test: build `layout.c` in a
`build.rs` test (or in CI) and assert Rust `size_of`/`offset_of!` equal its output; run on Linux and
Windows x64 CI.

**R2. Callback registration.** `drm_init` must receive the state callback with a user-data pointer that
stays valid until the next `drm_init`/`drm_shutdown`; it is invoked synchronously on the calling thread
with `"RUNNING"` before `drm_init` returns. Ref: `drm_linux.c:79-84`, `adamplay_backend.go:233-238`. Test:
fake `drm_init` calls the callback inline; assert the callback fires while the caller holds the backend
mutex without deadlock, and that the string is `RUNNING`.

**R3. Strings are borrowed and must be NUL-clean.** Pass `CString`s that live only for the call; reject
interior NULs and fail instead of truncating (Go's `C.CString` silently allows them). Reject password
longer than 249 bytes and username longer than 319. Ref: `adamplay_backend.go:223-257`; `drm_lib.c:247-253`;
`main.c:502` (section 6.3). Test: fake records the pointer, test frees the `CString` after the call and
asserts the fake copied; test that a 250-byte password is rejected before any C call.

**R4. `drm_get_account` result.** Free with the same C runtime's `free`; parse the JSON schema
`{storefront_id, dev_token, music_token}`; NULL means "no files" -> use the fallback account if its token
is non-empty, else the error `"failed to get account info"`. Ref: `adamplay_backend.go:588-608`;
`drm_linux.c:129-168`. Test: fake returns a malloc'd string, run 10 000 times and assert no growth in
`mallinfo2().uordblks`; fake returns NULL, assert fallback and error text; a token with `"` and `\` is
escaped correctly.

**R5. Free with the allocator's `free`.** On Windows the DLL is a UCRT mingw build; use the UCRT `free`
(Rust's `libc::free` on the `*-pc-windows-msvc` target resolves to ucrtbase; **unverified**, check on the
VM) and never `Box::from_raw`/Rust's allocator. Ref: `adamplay_backend.go:569,601,634,638`. Test: on
Windows CI, fake DLL allocates with `malloc`, the wrapper frees, run under Application Verifier or a heap
check.

**R6. Opaque key handle semantic.** The handle returned by `hybris_open_kd_ctx_from_uri` is a
`(*mut c_void, epoch: c_uint)` pair that is never freed, never dereferenced, and never used without its
epoch; it is only valid with the `gen` it was opened under. Ref: `drm_hybris.h:55-61`,
`adamplay_backend.go:759-760,778`. Test: fake returns a distinct sentinel pointer, test asserts the Rust
type exposes no deref and that decrypt passes the same epoch.

**R7. Epoch values.** `hybris_open_kd_ctx_from_uri` writes the epoch even when it returns NULL; when the
caller passes NULL for `epoch` it must not be written. Ref: `drm_hybris.c:692-693`. Test: fake counts
writes; the warm-up call passes NULL.

**R8. Decrypt.** Skip the C call when `len < 16`; pass the whole sample (C decrypts only `len & !15` bytes
and leaves the tail in the clear); map `0 -> Ok`, `-2 -> Stale`, other -> `Failed(ret)` with the message
`"FairPlay decrypt failed (size=N): ret=R"`. Ref: `adamplay_backend.go:768-786`; `drm_hybris.c:707-717`.
Test: fake decrypt XORs `len & !15` bytes; lengths 0, 15, 16, 17, 33; fake returns -2 after "refresh".

**R9. Stale context is an error, not a retry.** On `-2` return an error up so the CBCS connection closes
and the client reconnects and reopens keys; do not retry decrypt with the old context. Ref:
`adamplay_backend.go:780-783`; `cbcs_serve.go:70-72`. Test: fake open returns epoch 1, bump fake epoch to 2,
assert decrypt -> Stale -> the pipe is closed -> a new `DialCBCS` opens a new context with epoch 2.

**R10. In-flight accounting.** Every C call that uses key state or reads account state is wrapped in
`enter(gen)`/`leave`; `gen == 0` for calls without key state; stop refuses new calls first and waits at
most 15 s for the counter to reach zero before calling `drm_shutdown`. `hybris_*_init` calls are not
counted. Ref: `adamplay_backend.go:111-135,439-458,532-541`; tests in
`adamplay_backend_inflight_test.go:11-81`. Test: port the three Go tests (drain waits, stuck call times out
with `false`, old generation rejected, gen-less calls allowed while running) against the Rust type, with a
fake `hybris_open_kd_ctx_from_uri` that blocks on a condvar.

**R11. Generations.** `gen` increments exactly once per successful `Start`, after `drm_init` succeeded;
never reset by `Stop`; each `DialCBCS` captures it at dial time. Ref: `:270-271,717`. Test: Start, dial,
Stop, Start, use old connection's decrypt -> `errBackendStopped`-equivalent.

**R12. Start order and side effects.** Create `mpl_db/` (0700); delete the seven stale files listed in 7.2
before `drm_init`; `drm_init`; on login failure set `running = false` and call `drm_shutdown`; marker file
`session-ready` is required for session reuse and **its absence deletes `MUSIC_TOKEN`**; marker written
with content `1`, mode 0600, only after `hybris_fairplay_init` returns 0. Ref: `:194-217,288-293,344-350,378`.
Test: temp dir fixtures; fake init returns 0/-1; assert file operations and their order.

**R13. Guard the hard exit.** `stat(<linker>/q.so)` and `stat(lib64)` before `hybris_backend_init` and map
a miss to a setup error instead of calling (the C side `exit(1)`s). Ref: `adamplay_backend.go:323-330`.
Test: fake `hybris_backend_init` calls `abort()` when `q.so` is missing; run the wrapper in a subprocess
and assert it returns the setup error without reaching the fake.

**R14. Background init and serialisation.** Session reuse: `hybris_backend_init` + `hybris_fairplay_init`
on a background thread, `hybrisInitDone` signalled (success or failure); a Start with credentials waits for
it (or `ctx`) before running; `DialCBCS` waits up to 60 s for it. Sign-in runs on its own thread, bounded
by the caller's deadline, and **is abandoned, not cancelled, on timeout**; its late result is only logged.
Ref: `:158-171,296-313,385-403,727-740`. Test: fake `hybris_fairplay_init` sleeps 2 s; with a 100 ms
deadline `start` returns a timeout error within ~100 ms and the fake still completes without a crash;
`DialCBCS` returns `ctx.Err()` if cancelled while waiting.

**R15. `hybris_fairplay_init` arguments and idempotence.** Pass `base_dir`, the device string
(`Music/4.9/Android/10/Samsung S9/7663313/en-US/en-US/<16 hex>`), `lib64_dir`, credentials (or NULL/NULL),
the Rust auth callback and a never-freed user-data pointer. A second call after success with no
credentials is a no-op that ignores the arguments. Ref: `drm_hybris.c:646-651`; `deviceid.go:30-64`. Test:
fake returns 0 then records that the second call's arguments were ignored; assert the wrapper does not
rely on them.

**R16. Auth user data lives forever.** The C side keeps `auth_cb`/`auth_ud` after init returns and calls
them later (re-sign-in, dialogs). Leak a `Box` (or use a `'static` registry) and never drop it. Ref:
`drm_lib.c:201-204,436-444`; `adamplay_backend.go:150-152`. Test: fake stores the pointers, returns, then
calls the callback from a second thread 100 ms later while the Rust test has dropped every local.

**R17. Auth callback body.** `size <= 0` or NULL `buf` -> return untouched; else zero-fill `size` bytes;
NULL `ud`/unknown handle -> leave zeros; compute the reply; truncate to `size-1`; copy. Never panic across
the boundary (`catch_unwind`). Never take the backend mutex. 2FA reply: keep only digits unless the value
is exactly `__resend__` or `__cant_devices__`; timeout and error -> empty (cancels); dialog choice error ->
`"0"`; challenge text is `dialog_choice:<title>\n<btn0>\n<btn1>...`. 5-minute bound per challenge.
Ref: `adamplay_cgo_bridge.go:21-38`; `adamplay_backend.go:84,854-913`; `fairplay_setup.go:25-32`; C reads at
`main.c:421-429,484-502`. Test: fake calls the callback with buffer sizes 32 and 8 and sentinel-filled
buffers (checks full zero fill and NUL termination), with a reply longer than the buffer (truncation to
`size-1`), a 7-digit code (C uses 6), `size = 0`, and a NULL `ud`; run the callback while another thread
holds the backend mutex.

**R18. `hybris_last_error`.** Read only after a non-zero return, on the calling thread, copy immediately,
decode lossily, compare against `"Sign-in cancelled"` to produce the cancelled error, else use the text,
else `"Apple's sign-in did not complete (code N)"`. Ref: `adamplay_backend.go:368-376`. Test: fake sets a
static buffer to each message in 4.6 (one with a truncated UTF-8 tail), assert mapping.

**R19. State callback.** Non-blocking send into a bounded channel (16); drop on full; one state loop for
the process life; FairPlay state is capped at Unknown until FairPlay is actually ready; all nine strings in
`state.go:162-172` map as listed, unknown -> zero value. Ref: `adamplay_cgo_bridge.go:41-66`;
`adamplay_backend.go:804-839`. Test: fire 40 states from a thread without a consumer, assert the callback
never blocks and exactly 16 are buffered; fire `RUNNING` with `hybrisReady = false`, assert FairPlay
`Unknown`.

**R20. Stub symbols.** Return the fixed errors in section 8 after `enter(0)`; `drm_get_progressive_url`
and `drm_decrypt_itun` do not write their out-parameters. Ref: `drm_linux.c:172-196`;
`adamplay_backend.go:559-572,612-686`. Test: pure-Rust: each stub returns exactly the documented message;
empty samples are skipped; a stopped backend returns `"DRM backend is not running"` first.

**R21. Signals and threads.** Do not register SIGABRT handlers (the C library owns it, `guard.cpp:47-95`);
no `signal-hook`-style crates that install one. Do not hold any Rust lock across a C call that can block on
the network or call back. Consider one dedicated DRM thread on Windows (6.2). Test: after loading the fake
(which installs a SIGABRT handler in a constructor), assert `sigaction(SIGABRT)` is unchanged after the
wrapper initialises; deadlock test with the callback.

**R22. Nothing is torn down.** `Stop` calls `drm_shutdown` only; it does not unload libraries, reset
`hybrisReady`, or stop C threads; a later `Start` must still work and must not re-run
`hybris_backend_init` unless `hybrisReady` is false. Ref: `:296,537-541`; `drm_linux.c:89-97`. Test:
Start/Stop/Start with a fake that counts `hybris_backend_init` calls (expect 1).

**R23. CBCS protocol.** Reproduce `serveCBCS` exactly (section 9), including the 64 MiB limit, EOF
semantics, and "zero size ends the key, not the connection". Ref: `cbcs_serve.go`; tests
`cbcs_serve_test.go`, `cbcs_serve_fsm_test.go` are portable as-is. Test: port both Go test files.

**R24. libvlc source ownership and teardown order.** Detach sequence: Abort -> `libvlc_media_player_stop`
-> `set_media(NULL)` -> close source -> free opaque; the opaque cell must outlive every callback; the
close callback is a no-op; the player owns the source on every path including errors. Ref: `player.go:85-123`,
`callbacks.go:62-67,129`. Test: use a real libvlc if present (as the Go tests do, skipping otherwise,
`callbacks_test.go:62-71`) or a fake libvlc that records the call order and calls `read` from a second
thread: assert `Stop()` completes while a blocked read is pending (the Go test
`TestStopUnblocksPendingRead`, `callbacks_test.go:92-110`), and that the source `close` ran exactly once.

**R25. libvlc read/seek/open semantics.** `open`: `*datap = opaque`, seek 0, `*sizep = size or u64::MAX`;
`read`: return `>0`, `0` on clean EOF (set `ended` flag), `-1` on any error, loop on `(0, Ok)`; `seek`:
clear `ended`, `SeekStart` only; `SourceEnded()` true only after a clean EOF with no later seek/open.
Ref: `callbacks.go:74-126`; `callbacks_eof_test.go`. Test: port `callbacks_test.go` and
`callbacks_eof_test.go`; a fake `libvlc_media_new_callbacks` stores the function pointers and the test
drives them directly with a table of sources (data+EOF, error, aborted, unknown size, seek failure).

**R26. libvlc polling and volume.** No event manager; `SetTime` applies immediately in Playing/Paused,
else polls 100 ms up to 10 s and is cancelled by any `Load/Stop/Close`; `SetVolume` clamps 0..200 and
unmutes; volume/mute are never reapplied on load; `Volume()` falls back to the last request when libvlc
returns `< 0`; state names per 10.1. Ref: `player.go:135-260,291-312`. Test: fake libvlc with a scriptable
state machine; `Stop()` after `SetTime` must cancel the delayed seek (Go test `sync_stutter_test.go`,
not reviewed in detail here).

**R27. Build without libvlc.** Provide a feature/cfg where `Player::new()` returns `Unavailable`
and every other method is a no-op, so the engine builds and runs AAC/MV only. Ref: `player_nocgo.go`.
Test: compile with the feature off and assert the engine reports no VLC player.

**R28. Version strings.** Do not copy `"Adam/1.4.1"`; use the real version. (`player.go:46,48` is stale;
this is a behavioural change rather than a parity rule.)

---

## 12. Decisions taken in the Rust port (after this document was written)

* **`drm_linux.c` is ported to Rust** (`bad_apple_drm::shim`: `drm_init`, `drm_shutdown`, `drm_get_account`), checked
  against the real C file on 306 generated directories by `shim_tests::shim_agrees_with_the_c_library`. The three stub
  symbols are not bound. `drm-sys` binds only the five `hybris_*` symbols; FairPlay, the vendored wrapper and libhybris
  stay C, because they drive Apple's closed Android libraries and sit on the lossless key path.
* **Differences from the C shim, on purpose:** a base directory of 4096 bytes or more is refused at `init` (the C code
  cut it short and read another directory); state callbacks are closures, so no user pointer outlives `drm_shutdown`.
* **The library is opened at run time** (`libloading`), not linked, so a build, a test run or an engine start without
  Apple's libraries works and DRM is simply unavailable (as a Go build without `adamplay_backend`). The loaded library
  is leaked for the life of the process; the auth user data lives inside it, which satisfies "must stay valid forever"
  (4.5). `ADAM_DRM_LIB` overrides the path in tests.
* **Checks done before the C call** because C would exit or overflow: `<linker>/q.so` and the library directory exist
  (4.4), username <= 319 bytes and password <= 249 bytes (6.3), no interior NUL.
* **Tested against the real `libdrm_client.so`:** it loads, resolves all five symbols, refuses `open_kd_ctx` and
  `fairplay_init` before `backend_init`, and `hybris_backend_init` loads Apple's libraries and is idempotent (opt-in
  test, about 0.1 s after the first load). A signed-in key open cannot be tested without an Apple session; the dev
  `drm/files` is in `WAITING_2FA`, with no `session-ready`. A fake C library (`tests/fake_drm.c`) covers what the real
  one cannot be made to do on demand: auth replies from a native thread and cut to the buffer, a panicking handler,
  stale epochs, error text cut mid-character.
