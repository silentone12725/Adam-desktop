# Changelog

All notable changes to Adam (formerly Apple Music Linux), from the first release. The format follows Keep a
Changelog, and releases are numbered MAJOR.MINOR.PATCH (the early ones were published as
pre-releases). Each release has short notes in releases/ and on the project's Releases page; this file holds
everything that changed.

## Unreleased

- **Usage statistics report more, and ask again.** Telemetry now also reports the window manager, which blur path is in effect, and which Adam settings are on or off or at a coarse level (never paths, names, keys or tokens), at both the Full and Minimal levels. The consent version is 2, so everyone is asked again with the updated list. The local telemetry viewer (`scripts/telemetry-viewer.mjs`) shows the collected data.

## 1.6.0 - 2026-12-09

**Highlights**
- **Lossless on Windows.** The Windows installer now includes the lossless (ALAC) and FairPlay runtime, with the same Apple Account sign-in as Linux. A sideloadable **MSIX** package is published beside it.
- **Device identity.** Choose which Android device Apple sees at sign-in, save up to ten identities, and export or import them as encrypted files.
- **Sign-in that explains itself.** Apple's refusals now say why (wrong password, locked account, terms to accept, wrong code), a wrong-password dialog no longer gets stuck, and "Can't get to your devices?" can send the code by text or call.
- **Your data, your call.** Optional usage statistics (off until you answer; exactly what is sent is listed in the README), Settings → Your data → **Delete all Adam data**, an uninstaller that can remove your data, and a rolling log with tokens and paths removed.
- **Faster, steadier.** The window opens sooner, Windows' first launch no longer stalls on VLC, clicks made while the page starts are replayed, and every exit path (including a hard kill) shuts the engine down cleanly.
- **Hardened.** The engine's certificate is pinned and name-constrained, your Apple token no longer follows redirects to other hosts, the page can no longer read or write your sign-in secrets, and four audits of the engine, app and native library are fixed.
- **Linux packages carry their dependencies.** OpenSSL 3 and `libidn` ship with Adam, and a missing system library is named instead of "Failed to fetch".
- **Up Next history**, a new **Blue** theme preset, **launch at login** on every Linux session, and a **Downloads** folder chooser that works on any drive.

> **Before you upgrade**
> - **Linux needs glibc 2.38 or newer** (Ubuntu 24.04, Fedora 39, Debian 13 and later): the bundled Android linker needs it. Ubuntu 22.04 and Debian 12 are no longer supported.
> - **Windows needs Windows 10 version 1709 or later (or Windows 11), 64-bit.** Older builds, and CPUs without the FSGSBASE instructions, play AAC but not lossless.
> - **Lossless needs the Apple Account sign-in once** (Settings → Account → Sign In…). Apple's FairPlay libraries (about 68 MB, pinned and checksum-verified) are downloaded on first launch; the `.run` installer fetches them at the end of the install.
> - **Cached lossless tracks are downloaded again once.** The lossless cache format changed, so the first start deletes the old `*-alac.m4a` files.
> - **Adam asks once about usage statistics** after you update. Nothing is sent until you choose (see "Usage statistics" below).
> - **Windows SmartScreen can still warn about the installer.** `adam-setup-1.6.0.exe` is not signed with a certificate Windows already trusts, so Windows shows "Windows protected your PC". Choose **More info → Run anyway**. Check the file against `SHA256SUMS` first if you want to be sure it is the release.
> - **Hi-Res off now plays at 48 kHz or below** when a track offers both; turn Hi-Res on for the highest rate (up to 192 kHz).

### Lossless (ALAC) and Windows
- **Windows lossless works end to end.** Apple's FairPlay code uses very large stack frames that Windows had not prepared, so the engine died as soon as FairPlay started; every thread's stack, including the lease-recovery thread, is now prepared first. The installer packs the runtime DLLs, and the libraries are fetched by the app on first launch.
- **A Windows without the needed CPU instructions is handled cleanly**: when FSGSBASE is unavailable, lossless is switched off (the log says why) instead of the engine crashing.
- **Non-ASCII profile paths on Windows.** The engine now runs with a UTF-8 code page, so a user name such as `José` is passed to the native library correctly (this has not been tried on a real account).
- **The real format is shown.** Sessions report the sample rate and bit depth Apple's playlist states (for example 48 kHz / 24-bit). Hi-Res off picks the best variant at 48 kHz or below; Hi-Res on picks the highest; the badge says Hi-Res only above 48 kHz. Hi-res files are cached separately (`-alac-hires`), so changing the setting no longer replays a file of the other tier.
- **Tracks with no lossless version play** as AAC instead of failing with `no HLS URL for track`.
- **When FairPlay is not ready, lossless, hi-res and Atmos requests are opened as AAC** (and exports likewise) instead of opening a session that cannot play. If lossless "stopped working", check the account state under Settings → Engine Status first.
- **The first content key after the prefetch segments is honoured** and later unknown key tags are ignored, which fixes silence at about 30 seconds. Keys are no longer refused on a normal streaming subscription.
- **A truncated fragment is an error, not a clean end**; a segment over 50 MB or a playlist over 1 MiB is an error instead of being silently cut; a track cut short by a crash or a quick track change no longer stays truncated in the cache.
- **Lease recovery is safe.** The worker that renews Apple's playback lease runs behind the same crash guard as key opens, is one worker for the life of the process, and stops when you sign out.
- **FairPlay initialisation and sign-in are serialised**, so a background session reuse and a sign-in can no longer both run the whole init.

### Sign-in
- **Apple's failures are explained.** Wrong password, locked account, terms to accept, not a store account, wrong code, timeout and setup problems each give a message, and sometimes a link (for example to reset a password).
- **Wrong password no longer leaves a stuck dialog.** Retry shows the form again with your email and asks for the password again; Cancel closes the sheet. A new challenge is shown ahead of a failure that belongs to the old one.
- **Repeated wrong passwords pause sign-in.** Two rejected passwords pause it for 15 minutes, a locked account for 30, so Adam never hammers an account into a lock. The pause survives a restart (file `signin-pause` in the DRM folder); a successful sign-in clears it.
- **One sign-in at a time**, with a Cancel that ends one that is waiting, and a 7-minute limit (5 minutes for the code).
- **Remember password (optional, off by default).** Tick "Remember password on this computer" and Adam signs you in at launch without a prompt. The password is stored in the system keyring when there is one, or sealed on disk otherwise; if Apple asks for a code or rejects it, the attempt ends quietly and the password is dropped. Unticked, nothing is kept but the email, and only after Apple accepts it.
- **"Can't get to your devices?"** offers the code by text message or call; **Resend code** and Apple's own recovery dialogs work; a dialog nobody answers is dismissed instead of choosing "Text code" for you.
- **Codes are cleaned**: spaces, line breaks and autofill formatting are stripped to the six digits.
- **TLS 1.3 is the minimum** for every sign-in connection (set `ADAM_TLS=default` to turn that off if an Apple endpoint or proxy needs less).
- **"Signed in" means signed in**: lossless is reported ready only once FairPlay is actually up, and a saved password is sealed even without a keyring.

