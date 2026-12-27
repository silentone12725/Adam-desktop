<div align="center">

# Adam

[![GitHub release](https://img.shields.io/github/v/release/silentone12725/Adam-desktop?include_prereleases&style=for-the-badge)](https://github.com/silentone12725/Adam-desktop/releases/latest)
[![License](https://img.shields.io/badge/license-MIT-blue?style=for-the-badge)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-linux%20%7C%20windows-blue?style=for-the-badge)](https://github.com/silentone12725/Adam-desktop/releases/latest)
[![Discord](https://img.shields.io/badge/Discord-join%20the%20server-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/tY4v52KpVV)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-buy%20me%20a%20coffee-FF5E5B?style=for-the-badge&logo=kofi&logoColor=white)](https://ko-fi.com/silentone0725)

An Apple Music desktop client for Linux and Windows — lossless audio, music videos, downloads, and a native-feeling UI.

<div align="center">
  <img src="assets/screenshots/Blur-preview.png" alt="Blur theme" width="49%"/>
  <img src="assets/screenshots/Accented-preview.png" alt="Accent theme" width="49%"/>
</div>

</div>

> [!IMPORTANT]
> **Disclaimer**
>
> **No Affiliation**
>
> This project and its contributors are not affiliated with, authorized by, endorsed by, or in any way officially connected with Apple Inc. or any of its subsidiaries or affiliates. This is an independent, unofficial client developed for personal use.
>
> **Trademarks**
>
> "Apple Music", "Apple", and related names, marks, and logos are registered trademarks of Apple Inc. Any use of these trademarks is for identification and reference purposes only and does not imply any association with the trademark holder.
>
> **Limitation of Liability**
>
> This application is provided "AS IS". The developers are not liable for any claim, damages, or legal consequences arising from its use. You use it entirely at your own risk. An active Apple Music subscription is required.

## Contents

[Features](#features) · [Privacy](#privacy--your-data) · [Roadmap](#roadmap) · [Requirements](#requirements) · [Download & Install](#download--install) · [Uninstalling](#uninstalling-and-what-is-deleted) · [Opening links](#opening-links-in-adam) · [Login](#login) · [Troubleshooting](#troubleshooting) · [Dev](#dev) · [Development builds](#development-builds-nightly) · [Build](#build) · [Project structure](#project-structure) · [Changelog](#changelog) · [Community](#community) · [References](#references)

## Features

### Playback
- **Lossless & Hi-Res** — ALAC up to 192kHz via FairPlay-decrypted HLS
- **AAC streaming** — dedicated MSE pipeline for AAC with accurate seek
- **In-process DRM** — FairPlay runs inside the engine, with no helper process or local sockets
- **Clean mode switching** — moving between lossless, AAC and music video stops the previous player first, so tracks never overlap
- **Music Videos** — full MV playback with resolution selector (480p → 1080p), subtitles, fullscreen, and fast fragment-level seeking; H.264-preferred to avoid HEVC decode issues on Linux
- **Audio quality badge** — shows codec, bit depth, and sample rate right in the player bar; click for full details

### Downloads
- Save individual tracks, full albums, or entire playlists to disk in one click
- Music videos download as a properly muxed file (audio + video combined)
- Live byte-by-byte progress during download
- Configurable filename templates: `{artist}`, `{album}`, `{quality}`, `{isrc}`, `{release_date}`, and more
- Cover art embedded in every file, including FLAC
- Output folder configurable via a native folder picker

### Themes & Appearance
- **Three theme modes**: Blur (your wallpaper, blurred, behind the app), Accent (the fixed Apple Music palette, with per-colour pickers and your own saved presets), or a fully custom CSS file. Signed-out pages always use Blur
- **Album art theming** — album and playlist pages take their colours from the artwork, and follow the playing track
- Save and share your own theme presets (export/import JSON)
- Adjustable blur strength and sidebar opacity sliders
- Light and dark mode support

<div align="center">
  <img src="assets/screenshots/Features.png" alt="Features" width="49%"/>
</div>

<details>
<summary><b>Compositor &amp; blur</b></summary>

- Native `blur-behind` on KDE X11 (KWin) and KDE Wayland — no screen-share dialog
- Hyprland wallpaper blur via `hyprpaper` / `swww`
- Native window blur on Windows 10/11 (the Windows Composition backdrop), and wallpaper blur on GNOME (read from the desktop settings), so Blur works on every desktop
- Software blur fallback on X11 and Sway
- Automatically switches to software blur if the GPU crashes

</details>

### System Integration
- **MPRIS2** — play/pause, next/prev, seek, and shuffle via D-Bus (works with KDE, GNOME shell, Waybar, etc.)

<div align="center">
  <img src="assets/screenshots/MPRIS_integration.png" alt="MPRIS2 integration" width="600"/>
</div>

- **Media keys** — hardware play/pause, next, and previous keys work even when the window is in the background (includes Bluetooth AVRCP)
- **System tray** — minimize to tray; playback controls in the right-click menu
- **Launch at login** — optional, under Settings → Startup (off by default), with *Start minimised* to begin in the tray. It works on every Linux session, see [Launch at login and the system tray](#launch-at-login-and-the-system-tray); on Windows it uses the Run key (or a Startup shortcut in the MSIX)
- **Mini player** — a small always-on-top now-playing window
- **Discord Rich Presence**, **Last.fm** and **ListenBrainz** scrobbling
- **Wayland + X11** — tested on Hyprland, KDE Plasma, GNOME, and Sway
- **Windows** — lossless playback, media overlay, lock screen and hardware media keys (SMTC), taskbar buttons and jump list, launch at login, and Discord Rich Presence; see [Option D](#option-d--windows-installer)

### Privacy & your data

- **Usage statistics are optional and off until you answer.** After an update Adam asks once whether to share a daily ping so the project can count devices and see what hardware to optimise for. Settings → Privacy changes the choice at any time and shows the exact data that would be sent. [Exactly what is collected](#usage-statistics-exactly-what-is-collected) is listed below.
- **Delete all Adam data** (Settings → Your data) confirms in a system dialog, then signs out, stops the engine, quits and removes your settings, Apple sign-in, DRM session, caches, logs and the updater cache. Music you exported is not touched; launch at login and link associations are not removed. See [Uninstalling](#uninstalling-and-what-is-deleted) for the uninstaller options.
- **A rolling log** (`adam.log`, two files of 1 MB, and `crash.log`) with tokens and local paths removed on a best-effort basis; review a log before you share it.
- **Local connections are pinned.** Adam talks to its own engine over TLS 1.3 and trusts only the engine's own certificate, which can only vouch for `localhost`. Redirects never carry your Apple Music token to another host, and an https request is never downgraded to http.
- **The page cannot reach your secrets.** The Apple sign-in, Last.fm and ListenBrainz entries in Adam's encrypted store are off limits to the web page, and every message between the page and the app is checked.
- **Remember password is optional and off by default.** Without it Adam keeps only your email, and only after Apple accepts it.

#### Usage statistics: exactly what is collected

Nothing is sent until you pick **Full** or **Minimal** in the first-run popup (or later under Settings → Privacy → *Share anonymous usage statistics*). **Off** sends nothing. Development runs and builds with no collector URL send nothing and never ask.

| Sent | Minimal | Full |
|---|:-:|:-:|
| App version and release channel | ✓ | ✓ |
| How Adam was installed (AppImage, installer, Flatpak, …) | | ✓ |
| OS, release, architecture, Linux distribution and version, desktop environment, window manager, display server | ✓ | ✓ |
| CPU model and core count, RAM (rounded to 4/8/16/32/64/64+ GB), GPU vendor | ✓ | ✓ |
| Screen count, primary screen size and scale | ✓ | ✓ |
| Which Adam settings are on or off, or a named choice or coarse level (never a path, file-name template, key or token): playback (lossless, streaming quality, crossfade mode and length), appearance (theme, blur level and path, glass opacity, zoom, reduced motion, hidden sections), explicit and clean filters, download options (quality, lyrics, artwork, FFmpeg), cache size and age level, launch at login, signed in or not, and whether Discord presence, Last.fm, ListenBrainz, hotkeys, resume and history are on | ✓ | ✓ |
| Electron and Chromium versions | ✓ | ✓ |
| Whether lossless is available (lossless, AAC or unavailable) | ✓ | ✓ |
| A one-way **device id** | ✓ | ✓ |
| A one-way **user id** (per OS user) | | ✓ |
| Download-speed range (<5, 5–25, 25–100, 100–500, 500+ Mbps) | | ✓ |
| Interface language | | ✓ |

- **Never sent:** your Apple account, library, playlists or listening history, file names or paths, environment variables, your IP address (the collector does not store it), or the raw machine id or user name.
- **Counting a device once.** The device id is a one-way HMAC of the operating system's own machine id (`/etc/machine-id` on Linux, the registry `MachineGuid` on Windows). It is the same after a reinstall of Adam, and the raw id never leaves your computer. The collector hashes it again with a secret before storing it. The user id also mixes in the OS user name. If no machine id can be read, a random id kept in Adam's config folder is used instead. Machines cloned from one image share an id, and a dual-boot machine counts twice.
- **When.** At most one ping per day (checked every 6 hours, the first check a minute after start). Full also downloads about 512 KB from the collector once a week to measure your connection speed; Minimal never does that.
- **Where.** A small Cloudflare Worker with a database, `https://adam-telemetry.technicalguy0725.workers.dev` (source in [`telemetry-worker/`](telemetry-worker/README.md)). Each ping carries a small proof of work, a fraction of a second of CPU, so fake devices are costly.
- **How long.** One row per device holds the latest ping. Rows older than 400 days are deleted every day.
- **Opting out.** Choosing Off (or going from Full to Minimal) stops pings at once and asks the collector to delete the device and user. That request is best-effort: offline, the row stays until the 400-day cleanup. *Delete all Adam data* sends the same request.
- **The Worker's code and what it enforces** (the field allowlist, rate limits, proof of work, operator controls) are in `telemetry-worker/`; `scripts/telemetry-stats.sh` reads the aggregate numbers for the operator.

<details>
<summary><b>Other</b></summary>

- **Play History** — a History tab beside Playing Next in the Up Next panel (last 30 songs, a track played again moves to the top); click any to replay; persists across restarts
- Back / Forward navigation buttons in the sidebar header
- Smart segment cache — tracks pre-warmed before you press play
- Separate cache for music video segments (2 GiB by default, adjustable)
- Encrypted local library cache that persists across restarts
- Settings auto-save with visual confirmation

</details>

## Roadmap

- **arm64 support** — packaging and wrapper binary for Apple Silicon / Raspberry Pi
- **AutoEQ** — per-headphone parametric EQ from autoeq.app, with an EQ Studio panel in Settings (engine package ready; not yet wired into playback or the UI)
- **Cavern** — lossless Dolby Atmos binaural rendering through CavernPipeServer, opt-in via `scripts/install-cavern.sh` (engine package ready; not yet wired into playback)

## Requirements

You need an **active Apple Music subscription** and an internet connection. Everything else depends on the platform.

| | Linux | Windows |
|---|---|---|
| **System** | x86_64, glibc **2.38 or newer** (Ubuntu 24.04, Fedora 39, Debian 13 and later) | 64-bit Windows 10 (version 1709 or later) or Windows 11 |
| **Audio** | PulseAudio or PipeWire (ALSA works as a fallback) | Built in |
| **Bundled with Adam** | VLC (audio-only subset), a minimal FFmpeg, OpenSSL 3 (used only if your system has none) and `libidn` | VLC, FFmpeg and the C runtime libraries |
| **Needed from the system** | GTK 3, NSS, ALSA, libcurl, libdbus and the other libraries any Electron app uses | Nothing |
| **Disk** | about 310 MB installed, plus about 68 MB downloaded on first launch for lossless | the 144 MB installer, plus about 68 MB downloaded on first launch for lossless |
| **MSIX package** | — | Windows 10 version 2004 (build 19041) or later |

Lossless needs a one-time sign-in under Settings → Account (see [Login](#login)); without it Adam plays AAC 256 kbps.

A Wayland compositor with blur support (Hyprland, KWin) gives the best glass UI. X11, GNOME and Sway use a software blur fallback, and Windows uses its own window backdrop.

If a system library is missing, Adam says which one at start-up (and the `.run` installer says so while installing) and names the package that provides it. See [Troubleshooting](#troubleshooting).

## Download & Install

Download the file for your system from the [latest release](https://github.com/silentone12725/Adam-desktop/releases/latest). Every release lists a SHA-256 for each file in `SHA256SUMS`; compare it before you run anything you downloaded.

| | Format | Size | Best for |
|:-:|---|--:|---|
| **A** | [`.run` installer](#option-a--run-installer-recommended) | 99 MB | Most Linux users — no root needed (**recommended**) |
| **B** | [AppImage](#option-b--appimage-portable) | 132 MB | Portable, nothing installed |
| **C** | [Flatpak](#option-c--flatpak-experimental) | built from source | Sandboxed (experimental, not part of the release downloads) |
| **D** | [Windows installer](#option-d--windows-installer) | 144 MB | Windows 10/11 x64 — AAC, lossless and music videos |
| **E** | [Windows MSIX package](#option-e--windows-msix-package-sideload) | 211 MB | Windows 10/11 x64, installed as a package (sideload) |

The Linux formats A and B contain the same build.

### Option A — `.run` installer (recommended)

No root needed for a user install. The installer unpacks with `zstd` (`sudo apt install zstd`, `sudo dnf install zstd` or `sudo pacman -S zstd` if you do not have it) and warns you if a system library Adam needs is missing.

```bash
chmod +x adam.run
./adam.run
```

This installs to `~/.local/lib/adam` and adds a launcher to `~/.local/bin`. A desktop entry and icon are registered automatically.

**Other install options:**

```bash
./adam.run --system       # install system-wide to /opt/ (needs sudo)
./adam.run --force        # overwrite an existing installation
./adam.run --no-lossless  # skip the FairPlay library download (lossless stays off)
./adam.run --tray-support # install the system-tray package for this desktop if it has none (see below)
./adam.run --no-tray-check # skip the system-tray check
./adam.run --uninstall    # remove the installation and all your data (see Uninstalling below)
./adam.run --uninstall --keep-data  # remove the program, keep your settings and sign-in
./adam.run --help         # show all options
```

After install, launch from your app menu or run `adam` in a terminal.

### Uninstalling, and what is deleted

A normal uninstall leaves nothing of yours behind: your settings, the **DRM session** (its token and account files), the **web sign-in** (the Electron session and its cookies), the saved credentials, every cache and log, the launch-at-login entry, and the link types Adam was made the handler of. To keep them (for a reinstall or for testing) use the keep option.

| Install | Remove everything | Keep settings and sign-in |
|---|---|---|
| Linux `.run` | `./adam.run --uninstall` | `./adam.run --uninstall --keep-data` |
| Windows installer (exe) | Settings → Apps, or `"%LOCALAPPDATA%\Programs\Adam\Uninstall Adam.exe" /currentuser` | add `/S /KEEPDATA` to that command |
| Windows MSIX | run `adam.exe --purge-data` first, then remove the app in Settings → Apps | just remove the app |
| Any install | `adam --purge-data` deletes the data and switches off launch at login (refused while Adam is running) | |

An update never deletes your data. On Linux the data is `~/.config/adam` and `~/.cache/adam` (and the old `~/.config/apple-music-linux` if present); on Windows it is `%APPDATA%\adam` and `%LOCALAPPDATA%\adam`. A removed MSIX leaves that data behind because a package runs no code when it is uninstalled, which is why `--purge-data` exists.

### Launch at login and the system tray

**Launch at login** (Settings → Startup) picks the mechanism your session actually runs, so it works on every desktop:

| Session | What Adam writes | Why |
|---|---|---|
| GNOME, KDE Plasma, Xfce, Cinnamon, MATE, LXQt, Budgie, Deepin, COSMIC … | `~/.config/autostart/adam.desktop` | these run XDG autostart themselves |
| Hyprland with uwsm, niri (`niri-session`), any session that activates `xdg-desktop-autostart.target` | the same `adam.desktop` | systemd turns it into a service |
| A plain Hyprland, Sway, river or similar session that starts `graphical-session.target` | `~/.config/systemd/user/adam-autostart.service`, enabled | these do not run autostart entries, and this edits no dotfile |
| i3, bspwm, labwc … with no systemd session | a marked block in the compositor's config (`exec`, `exec-once`, `spawn-at-startup` …) | nothing else would start it |

Settings shows which one is in use. Turning the toggle off removes it again, including the config block, and the entry is read back from the system, so one you remove yourself shows as off. A config that is a symlink (dotfiles in a repo) is written through the link; a Hyprland setup with a Lua config next to `hyprland.conf` is not edited. The Flatpak build cannot do this from inside its sandbox and says so.

**Start minimised** starts in the tray without showing the window. Adam's tray icon needs a StatusNotifier host:

- built in: KDE Plasma, MATE, Cinnamon, LXQt, Budgie, Deepin, COSMIC, Xfce
- GNOME: the *AppIndicator and KStatusNotifierItem Support* extension (`gnome-shell-extension-appindicator`, then `gnome-extensions enable appindicatorsupport@rgcjonas.gmail.com` and log in again)
- Hyprland, Sway, river, niri, labwc …: a bar with a tray module, for example `waybar` with its `tray` module
- X11 with i3, polybar, tint2 …: Electron falls back to the XEmbed tray these bars provide; `snixembed` bridges a bar that only speaks StatusNotifier

When there is no tray, a minimised start puts the window in the taskbar instead of hiding it where it cannot be found, and Settings shows the package for your distribution (pacman, apt, dnf or zypper). The `.run` installer offers the same package when it sees no tray on GNOME or a bare Wayland compositor, and installs nothing unless you answer yes or pass `--tray-support`.

### Lossless (ALAC) and the FairPlay libraries

Lossless and hi-res playback decrypt through Apple's own Android FairPlay libraries, which Adam
is not allowed to redistribute. They are downloaded on your machine instead (about 68 MB, pinned and checksum-verified), so Adam itself stays
open source. The `.run` installer fetches them at the end of the install; the other formats, including the Windows installer, fetch them on first launch.

> [!NOTE]
> Without them everything else works and playback uses AAC 256 kbps.

<details>
<summary>Where they come from and how to repair them</summary>

- The `.run` installer downloads them at the end of a user install (~65 MB).
- The AppImage, a `--system` install, the Flatpak and the Windows installer download them in the background on first launch;
  lossless switches on by itself once they are in place (at the next pause if something is playing).
- They come from the [wrapper project](https://github.com/WorldObservationLog/wrapper), with
  [a fork](https://github.com/silentone12725/wrapper) as fallback, pinned to fixed commits. Every file
  is checked against the SHA-256 list in `drm/fairplay-libs.lock`; a file that does not match is refused.
- They go to `~/.config/adam/drm/rootfs/system/lib64` (`%APPDATA%\adam\drm\rootfs\system\lib64` on Windows). A download that was cut off is retried on the next launch. To repair by hand on Linux, run the bundled
  script: `sh ~/.local/lib/adam/resources/fetch-fairplay-libs.sh` (adjust the path for `--system`
  installs or an extracted AppImage).

</details>

### Option B — AppImage (portable)

No install needed — just run it directly.

```bash
chmod +x Adam-*-x86_64.AppImage
./Adam-*-x86_64.AppImage
```

[AppImageLauncher](https://github.com/TheAssassin/AppImageLauncher) can integrate it into your app menu automatically on first run.

Release builds are made on Ubuntu 22.04 and checked in CI by `scripts/check-glibc.sh` to need no more than glibc 2.38 (the bundled Android linker needs it), and are packed with the static AppImage runtime, so they start on 24.04 and newer without `libfuse2`. If your system still has trouble mounting AppImages, run it without FUSE: `./Adam-*-x86_64.AppImage --appimage-extract-and-run`.

### Option C — Flatpak (experimental)

A single-file Flatpak bundle that runs in the Flatpak sandbox. You need `flatpak` installed and the Flathub remote configured (the bundle pulls the freedesktop runtime from it).

```bash
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user adam.flatpak
flatpak run io.github.silentone12725.Adam
```

It also appears in your app menu as **Adam**. To remove it: `flatpak uninstall --user io.github.silentone12725.Adam`.

<details>
<summary>Things to know</summary>

- It keeps its own settings and web session under `~/.var/app/io.github.silentone12725.Adam/`, separate from the other formats, so you sign in again.
- Only one copy of the app can run at a time (the engine uses port 20025), so close the other formats first.
- Wallpaper detection for the blur theme is limited by the sandbox; the software blur is used instead.
- This is a self-hosted bundle, not a Flathub listing.

</details>

### Option D — Windows installer

`adam-setup-<version>.exe` is an NSIS installer for 64-bit Windows 10 (version 1709 or later) and Windows 11. It installs for the current user only (no administrator rights), by default to `%LOCALAPPDATA%\Programs\Adam`, and you can pick another folder. It bundles the engine, VLC, a minimal FFmpeg and the Apple Music runtime for lossless, so **AAC, lossless/hi-res and music videos all work**.

**Install**

1. Download `adam-setup-<version>.exe` and, if you like, check it against `SHA256SUMS` (`Get-FileHash .\adam-setup-<version>.exe` in PowerShell).
2. Run it. **Windows may show "Windows protected your PC" (SmartScreen).** That is expected: the installer is not signed with a code-signing certificate that Windows already trusts, and SmartScreen warns about any file it does not know. Choose **More info**, then **Run anyway**.
3. Finish the wizard and start Adam from the Start menu.
4. On first launch Adam downloads Apple's Android FairPlay libraries (about 68 MB, pinned and checksum-verified) in the background and restarts its engine by itself when they are in place. Then sign in for lossless under Settings → Account → Sign In… (see [Login](#login)).

The app follows Windows conventions: settings in `%APPDATA%\adam`, a native window backdrop for the blur theme, and the same Apple Music pink default theme.

**Uninstall:** Settings → Apps → Adam → Uninstall. The uninstaller asks whether to also delete your settings, Apple Music sign-in and caches (checked by default); see [Uninstalling](#uninstalling-and-what-is-deleted).

Windows integration:

- **Media controls** — the Windows media overlay, lock screen and hardware media keys show the current track and drive play/pause/next/previous/seek (SMTC).
- **Taskbar** — thumbnail buttons (previous, play/pause, next), playback progress on the taskbar icon, and jump-list tasks.
- **Startup** — *Launch at login* and *Start minimised* under Settings → Startup (both off by default; minimised starts hidden in the tray).
- **Links** — the installer lists Adam under Settings → Apps → Default apps → *Choose defaults by link type* for `adam://` and the Apple Music schemes. Windows does not let an app take a link type silently, so pick Adam there yourself.
- **Discord Rich Presence** over the Windows named pipe.

> [!NOTE]
> Cavern (Atmos JOC) rendering is not wired into playback yet on any platform; see the [Roadmap](#roadmap).

### Option E — Windows MSIX package (sideload)

`adam-<version>.msix` is the same app packaged as an MSIX for Windows 10 version 2004 (build 19041) or later. It installs and updates as a Windows package, keeps your data in the normal `%APPDATA%\adam` and `%LOCALAPPDATA%\adam` folders, and is **not for the Microsoft Store**.

It is signed with a certificate Windows does not trust by default, so it only installs after you trust that certificate. The certificate and the step-by-step instructions are attached to each release on the Releases page (they are not kept in this repository). If you would rather not trust a certificate, use [Option D](#option-d--windows-installer).

### GNOME

The system tray requires the [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/). The glass UI uses a software blur fallback on GNOME — Mutter does not support compositor blur-behind.

## Opening links in Adam

Adam opens Apple Music links from other apps and from the command line (`adam <link>`):

- **`adam://`** links always work: `adam://song/<id>`, `adam://album/<id>`, `adam://playlist/<id>`, `adam://play/<s|a|p|r>/<id>`, `adam://open/<s|a|p|r>/<id>` (add `?sf=us` for a storefront), or `adam://music.apple.com/...` with any Apple Music path.
- **Apple Music URLs** (`https://music.apple.com/...` on any Apple Music host, including legacy `itunes.apple.com` links and `?i=` song links) open that page in the app, whether it is a song, album, playlist, artist, music video or any other page (browse, radio, search, curators, library, stations), the way Apple's own app does. Only `adam://play/...` and `adam://<type>/<id>` start playing.
- **Apple's own schemes** are the ones the Apple Music app registers (full list below). **On Linux Adam claims none of them until you turn them on in Settings → Links**, one by one, because claiming a scheme takes it away from whatever handles it now. On Windows there is no such setting: pick Adam under Settings → Apps → Default apps (see the Windows notes below). `daap://` (shared iTunes libraries) and `itpc://` (podcast subscriptions) cannot be played in a web client, so Adam shows a notice for them.

<details>
<summary>The 24 schemes Adam can claim (Settings → Links on Linux)</summary>

`music://` `musics://` `itms://` `itmss://` `itunes://` `itals://` `italss://` `itvls://` `itvlss://` `itsradio://` `itunesradio://` `daap://` `itpc://` and the Windows `itunes.assocprotocol.*` aliases.

</details>

A plain `https://music.apple.com` link clicked in another app opens in your browser: operating systems do not let an app claim links for another company's website. To get from the browser into Adam, turn on `music://` and click **Open in Music** on the website, or use a URL-redirect browser extension that rewrites `music.apple.com` to `adam://music.apple.com`. On Windows you may also have to confirm the choice under Settings → Apps → Default apps.

## Login

Two sign-ins are needed, on Linux and on Windows.

### 1. Apple Music web session

Sign in on first launch the same way you would at music.apple.com. This covers AAC playback, the catalog and your library.

<div align="center">
  <img src="assets/screenshots/electron_login.png" alt="Apple Music web login" width="600"/>
</div>

### 2. Lossless account (lossless, hi-res)

This authenticates the FairPlay layer. Without it, playback falls back to AAC 256 kbps.

After a new web sign-in, the app can offer to set up lossless audio. You can choose
**Not Now** or enter your credentials in the separate lossless account form.
Apple may ask for another verification code.

1. Click the **Settings** cog wheel next to your account button
2. Open **Account → Sign In…**, enter your Apple Account email and password, then the six-digit verification code Apple sends you

<div align="center">
  <img src="assets/screenshots/engine_login.png" alt="Adam Settings — lossless account sign-in" width="49%"/>
  <img src="assets/screenshots/Account_logged_in.png" alt="Account signed in" width="49%"/>
</div>

The **Engine Status** section in Settings shows whether the DRM layer is ready (DRM process, FairPlay, session, backend). If it is not, lossless, hi-res and Atmos requests are opened as AAC 256 kbps and music videos are unavailable.

Wrong passwords are explained, not just refused. Two rejected passwords pause sign-in for 15 minutes (a locked account for 30) so Adam never pushes an account into a lock; the pause survives a restart and a successful sign-in clears it. **Remember password on this computer** (unticked by default) signs you in at launch; it is stored in the system keyring when there is one. If the code does not arrive on your devices, **Can't get to your devices?** can send it by text message or call.

### Device identity

Apple lists each lossless sign-in under *Manage Devices* as an Android device, and a device it has not seen before takes one of a limited number of slots (about ten), so stale entries are worth removing there. **Settings → Device identity** chooses which Android device Apple sees, and keeps, exports and imports identities.

An identity is the model and Android release shown to Apple, a random Android ID and Apple's device records. Music videos and AAC use a separate Widevine identity (`~/.config/adam/adamplay/`), which is why a second, generic Google entry can appear.

- **Device model dropdown.** The default is the shared "Samsung S9" string. The other choices are Google Pixel 8, OnePlus CPH2449, motorola edge 40, Xiaomi 2211133G and Nothing A065, each with the Android release that device runs. Only the default has been used with Apple; the others are untested, so try one on a scratch profile (`ADAM_DEV_HOME`) first.
- **Only while signed out.** Once you are signed in, signing in or waiting for a code, the dropdown and **Apply…** are greyed out ("Sign out to change the device identity"), and the engine refuses the change as well. A plain sign-out keeps the identity, so signing in again adds no device.
- **What a change costs.** If this computer never signed in on the current identity, changing it has no consequences. If it did, the current identity (its Android ID and Apple's device records) is erased and a new one is created: Apple treats the computer as a new device, lists it among your devices and asks for a verification code. Adam says so before you confirm and offers **Save current, then switch**.
- **Saved identities.** *Save current…* keeps the identity under a name (up to ten; it works while signed in), and *Switch…* brings one back with its Android ID and records. *Delete…* is final, so it offers to export first.
- **Export and import.** *Export…* writes an encrypted `.zip` and *Import…* adds one to the saved list; it never replaces the identity in use. Only import identities you exported yourself.

The export is a plain zip with two entries: `manifest.json` (readable: format version 1, label, profile, model, Android release, creation time, a SHA-256 per file, and the key-derivation and cipher parameters) and `identity.enc`, an AES-256-GCM encrypted inner zip of the identity files. The key comes from the passphrase (at least 10 characters) through PBKDF2-SHA256 with 600,000 iterations, and the exact manifest bytes are the authenticated data, so editing the manifest breaks decryption. Import accepts nothing else: the file is at most 256 KiB, has exactly those two entries with plain names (no folders, symlinks, extra fields or comments), is bounded in size and compression ratio, is parsed only by Go's standard zip reader, and a wrong passphrase and a damaged file give the same error. Failed passphrases are throttled.

**Advanced.** The same setting can be made by hand: put a profile name (`samsung-s9`, `pixel-8`, `oneplus-11`, `moto-edge-40`, `xiaomi-13`, `nothing-2`) or a plain model text in a file called `device-profile` in `~/.config/adam/drm/files/`, or set `ADAM_DEVICE_PROFILE`, which wins over the file and greys the dropdown out. "Forget This Device" gives the install a new Android ID and keeps the profile.

## Troubleshooting

| Symptom | What to do |
|---|---|
| **The page says "Failed to fetch", or Adam says it is missing system libraries** (Linux) | The playback engine could not start. Adam names the missing library; install the package that provides it. Debian/Ubuntu: `sudo apt install libgtk-3-0t64 libnss3 libasound2t64 libcurl4t64 libpulse0 libdbus-1-3` (without `t64` before Ubuntu 24.04). Fedora: `sudo dnf install gtk3 nss alsa-lib libcurl pulseaudio-libs dbus-libs`. Arch: `sudo pacman -S gtk3 nss alsa-lib curl libpulse dbus`. OpenSSL 3 and `libidn` ship with Adam and need no install. |
| **"Engine port 20025 is already in use"** | Another copy of Adam (perhaps another format, or the Flatpak) is running. Close it and start Adam again. |
| **The AppImage will not start** | Run it without FUSE: `./Adam-*-x86_64.AppImage --appimage-extract-and-run`. It needs glibc 2.38 or newer. |
| **Windows says "Windows protected your PC"** | See [Option D](#option-d--windows-installer): choose **More info**, then **Run anyway**. |
| **Lossless is not available** | Sign in under Settings → Account → Sign In…, and check **Engine Status**. The FairPlay libraries must have finished downloading (about 68 MB on first launch; they are retried on the next launch if it was cut off). On Windows a CPU or Windows version without FSGSBASE (before Windows 10 1709) cannot run lossless. Until it is ready, lossless requests play as AAC 256 kbps. |
| **Sign-in is paused for N minutes** | Apple rejected the password twice (or locked the account), and Adam waits instead of retrying so it cannot push the account into a lock. Wait it out, or reset your password at iforgot.apple.com. |
| **The verification code never arrives** | Choose **Can't get to your devices?** in the code step to get it by text message or call. Apple may pause a device for a few days after many attempts. |
| **Sign-in fails behind a proxy** | Sign-in connections require TLS 1.3. Start Adam with `ADAM_TLS=default` if your proxy only speaks older versions. |
| **Lossless tracks download again after an update** | The lossless cache format changed in 1.6.0; the old files are removed once. |
| **Something else** | Start Adam from a terminal with `ADAM_DEBUG=1` for full output. The log files are in `~/.config/adam/logs/` (`%APPDATA%\adam\logs` on Windows); tokens and paths in them are removed on a best-effort basis, but read a log before you share it. Report bugs with the [bug report form](https://github.com/silentone12725/Adam-desktop/issues/new/choose). |

### Debug logging

Adam prints events and errors to the terminal and writes a fuller log to `~/.config/adam/logs/` (`%APPDATA%\adam\logs` on Windows). The newest 10 logs are kept. To see more detail while reproducing a problem, start Adam from a terminal with one or more of these variables set:

| Variable | What it adds |
|---|---|
| `ADAM_DEBUG=1` | Mirrors everything the page logs to the terminal and turns on the engine's profiling routes (`/debug/pprof/*`). |
| `ADAM_ENGINE_DEBUG=1` | Per-track and per-request tracing from the playback engine. |
| `ADAM_DRM_DEBUG=1` | Lossless sign-in and key details: start-up checkpoints, each key opened, and Apple's own Android logs. |

Set them only for the run you need and then start Adam normally again. They add a lot of output, and `ADAM_DEBUG=1` should not be left on, because the profiling routes can reveal memory contents.

**Start Adam with logging on**

| How you installed Adam | Command |
|---|---|
| `.run` installer or package (Linux) | `ADAM_ENGINE_DEBUG=1 ADAM_DRM_DEBUG=1 adam 2>&1 \| tee adam-debug.log` |
| AppImage | `ADAM_ENGINE_DEBUG=1 ADAM_DRM_DEBUG=1 ./Adam-*-x86_64.AppImage 2>&1 \| tee adam-debug.log` |
| Flatpak | `flatpak run --env=ADAM_ENGINE_DEBUG=1 --env=ADAM_DRM_DEBUG=1 io.github.silentone12725.Adam 2>&1 \| tee adam-debug.log` |
| Windows (PowerShell) | `$env:ADAM_ENGINE_DEBUG=1; $env:ADAM_DRM_DEBUG=1; & "$env:LOCALAPPDATA\Programs\Adam\Adam.exe" *> adam-debug.log` |

On Linux, `tee` shows the output and also saves it to `adam-debug.log` in the current folder. On Windows the output goes to the file only.

**Sharing a log**

1. Reproduce the problem, then close Adam so the log is complete.
2. Open `adam-debug.log` (or the newest file in the logs folder) and remove anything personal: your account name, email, device names and file paths. Tokens and paths are stripped on a best-effort basis only.
3. Attach the file to the bug report, or paste the relevant lines. For lossless problems, lines containing `key context`, `refreshed context`, `decrypt` or `[alac]` are the most useful: `grep -E 'key context|refreshed context|decrypt|\[alac\]' adam-debug.log`.
4. Add your Adam version, how you installed it and your distribution or Windows version.

## Dev

The bundled FFmpeg (`third_party/ffmpeg`) and the Android linker (`drm/hybris-linker/q.so`) are stored with [Git LFS](https://git-lfs.com), so install it before cloning.

```bash
git lfs install
git clone https://github.com/silentone12725/Adam-desktop
cd Adam-desktop/electron
bash build.sh
```

`build.sh` installs npm dependencies, bundles system VLC libs into `dist/resources/vlc`, and launches the app.

**Dependencies:**

```bash
# Arch
sudo pacman -S vlc nodejs npm

# Ubuntu/Debian
sudo apt install vlc nodejs npm
```

**Lossless in development** — fetch Apple's FairPlay libraries into the repo's rootfs once:

```bash
make -C drm android-stubs
scripts/fetch-fairplay-libs.sh --dest drm/rootfs/system/lib64 --lock drm/fairplay-libs.lock --stubs drm/stubs/out
```

**Rebuild the Go engine** with the script, which also puts the Android linker, the Android stubs and the OpenSSL fallback next to it (an engine without them cannot restore FairPlay):

```bash
scripts/build-engine.sh electron/dist/resources
```

The engine must be built with CGO and the `adamplay_backend` tag. Without the tag the DRM layer is a stub: the engine builds fine but silently has no lossless. The repository path may contain a space, which CGO's `-L` cannot take; the script links through a spaceless temporary directory, and `ldd electron/dist/resources/engine | grep -E "drm|crypto"` should show both libraries resolving.

## Development builds (nightly)

The `nightly` branch is where the next release is prepared: it gets changes first and is the least tested. Nightly builds are announced in the nightly channel of the [Discord server](https://discord.gg/tY4v52KpVV), and what changed in each is in [`NIGHTLY_CHANGELOG.md`](NIGHTLY_CHANGELOG.md). Expect rough edges. `main` is the stable line the releases are made from.

<details>
<summary>For maintainers: publishing a nightly</summary>

Name the files `adam-nightly-<date>-linux.run` and `adam-setup-nightly-<date>-windows-drm.exe`, put them in a shared folder with a `SHA256SUMS`, and post the link in the nightly channel. Keep the changelog separate from that announcement: add the build's entry at the top of `NIGHTLY_CHANGELOG.md` (the history, newest first) and post the same entry as its own message in the nightly channel. Never commit `drm/files` (a personal Apple session) or Apple's FairPlay libraries.

To test the first-launch download on Windows, install with `%APPDATA%\adam\drm\rootfs\system\lib64` missing, start Adam, and about a minute later 25 files should be there and the engine should have restarted by itself. Lossless turns on after the sign-in.

</details>

## Build

### Linux

You need Node.js 22 with npm, Go 1.26 or newer (the version in `engine/go.mod`) with CGO, `gcc`, `make`, `zstd` and `tar`, the system VLC with its development files (`libvlc-dev`, or `vlc` on Arch), and the `libcurl` and OpenSSL development files. The release build links OpenSSL 3 and ships it as a fallback; a build against OpenSSL 4 works but ships no fallback. Run `git lfs pull` once: the bundled FFmpeg and the Android linker are stored in Git LFS.

```bash
make -C drm                           # DRM library + Android stub libraries
cd electron && npm ci
NODE_ENV=production npm run dist      # engine, VLC subset + AppImage → electron/dist/*.AppImage
cd .. && scripts/build-installer.sh   # .run installer → dist/adam.run
scripts/build-flatpak.sh              # Flatpak bundle → dist/adam.flatpak (after one of the above)
```

Release builds are made on Ubuntu 22.04 by the manual **Release build** workflow, which builds the `.run` and the AppImage, checks the glibc baseline, and attaches them to a *draft* GitHub release (nothing is published automatically). Building on a clean machine matters: a package built on a rolling-release system can depend on libraries other distributions do not have.

### Windows

**Prerequisites** (all on `PATH` unless noted):

- [MSYS2](https://www.msys2.org) UCRT64 with `pacman -S mingw-w64-ucrt-x86_64-{gcc,make,openssl}` (the DRM library needs **OpenSSL 3**: a toolchain that ships OpenSSL 4 will not find `libcrypto-3-x64.dll`), and `C:\msys64\ucrt64\bin` on `PATH`
- Go, Node.js (with npm) and git; run `git lfs pull` once so `third_party/ffmpeg-win` is present
- A 64-bit VLC 3.x install (default `C:\Program Files\VideoLAN\VLC`); the script fetches the libvlc headers itself
- Visual Studio 2022 Build Tools with the Windows 10/11 SDK, for the window-blur DLL (`electron\native\composition-backdrop.dll`, built automatically if missing) and, for the MSIX, `makeappx` and `signtool`
- For lossless: a `libhybris-win` build directory holding `libhybris-core.dll` and `hybris-linker\q.so`, and the Android stub libraries (`make -C drm android-stubs` on Linux, copied to `drm\stubs\out`, because the stubs are ELF files)

**Build the installer** from a PowerShell prompt in the repo root:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1 -HybrisDir D:\libhybris-win\build
```

The script builds `libdrm_client.dll` and the engine (CGO + the `adamplay_backend` tag), copies the MSYS2 runtime DLLs and an audio-only VLC subset, packs the hybris runtime next to them (`q.so` replaces `drm\hybris-linker\q.so` for the build and is restored afterwards), then runs electron-builder. The installer lands at `electron\dist\adam-setup-<version>.exe`. Apple's FairPlay libraries are not packed: the app downloads them on first launch.

| Option | Effect |
|---|---|
| `-HybrisDir <dir>` | Pack the Android runtime for lossless. Without it the installer has no lossless |
| `-EngineExe <file>` | Pack a prebuilt `engine.exe` instead of running `go build` (see below) |
| `-SkipInstaller` | Stop after staging everything in `electron\dist\resources-win` |
| `-VlcDir D:\vlc` | Use a VLC install in another location |
| `-VlcInclude <dir>` | Use an existing directory containing `vlc\vlc.h` instead of fetching one |
| `-Msys <dir>` | MSYS2 UCRT64 `bin` directory if not `C:\msys64\ucrt64\bin` |
| `-Pfx <file>` with `-PfxPasswordFile <file>` | Sign the binaries and the installer with your own certificate |

**If Windows Defender blocks the cgo build.** Defender can flag a generated file of the SQLite module in the Go module cache (a false positive), which stops `go build` on Windows. Cross-compile the engine on Linux with [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) (UCRT) instead, linking against copies of `libvlc.dll`, `libvlccore.dll` and `libdrm_client.dll` from the Windows machine and its libvlc headers:

```bash
cd engine && PATH=<llvm-mingw>/bin:$PATH GOOS=windows GOARCH=amd64 CGO_ENABLED=1 \
  CC=x86_64-w64-mingw32-clang CXX=x86_64-w64-mingw32-clang++ \
  CGO_CFLAGS="-I<winlibs>/inc" CGO_LDFLAGS="-L<winlibs>/lib" \
  go build -tags adamplay_backend -ldflags '-w -s' -trimpath -o engine-win.exe ./cmd
```

Copy `engine-win.exe` to the Windows machine and pass it with `-EngineExe`. Check that it imports `libdrm_client.dll` and `libvlc.dll` (`llvm-objdump -p engine-win.exe | grep 'DLL Name'`); without the `adamplay_backend` tag the engine silently has no lossless.

**MSIX package.** After `build-windows.ps1 -SkipInstaller`, `scripts\build-msix.ps1 -Pfx <your .pfx> -PfxPasswordFile <file>` builds `electron\dist\adam-<version>.msix`, signed with your own certificate (the package's publisher is read from it). A package signed with a certificate Windows does not trust installs only after that certificate is trusted on the machine.

**Engine without lossless (AAC and music videos only).** With cgo off the engine needs no C toolchain and no libvlc, and it cross-compiles from Linux. Use it only when you want that variant: lossless is unavailable no matter who is signed in.

```bash
cd engine && GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -ldflags '-w -s' -trimpath -o ../electron/dist/resources/engine.exe ./cmd
```

For development on Windows, run `npm install` then `npx electron .` in `electron\`; it uses `electron\dist\resources\engine.exe`.

### Cleaning

Builds leave intermediates behind (objects, the electron-builder staging directory and the unpacked app).

```bash
scripts/clean.sh --dry-run         # see what would go
scripts/clean.sh                   # intermediates: objects, probe/test binaries, staging
scripts/clean.sh --dist            # + packaged output (dist/, AppImage, electron/dist/linux-unpacked)
make -C drm release                # build the library, then drop what it was built from
scripts/build-installer.sh --clean # build the installer, then drop electron/dist/linux-unpacked
```

`scripts/clean.sh --all` also removes the built library and `electron/dist/resources` — the engine
`npx electron .` runs — so rebuild with `make -C drm` and `npm run build:go` afterwards. Your Apple session
(`drm/files`) is never touched.

## Project structure

<details>
<summary>Directory tree</summary>

```
Adam-desktop/
├── electron/                  Desktop shell
│   ├── main.mjs               Main process: window, IPC, MPRIS2, tray, themes, prefs,
│   │                          Discord / Last.fm / ListenBrainz, engine lifecycle
│   ├── preload.cjs            adamBridge: the IPC surface exposed to music.apple.com
│   ├── miniplayer.html        Mini player window (with miniplayer-preload.cjs)
│   ├── src/                   Renderer code injected into the Apple Music web player
│   │   ├── engine-playback.js   Playback, queue, settings panel, theming, MSE and MV pipelines
│   │   ├── engine/              ES modules bundled into engine-playback.js
│   │   │                        (handoff rules, catalog helpers, album palette, MP4 parser)
│   │   ├── engine-sse.js        Server-sent-events client for engine state
│   │   ├── smart-cache.js       Reports what you are looking at so the engine can pre-warm it
│   │   └── vision-glass.js      Glass UI and CSS overrides
│   ├── native/                Windows window-blur DLL source (Composition backdrop, built on Windows)
│   ├── *-bundle.js            Generated by scripts/build-renderer.sh (do not edit)
│   └── test/                  node --test suites for the renderer and main process
├── engine/                    Go HTTP engine (127.0.0.1:20025, TLS)
│   ├── cmd/                   Server, routes and handlers (playback, VLC, cache, export, library)
│   ├── core/
│   │   ├── apple/             Apple Music provider (catalog → HLS → sessions)
│   │   ├── playback/          Session lifecycle and stream coordination
│   │   ├── pipeline/          Source / stage types for the media pipeline
│   │   ├── fairplay/          CBCS ALAC decryption and licence pool
│   │   ├── drm/               DRM manager and the in-process native backend (cgo)
│   │   ├── hls/               Playlist parsing
│   │   ├── vlc/               In-process libvlc for lossless playback
│   │   ├── diskcache/         Disk cache with LRU eviction
│   │   ├── prefetch/          Background pre-warm scheduler
│   │   ├── export/            Track and music-video export
│   │   ├── library/           Encrypted local library cache
│   │   ├── autoeq/ ffmpeg/ cavern/   Headphone EQ and binaural (Atmos) rendering
│   │   └── archtest/          Import-boundary tests
│   └── utils/                 aacstream, alacstream, ampapi, lyrics, mvlabel, config
├── drm/                       DRM library (libdrm_client.so)
│   ├── drm_linux.c            Session lifecycle and account files
│   ├── drm_hybris.c           Loads Apple's Android FairPlay libraries through libhybris
│   ├── native/                Vendored wrapper: FairPlay login, lease, key contexts, decrypt
│   ├── stubs/                 Stand-ins for Android libraries Apple's code links but never calls
│   ├── fairplay-libs.lock     Pinned sources + SHA-256 of Apple's libraries (fetched, never shipped)
│   ├── hybris-linker/         The Android linker the FairPlay libraries load through (Git LFS)
│   └── files/                 Your Apple session (never packaged or committed)
├── telemetry-worker/          Cloudflare Worker that collects the opt-in usage statistics
├── flatpak/                   Flatpak manifest, desktop entry, metainfo and icon
├── third_party/               Prebuilt minimal FFmpeg (LGPL, Git LFS): ffmpeg/ for Linux, ffmpeg-win/ for Windows
├── scripts/                   Build and release tooling:
│                              build-engine.sh, build-installer.sh, build-renderer.sh, bundle-vlc.sh,
│                              build-vlc-ffmpeg.sh, build-ffmpeg.sh, build-flatpak.sh, repack-appimage.sh,
│                              build-windows.ps1, build-msix.ps1 (+ msix-appxmanifest.xml, make-msix-assets.py),
│                              build-ffmpeg-windows.sh, stamp-build.sh, clean.sh, install-cavern.sh,
│                              fetch-fairplay-libs.sh, check-glibc.sh, survey-deps.sh, check-secrets.sh,
│                              check-closing-keywords.sh, record-release-tag.sh, sync-labels.sh,
│                              telemetry-stats.sh, lint.sh, gen-menu-titles.py
├── .github/                   CI and release workflows, the issue tracker and triage automation
│                              (scripts/, TRACKING.md), issue forms, CONTRIBUTING.md, SECURITY.md
├── verification/              API schema, QA console, benchmark and test harnesses
├── releases/                  Release notes (one file per version)
├── NIGHTLY_CHANGELOG.md       Changes in development builds, newest first
├── CONTRIBUTORS.md
├── assets/                    Screenshots and tray icon
├── adam-custom.example.css     Template for the Custom CSS theme
├── CHANGELOG.md
└── go.work                    Go workspace (engine module)
```

</details>

How the pieces fit: the Electron app loads music.apple.com and injects the renderer bundles. The renderer asks the engine for a session per track. The engine fetches the stream and either serves AAC to a MediaSource in the page, or decrypts the lossless stream fragment by fragment through Apple's FairPlay code (loaded by the DRM library) and plays it through libvlc inside the engine.

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## Community

Questions, feature ideas and polls live on the [Adam Discord server](https://discord.gg/tY4v52KpVV). **Bugs go to a [GitHub issue](https://github.com/silentone12725/Adam-desktop/issues/new/choose)** (the form asks for your version, platform and install method, and an optional diagnostics block). Pull requests are made against the `nightly` branch; see [CONTRIBUTING.md](.github/CONTRIBUTING.md) and, for security problems, [SECURITY.md](.github/SECURITY.md). Issue states are kept by an automated tracker, described in [`.github/TRACKING.md`](.github/TRACKING.md).

Adam is free and developed in spare time. If it's useful to you, you can [buy me a coffee on Ko-fi](https://ko-fi.com/silentone0725).

## References

<details>
<summary>Libraries, projects and design work Adam builds on</summary>

**Design**
- [Juxtopposed](https://www.youtube.com/@juxtopposed)'s [Apple Music Redesign](https://www.figma.com/community/file/1622299389536274468/apple-music-redesign) Figma file, made for [this video](https://youtu.be/yT_aFozeDc8) and licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Adam's redesigned theme takes inspiration, ideas and assets from it, adapted for the app; this does not imply that Juxtopposed endorses Adam.

**Runtime**
- [Electron](https://electronjs.org) — desktop shell
- [libvlc](https://www.videolan.org/vlc/libvlc.html) — lossless audio playback, bundled as an audio-only subset
- [FFmpeg](https://ffmpeg.org) — a minimal LGPL build (9.0.2, [source](https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz)) is bundled for music-video remuxing and export, and supplies the codec libraries VLC loads
- [OpenSSL](https://www.openssl.org) and [libcurl](https://curl.se) — AES decryption and HTTP in the DRM client library
- [MusicKit JS](https://developer.apple.com/documentation/musickitjs) — Apple's web playback SDK, loaded from music.apple.com

**Go engine**
- [musickit-sdk-linux](https://github.com/silentone12725/musickit-sdk-linux) — the engine as a standalone SDK: a local HTTP API for Apple Music playback, FairPlay DRM, lossless audio, lyrics and downloads
- [mp4ff](https://github.com/Eyevinn/mp4ff) (via the itouakirai fork) and [go-mp4tag](https://github.com/zhaarey/go-mp4tag) — MP4 parsing and tagging
- [grafov/m3u8](https://github.com/grafov/m3u8) — HLS playlists
- [modernc.org/sqlite](https://pkg.go.dev/modernc.org/sqlite) — the encrypted library cache
- [AutoEQ](https://autoeq.app) — headphone correction data
- [Cavern](https://github.com/VoidXH/Cavern) — optional Dolby Atmos binaural rendering

**Electron app**
- [mpris-service](https://github.com/dbkr/mpris-service) — MPRIS2 over D-Bus
- [esbuild](https://esbuild.github.io) — renderer bundles
- [electron-builder](https://www.electron.build) — AppImage and package layout
- [Last.fm](https://www.last.fm/api) and [ListenBrainz](https://listenbrainz.readthedocs.io) — scrobbling APIs

</details>
