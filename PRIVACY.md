# Privacy

Written for the 1.x Electron app. The native app has the same Off, Minimal and Full choices and uses the same collector; the Electron and Chromium versions row does not apply to it.

### Privacy & your data

- **Usage statistics are optional and off until you answer.** After an update Adam asks once whether to share a daily ping so the project can count devices and see what hardware to optimise for. Settings → Privacy changes the choice at any time and shows the exact data that would be sent. [Exactly what is collected](#usage-statistics-exactly-what-is-collected) is listed below.
- **Delete all Adam data** (Settings → Your data) confirms in a system dialog, then signs out, stops the engine, quits and removes your settings, Apple sign-in, DRM session, caches, logs and the updater cache. Music you exported is not touched; launch at login and link associations are not removed. See [Uninstalling](GUIDE.md#uninstalling-and-what-is-deleted) for the uninstaller options.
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