### Device identity
- **Settings → Device identity** chooses which Android device Apple sees: the default Samsung S9 or one of five others (Google Pixel 8, OnePlus CPH2449, motorola edge 40, Xiaomi 2211133G, Nothing A065), each with its own Android release. Only the default has been used with Apple; the others are untested.
- It can only be changed while signed out. Switching says what it costs: nothing if this computer never signed in on the identity, otherwise the current identity is erased and a new one is created, which Apple counts as a new device and asks for a verification code.
- **Save current…**, **Switch…**, **Delete…** and up to ten saved identities. **Export…** writes an encrypted `.zip` (AES-256-GCM, key from a passphrase of at least 10 characters, 600,000 PBKDF2 rounds); **Import…** checks the file strictly and throttles wrong passphrases. `ADAM_DEVICE_PROFILE` or a `device-profile` file still work by hand.
- The sign-in sheet shows "Device: …" with a link to the setting. A plain sign-out keeps the identity; only **Forget This Device** removes it.

### Playback and interface
- **Up Next has a History tab** beside Playing Next, with your last 30 songs; a track played again moves to the top.
- **Resume no longer stops after 30 to 60 seconds**: seeking into a track that was still downloading used the wrong path. The Resume chip is a blurred glass card.
- **Playback transitions are serialised.** Native transport commands, queue changes, skips and releases no longer race: a superseded track change cannot reset the one that replaced it, album queue order is kept, released sessions are stopped, failed skip targets recover, and external playback cancels stale navigation. Loads that finish out of order no longer replace what is playing, and the media-key status (MPRIS) recovers from a stale "Stopped".
- **A load waits instead of failing silently.** When a pre-warm download holds a track, loading it waits (up to 60 seconds) for it and then plays; the old fallback pointed libvlc at a port that only speaks TLS and produced silence.
- **The window opens sooner.** The engine starts before the window is created, and the window no longer waits for FairPlay to be ready.
- **A spinner on the clicked item and a skeleton over the content** while the next page loads (only for waits over a quarter of a second); the skeletons copy each page's real layout and every theme shows through them. Sidebar clicks made while the page is still starting are held and replayed.
- **Idle page reload.** Apple's page keeps every page you leave in memory; when the window has been hidden for 2 minutes (or unfocused for 15), nothing is playing, and the page is far above its normal size, it reloads itself and keeps the Resume chip. There is no setting for it; `ADAM_MEM_RELOAD=0` turns it off.
- **Themes.** A new **Blue** preset (`#5ac8f5`); Apple's own blue (sidebar icons and tinted controls) follows the theme; theme colours are validated so they cannot load remote images; a custom CSS file must be a `.css` under 4 MB.
- **Downloads.** Export to the folder chosen in Settings on any drive, with valid Windows file names (and names are cut to a safe length); a saved download template is no longer overwritten when Settings opens; `{track_number:02d}` previews as `01`; failed downloads retry up to three times; the Download menu item is found by its icon, so it works in every language. Apple's Pin, Unpin and Delete menu items are found the same way.
- **Lyrics** clear between tracks; a translation is no longer lost when the file lists transliterations first.
- **Music videos** that fail to start release their listeners and timers; Sound Check reads only the head of the stream.

### Startup, links and the system tray
- **Launch at login and Start minimised** (Settings → Startup, off by default) work on every Linux session: the XDG autostart entry where the desktop runs it, a systemd user unit on plain Hyprland and Sway sessions, or a marked block in the compositor's config on i3, bspwm and the like (removed again when you turn it off). On Windows it uses the Run key, or a Startup shortcut in the MSIX. Where there is no system tray, a minimised start puts the window in the taskbar and Settings offers the package that adds one.
- **Apple Music links open the item's page** in the app (any Apple Music host, including legacy `itunes.apple.com` links); only `adam://play/…` and `adam://<type>/<id>` start playing, and only when you are signed in. A link with no country keeps the window's storefront, and loads started by a link work during playback.
- **Settings → Links** (Linux) claims Apple's URL schemes one by one; on Windows the installer lists Adam under Default apps → Choose defaults by link type.

### Usage statistics (optional) and your data
**Usage statistics are off until you answer.** After you update, Adam asks once ("Help improve Adam?", about 6 seconds after the page loads, signed in or not). Nothing is sent until you choose. You can change or revoke the choice under **Settings → Privacy**, which also shows the exact data ("Show data").

| Sent | Minimal | Full |
|---|---|---|
| App version and release channel | yes | yes |
| How Adam was installed (AppImage, installer, Flatpak, …) | no | yes |
| OS, release, architecture, Linux distribution and version, desktop environment, display server | yes | yes |
| CPU model and core count, RAM (rounded to 4/8/16/32/64/64+ GB), GPU vendor | yes | yes |
| Screen count, primary screen size and scale | yes | yes |
| Electron and Chromium versions | yes | yes |
| Whether lossless is available (lossless, AAC or unavailable) | yes | yes |
| A one-way **device id** | yes | yes |
| A one-way **user id** (per OS user) | no | yes |
| Download-speed range (<5, 5–25, 25–100, 100–500, 500+ Mbps) | no | yes |
| Interface language | no | yes |

- **Never sent:** your Apple account, library, playlists or listening history, file names or paths, environment variables, your IP address (the collector does not store it), or the raw machine id or user name.
- **How a device is counted once:** the device id is a one-way HMAC of the operating system's own machine id (`/etc/machine-id` on Linux, the registry `MachineGuid` on Windows), so it is the same after a reinstall and the raw id never leaves your computer; the collector hashes it again with a secret before storing it. The user id also mixes in the OS user name. If no machine id can be read, a random id stored in Adam's config folder is used instead.
- **When:** at most one ping per day (checked every 6 hours, first check a minute after start). **Full** also downloads about 512 KB from the collector once a week to measure your connection speed; Minimal never does.
- **Where:** a small Cloudflare Worker with a database (source in `telemetry-worker/`), `https://adam-telemetry.technicalguy0725.workers.dev`. Packaged builds only; development runs send nothing unless you set `ADAM_TELEMETRY_URL`. Each ping includes a small proof of work (a fraction of a second of CPU) that keeps fake devices costly.
- **Kept for:** one row per device with the latest ping; rows older than 400 days are deleted every day.
- **Opting out** (or going from Full to Minimal) stops pings at once and asks the collector to delete the device and user. That request is best-effort: if you are offline, the row stays until the 400-day cleanup.

