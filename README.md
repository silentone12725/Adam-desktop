<div align="center">

# Adam

[![GitHub release](https://img.shields.io/github/v/release/silentone12725/Adam-desktop?include_prereleases&style=for-the-badge)](https://github.com/silentone12725/Adam-desktop/releases)
[![License](https://img.shields.io/badge/license-MIT-blue?style=for-the-badge)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-join%20the%20server-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/tY4v52KpVV)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-buy%20me%20a%20coffee-FF5E5B?style=for-the-badge&logo=kofi&logoColor=white)](https://ko-fi.com/silentone0725)

**Apple Music on Linux and Windows, with real lossless.**

[Download](https://github.com/silentone12725/Adam-desktop/releases/latest) · [Guide](GUIDE.md) · [Changelog](CHANGELOG.md) · [Discord](https://discord.gg/tY4v52KpVV)

<img src="assets/screenshots/Blur-preview.png" alt="Home page with the blur theme" width="49%"/>
<img src="assets/screenshots/Accented-preview.png" alt="Home page with the accent theme" width="49%"/>

</div>

> [!IMPORTANT]
> Adam is an unofficial client, not affiliated with or endorsed by Apple Inc. "Apple" and "Apple Music" are Apple's trademarks, used only to say what Adam works with. It is provided "as is", at your own risk, and needs an active Apple Music subscription.

## Why Adam

Apple Music in a browser stops at AAC, and Apple makes no app for Linux. Adam puts Apple's own web player in a desktop app and adds what it is missing: lossless and hi-res playback through Apple's own FairPlay libraries, downloads, themes, and proper media controls on your desktop.

## Features

**Sound**
- Lossless and hi-res ALAC up to 24-bit / 192 kHz, and AAC
- A badge in the player bar shows the codec, bit depth and sample rate that is really playing

**Music videos and downloads**
- Videos from 480p to 1080p, with subtitles, fullscreen and quick seeking
- Save songs, albums, playlists and videos, with cover art, your own filename templates and folder

**Look**
- Blurred wallpaper, the Apple Music palette or your own CSS
- Album pages take their colours from the artwork; presets can be saved and shared

<p align="center"><img src="assets/screenshots/Features.png.png" alt="Theme, audio quality and cache settings" width="320"/></p>

**Desktop**
- MPRIS2 on Linux, media overlay and taskbar buttons on Windows, and hardware media keys
- Tray, mini player, launch at login and Apple Music links
- Discord Rich Presence, Last.fm and ListenBrainz

<p align="center"><img src="assets/screenshots/MPRIS_integration.png" alt="Adam in the Linux media panel (MPRIS2)" width="600"/></p>

## Requirements

An active Apple Music subscription and an internet connection.

| | Linux | Windows |
|---|---|---|
| **System** | x86_64, glibc 2.38 or newer (Ubuntu 24.04, Fedora 39, Debian 13 and later) | 64-bit Windows 10 (1709 or later) or Windows 11 |
| **Disk** | about 310 MB, plus 68 MB for lossless | 144 MB installer, plus 68 MB for lossless |

## Download & Install

Get the file for your system from the [latest release](https://github.com/silentone12725/Adam-desktop/releases/latest) and compare it with `SHA256SUMS`.

| File | For |
|---|---|
| `adam.run` | Linux, recommended, no root needed |
| `Adam-<version>-x86_64.AppImage` | Linux, portable |
| `adam-setup-<version>.exe` | Windows installer |
| `adam-<version>.msix` | Windows package (sideload) |

**Linux**

```bash
chmod +x adam.run && ./adam.run
```

**Windows:** run the installer. If SmartScreen warns, choose **More info**, then **Run anyway**. For the MSIX, trust the certificate attached to the release first.

Lossless uses Apple's own FairPlay libraries, which Adam may not redistribute. They are downloaded on your computer (about 68 MB, checksum-verified) during install or on first launch.

**Uninstall:** `./adam.run --uninstall` on Linux (add `--keep-data` to keep your settings and sign-in), or Settings → Apps on Windows.

## Signing in

1. **Apple Music:** sign in on first launch, as on music.apple.com. This gives AAC playback, the catalogue and your library.

   <p align="center"><img src="assets/screenshots/electron_login.png" alt="Apple Music sign-in" width="600"/></p>

2. **Lossless:** open **Settings → Account → Sign In…** and enter your Apple Account and the verification code. Without this, playback uses AAC 256 kbps.

   <p align="center">
     <img src="assets/screenshots/engine_login.png" alt="Settings before the lossless sign-in" width="40%"/>
     <img src="assets/screenshots/Account_logged_in.png" alt="Lossless account signed in" width="40%"/>
   </p>

## Troubleshooting

| Problem | What to do |
|---|---|
| "Failed to fetch" or missing libraries (Linux) | Install the package Adam names |
| "Engine port 20025 is already in use" | Close the other copy of Adam |
| AppImage does not start | Run it with `--appimage-extract-and-run` |
| No lossless | Sign in for lossless and check **Engine Status** in Settings |

For logs, run Adam from a terminal with `ADAM_DEBUG=1`. More in the [guide](GUIDE.md#troubleshooting).

## Privacy

Usage statistics are optional and off until you answer. **Settings → Privacy** shows exactly what would be sent, and **Settings → Your data → Delete all Adam data** removes everything. See [PRIVACY.md](PRIVACY.md).

## Build from source

Needs Git LFS, Node.js, Go and VLC.

```bash
git lfs install
git clone https://github.com/silentone12725/Adam-desktop
cd Adam-desktop/electron && bash build.sh
```

Release builds and Windows are covered in the [guide](GUIDE.md#build).

## More

- [Guide](GUIDE.md): all install options, links, device identity, troubleshooting
- [Changelog](CHANGELOG.md) · [Contributors](CONTRIBUTORS.md) · [Report a bug](https://github.com/silentone12725/Adam-desktop/issues/new/choose)
- A rewritten native app is in early testing: see the [pre-releases](https://github.com/silentone12725/Adam-desktop/releases)
- [MIT licence](LICENSE)
