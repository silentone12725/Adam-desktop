# Nightly changelog

Unreleased changes, one entry per nightly build, newest first. Each entry is also posted on its own in the nightly channel on Discord, separate from the download announcement. Add the new entry at the top before publishing a nightly.

# Nightly: Adam 0.2.0, local files (2026-12-28)

### In short

Adam now plays your own music and video files, beside Apple Music. This release also adds new artist pages, opens your library faster, and fixes what three rounds of code audits found. It is a **pre-release**.

#### Downloads

| File | For |
|---|---|
| `adam.run` | Linux, self-extracting installer (per user) |
| `Adam-0.2.0-x86_64.AppImage` | Linux, portable |
| `adam.flatpak` | Linux, Flatpak |
| `adam-setup-0.2.0.exe` | Windows, installer (per user) |
| `adam-0.2.0.msix` | Windows, MSIX package |
| `SHA256SUMS` | checksums |

Install it over 0.1.0 the same way you installed that one. Your sign-in and settings stay. Coming from the Electron app (1.x), the migration described in the 0.1.0 notes still applies. The Linux program needs glibc 2.35 or newer. The MSIX package is numbered 2.0.2.0, and needs the project's certificate (`Silent-One-Code-Signing.cer`) in "Trusted People" first.

### Local files

- **A Local Files page** under Library lists your Music and Videos folders and any folder you add, as cards or as a folder tree beside a table of songs. Folders can be hidden. Video thumbnails can be blurred, all of them or folder by folder.
- **Open files** with the Open Files button, Ctrl+O, drag and drop, the command line, or "Open with" in your file manager. Adam does not take over as the default player.
- **Sound:** FLAC, MP3, M4A (ALAC and AAC), Ogg Vorbis, Opus, WAV, AIFF, CAF, WMA, WavPack, Monkey's Audio, TTA and AC-3.
- **Video:** MP4, MKV, WebM, MOV, AVI, WMV, MPEG, TS and OGV, in Adam's video page. You can change the playback speed and pick the sound and picture track without restarting playback.
- **Subtitles** from inside the file, from a file beside it, or loaded by hand, and closed captions, with their colours, styles and place kept. Closed captions on Apple's music videos are offered too.
- The packages now ship `ffprobe` beside FFmpeg.

### Pages and interface

- **New artist pages:** video headers in full quality, Apple's page colour, the latest release beside the top songs, more of Apple's sections, and pictures framed around faces.
- **Faster library:** library sections and playlists you open often are shown from disk and then checked for changes. Long lists show their first screen before the rest has arrived.
- Playlists show Apple's moving cover and page colour, and library playlists show a cover beside each song. Covers are downloaded at the size they are drawn.
- A sign-in card replaces the error line when you are signed out. The band under the top bar is gone, and the floating buttons show what scrolls under them.

### Fixes

- Windows no longer closes at start with "Invalid CKC error" when the saved lossless sign-in has expired. Lossless is turned off and Adam asks you to sign in again.
- Volume and mute are remembered from one song to the next and after a restart.
- Opening Adam a second time shows the window that is already open, instead of opening another.
- Pause while a song is still loading is remembered, and Stop during a load is honoured.
- Seek and pause work while the audio format is changing. A late seek is no longer repeated on the next song.
- Moving between 16-bit and 24-bit songs no longer reopens the sound device in the middle of a crossfade.
- A seek after the last song has ended starts it again instead of failing.
- A live radio station retries after a failed request instead of stopping.
- Queue, shuffle and download fixes; controls that did nothing are hidden.
- Signing out stops playback. Damaged cover pictures are no longer kept, and damaged media files are refused instead of using up memory.
- The daily clean-up no longer deletes Apple's FairPlay libraries.
- PipeWire gets the sound card back when Adam has finished with it.
- On Windows, one private temporary folder is reused instead of a new one being made each time.

### Credits