**Delete all Adam data** (Settings → Your data) asks again in a system dialog, then signs out, stops the engine, quits and removes your settings, Apple sign-in, DRM session, caches, logs and the updater cache. Music you exported is not touched; launch at login and link associations are not removed. `adam --purge-data` does the same without the app running.
- **Uninstalling removes your data by default.** The Windows uninstaller has a page, "Also delete my settings, Apple Music sign-in and caches" (checked; untick it to keep them). Linux `.run --uninstall` asks the same on a terminal, and **deletes without asking when there is no terminal**; `--keep-data` and `--delete-data` skip the question. In 1.5.0 the Windows uninstaller kept your data.
- **A rolling log**: `adam.log` (two files of 1 MB) plus `crash.log`, with tokens and local paths removed on a best-effort basis; review a log before you share it.

### Security and reliability
- **The engine's connection is pinned.** Adam trusts only the engine's own certificate, a fresh name-constrained one (valid for `localhost` and `127.0.0.0/8` only, TLS 1.3) made at every start.
- **The page can no longer read or write your secrets**: Apple sign-in, Last.fm and ListenBrainz entries in the encrypted store are off limits, store values and counts are capped, and every IPC message is checked against the sender and its arguments.
- **Redirects no longer carry your Apple Music token** to another host (Apple API, playlist, web-playback, lyrics, library and licence requests), an https request is never downgraded to http, and query strings are removed from URLs in logs and errors.
- **The main window refuses redirects off Apple's hosts**; the Last.fm window denies camera, microphone and location and stays on Last.fm's sites; a throwing handler no longer ends the app; a failing window-backdrop DLL no longer leaves a windowless process on Windows.
- **Files are private and complete.** Session files (`MUSIC_TOKEN`, `STOREFRONT_ID`, `drm-state`, `session-ready`) are written atomically with mode 0600; the cache commits only after the data is flushed to disk; the library cache is flushed before it replaces the old one; a settings file that cannot be read is kept as `.unreadable` instead of being overwritten; the engine's temporary files live in a private per-user folder; export paths are confined, and the Cavern pipe socket moved into a private temporary folder.
- **Clean shutdown on every exit path**, including a hard kill, a crash and a Windows log-off: the engine stops with Adam and the next start sweeps a dead run's unfinished downloads. A reload that the engine does not answer is forced after a short delay.
- **Bounded work.** Parallel segment downloads buffer only a small window, library playlist paging stops on a loop or a link to another host, SSE writes have a 20-second deadline, and an export that fails cleans up its temporary files.
- **Engine API.** New `GET /api/v1/diagnostics`, `POST /api/v1/drm/authenticate/cancel` and the `/api/v1/drm/identity/*` routes (changes need the `X-Adam-Identity-Token` header); responses carry `Vary: Origin`. The sign-in states are now `signed_in`, `signed_out` and `signing_in` (were `logged_in`, …), the resend route is gone (use the challenge reply), and `GET /api/v1/diagnostics` gives a support summary with no paths, accounts or tokens. Anything scripting the engine must be updated; the app and engine ship together.

### Linux packages and installers
- **OpenSSL 3 and `libidn.so.12` ship with Adam.** OpenSSL 3 is used only when your system has none (so a newer system OpenSSL is never replaced); `libidn` is a hard dependency of VLC's core that Fedora and minimal installs lack. Together with a build on a clean Ubuntu 22.04 machine, this fixes the "Failed to fetch" reports where the engine could not start.
- **A missing library is named.** The app and the `.run` installer check the app and engine for missing system libraries (GTK 3, NSS, ALSA, libcurl, libdbus, PulseAudio …) and tell you which package provides them; the release build lists what a package still needs from the system.
- **The `.run` installer extracts to a staging folder and checks every step**, so a truncated download can no longer leave a half-installed Adam, and files of the old version do not survive into the new one. The desktop entry quotes its path.
- **Faster first start on Windows**: the VLC plugin cache ships with the installer.

### Windows packages
- **NSIS installer** (`adam-setup-1.6.0.exe`): per-user, lossless runtime included, **not code-signed** (see SmartScreen above).
- **MSIX** (`adam-1.6.0.msix`): a sideload package for Windows 10 version 2004 or later; your data stays in `%APPDATA%\adam` and `%LOCALAPPDATA%\adam` when the package is removed (`adam --purge-data` or Delete all Adam data cleans up). Not for the Microsoft Store. The install steps are attached to the release.

### Under the hood
- The engine's routes are registered through one recording wrapper and the inventory is checked in; the large Go and Electron files were split into focused modules; four audits (engine and server, streaming and cache, Electron and installers, native DRM library) found and fixed the issues above, each with a test.
- GitHub: issue forms with diagnostics, a tracker that closes an issue only once a published release contains its fix, and CI that fails only for things that need a person (downloads are retried, hosted Windows jobs are gone).
- The native DRM library drops about 3,000 lines of unused wrapper code, forgets credentials after every sign-in, writes session files atomically, refuses over-long data paths, and registers a TLS 1.3 minimum on every Android libcurl handle.

### Known issues
- **Missing system libraries on some Linux systems** (libcurl, libdbus, GTK and the other desktop libraries): Adam and the `.run` installer now name what is missing; OpenSSL 3 and libidn no longer need installing.
- **If Apple's trusted-device prompt never arrives**, use "Can't get to your devices?" to get the code by text message or call. Repeated sign-in attempts can make Apple pause the device for a few days.
- **Lossless on Windows is new in this release.** It has been exercised on a Windows 11 test machine (FairPlay sign-in, decrypting and playing a full ALAC track); please report problems.
- **Device identities other than the default Samsung S9 are untested with Apple.**
- **Windows profile paths with non-ASCII characters** have not been tried with a real account.
- **TLS 1.3 is required for sign-in connections**; a proxy that only speaks TLS 1.2 fails sign-in (use `ADAM_TLS=default`).
- **Telemetry deletion is best-effort** if you are offline when you opt out.

Thanks to ATAC-Helicopter for the contributions credited in `CONTRIBUTORS.md`.

## 1.5.0 - 2026-11-01

