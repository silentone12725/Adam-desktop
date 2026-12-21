# The shell, measured from the web player

Read over CDP (port 9222) from the running web app at 1806x1016, 2026-12-20. `src/view.rs` uses these numbers.

| Part | Value |
|---|---|
| Window | black page, text `rgba(255,255,255,.92)`, muted `.64`, font SF Pro 13/16 |
| Sidebar | 260 px wide, `#181818`, 1 px right border `#3b3b3b`; logo row 44 px; items inset 20 px |
| Nav item | 222x34, radius 8, padding 3; pitch 40 px; icon 24 px `#fb5c74` at x+5; label 14/20 at x+33; active background `#552325` |
| Section header | 36 px tall, 12 px / 600, muted (`Library`, `Playlists`) |
| Account chip | 38 px, avatar 24 px circle, name 13 px, three 28 px circle buttons (`#303030`) |
| Page | content starts 40 px from the sidebar; `h1` 34/40 bold at y 32 |
| Shelf title | 17/22 bold; shelf starts 9 px (hero) or 13 px (lockups) below it |
| Hero tile ("power swoosh") | 277x370, radius 10, gap 20; text on the bottom: title 13/600, subtitle 11 |
| Lockup | 228 wide; artwork 228 square, radius 7; title 12/15; subtitle 12/15 muted |

## Local ALAC playback

Use **Open file** in the player bar to play an unprotected ALAC file through the Rust decoder and direct output. To launch the player independently of the catalog, run `cargo run --manifest-path engine-rs/native/Cargo.toml -- --local [file.m4a]` from the repository root. Omit the file argument to use the picker.

On Fedora, the native build uses the development packages for Fontconfig, XCB and XKB Common (including `libxkbcommon-x11-devel`).

Linux uses a raw ALSA hardware device. Set `ADAM_ALSA_DEVICE=hw:CARD=<card>,DEV=<device>` to choose an endpoint listed by `aplay -l`. A busy device or an unsupported source format is reported in the player bar. Windows uses the default render endpoint in WASAPI exclusive mode. The player runs at unity gain, so set a comfortable listening level on the hardware before starting playback.
