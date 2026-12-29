<div align="center">

# Adam

[![GitHub release](https://img.shields.io/github/v/release/silentone12725/Adam-desktop?include_prereleases&style=for-the-badge)](https://github.com/silentone12725/Adam-desktop/releases)
[![License](https://img.shields.io/badge/license-MIT-blue?style=for-the-badge)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-join%20the%20server-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/tY4v52KpVV)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-buy%20me%20a%20coffee-FF5E5B?style=for-the-badge&logo=kofi&logoColor=white)](https://ko-fi.com/silentone0725)

An Apple Music desktop client for Linux and Windows.
</div>

> [!IMPORTANT]
> Adam is an unofficial client, not affiliated with or endorsed by Apple Inc. "Apple" and "Apple Music" are Apple's trademarks, used only to say what Adam works with. It is provided "as is", at your own risk, and needs an active Apple Music subscription.

This is the `nightly` branch, where the next release is prepared. It holds the native app (`engine-rs/`), a single Rust program. The stable 1.x Electron app is on [`main`](https://github.com/silentone12725/Adam-desktop/tree/main).

## Features

- Lossless and hi-res playback, with direct output to your sound device
- Dolby Atmos on headphones and AutoEQ headphone correction
- Music videos, live radio and word-by-word lyrics
- Your own music and video files, with subtitles
- Downloads, themes, media keys, tray, mini player, Discord, Last.fm and ListenBrainz

## Download & Install

Get the file for your system from the newest [pre-release](https://github.com/silentone12725/Adam-desktop/releases) and compare it with `SHA256SUMS`.

| File | For |
|---|---|
| `adam.run` | Linux (recommended, no root): `chmod +x adam.run && ./adam.run` |
| `Adam-<version>-x86_64.AppImage` | Linux, portable |
| `adam.flatpak` | Linux, Flatpak: `flatpak install --user adam.flatpak` |
| `adam-setup-<version>.exe` | Windows 10/11. If SmartScreen warns: **More info**, then **Run anyway** |
| `adam-<version>.msix` | Windows package; trust the release's certificate first |

Linux needs glibc 2.35 or newer. Sign in inside the app; Apple's FairPlay libraries for lossless are downloaded on first start. To remove a `.run` install: `./adam.run --uninstall` (add `--keep-data` to keep your settings and sign-in).

## Build

Run from a checkout with `git lfs pull` done. You need a Rust toolchain, podman and a static FFmpeg with ffprobe (see `scripts/ffmpeg-builds.lock`).

```bash
cargo run --release --manifest-path engine-rs/native/Cargo.toml   # run it
scripts/build-native-linux.sh /path/to/ffmpeg                     # Linux package folder
scripts/package-native-linux.sh run appimage flatpak              # installers in dist/native
```

For Windows see `scripts/package-native-windows.sh`. The [guide](GUIDE.md) covers the 1.x Electron app, whose code is also in this branch.

## More

- [Privacy and usage statistics](PRIVACY.md)
- [Changelog](CHANGELOG.md) · [Nightly changelog](NIGHTLY_CHANGELOG.md)
- [Contributors](CONTRIBUTORS.md) · [Report a bug](https://github.com/silentone12725/Adam-desktop/issues/new/choose)
- [MIT licence](LICENSE)