**Highlights**
- Renamed to Adam; existing data is migrated
- An Apple-style sign-in sheet for lossless, with FairPlay keys following the upstream downloader
- A Windows 10/11 installer (AAC and music videos)
- Dependable engine startup and quit, and a volume that respects the desktop mixer
- Every Apple Music link opens in the app; themes are no longer derived from an accent colour
- A track ends where its audio ends: no replayed endings, no pause after shorter audio, nothing cut off; long pauses resume
- Music-video crackle is gone, and a refused 4K licence falls back to a lower tier
- Lossless options show AAC, greyed out, until you sign in; the mini player button moves next to Downloads

### Lossless (ALAC)
- **FairPlay keys follow the upstream downloader.** Every key, including the shared prefetch key that encrypts each track's first segment, goes through Apple's own key exchange (`getKdContext`) and sample decryptor. Streaming to the disk cache and VLC is unchanged, so playback still starts before the download finishes.
- **Apple's FairPlay libraries are downloaded, not shipped.** The `.run` installer fetches them (`--no-lossless` skips it); the AppImage, system-wide installs and the Flatpak fetch them on first launch and switch lossless on once they arrive. Sources are pinned to fixed commits and every file is checked against `drm/fairplay-libs.lock`.
- **Concurrent FairPlay calls are serialised.** Key opens, sample decrypts and the lease-recovery reset share one lock, and a key context freed by a lease refresh is detected and reopened.
- **VLC opens every track unmuted at your last volume**, remembered across restarts.
- **Each install has its own device identity.** A new install generates a random Android ID (stored in `drm/files/device-id`) instead of sharing one with every other install; an install that is already signed in keeps its identity until its next sign-out, so the upgrade does not log anyone out.
- **Removed** the unused CoreFP/Wine route, the old native FairPlay licence exchange and about 18,000 lines of other unreachable code.

### Sign-in for lossless
- **An Apple-style sign-in sheet.** Settings → Account → Sign In… opens a sheet over Settings in the style of macOS's Apple Account sheets: email and password (with a button that shows the password for a few seconds), then a six-digit verification-code screen that accepts typing, pasting and autofill. The code goes straight to Apple's FairPlay login; a wrong code clears the fields and asks again, and the sheet closes by itself once lossless is ready. Enter moves from email to password and submits.
- **Lossless has its own sign-in.** FairPlay keeps a session separate from the web player's, so the web sign-in covers AAC, the catalog and the library, and lossless uses the sign-in under Settings → Account. The account state is read fresh each time Settings opens.
- **Every sign-in asks for the verification code.** Signing out forgets Apple's trust in this computer (`adi.pb` and FairPlay's device files) and restarts the engine.

