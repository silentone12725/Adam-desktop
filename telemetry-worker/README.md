# Telemetry

Adam can send one anonymous ping per day so we can count devices and see what hardware and configurations are in
use. It is **off until the user chooses**: a popup on first use asks, and Settings → Privacy changes the choice or turns it off
again. There are two levels, **Full** and **Minimal**, plus Off. The popup is an either-or choice between the two (Full is marked
recommended), with a small "No thanks" link below; nothing is pre-selected and nothing is sent until the user picks. The screens say
"Full"; the stored and wire value for it is still `standard`, so no data was migrated.

## What is sent

The exact object is built by `buildPing` in `electron/telemetry.mjs` and is shown to the user under Settings →
Privacy → "Show data". Every field is picked by name and validated by shape; nothing is copied through.

| Field | Minimal | Full (`standard`) |
|---|---|---|
| App version, release channel | yes | yes |
| How Adam was installed (AppImage, installer, ...) | no | yes |
| OS, release, architecture, Linux distribution id, desktop environment, display server | yes | yes |
| CPU model and core count, RAM (rounded up to 4/8/16/32/64/64+ GB), GPU vendor | yes | yes |
| Screen count, primary screen size and scale | yes | yes |
| Electron and Chromium versions | yes | yes |
| Whether lossless playback is available | yes | yes |
| `deviceId` (one-way, described below) | yes | yes |
| `userId` (one-way, per OS user) | no | yes |
| Download-speed range (`<5`, `5-25`, `25-100`, `100-500`, `500+` Mbps), measured with `/v1/probe` | no | yes |
| Interface language | no | yes |

Minimal is Full without anything about the person: no user id, no connection speed (and no `/v1/probe` request),
no language and no install type. The hardware and OS fields stay, so hardware statistics are the same at both levels.
Device counts include both levels; user counts and the speed buckets come from Full devices only.

Never sent: Apple account, library, playlists, listening history, file names or paths, environment variables, or the
raw machine id or user name. The server does not store the request IP, headers or user agent.

## Counting a device once

`deviceId = HMAC-SHA256(salt, "device:" + machineId)`, where `machineId` is `/etc/machine-id` (Linux) or the registry
`MachineGuid` (Windows): a random value the OS creates when it is installed. Reinstalling Adam, or updating it, keeps
the same id, so the device is not counted twice. `userId` also mixes in the OS user name, so two people sharing a
machine count as two users but one device. The server hashes both again with a secret pepper before storing them.

Limits: reinstalling the OS gives a new id; VM images cloned from one another share an id; a dual-boot machine counts
twice. If no machine id can be read, a random id stored in the config folder is used instead (`idSource: "random"`),
which wiping that folder resets.

## Consent and opt-out

- The decision (`declined`, or `granted` with `level` `standard` or `minimal`) is stored in the prefs file under `telemetry` (main-owned; the page cannot write it). An older stored decision without a level is Full.
- Going from Full to Minimal, or to Off, asks the server to delete that device and user (`POST /v1/forget`); a minimal ping then recreates the device row. Going up a level just sends a new ping.
- `CONSENT_VERSION` in `telemetry.mjs` must be bumped whenever a field is added; everyone is then asked again.
- Updating from a release that had no telemetry: the prefs file has no `telemetry` decision, so the popup is shown on the first launch after the
  update (about 6 s after the Apple Music page loads, whether or not the user is signed in), once. It reappears after a page reload only if no
  choice was made yet. Unrelated settings in the prefs file are untouched by the decision. Builds with no collector URL never ask.
- Opting out stops pings at once and asks the server to delete that device and user (`POST /v1/forget`).
- With no endpoint configured, no prompt is shown and nothing is sent. Dev (unpackaged) runs send nothing unless
  `ADAM_TELEMETRY_URL` is set.

## Setting up the collector

`telemetry-worker/` is a Cloudflare Worker with a D1 database. Rows older than 400 days are deleted by a daily cron.

```sh
cd telemetry-worker
npx wrangler d1 create adam-telemetry          # put the id in wrangler.toml
npx wrangler d1 execute adam-telemetry --remote --file=schema.sql
npx wrangler secret put PEPPER                 # long random string; never commit it
npx wrangler secret put STATS_KEY              # bearer key for GET /v1/stats
npx wrangler deploy
```

Viewing the numbers: `scripts/telemetry-stats.sh` prints active devices and users (1/7/30 days) and the breakdowns. It reads
`TELEMETRY_URL` and `STATS_KEY` from the environment or from `signing/telemetry-secrets.env` (gitignored). The Cloudflare
dashboard (Workers & Pages -> D1 -> adam-telemetry -> Console) also lets you run SQL against the `devices` table.

Then set `TELEMETRY_URL` in `electron/ipc-telemetry.mjs` to the Worker's `https://` URL. Read the numbers with
`curl -H "Authorization: Bearer $STATS_KEY" https://<worker>/v1/stats` (active devices and users over 1/7/30 days,
and counts by OS, version, engine mode, RAM, speed bucket, GPU vendor and consent level).

## Abuse limits

Pings are unauthenticated by design (there is no account), so anyone can post well-formed pings; the Worker only
validates shape and drops unknown fields. `wrangler.toml` binds a Cloudflare rate limiter as `RL` (20 requests per
60 seconds per address, enforced on every route). A device sends about one ping and one probe a day, so normal use never
reaches it; a ping refused while many people share one address is simply retried by the app later. The address is only
the limiter's key and is never stored. Cloudflare's limiter is approximate and counts per location, so it stops floods,
not a patient attacker. Counts can still be inflated by a determined attacker, so treat the numbers as estimates
rather than proof of unique people.
