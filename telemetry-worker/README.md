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
| Which app: `native` or `electron` (`app.client`; the Electron app does not send it and is recognised by its Electron version) | yes | yes |
| How Adam was installed (AppImage, installer, ...) | no | yes |
| OS, release, architecture, Linux distribution id (on Windows the version, e.g. "windows 11 26100"), desktop environment, window manager, display server (on Windows: Explorer, DWM, "windows") | yes | yes |
| CPU model and core count, RAM (rounded up to 4/8/16/32/64/64+ GB), GPU vendor (read by the engine from the OS; an integrated and a discrete GPU are reported separately as `igpu` and `dgpu`, and `vendor` is the one doing the work) | yes | yes |
| Screen count, primary screen size and scale | yes | yes |
| Adam settings as on/off, a named choice or a coarse level (playback, appearance and blur path, filters, download options, cache level, launch at login, signed in or not, whether Discord, Last.fm, ListenBrainz, hotkeys, resume and history are on). Never a path, name template, key or token | yes | yes |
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

`deviceId = HMAC-SHA256(salt, "device:m:" + machineId)`, where `machineId` is `/etc/machine-id` (Linux) or the registry
`MachineGuid` (Windows): a random value the OS creates when it is installed. Reinstalling Adam, or updating it, keeps
the same id, so the device is not counted twice. `userId` also mixes in the OS user name, so two people sharing a
machine count as two users but one device. The server hashes both again with a secret pepper before storing them.

Limits: reinstalling the OS gives a new id; VM images cloned from one another share an id; a dual-boot machine counts
twice. If no machine id can be read, a random id stored in the config folder is used instead (`idSource: "random"`),
which wiping that folder resets.

## Consent and opt-out

- The decision (`declined`, or `granted` with `level` `standard` or `minimal`) is stored in the prefs file under `telemetry` (only the telemetry IPC writes it; the generic pref writer refuses it). An older stored decision without a level is Full.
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

## Abuse protection and threat model

Pings carry no account, so anyone who can reach the Worker can post a well-formed ping. The controls below make that
costly, bounded and visible; none of them can prove that a device is a real person, so the numbers are estimates.

### The protocol the app speaks

1. `GET /v1/challenge` returns `{challenge, bits}`. The challenge is `<unix seconds>.<bits>.<nonce>.<HMAC>`; the HMAC (keyed
   with `PEPPER`) is the only state, so nothing is stored. It is valid for 10 minutes.
2. The app finds a `counter` so that `SHA-256(challenge + ":" + deviceId + ":" + counter)` starts with `bits` zero bits.
   `bits` is 18 by default (a quarter of a million hashes, a fraction of a second); the app does the search in slices of
   250 hashes and yields between them, gives up after 60 s, and refuses a collector that asks for more than 24 bits.
3. `POST /v1/ping` with `content-type: application/json`, the header `x-adam-telemetry: 1` and the ping plus
   `pow: {challenge, counter}`. The proof is checked before the database is touched and is never stored.
4. `POST /v1/forget` needs the same headers but no proof: the ids are 256-bit and unguessable, so it can only remove what
   the caller already owns.

### Threats and what answers them

| Threat | Mitigation |
|---|---|
| Fake devices with random ids inflate the count | Proof of work bound to the device id (each fake device costs its own search); a cap on new devices per UTC day (`MAX_NEW_DEVICES_PER_DAY`, default 10000) that still lets known devices update; the stats show new devices per day and the largest groups of identical configurations. **Accepted:** a determined attacker with a GPU can still make thousands of devices, so treat counts as estimates. |
| Replaying one valid ping to burn the D1 write budget | An identical payload for a known device inside 6 hours is acknowledged without a write, and so is a changed one within 10 minutes of the last write (except a drop to the minimal level); the proof is per device and expires after 10 minutes; the per-address limiter. |
| A web page posts to the Worker from visitors' browsers (spreads requests over many addresses) | Any request with `Origin` or `Sec-Fetch-Site` is refused with 403, `OPTIONS` gets 405, and no CORS headers are ever sent; POSTs must be JSON with the app header, which a cross-site "simple" request cannot set. |
| Database bloat | Strict field allowlist and value shapes; one row per device; at most 16 user rows per device; 4 KB body cap; retention job deletes rows older than 400 days (devices, users and daily counts). |
| Brute-forcing the stats key | 256-bit random key, constant-time comparison, and a separate `RL_AUTH` limiter of 5 attempts per 60 s per address on `/v1/stats`. |
| Denial of service and cost | Rate limiter `RL` (20 requests per 60 s per address, every route); proof of work and the browser filter run before any I/O; `PAUSED=1` stops all ping writes without touching D1; `POW_BITS` can be raised without an app update (the app solves whatever the challenge says, up to 24 bits). **Accepted:** a volumetric flood can still use up the free plan's 100,000 requests a day (see below). |
| Fake field values | Values are validated by shape and bucket; unknown keys are dropped; the server re-checks each field's type, enum or bucket and number range instead of trusting the client. |
| Clock and ordering abuse | Server time is used for everything; a challenge stamped more than 60 s in the future or older than 10 minutes is refused. |
| The operator cannot see an attack | `/v1/stats` (behind the key) reports new devices per day, devices last seen per day, the five largest groups of identical configurations and the live limits; `scripts/telemetry-stats.sh` prints them. |