### Reliability
Ported from the pull request by Flavio Giacchetti ([silentone12725/apple-music-linux#1](https://github.com/silentone12725/apple-music-linux/pull/1)), adapted to Adam (Windows included, `adam` names).
- **Engine startup only takes over an orphan of this exact engine** (same binary, data directory and port; `/proc` on Linux, the image path and command line on Windows). It never deletes the session lock file, waits for the port, and reports a clear error when something else is using it. Starts, crash restarts and quitting are owned by one lifecycle module, so a quit during startup cannot spawn an engine.
- **Quitting flushes storage and cookies and stops the engine, each with a bounded wait, and then exits**, so the web player's unload handlers cannot veto the quit. The tray *Exit* and *Restart* items use the same path.
- **Closing the terminal does not crash the app** (`EIO` is ignored like `EPIPE`), and the engine's event streams end when it shuts down.
- **Sign-in popups keep their opener.** Apple's sign-in and authorize pages open as popups that keep `window.opener` and the session (MusicKit reports completion through it), with no `adamBridge` and every later navigation checked; the Last.fm window is managed the same way. Storage access is granted to Apple pages only.
- **Settings → Display → Reduce animations** (off by default) makes the web player use still artwork. Idle startup pre-warms three tracks instead of ten, and none when something is already playing.
- **The installer ships fresh renderer bundles** next to the app, so an upgrade over an existing install is not overridden by stale copies.

### Playback
Ported from [silentone12725/apple-music-linux#1](https://github.com/silentone12725/apple-music-linux/pull/1), adapted to Adam.
- **The desktop mixer is respected.** libvlc gets a stable app identity and its volume is not re-applied (or `pactl` run) on every track; the page follows mixer changes through `volume`/`muted` on `/vlc/time`.
- **Native transport commands are serialised.** Pause, resume and skip commands are dropped when the track has changed, status replies that arrive after a stop or skip are discarded, and a seek response for a skipped track cannot unfreeze the next one.
- **The natural end of a track advances** instead of replaying the last fragment (the allowed gap is capped at 10% of the track).
- **ALAC download and precache contexts end on shutdown**, the transport buttons follow the native session, and a poll error does not stop status updates.
- **Track durations match the real stream.** When a stream's own playlist length differs from the catalog length by more than a second, the engine reports the stream's, so progress, fades and gapless timing line up. Lossless files carry the same length.
- **No more replayed track endings.** The engine tells VLC reaching the real end of a file from a failed read (`eof` on `/vlc/time`); a clean short end advances instead of reloading and replaying the last seconds.
- **The audio's real end decides when a track ends.** Once the stream's end is known, the fade-out, the next-track prefetch and MusicKit's length follow it. Audio longer than the reported length is not cut or faded out early (the length grows as it plays), and audio shorter than reported is not followed by a pause.
- **Long pauses resume.** Open sessions are kept alive (`POST /api/v1/playback/{id}/touch`), and a session the engine no longer knows is reopened at the saved position on Play.
- **Missing track-change events are recovered**: a track MusicKit leaves loading without announcing now starts after 300 ms.
- **Music-video crackle fixed.** Audio/video drift is closed by running the video 4-6% faster or slower instead of seeking the audio about twice a second.

### Music videos
- **A refused video licence falls back to the next lower tier** (H.264 preferred) instead of failing the video. Apple refuses the 4K keys to this client; the refusal is remembered per video for an hour.
- **Quality is logged clearly**: `[mv-quality]` lines show what was requested, what each tier allows (HDCP-LEVEL, ALLOWED-CPC key systems) and what plays.
- **An opt-in live check for 4K music videos** (`engine/core/e2e/mv_4k_integration_test.go`, skipped without `AM_TEST_TOKEN` and `AM_TEST_MUT`) opens videos whose master playlists offer 4K-class heights with a 2160 ceiling, logs the heights offered and the chosen variant's codec, streams the first 6 MB and checks that it decrypts to real fMP4 video. It reports whether the key request is accepted, and writes the results to `verification/mv-4k/`.

### DRM
- The music token request is built with cJSON, so long tokens are no longer truncated at 512 bytes; the subscription status read is bounds-checked; a failed FairPlay init releases its lock instead of hanging. Adapted from silentone12725/apple-music-linux#1.

### Themes
- **The theme is no longer derived from an accent colour**, neither the system's nor a picked one. The default is the `Apple Music` preset (black, grey sidebar, red only for accents), and Reset returns to it. Palettes saved by older versions are reset once (your own saved presets and chosen mode are kept).
- **Blur is available on every desktop:** Windows 10/11 use a native window blur (the Windows Composition backdrop), and GNOME, Hyprland and KDE blur the wallpaper. The wallpaper is blurred once in the app instead of by a full-window CSS filter, so machines without a GPU still render the page. Signed-out pages use the blur theme, and the chosen theme applies after sign-in.

### Interface
- **Lossless options are honest when signed out.** Without a sign-in (or in a build with no DRM layer) the Lossless toggle is shown off and locked, and the Streaming and Downloads quality dropdowns show High Quality (AAC 256 kbps), greyed out and with the same options. Your saved choice returns after signing in.
- **The mini player button sits next to Downloads and Settings** at the bottom of the sidebar, spaced like them, so Windows and Linux look the same.

### Links
- **Every Apple Music URL form opens in Adam.** `adam://` has `play`/`open` forms, any `music.apple.com` path (browse, radio, search, curators, library, stations) opens in the app, and so do `?i=` song links, legacy `itunes.apple.com` links and all Apple Music hosts. `music.apple.com` MPRIS `OpenUri` requests open as well.
- **Settings → Links lets you choose which of Apple Music's 24 URL schemes Adam claims** (`music://`, `musics://`, `itms://`, `itmss://`, `itunes://`, `itals://`, `italss://`, `itvls://`, `itvlss://`, `itsradio://`, `itunesradio://`, `daap://`, `itpc://` and the Windows `itunes.assocprotocol.*` aliases). None is claimed by default, only Adam's own registrations are ever removed, and `daap://` and `itpc://` show a notice because a web client cannot act on them. On Linux the choice is written to `mimeapps.list`.

### Renamed to Adam
- **The app is now Adam.** Window and tray names, installer and shortcut names, executable (`adam`), AppImage/`.run`/Flatpak/NSIS artifact names, the app ID (`io.github.silentone12725.Adam`, also the Windows AppUserModelID), the link scheme (`adam://`), environment variables (`ADAM_*`, was `AML_*`), the `adamBridge` page bridge, log prefixes and the default export folder (`~/Music/Adam-Downloads`).
- **Existing data is migrated on first launch.** `~/.config/apple-music-linux` and `~/.config/aml` merge into `~/.config/adam` (`%APPDATA%\adam` on Windows); `~/.cache/apple-music-linux` and `~/.cache/aml` merge into `~/.cache/adam`. This covers the Apple session, Widevine identity, EQ, HRTF, the MV cache key, the encrypted store (`aml_*` keys become `adam_*`) and page settings. Nothing existing is overwritten.
- **Breaking:** custom CSS written against `.aml-*` classes or `--aml-*` variables must be updated to `adam-` (see `adam-custom.example.css`); old `aml://` links no longer open the app; scripts that set `AML_*` variables need `ADAM_*`. The old install location (`~/.local/share/apple-music-linux`) is not removed by the new installer.

### Windows
- **A Windows 10/11 x64 installer** (NSIS, built by `scripts/build-windows.ps1`). The release installer is AAC and music videos only. Lossless (the DRM layer) was left out of this release for a stable experience, and the engine is built without cgo; Windows lossless is in the nightly builds (the [`nightly`](https://github.com/silentone12725/apple-music-linux/tree/nightly) branch, announced in the [Discord server](https://discord.gg/tY4v52KpVV)'s nightly channel).
- **System integration:** SMTC media controls (overlay, lock screen, hardware media keys, seek), taskbar thumbnail buttons and progress, jump-list tasks, launch at login (starts in the tray), `adam://` links, Discord Rich Presence over the named pipe, and a system backdrop for the window.
- **The DRM backend is renamed `adamplay`** (`AdamplayBackend`, build tag `adamplay_backend`, was `native_backend`).

### Offline, packaging and housekeeping
- **An offline page** replaces the blank window when Apple Music cannot be reached, and reconnects by itself.
- **AppImage:** a versioned name (`Adam-<version>-x86_64.AppImage`), a glibc baseline check (`scripts/check-glibc.sh`) and a static-runtime repack (`scripts/repack-appimage.sh`) in the release workflow.
- **Config directory housekeeping:** obsolete wrapper-era folders, stale profile data, interrupted-write temp files and over-budget caches are removed at startup (at most daily, rule-based, live data protected). The 256 MB HTTP cache cap takes effect, and prefs and the credential store are written atomically.
- **Device identity:** an existing or earlier identity is used before anything else; generating one is opt-in (`ADAM_GENERATE_IDENTITY=1`) because the license server rejects self-made ones. Key contexts are wiped and freed.

### Build and CI
- **CI skips unfinished work.** Draft pull requests, titles marked `[WIP]` or `WIP:` and pushes marked `[wip]` are not checked; the Windows build runs only on request until the Windows DRM runtime is released.
- **CI failures fixed:** `scripts/build-windows.ps1` builds the DRM DLL with the current `windows-build` make target, `scripts/ffmpeg-config.sh` carries its bash shebang so the shell-syntax check passes, and a library test no longer races its own background save.

### Hardening
- **Exports** keep the file extension of titles containing a dot, never overwrite a file the policy protects, move job phases only forward, and make relative output folders absolute.
- **The engine validates its inputs:** seek requests from a skipped track are refused (409), non-finite seek times, negative cache sizes and oversized samples or SOFA headers are rejected, and only the engine's own loopback origin is accepted (`ADAM_ALLOW_LOCAL_ORIGINS=1` allows others).
- **Library and prefetch:** query failures are logged and playlist paging is bounded; the prefetch queue hands back pushes to a closed queue and cancels stale jobs; opening an asset cannot wedge after a provider panic; SSE `waitFor` does not leak listeners and reconnects back off after short-lived connections; imported theme presets are validated.

## 1.4.0 - 2026-10-06

**Highlights**
- DRM runs inside the engine: no wrapper process or sockets, smaller and verified packages
- ALAC plays in-process through libvlc and starts while it downloads
- A rebuilt music-video pipeline with fragment-level seeking
- Exports that yield to playback; Discord, Last.fm and ListenBrainz; a mini player
- Album-art theming and two security audits

A major release: 304 commits across 689 files since 1.3.0. Grouped by area because of its
size; the same list is in releases/v1.4.0.md.

### DRM and key handling
- **DRM moved in-process.** The subprocess and TCP backends (ProcessBackend, drm-rootless, the TCP sockets) were removed in stages: first a hybris-backed backend, then an in-process cgo backend, then a clean-room native backend (libdrm_client.so) that drives Apple's Android libraries through libhybris. FairPlay keys are derived through a vendored host-native wrapper (lease management and recovery, key contexts, an exception barrier so a C++ exception cannot abort the engine). Packaged builds ship the in-process DRM.
- **Lease recovery** runs inside the engine: decrypts queue during recovery instead of failing, the RUNNING-to-idle state transition is fixed, DRM start is serialised, a nil DRM manager is guarded, logout is fixed, the 2FA reply race and the authentication wait are bounded, and session values are trimmed.
- **The DRM client** (HTTPS with HTTP/2 option, cookie jar, JWT parsing, device GUID persistence, license fetch, skd:// to HTTPS conversion for license requests, system CA certificates, FairPlay license parsing) was rebuilt and audited: 22 findings fixed, an RFC 6265 cookie jar, HTTP/1.1 framing and size caps, timeouts, redirect and retry rules, TLS server-name verification, optional SPKI pinning (AML_TLS_PINS), and hi-res availability that follows a switch (AML_DISABLE_HIRES) instead of being hard-coded.
- **Android runtime.** The stripped ICU libraries load under hybris (the __register_atfork import is retargeted), the libdl.so shim is tracked, the DRM library builds against the in-tree libhybris-core.so, and the runtime shrank from 99 libraries (116 MiB) to the 25 in drm/android-libs.txt (65 MiB): libandroid.so and libOpenSLES.so are empty stubs because Apple's libraries import nothing from them. The unused embedding of those libraries inside libdrm_client.so was removed (64 MB to 1 MB).
- **Content keys.** A content-key cache, format fields, session reuse and audio analysis were ported from Android Apple Music 6.5.2; cached keys survive a cancelled stream; in-process ALAC decryption survives key switches and reconnects; malformed CBCS fragments return errors instead of panicking; the FairPlay license pool is pre-warmed at startup; Widevine license parameters are carried by a typed context key; and a Widevine device identity can be supplied with AML_WIDEVINE_DIR (the built-in default still works).
- **Itun (progressive music-video) groundwork**: the offline decryption pipeline and proactive URL refresh were added, and the engine now requests the real progressive URL through the vendored wrapper (opt-in with AML_MV_PROGRESSIVE=1 while it is evaluated).

### Lossless and AAC playback
- **ALAC plays in-process through libvlc callbacks**: libvlc reads from the disk cache or the in-progress download, with no loopback HTTP and no subprocess. A first play serves while it downloads (the Android RandomAccessFile model), and seeking works during the download through Range-from-writer. A cache-commit race and an engine crash after VLC passthrough teardown were fixed.
- **Faster starts.** The track being started downloads first (other downloads and the next track's pre-warm wait for its first 3 MiB, instead of splitting the CDN link); idle streams no longer trigger a DRM reconnect; the default key context is opened at startup; and the power-profile and library-token updates are event-driven instead of polled.
- **AAC**: cache misses stream while downloading instead of waiting for the full file, the MSE buffer window is capped (240 s / 120 s, was 900 s), and an AAC time-to-first-byte benchmark was added.
- **Quality settings**: the lossless toggle really disables lossless, and the lossless and music-video quality dropdowns stay disabled until you are signed in.
- **Library**: a JS-driven sync into an encrypted SQLite store that persists across restarts, auto-sync as soon as web sign-in completes (no DRM needed), a local cache by default for library tracks, and hardened key handling and server limits.
- **Queue and navigation**: a session history queue with sliding-window navigation, error dialogs suppressed during transitions, external play buttons that switch tracks during ALAC/VLC playback, library song IDs (a.DIGITS), lazy-queue and inter-playlist jumps, station batches synced into the queue (including queueItemsDidChange), a queue cascade on a null nowPlayingItemDidChange prevented, VLC track-click navigation, IPv4 forcing, and a stale singleflight cleanup no longer deleting a live session.
- **Prefetch** yields to active playback and uses Apple's fade and retry policy; the engine periodically returns idle heap to the OS.
- **Mode handoff**: switching from lossless to AAC or a music video stops libvlc and waits for the engine to confirm before the next track starts (releasing the engine session did not stop it, so the old track kept playing underneath). The stop is awaited with a timeout, also in the MusicKit handoff, and the rules are unit-tested.
- **MSE diagnostics**: an AAC MediaSource failure now logs the audio element's error code and message, and anything that detaches the stream logs its caller.

### Music videos
- **Segmented CMAF video ("vseg") is the default backend**: HLS segments are decrypted and re-fragmented through FFmpeg and streamed into MSE as fragments become ready. It replaced a series of experiments this cycle: an mp4box.js MSE path, a native video element over localhost HTTPS with a faststart cache and a growing-file index, a progressive pipeline, and a WebCodecs path (an engine demux endpoint, a full pipeline, then demoted to a shadow path). HLS CBCS decryption is always used for video; the iTunes FairPlay CDN path was removed.
- **Seeking**: seeks go through the HLS segment table; a fragment-level path fetches and decrypts only the fragment holding the target (about 1.4 s against 2.8 s for a whole segment on the real CDN) with an automatic FFmpeg fallback; the from-0 download is parked while a seek producer works, because CDN bandwidth is shared; and a seekable decrypted-track cache with a fragment index, a seek cache with pre-buffering, a freeze-frame overlay during a seek past the buffer, and audio that restarts as soon as the video plays after a seek were added.
- **Startup**: segment 0 streams directly while the rest prefetch in parallel; audio and video playlists open concurrently; the segment lookahead was fixed (a bandwidth estimate taken from the 1.4 KB init segment had clamped prefetch to one connection, leaving the link idle about a second at every segment boundary); fragment-aligned flush coalescing; and playback waits for a 3 s buffer before starting.
- **Stability**: fragments no longer stream past their end into the next moof; recovery from dead pipes, code=3 decode errors (ExoPlayer-style: in place first, then skip past), and starvation deadlocks; a re-entrancy guard on Chrome's seeking events; A/V desync and the seek bar after long pauses; MPRIS resume; duplicate listeners; play/pause mirroring between audio and video; the MSE buffer bounded without dropping chunks; the vseg cache file kept open after the producer commits; and polling instead of blocking when the fragment indexer lags.
- **Smaller fixes**: MV ids registered so play buttons work on search rows, banner navigation separated from play-button playback, MV navigation links skipped by the interceptor, audio stopped on exit, and an EC-3 decode crash on first native play.

### Downloads and exports
- A **priority queue** with FIFO ties and race-free cancellation, an **AIMD throttle** so exports yield to playback without stopping, a configurable throttle floor, and a priority endpoint.
- Exports **reuse playback bytes** (the committed cache, then the live tail), use **private sessions** so releasing an export can never delete a playback session, stream to disk, honour cancel, and stop on shutdown; playback streams are classed foreground or background.
- A retry countdown, a manual retry override, a catalog search panel, a Copy Link intercept, library playlists, temp-file isolation and artwork retry in the downloads view.

### Integrations
- **Discord Rich Presence**, **Last.fm** and **ListenBrainz** scrobbling, and a frameless **mini player**.
- **MPRIS2**: repeat/loop status, a live position for AAC, and the remaining standards gaps closed.
- A reliable quit: VLC stops immediately on engine shutdown and the quit time is hard-capped.

### Theme and interface
- **Album-art palette theming** across every major surface, a blurred artwork backdrop built from 600 px artwork, and the theme following the currently playing track on all pages; the area below the content continues the page colour.
- **Footer**: Apple's footer text and divider lines are hidden while its box is kept as the player-bar clearance, painted in the page colour so the theme runs to the bottom edge. The theme selector offers Blur, Accent and Custom CSS.
- **Settings**: frosted-glass dropdowns, backdrop blur and HIG polish, a compact toggle (reverted to plain checkboxes), DRM, tools and prefs pre-loaded so the panel opens instantly, a global accent colour no longer forced on the dialog, and a corrected DRM status indicator.
- Search-row, sidebar-item and detail-header fixes, the "Also available in the iTunes Store" button hidden everywhere, a new app icon with shape variants, and loose project files reorganised.
- VA-API hardware video decode is used where available, with a leaner disk cache and tray show/hide fixed.

### Security and hardening
- The engine rejects cross-site requests (an exact Origin check, with Host checked for DNS rebinding) and accepts request-supplied tool paths only for ffmpeg, vlc and cvlc.
- The Electron app checks IPC senders, applies a permission policy and a navigation guard, validates IPC arguments, and accepts only identifier keys and primitive values from the page's settings writes (view:tweak).
- HTTP clients were hardened and unbounded reads capped; communications, key logging, CORS and permissions were tightened; retained tokens are dropped and the lyrics proxy hardened; playlist and MP4 parsing were fuzzed and fixed; library key handling and server limits were hardened.
- Two audit passes ("security/stability audit fixes", then a proofread of the HLS, pipeline, export, DRM, handlers, apple provider and aacstream packages) fixed races, goroutine and pipe leaks, an FFmpeg source hang, export tail races, MV cache-key collisions, range responses, past-end seek starts, token body caps and nil guards.

### Engine and API
- The engine's apiserver was split into domain handlers, packages were renamed (engine/engine to engine/core, arbitrary names to ones that reflect their function), complexity-reducing helpers were extracted, hot-path allocations and a file-descriptor leak were removed, three hot paths (HLS, AutoEQ, prefetch) were made cheaper, and 2,140 lines of unreachable code were deleted.
- New personalised-feed endpoints (recommendations, heavy rotation, recently played) ship dormant, and a client-side Web Audio EQ is included but unused.
- Debug logging is gated behind AML_DEBUG, fmt output moved to slog, and time-stamp handling no longer changes with AML_DEBUG.

### Build, packaging and tooling
- **A verified build.** The installer script rebuilds the DRM library, the engine, the renderer bundles and the VLC subset on every run, refuses to continue if the Android runtime does not match drm/android-libs.txt, and checks that the packaged engine, DRM libraries and renderer bundles are byte-identical to the fresh build. npm run dist uses the same inputs, esbuild is a declared dependency, and the Android runtime and the hybris linker are tracked with Git LFS. Bundle drift is guarded by a test, and the renderer is built as an esbuild module pipeline with extracted modules.
- **Self-contained packages**: VLC's plugins no longer depend on the build machine's FFmpeg. A prebuilt minimal FFmpeg 9.0.2 (LGPL, third_party/ffmpeg) is bundled, with its own libraries, and the engine uses its binary for music-video remuxing and exports; the few other libraries VLC needs are copied in and checked at build time.
- **Flatpak**: a self-hosted bundle (io.github.silentone12725.AppleMusicLinux) built by scripts/build-flatpak.sh from the same files as the other packages.
- **Smaller packages**: installer about 113 MB and AppImage about 162 MB (1.3.0: 122 MB and 181 MB).
- **Installer**: named apple-music-linux.run (the version is inside, so releases/latest/download links keep working); the apple-music-linux command goes in ~/.local/bin (the XDG location) without editing any shell startup file, and --uninstall removes only what it installed.
- **Debug output follows how you start the app**: from a terminal (or with AML_DEBUG=1) it turns on the renderer log forwarding, a log file and verbose logging. The "Enable debug mode" setting is gone; a DevTools window opens only with AML_DEVTOOLS.
- Opt-in live checks of the real playback pipeline decrypt and decode ALAC, AAC, Atmos and music-video streams (comparable byte for byte between Android runtimes), plus a live check of the itun path.
- Repository cleanup: generated output, one-off reverse-engineering tools, UI captures and stale benchmark reports were removed, a clean script was added, and the go.work follows the engine's Go version.

## 1.3.0 - 2026-08-11

**Highlights**
- Music videos with a quality menu (480p to 2160p), subtitles, fullscreen and download
- Playlist and album downloads, FLAC conversion and filename templates
- A theme engine with blur, accent and custom CSS modes
- AAC streams straight into the browser instead of through libvlc

Music videos, downloads, the theme engine and the AAC streaming path.

### Added
- Music videos: a configurable maximum height (480p, 720p, 1080p, 2160p) sent as mvMaxHeight,
  H.264-preferred variant selection (HEVC software decode fails on most Linux/Electron setups),
  a quality menu that lists only the heights the stream really offers, a separately sized and
  independently switchable video segment cache (default 2 GiB), a decrypted-track cache that skips
  the DRM and FFmpeg pipeline on replay, seeking via ?t=, a subtitle overlay for EIA-608/WebVTT
  cues, full-overlay fullscreen, and music-video download that muxes separate video and audio
  temp files with FFmpeg instead of holding the video in memory.
- Downloads and export: playlist and album downloads that expand into per-track jobs, live
  download progress, stable queue order, metadata hints so rows show artwork and names at once,
  post-processing pipelined behind the next download, new filename template variables ({quality},
  {tag}, {release_date}, {isrc}, {id}, {url_artist}), content-rating and Apple Digital Master
  markers, FLAC conversion that embeds cover art, a native download-folder picker, and byte-range
  HLS support (fixes AAC downloads from byte-range playlists). The default output directory is
  ~/Music/AML-Downloads.
- Theme engine: blur (glass), accent (system or custom palette) and custom CSS modes; system
  accent detection on KDE, Hyprland and GNOME; automatic palette generation for dark and light
  appearance; saved, exported and imported user presets; custom CSS injection that persists;
  separate sidebar and background blur sliders; and an "Apple Music Pink" builtin preset.
- A redesigned audio quality badge (Lossless icon, green, "HI-RES" above 48 kHz or 16-bit, a
  detail popup, and a badge on the Now Playing overlay).
- Compositor and blur backends: KDE X11 native blur, KDE Wayland and Hyprland wallpaper blur, a
  reworked software blur, and a software-blur fallback when the GPU process crashes.
- System tray controls and global media keys (play/pause, next, previous, stop), and MPRIS Shuffle.
- Engine API: GET /api/v1/tools, GET/PUT/DELETE /api/v1/cache/mv, selective cache clearing, a
  fonts route so the webview can load SF Pro, and album IDs in GET /api/v1/metadata.

### Changed
- AAC tracks stream straight into a MediaSource/SourceBuffer pipeline instead of libvlc (ALAC and
  lossless stay on VLC): seeks work end to end, backward seeks replay from a chunk cache, and a
  manual pause can no longer be overridden by MusicKit.
- VLC: volume persists across seeks and loads, the WirePlumber mute race is handled, in-place
  seeking (SetTime), a buffering indicator during seeks, accurate seek positions, a flush of
  buffered audio before each seek reload, and karaoke lyrics that stay in sync while paused.
- Settings panel: a floating close button, "Saved" feedback on every write, an inline preset name
  field in place of the blocked prompt(), and separate Clear Songs and Clear Pre-warm buttons.
- In-playlist track clicks use a dual-trigger state machine and skipToNextItem().
- Battery-aware power budget: debounce, wait and poll intervals scale across AC, battery above
  25% and battery at 25% or below.
- Many UI polish changes: search bar and suggestions, scrollbars, library headers and filter tabs,
  player-bar clearance, and the sidebar.

### Fixed
- Eight Go engine races: concurrent crash handlers emitting false failures, a start-up
  time-of-check/time-of-use race, an inconsistent DRM snapshot, unsynchronised cache size
  fields, mid-eviction file deletes, an unguarded VLC session ID, and a session stored before
  its context.
- VA-API disabled to avoid a Chrome 138 Linux regression that broke music-video playback
  (CHUNK_DEMUXER_ERROR_APPEND_FAILED).
- Window title locked, window show timing and fallback corrected, and X11 BadWindow errors
  suppressed so the x11 package cannot crash the process.
- Download templates reverting on reopen, dropdown highlight comparisons, a listener leak, and
  stale poll results overwriting newer ones.
- The CBCS clear-leader init segment and the seek bar thumb, the MusicKit loading blink, and
  other music-video issues.

## 1.2.0-pre - 2026-07-23

**Highlights**
- A dedicated AAC playback path (ALAC and Atmos stay on VLC)
- Theme and accent colours with saved presets, and custom CSS
- Back and Forward buttons, and cache management buttons

### Added
- A dedicated MSE playback path for AAC (ALAC and Atmos stay on VLC), with a faster stream start
  through the engine's HLS fetcher.
- Back and Forward navigation buttons in the sidebar header with accurate history tracking.
- Theme and accent colour system: a live accent picker, five tunable palette keys (background,
  accent, sidebar, border, active item), Dark, Light, Blur and System-accent modes, an Apple
  Music Pink builtin preset, and saving, exporting and importing presets.
- Custom CSS: browse and import a .css file, injected over all other styles and reloaded on
  reimport, with aml-custom.example.css as a template.
- Cache management: separate Clear Songs and Clear Pre-warm buttons and
  DELETE /api/v1/cache/playback?what=persistent|prewarm.

### Fixed
- AAC seeks: the position now snaps to the real seek target, the seek buffer fills from the
  requested position, and volume is restored after switching from a VLC track to AAC.
- VLC volume and mute: an infinite volumechange loop, and the mute state now round-trips through
  MusicKit's audio element.
- Saving a preset (window.prompt() is disabled in Electron; replaced with an inline field).
- The footer and the "Also available in the iTunes Store" button are hidden site-wide.

### Known issues
- Clicking a track's play button inside an open playlist did not switch to it immediately.

## 1.1.0-pre - 2026-07-21

**Highlights**
- A per-track decrypted audio disk cache, and VLC bundled with the app
- DRM first-launch fixes: no more double sign-in

### Added
- A per-track decrypted audio disk cache (later plays need no re-decryption or re-fetch), with
  GET /api/v1/cache/stats, DELETE /api/v1/cache/playback and PUT /api/v1/cache/config.
- VLC routes in the engine (/api/v1/vlc/queue, load, pause, resume, time, seek, volume), which
  returned 404 in 1.0.0, and a bundled VLC so no system VLC is needed.
- Animated spinners in the DRM status panel during starting and unknown states.

### Fixed
- DRM first launch: the CANNOT LINK EXECUTABLE failure (a no-op libnetd_client.so stub satisfies
  libandroid_runtime.so's dependency), DNS inside the chroot (a resolv.conf with public servers
  before entering it), and the half-logged-in state that needed two sign-ins: the DRM credential
  challenge now opens the sign-in form automatically.

### Changed
- wrapper/ was renamed to drm/, and .gitignore now excludes the DRM session files.

### Known issues
- On a completely fresh install, DRM provisioning takes about 30 seconds on first launch; the
  status shows spinners and turns green automatically.

## 1.0.0-pre - 2026-07-19

**Highlights**
- The first pre-release: a standalone AppImage
- VLC playback (lossless and hi-res), MPRIS2 and a frosted-glass UI

First pre-release: a standalone x86-64 AppImage.

### Added
- VLC-based audio playback (lossless and hi-res through libvlc in-process).
- Two-way MPRIS2 support, including bidirectional seek.
- A frosted-glass UI with a single-pass backdrop-filter.
- Automatic engine status polling in settings, and an Apple Music tray icon.
