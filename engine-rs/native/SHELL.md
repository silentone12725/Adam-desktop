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
| Player bar | pill 668x56, centred in the page, 20 px above the bottom; transport 24 px icons, gap 8; lyrics/queue/volume on the right |

Not built: shelf scroll arrows, the Radio item, the player's live state, a forward button, detail pages.