Operator knobs live in `wrangler.toml` `[vars]`: `POW_BITS` (8-24), `MAX_NEW_DEVICES_PER_DAY` and `PAUSED`. Change one and
run `npx wrangler deploy`. To react to an attack: raise `POW_BITS` (20 or 22), lower the cap, or set `PAUSED = "1"`.

### What the research changed (Cloudflare documentation, checked while building this)

- **Rate Limiting binding** ("Workers > Runtime APIs > Rate Limiting"): limits are approximate, counted per Cloudflare
  location, and a request may exceed them while counts propagate; periods are 10 or 60 seconds. So it stops floods, not a
  patient attacker, and it cannot be the only control.
- **D1 free plan** ("D1 > Platform > Pricing / Limits"): 100,000 rows written and 5 million rows read per day, 500 MB per
  database. An index adds a written row, so a new device costs about 5 writes and an update about 4: roughly 20,000
  pings a day fit. When the daily limit is hit D1 returns errors until 00:00 UTC; the app just retries later. That is
  why replays are suppressed without a write and the default new-device cap is 10000, not more. Workers Paid removes
  these limits.
- **Workers free plan** ("Workers > Platform > Limits"): 100,000 requests a day and 10 ms of CPU per request. The proof check
  is one HMAC and one SHA-256, well inside that. Past 100,000 requests the Worker stops answering until the next day.
- **`workers.dev` hostnames** ("Workers > Configuration > Routing > workers.dev"): they are treated as a free website, are
  checked by Cloudflare's Browser Integrity Check (clients with a default library `User-Agent` can get error 1010 before
  the Worker runs, so the app sends `Adam/<version> telemetry`), and WAF custom rules, WAF rate-limiting rules and Bot
  Fight Mode apply to zones you own, not to `workers.dev` (Cloudflare community answers; the docs recommend a custom domain
  for production Workers). That is the main limit of the current setup.
- **Turnstile** ("Turnstile > Get started"; "Mobile implementation"): it runs a JavaScript challenge in a browser or a
  WebView and the token is checked by a server call. The app's main process is not a browser, so it cannot use it.
- **Proof of work** (hashcash; used by several anti-spam services): it makes bulk submission cost CPU and needs no account,
  but it is not a barrier to an attacker with a GPU. Used here as one layer, with the caps and the visibility above.
- **Others:** Homebrew's analytics counts unique users with a random id and relies on aggregate reports; VS Code's
  machine id is documented as not guaranteed unique; Firefox's legacy daily-count ping carried no persistent id. None of
  them claims to stop a determined fake-submission attack either; they validate the shape and aggregate.

### Dashboard settings worth adding

- **Watch it:** Cloudflare dashboard -> Workers & Pages -> `adam-telemetry` -> Metrics (requests, errors, CPU) and Logs;
  Storage & Databases -> D1 -> `adam-telemetry` -> Metrics (rows read and written against the daily limits).
- **Stronger edge protection (needs a domain on Cloudflare):** add a custom domain to the Worker (Workers & Pages ->
  `adam-telemetry` -> Settings -> Domains & Routes -> Add -> Custom domain), then on that domain's zone: Security -> WAF
  -> Rate limiting rules (the free plan allows only a small number of rules) and Security -> Bots -> Bot Fight Mode. After the app points at
  the custom domain, disable the `workers.dev` route by setting `workers_dev = false` in `wrangler.toml`. Menu names change
  between dashboard versions.
- **If the free limits are ever hit by real use:** Workers Paid (about $5 a month) lifts the request and D1 write limits.

## Viewing the data

`GET /v1/stats` (aggregates) and `GET /v1/devices` (the stored rows, newest first, `limit`/`offset`) both need `Authorization: Bearer <STATS_KEY>`. The Worker refuses browser requests on purpose, so the web UI runs on your own machine:

```sh
node scripts/telemetry-viewer.mjs        # http://127.0.0.1:8787
```

It reads `TELEMETRY_URL` and `STATS_KEY` from the environment or `signing/telemetry-secrets.env`, keeps the key in that process and serves overview, Linux stack and settings breakdowns plus a sortable, filterable device table.