Thanks to the people listed in `CONTRIBUTORS.md`, and to Juxtopposed for the [Apple Music Redesign](https://www.figma.com/community/file/1622299389536274468/apple-music-redesign) Figma file (CC BY 4.0).

### Known limits and what has not been verified

- Checked on Linux: the `.run` install and the AppImage, each on a fresh profile, played a test video that was opened in the running app. The Flatpak was built but not installed.
- Checked on Windows (a virtual machine): the installer runs, the window opens signed in with the Home page, and a lossless key is fetched. A video with a subtitle file played, and an audio file opened into the running app started. The MSIX installs and starts once the certificate is trusted. The Local Files page, drag and drop and "Open with" were not tried there.
- Lossless sound on real Windows hardware and Windows media keys are still unconfirmed, as in 0.1.0.
- A link to a music video opens its page without starting it.
- The packages are not signed by a public certificate authority. Windows SmartScreen may ask you to choose "More info", then "Run anyway".

---

# Nightly: Adam 0.1.0, the native app (2026-12-25)

### In short

Adam 0.1.0 is a new application, not an update of the old code.

- **Before:** an Electron app. A Chromium window showed Apple's web player, a Go engine ran beside it, and libvlc played the lossless audio.
- **Now:** one native program written in Rust. It draws its own interface, asks Apple for your music itself, and plays it itself. There is no Electron, no Chromium, no Go engine and no libvlc. FFmpeg comes with it as a helper for some formats and for video.

The four big changes:

1. The engine was rewritten in Rust.
2. There is a new audio player that can send lossless audio straight to your sound device.
3. The whole interface was rebuilt. It is no longer Apple's web page with things added on top.
4. The installers are new and migrate you from the Electron app, with your sign-in and most of your settings.

It is a **pre-release**. The version number starts again at 0.1.0 because this is a different program, not the next step of 1.6.0.

#### Downloads

| File | For |
|---|---|
| `adam.run` | Linux, self-extracting installer (per user) |
| `Adam-0.1.0-x86_64.AppImage` | Linux, portable |
| `adam.flatpak` | Linux, Flatpak |
| `adam-setup-0.1.0.exe` | Windows, installer (per user) |
| `adam-0.1.0.msix` | Windows, MSIX package |
| `SHA256SUMS` | checksums |

The Linux program needs glibc 2.35 or newer (Ubuntu 22.04, Fedora 36, Debian 12 and later). The `.run` and AppImage carry the other libraries they need, FFmpeg, curl, certificates and fallback fonts; graphics drivers come from your system. The `.run` needs `zstd` to unpack and tells you how to install it if it is missing.

### Migrating from the Electron app

To migrate, install 0.1.0 the same way you installed the old version, over the top of it. You do not have to uninstall anything or move files by hand.

- **Most of your settings are migrated** on first start: appearance, reduced motion, hidden Radio, album art colouring (main window and mini player), sidebar opacity, the EQ button, song cache size and expiry, which link types open in Adam, changed keyboard shortcuts, history, resume, Sound Check (now called Loudness Normalisation), Discord Rich Presence, Last.fm and ListenBrainz connections, your usage statistics answer, and your Apple ID address (not the password).
- Migration only reads the old settings files and never changes them. It never overwrites a choice you already made in the new app. If your desktop keyring is locked, Adam tries again at the next start.
- **Your lossless sign-in needs no migration**, because it stays in the same folder as before.
- **If you only ever signed in to the web player**, that sign-in is migrated too: you open the new app already signed in and songs play in AAC. The Sign In button stays in the sidebar; use it if you want lossless. If the old sign-in has expired or cannot be read, sign in once in the new app.
- **Launch at login and `adam://` and Apple Music links** are migrated too. If you had "start in the tray" in your login entry, that is kept.
- **The `.run` and Windows installers close the running copy and replace the old program files.** Your data is left alone. The Windows installer does not run the old uninstaller, because that could delete your settings.
- **Apple's FairPlay libraries** (needed for lossless) cannot be shipped. If you used lossless before, you already have them. If not, Adam downloads them itself on first start (Linux and Windows) and checks each file against a pinned SHA-256 sum. No script to run. It uses `curl`. If the download fails, lossless stays off until the next start.
- **FFmpeg is included.** You do not install it.
- **The MSIX package is numbered 2.0.1.0** although the app is 0.1.0. Windows refuses to install a lower number over the 1.x packages.

Not migrated: custom theme presets, your old custom CSS, the saved window size and position, download settings and queued downloads, the Atmos switch and audio output choices. Set these again in Settings. Custom CSS can be imported again, but only its colour variables work now (see the interface section).

### How it works

- **One program.** The window and the engine are the same process. The window is drawn on the GPU (with GPUI, a Rust interface toolkit). The app calls the engine directly, not over the network. The engine still opens a local-only port (20027).
- **Pages.** The app asks Apple's Music API for the same kind of data Apple's web and Android apps ask for. It then draws Home, New, Radio, Search, your library, albums, playlists, artists and stations itself. Pages and pictures are cached on disk and in memory, so going back is quick.
- **Signing in.** You sign in with your Apple ID inside the app. The verification code and Apple's own messages are shown there too. The session stays on your computer under `~/.config/adam` (`%APPDATA%\adam` on Windows). The app's own preferences are in an `adam-native` folder beside it.
- **Web sign-in, if AAC is enough.** In Settings, **Web sign-in** opens Apple’s own page in Chrome, Chromium or Edge (Edge is part of Windows) with a temporary profile, and reads the web player’s token once you are signed in. You type nothing into Adam. Songs play in AAC, with no lossless. The option is hidden once you sign in through Adam itself. On Linux it needs one of those browsers installed. **The Flatpak has permission to run programs outside its sandbox**, which it needs to open your browser. You can remove that with `flatpak override --user --no-talk-name=org.freedesktop.Flatpak io.github.silentone12725.Adam`, and web sign-in then shows as unavailable. It has not been tried with a real Apple account.
- **Playing a song.** Lossless and hi-res songs are fetched encrypted, unlocked through Apple's own FairPlay libraries (loaded with libhybris), decoded in Rust and written to the sound device: ALSA on Linux, WASAPI on Windows. AAC, live radio and Atmos go through the same player.
- **Playing a video.** FFmpeg decodes the picture, with VA-API hardware decoding on Linux where it works. The sound goes through the audio player, like a song.

### What changed

#### The engine, rewritten in Rust

The engine is the part that talks to Apple's media servers, unlocks the streams, caches them and hands audio to the player.

- It was ported from Go part by part: playlists, the MP4 file layer, ALAC and AAC streams, FairPlay and Widevine, sign-in and session handling, playback sessions, preloading, the library store, downloads, AutoEQ and all the engine's requests.
- It was checked against the Go engine using recorded inputs and outputs, including damaged and hostile files, and by comparing the answers request by request.
- **A broken download carries on.** A half-fetched lossless song is kept and resumed at the next play instead of starting again.
- **Replays start faster.** The lookups a song needs before it can play are remembered for 30 minutes.
- **Safer with bad input.** Limits on damaged files, fixes for path and symlink tricks in downloads, a connection limit and timeouts on the local port, and passwords wiped from memory after use.

#### A new audio player

- **Straight to your device.** With Direct output on, lossless audio is sent to the sound card at the song's own sample rate and bit depth, bypassing the system mixer (ALSA `hw:` on Linux, WASAPI exclusive on Windows). It is bit-perfect only while nothing changes the sound: equalizer off, loudness normalisation off, full volume, no crossfade.
- On Linux, if PipeWire is holding the sound card, Adam asks it to let go and gives it back when the app exits. Other programs cannot use that card meanwhile.
- On Windows, the device is released while paused.
- The player recovers from dropouts by itself.
- AAC and other lossy audio use the shared system output unless you choose a device.
- Settings has: output device, Direct output on or off, loudness normalisation, gapless albums, and crossfade (off, two automatic modes, or a length you set).
- **Equalizer with AutoEQ headphone correction.** Pick your headphones from AutoEQ's list. The correction applies to lossless, AAC and Atmos.
- **Dolby Atmos on headphones.** Turn on Spatial Audio in Settings. Adam mixes the surround channels down for headphones. The moving sound objects of Atmos are only placed if you already have Cavern's pipe server installed (found on your PATH or through `ADAM_CAVERN`); this app has no installer or speaker-layout menu for it.

#### A new interface

- Home, New, Radio, Search, Library, album, playlist, artist and curator pages, laid out to match Apple Music. They adjust to the window size, and you can scale the whole interface from 50% to 200%.
- Animated covers and banners play as video, only while on screen. You can limit how many move at once, or reduce animations.
- **Now Playing** fills the window, with word-by-word lyrics, translation and pronunciation where Apple has them, and a moving cover background.
- **Queue** with Up Next and recently played. The rules are the Electron app's: songs and videos share one queue, shuffle plays each item once before repeating, long playlists are read completely, and Next and Previous work across the lists you played.
- **Search** suggests while you type and keeps recent searches. You can show results as one page or in tabs. Library search matches title, album, artist and composer, and forgives spelling mistakes.
- **Right-click menus** on songs and items, including Add to Playlist, Play Next, Favourite, Suggest Less, Delete from Library and Create Station.
- **Appearance:** light, dark or follow the system, colours taken from album art, and a blurred window (compositor blur on Linux with a blurred wallpaper as fallback; a system backdrop on Windows).
- **Custom CSS** now only changes six colours (`--adam-accent`, `--adam-accent-active`, `--adam-nav-bg`, `--adam-nav-border`, `--adam-fallback-bg`, `--adam-art-page-bg`). The app is not a web page, so selectors and other rules do nothing.
- Interface text in 32 languages.

#### Video and radio

- Music videos play with a quality menu (1080p, 720p, 480p), fullscreen and picture-in-picture. They buffer by the same rules as in the Electron app.
- 4K is not offered: Apple only releases those keys to hardware DRM.
- Uploaded videos (interviews, show episodes) play and download.
- Live stations (Apple Music 1 and others), radio episodes and outside broadcasters play. Artist and genre stations refill their queue before it runs out.

#### Desktop

- A tray icon with a menu, and a mini player.
- Media keys and system now-playing controls (MPRIS on Linux, system media controls on Windows).
- `adam://` and Apple Music links, only one running copy, launch at login, start minimised, keep playing in the tray after closing the window.
- Editable keyboard shortcuts.
- Discord Rich Presence, Last.fm and ListenBrainz.
- Closing the window, the tray's Exit, logging off or a crash should leave nothing that the next start has to clean up.

#### Library and downloads

- **A local copy of your library**, kept encrypted on your computer. It syncs after sign-in, again about once a day, and when you press Sync now.
- **Downloads** of songs, albums, playlists and videos. You build file and folder names from parts and see a sample path as you go. Lossless songs can be saved as FLAC. A failed download is retried automatically.
- **Play history** (Settings can clear it) and **settings backup and restore**. A backup does not include your accounts.

#### Privacy

- The statistics now say whether they come from the native app or the Electron one.
- **Usage statistics stay off until you answer** the question. You can choose Off, Basic or Standard at any time in Settings. If you already answered in the Electron app, that answer is kept.
- As Apple's web player does, the app tells Apple which songs you play, so Home, Recently Played and recommendations keep working.

#### Sign-in fixes

- "Resend code" and "Text me a code" no longer send your password without a code. Apple counted that as a wrong attempt and could lock the account.
- On Windows, the crash right after entering the two-factor code is fixed.

#### Installers and packaging

- New packages for the native app: `.run`, AppImage and Flatpak on Linux; an installer and an MSIX on Windows.
- They include FFmpeg and the DRM helper library. On Linux, libhybris (which loads Apple's libraries) was rebuilt for these packages so they run on older distributions.
- The Windows uninstaller asks whether to delete your settings and sign-in. The default is to keep them.

#### Quality

- Fixed: after using a card's play button, your next click could also open that card's album.
- A code audit fixed bugs and race conditions across the engines and the app. The app alone now has more than 400 tests.

### Known limits and what has not been verified

- Checked: the `.run` install and the Windows installer each over a stand-in Electron install (settings and, on Linux, the web sign-in migrated); the AppImage on bare Ubuntu 22.04 and Fedora 43; the Flatpak install on Fedora 43, including web sign-in with a stand-in browser; the MSIX install and removal. The MSIX was not launched.
- **Linux computers with no usable graphics card** (many virtual machines, for example) draw the window on the processor. If Mesa, the system's graphics library, is also older than version 25, Adam draws with OpenGL instead of Vulkan, because Vulkan showed only a black window in our test on Ubuntu 22.04. You do not need to change anything. Computers with a working graphics card are not affected.
- On Windows, FairPlay starts and a lossless key is fetched, but **audible lossless output has not been confirmed on real hardware**. The reason: Windows was tested only in a virtual machine, controlled remotely from a Linux computer, so nobody could listen to it on real speakers.
- Windows media keys have not been exercised. The reason is the same: a virtual machine has no physical keyboard of its own, and no one tried them on a real Windows computer.
- The Windows installer only removes an Electron install that was made for the current user. An "all users" install has to be uninstalled by hand.
- The packages are not signed by a public certificate authority. Windows SmartScreen may ask you to choose "More info", then "Run anyway".
- The Electron app is not part of this release. To go back, install [v1.6.0](https://github.com/silentone12725/Adam-desktop/releases/tag/v1.6.0); your old settings files are not changed by 0.1.0.

---

# Nightly: unreleased changes (2026-12-23, Rust engine)

The native client (`adam-native`) with the in-process Rust engine, Linux and Windows. **No Electron and no Go engine in this build**: ALAC and AAC are decoded by the Rust players and played through ALSA (Linux) or WASAPI (Windows); there is no libvlc. DRM is on: `libdrm_client` and the Android runtime load when the engine first starts. Apple's FairPlay libraries cannot ship: run the included `fetch-fairplay-libs.sh` once (see `README.txt`); this build does not download them by itself. Packaged as a plain archive per platform, not an installer.

### Windows sign-in: the TLS rewriter finding
- **Finding:** signing in on Windows crashed right after the 2FA code (`read addr=0x28` in `libstoreservicescore.so`, a `mov rax, fs:0x28` canary load). The libhybris-win TLS rewriter patches every `fs:` load in Apple's Android libraries to read the guest TLS block, but its linear sweep loses sync in some functions and leaves a few raw (1 in storeservicescore, 2 in androidappmusic, 11 in medialibrarycore, 1 in libc); a raw load reads the Windows `fs` base, which is not the guest TLS. Only a fresh sign-in reaches that code.
- **Fix:** a repair pass after the sweep rewrites the leftovers (storeservicescore 7185 patched, androidappmusic 3508, medialibrarycore 31938, libc 6, none raw; `ADAM_TLS_REWRITE_DEBUG=1` lists any left). The fixed `hybris-linker\q.so` is in this build, cross-built on Linux.
- **Thread stacks:** the DRM layer commits a thread's stack pages before guest code runs (Android code opens 100 KB+ frames with no probes). It now stays above the thread's stack guarantee, so Rust threads no longer overflow on Windows.

### Playback
- ALAC lossless and AAC through the Rust engine, with a lossless badge and tooltip in the player bar; lossy audio uses the shared output (PipeWire, the default device, WASAPI shared) unless you name a device.
- **A start-up gate:** when lossless, hi-res or Atmos is requested, playback waits (up to 90 seconds) while the DRM layer reports that it is starting. **It does not yet cover the first moments of launch**: in a test on Windows, the first song played right after the engine started still opened as AAC because the layer had not reported "starting" yet. Wait for the first lossless track until the log shows `FairPlay ready`, or press play again.
- HE-AAC and other profiles decode through ffmpeg; Atmos plays on the direct player (binaural AAC or Cavern streaming WAV), with the Atmos setting saved; full music videos play natively (sound on the direct player, picture decoded in software); live radio stations play as the live broadcast, with a "Live" station page (Play/Pause follows the player, no empty track list) and the queue refilled with Apple's next songs.
- Windows: system media transport controls (SMTC) show and control what is playing (play, pause, next, previous, seek, shuffle, repeat); WASAPI shared mode for lossy audio (lossless stays exclusive).
- Player errors show a short message ("Can't reach Apple Music", "Couldn't play this", and so on) and never engine internals.

### Interface
- Inter, retuned to SF Pro's metrics, is bundled as the default face; SF Pro is used when installed or put in a `fonts` folder beside the app or in `~/.config/adam/fonts` (`ADAM_FONT=inter` forces Inter).
- The account chip shows the name of your Apple Music profile (it reads "Account" until Apple answers); sheets such as Settings draw above the sidebar; Settings, Home, New, Radio, search suggestions, context menus and lyrics follow the web player; interface text in 32 languages; MPRIS on Linux, Discord Rich Presence, Last.fm and ListenBrainz.

### Known limits and what is not verified
- On Windows the DRM layer starts, FairPlay becomes ready and a lossless key is fetched; **audible lossless output has not been confirmed on real hardware**. The test VM's only audio device refuses exclusive mode, so `ADAM_WASAPI_SHARED=1` exists to send lossless through the system mixer for testing (not bit-perfect; do not use it for listening).
- Live radio and Windows SMTC were run on the Windows VM; Windows media keys were not exercised.
- Not code-signed. Windows needs `libdrm_client.dll`, `libhybris-core.dll`, `hybris-linker`, `android-stubs` and `ffmpeg` beside `adam-native.exe`, as packaged.

---

# Nightly: unreleased changes (2026-12-23, Go engine)

Electron app with the Go engine, Linux and Windows. Changes since v1.6.0.

### Windows sign-in: the TLS rewriter finding
- **Finding:** signing in on Windows crashed the engine right after the 2FA code was accepted (`read addr=0x28` in `libstoreservicescore.so`, a `mov rax, fs:0x28` stack-canary load in `AccountFlagsResponse::getErrorCode`). The cause is in the libhybris-win TLS rewriter, which patches every `fs:` load in Apple's Android libraries so it reads the guest TLS block instead of the Windows thread block. Its linear sweep loses sync inside some functions and leaves a few loads raw (1 in storeservicescore, 2 in androidappmusic, 11 in medialibrarycore, 1 in libc), and a raw load reads the Windows `fs` base, which is not the guest TLS. Only a fresh sign-in reaches the account-creation code, which is why playback with an existing session never showed it.
- **Fix:** a repair pass after the sweep rewrites the leftovers. With it the rewriter reports every load patched (storeservicescore 7185, androidappmusic 3508, medialibrarycore 31938, libc 6) and no raw ones; `ADAM_TLS_REWRITE_DEBUG=1` prints any that remain ("raw fs:[0x..] load left"). The fixed `hybris-linker\q.so` ships in this build and was cross-built on Linux.
- **Thread stacks:** Android code opens frames of 100 KB and more without stack probes, so the DRM layer touches every stack page of a thread before guest code runs. It now stops above the thread's stack guarantee, so threads of a Rust host no longer overflow (found while testing the Rust engine on Windows).

### Audio
- **Atmos and AutoEQ:** the Atmos toggle with the Cavern licence popup and in-app install, the patched Cavern pipe server (it now streams), binaural rendering for every layout, per-output AutoEQ presets (Bluetooth or wired) with a master switch and fallback, a band editor and response graph, output detection on Windows (Core Audio), settings backup and restore, and an exact lossless EQ through FFmpeg. The saved EQ also applies to music-video audio.
- **Lossless safety:** decrypted noise is refused and silent lossless playback is detected, instead of playing garbage or nothing. `alac-max` is a real cap, and the device library is asked for the hi-res playlist when the catalog master lacks the tier.
- **Live radio:** live stations (Apple Music 1 and the rest) play through the engine's own radio route instead of Apple's web player: station assets, the rotating Widevine key per key line, output as ADTS AAC that libvlc opens at once.

### Interface
- Settings in tabbed pages with themed dropdowns, an EQ quick control and switch in the nav bar; light and dark appearance (default: match the system); a Dolby Atmos badge; sidebar glass; an artist page with a glass pane and one button style; theme presets list the built-ins first, then yours A to Z.
- Lyrics: the now-playing badge redraws after the lyrics view reopens, the star keeps Apple's colours, and on Windows the close button sits below the drag strip.

### Fixes
- FairPlay library discovery works under Turkish locales (#21).
- The engine no longer cuts idle event streams after 20 seconds.
- Telemetry reports the integrated and discrete GPUs, the Windows edition, desktop and display server, and the window manager and blur path; the consent question is asked again (version 2). Still off until you answer.

### Builds
- Linux `.run` and the Windows installer both include the lossless/DRM runtime (cgo + `adamplay_backend`, libvlc). Windows engine cross-compiled on Linux with llvm-mingw.
- **Not verified:** lossless playback and a full sign-in with this build on a real account. The Windows installer is not code-signed (SmartScreen: More info, Run anyway).

---

# Nightly: unreleased changes (2026-12-02)

### Device identity
- **Settings → Device identity** chooses which Android device Apple sees when you sign in for lossless: the default Samsung S9 or one of five others (Google Pixel 8, OnePlus CPH2449, motorola edge 40, Xiaomi 2211133G, Nothing A065), each with its own Android release. Only the default has been used with Apple; the others are untested.
- It can only be changed while signed out. While you are signed in, signing in or waiting for a code, the dropdown is greyed out and the engine refuses the change. Switching says what it costs: nothing if this computer never signed in on the identity, otherwise the current identity (Android ID and Apple's device records) is erased and a new one is created, which Apple counts as a new device and asks for a verification code.
- **Save current…**, **Switch…**, **Delete…** (final, with an offer to export first) and up to ten saved identities. **Export…** writes an encrypted zip (a readable manifest plus an AES-256-GCM encrypted payload, key from a passphrase of at least 10 characters) and **Import…** adds one to the saved list. Import checks the file strictly (size, exact entries, no paths, bounded sizes, authenticated manifest) and throttles wrong passphrases.
- The sign-in sheet shows "Device: …" with a link to the setting. The same choice can still be made by hand with `ADAM_DEVICE_PROFILE` or a `device-profile` file.
- Fixed a stale comment: a plain sign-out keeps the device identity; only Forget This Device removes it.

### Playback and sign-in
- **Up Next has a History tab** beside Playing Next, with your last 30 songs; a track played again moves to the top.
- Lossless: the first content key after several prefetch segments is now honoured, and later unknown key tags are ignored (a fix for sign-in and silence at about 30 seconds).
- Sign-in: Retry and Cancel on Apple's wrong-password dialog now work when the failure event arrives before the response, and a new challenge is shown ahead of a failure that belongs to the old one.

# Nightly: unreleased changes (2026-11-30)

### Privacy
- **Optional usage statistics, off until you answer.** After updating, Adam asks once whether to share a daily ping so the project can count devices and see what hardware to optimise for. Choose **Full** (OS, hardware, screen, whether lossless is available, a connection-speed range, language, install type, and a one-way user id) or **Minimal** (the same OS and hardware details, without the user id, connection speed, language and install type). "No thanks" sends nothing. Settings → Privacy changes it at any time and shows the exact data; turning it off, or going from Full to Minimal, asks the server to delete this device. A reinstall is not counted twice, through a one-way hash of the OS machine id; the raw id never leaves your computer.
- Adam keeps a rolling log with tokens and local paths removed on a best-effort basis; review a log before you share it.

### Your data
- **Settings → Your data → Delete all Adam data…** asks again in a system dialog, then signs out, stops the engine, quits and removes the settings, Apple sign-in, DRM session, caches, logs and the updater cache. Music you exported is not touched. Launch at login and link associations are not removed.
- **Windows uninstaller:** a new page, "Also delete my settings, Apple Music sign-in and caches" (checked by default), lets you keep your data. **Linux `.run --uninstall`** asks the same at a terminal; `--keep-data` and `--delete-data` skip the question.
- Uninstall removes every session file, and `adam://open` keeps the window's country.

### Startup and links
- **Launch at login and start minimised** (Settings → Startup, off by default) on every Linux session. Where the desktop has no system tray, the installer offers the package that adds one. Apple links open the item's page, and loads work during playback.

### Security and reliability
- Adam's connection to its own engine is pinned to the engine's certificate, and that certificate can only vouch for localhost, instead of trusting any local certificate.
- Redirects no longer carry your Apple Music user token to another host for the Apple API, playlist, web-playback, lyrics, library and licence requests, and an https request is never downgraded to http. Query strings are removed from the URLs in the HLS error messages and two provider log lines.
- The engine's event stream no longer holds a connection for a client that stopped reading, and its generation number stays current on long-lived streams.
- A failure while acquiring a Widevine licence can no longer hand out an empty key; the key cache is bounded.
- The settings store no longer loses writes made during start-up, keeps an unreadable file instead of overwriting it, and has size limits; EQ imports are size-capped; theme colour values can no longer load remote images; the mini player cannot navigate away.
- The Apple sign-in token files and the engine's state file are written private (0600), the email and password buffers that the engine hands to Apple's library are wiped after use, and the Linux launcher only disables Chromium's sandbox when it cannot work.

### Fixes
- Opening Settings no longer overwrites a saved custom download template, and `{track_number:02d}` previews as `01`.
- A music video that fails to start now releases its listeners and timers, and a track change superseded mid-flight no longer fires twice.
- A lyrics translation is no longer lost when the file lists transliterations first, and the first-use statistics popup cannot open twice.

### Builds
- Linux and Windows installers are both available and include the lossless/DRM runtime. **Lossless playback and sign-in with this build have not been tested on a real account.**
- The Windows installer is not code-signed: a self-issued certificate does not change what SmartScreen shows, so Windows will still show "Windows protected your PC" (More info → Run anyway).

---

# Nightly: unreleased changes (2026-11-24)

### Playback
- **Tracks with no lossless version now play instead of failing.** Some older catalog entries (for example some Taiwan-storefront tracks) are AAC-only and have no enhanced HLS playlist. Adam used to stop with `no HLS URL for track`; it now plays them as AAC.
- AAC is served when FairPlay is not ready yet, the Hi-Res tier setting is honoured, and the cache is keyed by tier.
- A truncated stream fragment is now an error instead of a clean end, and a superseded track change no longer resets the play state of the track that replaced it.
- Lyrics clear between tracks, hover pre-warm cannot release the track that is playing, and failed downloads retry up to three times per asset.

### Sign-in
- Sign-in races and unsafe defaults are fixed, and a saved password is sealed even without a keyring. The account sheet clears a stale challenge, so an old one no longer reads as a wrong code.
- Adam reports lossless "ready" again, and "signed in" now follows the account's own state.

### Shutdown and safety
- **Clean shutdown on every exit path**, including a hard kill: the engine stops with Adam, and the next start sweeps a dead run's unfinished downloads.
- Temporary files are private with explicit modes, served files are contained, page-supplied values are clamped and scrobbles are validated.

### Interface
- Apple's Pin, Unpin, Delete and Download menu items are found by their icon or element rather than by their translated label, so they work in every language.
- The loading skeleton for the New page matches the real page, and long pages no longer stall clicks.

### Builds
- Linux and Windows installers are both available. The Windows installer was cross-compiled with the full lossless/DRM engine and has not been tested on a real account.

---

# Nightly: unreleased changes (2026-11-18)

### Sign-in
- **Wrong password no longer locks you into a stuck dialog.** Apple's "Check the account information you entered" dialog now answers properly: Retry shows the sign-in form again with your email filled in (it no longer resubmits the same wrong password, which can lock the account), and Cancel closes the sheet.
- **Saved-credential sign-in never asks for a code when the app opens.** If Apple wants a code, the form opens as "Sign-In Required" with your email already filled in, and you are asked when you click.
- A failed sign-in no longer closes the account sheet by mistake; lossless is reported as signed in only once FairPlay is actually up.
- The phone-number sign-in option works on more builds of Apple's libraries, and every sign-in connection now requires TLS 1.3.

### Playback
- Fixed a track that could be cut short or left truncated in the cache after a crash or a quick track change; loads that finish out of order no longer replace what is playing.
- The media-key status (MPRIS) recovers from a stale "Stopped" while VLC is still playing.

### Under the hood
- The standalone wrapper code was removed from the DRM library (about 3,000 lines), along with several memory leaks.
- Credit to ATAC-Helicopter for the contributions, now listed in `CONTRIBUTORS.md`.

---

# Nightly: unreleased changes (2026-11-11b)

### Speed
- **The window opens sooner.** The engine starts before the window is created, so the page and the engine come up together.
- **Windows first launch is no longer a minute of nothing.** The VLC plugin cache ships with the installer, so libvlc does not scan every plugin on the first start.
- **Sidebar clicks made while the page is still starting no longer reload Home or need a second click.** They are held until the player is ready and then replayed.
- Cheaper page styling: exact class selectors instead of `[class*=]` scans, which cost layout time on every page change.

### Loading feedback
- **A small spinner on the item you clicked, and a placeholder (skeleton) over the content** while the next page loads. Nothing shows for waits under a quarter of a second.
- The skeleton copies each page's real layout: Search, Home, New, library grids, songs, Artists, Music Videos, and playlists and albums. It fills the window and follows it when you resize.
- It has no background of its own, so every theme (palette, blurred wallpaper, compositor or acrylic blur) shows through.

### Memory
- **Idle page reload.** Apple's page keeps every page you leave in memory (about 300 MB per pass over the sidebar). When the window is hidden or unfocused for a while, nothing is playing and the page is far above its normal size, it reloads itself; the Resume chip waits for you.
- The engine restarts straight away after a reload and backs off after real crashes; music-video path caches are capped.

### Resume playback
- **Fixed resume stopping after 30 to 60 seconds.** Seeking into a track that was still downloading used the wrong path and cut the track short. Resume now seeks inside the buffer once the download has reached the position.
- The Resume chip is a blurred glass card with a neutral play button, no red.

### Themes
- **New Blue preset** (the blue Apple's web UI now uses, `#5ac8f5`).
- Apple's own blue (sidebar icons and tinted controls) follows the theme: the Apple Music preset uses the app icon's pink, so the page is consistent again.

### Windows
- **Sign-in crash fixed.** The loader's TLS rewriter now finds the ELF header correctly, which is what crashed the Apple sign-in on Windows. Not yet verified with a real account.

---

# Nightly: unreleased changes (2026-11-11)

### Windows lossless
- **Fixed the crash when lossless started.** Apple's FairPlay code uses very large stack frames, which Windows did not have ready, so the engine died as soon as FairPlay initialised. Each thread's stack is now prepared first. In testing on Windows 11 the engine signs in to FairPlay, decrypts a full ALAC track and plays and seeks it through VLC.
- The same fix covers the lease-recovery thread and threads the Apple libraries start themselves.
- Keys are no longer refused on a normal streaming subscription.
- The installer packs the runtime DLLs the DRM layer needs, and Apple's FairPlay libraries are downloaded by the app on first launch (no manual copying).

### Lossless (Linux and Windows)
- **The real format is shown.** Sessions report the sample rate and bit depth Apple's playlist states (for example 48 kHz / 24-bit) instead of a fixed 44.1 kHz / 16-bit.
- **Hi-Res off stays at 48 kHz or below** when a track offers both; Hi-Res on plays the highest (up to 192 kHz).
- The badge says Hi-Res only above 48 kHz, as Apple does.

### Sign-in
- "Can't get to your devices?" now offers the text / call options.
- Sign-in says why it failed, limits repeated attempts, treats Cancel as a cancel, and renews an expired session silently.

### Playback and export
- Non-US storefronts no longer get 30-second previews.
- Exports can go to the folder chosen in Settings on any drive, with valid Windows file names.

---

# Nightly: unreleased changes (2026-11-01)

### Playback
- **Track durations match the real stream.** When a stream's own playlist length differs from the catalog length by more than a second, the engine reports the stream's, so progress, fades and gapless timing line up. Lossless files carry the same length.
- **No more replayed track endings.** The engine tells VLC reaching the real end of a file from a failed read (`eof` on `/vlc/time`); a clean short end advances instead of reloading and replaying the last seconds.
- **Long pauses resume.** Open sessions are kept alive (`POST /api/v1/playback/{id}/touch`), and a session the engine no longer knows is reopened at the saved position on Play.
- **Missing track-change events are recovered**: a track MusicKit leaves loading without announcing now starts after 300 ms.
- **Music-video crackle fixed.** Audio/video drift is closed by running the video 4-6% faster or slower instead of seeking the audio about twice a second.

### Music videos
- **A refused video licence falls back to the next lower tier** (H.264 preferred) instead of failing the video. Apple refuses the 4K keys to this client; the refusal is remembered per video for an hour.
- **Quality is logged clearly**: `[mv-quality]` lines show what was requested, what each tier allows (HDCP-LEVEL, ALLOWED-CPC key systems) and what plays.
- **An opt-in live check for 4K music videos** (`engine/core/e2e/mv_4k_integration_test.go`, skipped without `AM_TEST_TOKEN` and `AM_TEST_MUT`) opens videos whose master playlists offer 4K-class heights with a 2160 ceiling, logs the heights offered and the chosen variant's codec, streams the first 6 MB and checks that it decrypts to real fMP4 video. It reports whether the key request is accepted, and writes the results to `verification/mv-4k/`.

### DRM
- The music token request is built with cJSON, so long tokens are no longer truncated at 512 bytes; the subscription status read is bounds-checked; a failed FairPlay init releases its lock instead of hanging. Adapted from silentone12725/apple-music-linux#1.
