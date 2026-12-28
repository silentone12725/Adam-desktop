// Collector for Adam's opt-in telemetry. Stores one validated row per device. It never stores the request IP,
// headers or user agent, and re-hashes the client's ids with a server-side secret so the table cannot be
// matched against anything outside it.
const SCHEMA = 1;
const MAX_BODY = 4096;
const RETENTION_DAYS = 400;
const HEX64 = /^[0-9a-f]{64}$/;
// Mirrors the client's allowlist (electron/telemetry.mjs): a key the client never sends is dropped, so a forged
// request cannot store arbitrary fields.
const FIELDS = {
  app: ['version', 'channel', 'installKind', 'client'],
  os: ['platform', 'release', 'arch', 'distro', 'desktop', 'sessionType', 'wm'],
  cpu: ['model', 'cores'],
  memory: ['ramGB'],
  gpu: ['vendor', 'igpu', 'dgpu'],
  display: ['count', 'width', 'height', 'scale'],
  runtime: ['electron', 'chromium'],
  engine: ['mode'],
  network: ['downMbps'],
  config: ['lossless', 'artTheme', 'launchAtLogin', 'explicit', 'clean', 'adm', 'sing', 'convertFlac', 'dlFfmpeg', 'dlMotionArt', 'dlEmbedArt', 'dlLyrics', 'dlTimedLyrics', 'hideRadio', 'hideUpsell', 'hidePreviewBadge', 'reduceMotion', 'retryOnFail', 'preserveGapless', 'crossfadeStation', 'songinfoPlaylist', 'signedIn', 'discord', 'history', 'hotkeys', 'resume', 'soundCheck', 'lastfm', 'listenbrainz', 'quality', 'crossfade', 'theme', 'dlQuality', 'dlMvQuality', 'lyricsType', 'dlArtSize', 'blur', 'glassOpacity', 'zoom', 'crossfadeLength', 'cacheSize', 'cacheTtl', 'acrylic', 'blurPath'],
  locale: ['language'],
};
// 'minimal' is 'standard' without anything about the person: no user id, no connection speed, no language, no install type.
const MINIMAL_DROPPED_SECTIONS = ['network', 'locale'];
const MINIMAL_APP_KEYS = ['version', 'channel', 'client'];
const LEVELS = ['standard', 'minimal'];
const POW_TTL = 600;        // seconds a challenge stays valid
const POW_FUTURE = 60;      // clock skew tolerated for a challenge stamped in the future
const POW_RE = /^(\d{9,12})\.(\d{1,2})\.([0-9a-f]{32})\.([0-9a-f]{64})$/;
const REPLAY_WINDOW = 6 * 3600; // an identical ping for the same device inside this window is acknowledged without a write
// A changed payload for a device that was written this recently is acknowledged without a write: one proof of work is good
// for ten minutes, and replaying it with a new payload each time would otherwise write every time.
const MIN_REWRITE = 600;
const DEFAULT_POW_BITS = 18;
const DEFAULT_MAX_NEW_DEVICES = 10000; // free D1 allows 100k rows written a day; a new device costs about 5
// OS users recorded for one device. One solved proof of work covers a device for ten minutes, so without a cap a
// script could add a users row with every request by sending a different userId.
const MAX_USERS_PER_DEVICE = 16;
const BUCKETS = { ramGB: ['4', '8', '16', '32', '64', '64+'], downMbps: ['<5', '5-25', '25-100', '100-500', '500+'] };
const ENUMS = {
  channel: ['nightly', 'release', 'dev', 'unknown'],
  client: ['native', 'electron'],
  platform: ['linux', 'win32', 'darwin'],
  sessionType: ['x11', 'wayland', 'tty', 'windows', 'unspecified'],
  mode: ['lossless', 'aac', 'unavailable'],
  blur: ['off', 'low', 'mid', 'high'],
  blurPath: ['hyprland-wallpaper', 'acrylic-system', 'acrylic-accent', 'gnome-wallpaper', 'screenshot', 'kde-native', 'kde-wayland', 'none'],
  glassOpacity: ['low', 'mid', 'high'],
  zoom: ['smaller', 'default', 'larger'],
  ...Object.fromEntries(['lossless', 'artTheme', 'launchAtLogin', 'explicit', 'clean', 'adm', 'sing', 'convertFlac', 'dlFfmpeg', 'dlMotionArt', 'dlEmbedArt', 'dlLyrics', 'dlTimedLyrics', 'hideRadio', 'hideUpsell', 'hidePreviewBadge', 'reduceMotion', 'retryOnFail', 'preserveGapless', 'crossfadeStation', 'songinfoPlaylist', 'signedIn', 'discord', 'history', 'hotkeys', 'resume', 'soundCheck', 'lastfm', 'listenbrainz'].map((k) => [k, ['on', 'off']])),
  crossfadeLength: ['low', 'mid', 'high'], cacheSize: ['low', 'mid', 'high'], cacheTtl: ['low', 'mid', 'high'],
};
// Numbers only where the client sends numbers, inside the range the client allows; everywhere else a string is required.
const NUMERIC = { cores: [1, 1024], count: [0, 32], width: [1, 16384], height: [1, 16384], scale: [0.25, 8] };

// Constant-time string comparison: both sides are HMACed first so the length is not leaked either.
async function safeEqual(a, b) {
  const key = await crypto.subtle.importKey('raw', crypto.getRandomValues(new Uint8Array(32)), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const enc = new TextEncoder();
  const [x, y] = await Promise.all([crypto.subtle.sign('HMAC', key, enc.encode(a)), crypto.subtle.sign('HMAC', key, enc.encode(b))]);
  const bx = new Uint8Array(x), by = new Uint8Array(y);
  let diff = 0;
  for (let i = 0; i < bx.length; i++) diff |= bx[i] ^ by[i];
  return diff === 0;
}

const json = (body, status = 200, extra = {}) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', 'cache-control': 'no-store', ...extra } });

const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, '0')).join('');

// An unset or empty variable means "use the default" (Number('') is 0, which would silently reject every new device).
function intVar(value, fallback, min, max) {
  if (value === undefined || value === null || String(value).trim() === '') return fallback;
  const n = Number(value);
  return Number.isInteger(n) ? Math.min(max, Math.max(min, n)) : fallback;
}
// 24 is the most the app will solve (electron/telemetry.mjs refuses more), so a higher setting would fail every ping.
const powBits = (env) => intVar(env.POW_BITS, DEFAULT_POW_BITS, 8, 24);

function leadingZeroBits(bytes) {
  let bits = 0;
  for (const b of bytes) {
    if (b === 0) { bits += 8; continue; }
    bits += Math.clz32(b) - 24;
    break;
  }
  return bits;
}

async function sha256(text) {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)));
}

// Stateless challenge: "<unix seconds>.<bits>.<random nonce>.<HMAC over those>". Nothing is stored; the MAC proves we issued it.
async function issueChallenge(env) {
  const ts = Math.floor(Date.now() / 1000);
  const bits = powBits(env);
  const nonce = hex(crypto.getRandomValues(new Uint8Array(16)));
  const mac = await rehash(env.PEPPER, `p:${ts}.${bits}.${nonce}`);
  return { challenge: `${ts}.${bits}.${nonce}.${mac}`, bits };
}

// The work is bound to the device id, so a solution for one device is worth nothing for another.
async function verifyPow(env, pow, deviceId) {
  if (!pow || typeof pow.challenge !== 'string' || pow.challenge.length > 200) return false;
  const m = POW_RE.exec(pow.challenge);
  if (!m) return false;
  const [, ts, bits, nonce, mac] = m;
  const now = Math.floor(Date.now() / 1000);
  if (now - Number(ts) > POW_TTL || Number(ts) - now > POW_FUTURE) return false;
  if (!(await safeEqual(mac, await rehash(env.PEPPER, `p:${ts}.${bits}.${nonce}`)))) return false;
  if (Number(bits) < powBits(env)) return false; // the operator raised the difficulty since this was issued
  if (!Number.isSafeInteger(pow.counter) || pow.counter < 0) return false;
  return leadingZeroBits(await sha256(`${pow.challenge}:${deviceId}:${pow.counter}`)) >= Number(bits);
}

// A browser always attaches Origin or Sec-Fetch-Site to a cross-site request; the app's main-process fetch never does.
// Refusing them (and sending no CORS headers) stops a web page from using visitors' browsers to spread requests.
const fromBrowser = (request) => request.headers.has('origin') || request.headers.has('sec-fetch-site');

// A POST must be JSON and carry the app's header: a cross-site "simple" request can set neither.
function postGuard(request) {
  if (!(request.headers.get('content-type') ?? '').toLowerCase().startsWith('application/json')) return json({ error: 'unsupported media type' }, 415);
  if (request.headers.get('x-adam-telemetry') !== '1') return json({ error: 'bad request' }, 400);
  return null;
}

async function rehash(pepper, value) {
  const key = await crypto.subtle.importKey('raw', new TextEncoder().encode(pepper), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const sig = await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(value));
  return [...new Uint8Array(sig)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

// Re-validates the shape: only known keys, the right type for each, enums and buckets checked, ranges for numbers.
function validate(p) {
  if (!p || typeof p !== 'object' || p.schema !== SCHEMA) return null;
  const level = p.level === undefined ? 'standard' : p.level; // clients from before levels existed sent the full payload
  if (!LEVELS.includes(level)) return null;
  if (!HEX64.test(p.deviceId) || (level === 'standard' && !HEX64.test(p.userId))) return null;
  if (!['machine', 'random'].includes(p.idSource)) return null;
  const clean = { schema: SCHEMA, level, idSource: p.idSource };
  for (const [section, allowed] of Object.entries(FIELDS)) {
    if (level === 'minimal' && MINIMAL_DROPPED_SECTIONS.includes(section)) continue;
    const keys = level === 'minimal' && section === 'app' ? MINIMAL_APP_KEYS : allowed;
    const src = p[section];
    if (!src || typeof src !== 'object') continue;
    const out = {};
    for (const [k, v] of Object.entries(src)) {
      if (!keys.includes(k)) continue;
      if (NUMERIC[k]) {
        if (typeof v === 'number' && Number.isFinite(v) && v >= NUMERIC[k][0] && v <= NUMERIC[k][1]) out[k] = v;
        continue;
      }
      if (typeof v !== 'string' || v.length === 0 || v.length > 64) continue;
      if (BUCKETS[k]) { if (BUCKETS[k].includes(v)) out[k] = v; continue; }
      if (ENUMS[k]) { if (ENUMS[k].includes(v)) out[k] = v; continue; }
      if (/^[\x20-\x7E]+$/.test(v) && !/[<>]/.test(v)) out[k] = v;
    }
    clean[section] = out;
  }
  return clean;
}

async function readJson(request) {
  if (Number(request.headers.get('content-length')) > MAX_BODY) return null;
  // Read at most MAX_BODY bytes: a chunked body has no content-length, so the cap is enforced while reading.
  const reader = request.body?.getReader();
  if (!reader) return null;
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > MAX_BODY) { await reader.cancel(); return null; }
    chunks.push(value);
  }
  const bytes = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) { bytes.set(c, at); at += c.length; }
  try { return JSON.parse(new TextDecoder().decode(bytes)); } catch { return null; }
}

// The rate limiter's key: an IPv4 address whole, or the /64 of an IPv6 one (an IPv6 user holds all of it). "::" is
// expanded first: taking the first four written groups of 2001:db8::1 would keep part of the host.
function limiterKey(address) {
  if (!address.includes(':') || address.includes('.')) return address;
  const [head, tail] = address.split('::');
  const left = head ? head.split(':') : [];
  const right = tail ? tail.split(':') : [];
  const zeros = tail === undefined ? [] : Array(Math.max(0, 8 - left.length - right.length)).fill('0');
  return [...left, ...zeros, ...right].slice(0, 4).join(':');
}

async function handle(request, env) {
    const url = new URL(request.url);

    // No browser traffic at all: this is an app endpoint, so there are no CORS headers and no preflight answers.
    if (fromBrowser(request)) return json({ error: 'browser requests are not accepted' }, 403);
    if (request.method === 'OPTIONS') return json({ error: 'method not allowed' }, 405);

    // Abuse limit: a Cloudflare rate limiter bound as RL (wrangler.toml). The client address is only the limiter's key
    // for this request; it is not stored or logged. Cloudflare's limiter is approximate and counts per location.
    const ip = limiterKey(request.headers.get('cf-connecting-ip') ?? 'unknown');
    if (env.RL) {
      const { success } = await env.RL.limit({ key: ip });
      if (!success) return json({ error: 'rate limited' }, 429, { 'retry-after': '60' });
    }

    if (request.method === 'GET' && url.pathname === '/v1/probe') {
      return new Response(new Uint8Array(512 * 1024), { headers: { 'content-type': 'application/octet-stream', 'cache-control': 'no-store' } });
    }

    if (request.method === 'GET' && url.pathname === '/v1/challenge') {
      return json(await issueChallenge(env));
    }

    if (request.method === 'POST' && url.pathname === '/v1/ping') {
      // Kill switch: set PAUSED=1 (wrangler.toml [vars], then deploy) to stop all writes at once without touching D1.
      if (env.PAUSED === '1') return json({ error: 'paused' }, 503, { 'retry-after': '3600' });
      const refused = postGuard(request);
      if (refused) return refused;
      const raw = await readJson(request);
      const clean = validate(raw);
      if (!clean) return json({ error: 'bad ping' }, 400);
      if (!(await verifyPow(env, raw.pow, raw.deviceId))) return json({ error: 'proof of work required' }, 403);
      const deviceId = await rehash(env.PEPPER, `d:${raw.deviceId}`);
      const now = Math.floor(Date.now() / 1000);
      const payload = JSON.stringify(clean);
      let userId = clean.level === 'standard' ? await rehash(env.PEPPER, `u:${raw.userId}`) : null;
      const existing = await env.DB.prepare('SELECT last_seen, payload FROM devices WHERE device_id = ?1').bind(deviceId).first();
      const user = userId === null ? null : await env.DB.prepare('SELECT last_seen FROM users WHERE user_id = ?1').bind(userId).first();
      // Replaying one valid ping must not burn the daily D1 write budget: an identical payload for a device that
      // reported in the last few hours is acknowledged without a write. A different OS user on the same machine has
      // the same payload but needs its own row, so a standard ping is only skipped when that user's own row is as
      // recent (another user's pings keep the device recent).
      if (existing && now - existing.last_seen < REPLAY_WINDOW && existing.payload === payload
          && (userId === null || (user && now - user.last_seen < REPLAY_WINDOW))) {
        return json({ ok: true, unchanged: true });
      }
      // Turning the level down to minimal is never held back: it is what takes the wider data out.
      if (existing && now - existing.last_seen < MIN_REWRITE && existing.payload !== payload
          && !(clean.level === 'minimal' && JSON.parse(existing.payload).level !== 'minimal')) {
        return json({ ok: true, unchanged: true });
      }
      const statements = [];
      if (!existing) {
        const day = new Date(now * 1000).toISOString().slice(0, 10);
        const cap = intVar(env.MAX_NEW_DEVICES_PER_DAY, DEFAULT_MAX_NEW_DEVICES, 0, 1e9);
        // The slot is taken in one statement: reading the count first let concurrent pings all pass the cap.
        const slot = cap > 0 && await env.DB.prepare('INSERT INTO daily_counts (day, new_devices) VALUES (?1, 1) ON CONFLICT(day) DO UPDATE SET new_devices = new_devices + 1 WHERE new_devices < ?2 RETURNING new_devices').bind(day, cap).first();
        if (!slot) return json({ error: 'daily limit reached' }, 503, { 'retry-after': '3600' });
      }
      statements.push(
        env.DB.prepare('INSERT INTO devices (device_id, first_seen, last_seen, payload) VALUES (?1, ?2, ?2, ?3) ON CONFLICT(device_id) DO UPDATE SET last_seen = ?2, payload = ?3')
          .bind(deviceId, now, payload),
      );
      // A minimal ping carries no user id, so no users row is written for it.
      if (userId !== null) {
        // A user beyond the per-device cap is not recorded; the device still is. Counted in the same statement: a count read
        // beforehand let concurrent pings all pass the cap.
        statements.push(env.DB.prepare('INSERT INTO users (user_id, device_id, last_seen) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM users WHERE user_id = ?1) OR (SELECT COUNT(*) FROM users WHERE device_id = ?2) < ?4 ON CONFLICT(user_id) DO UPDATE SET last_seen = ?3')
          .bind(userId, deviceId, now, MAX_USERS_PER_DEVICE));
      }
      await env.DB.batch(statements);
      return json({ ok: true });
    }

    // No proof of work here: the ids are 256-bit and unguessable, so a forget request can only remove what the caller
    // already owns, and the rate limiter covers the cost of the two deletes.
    if (request.method === 'POST' && url.pathname === '/v1/forget') {
      const refused = postGuard(request);
      if (refused) return refused;
      const raw = await readJson(request);
      if (!raw || !HEX64.test(raw.deviceId) || !HEX64.test(raw.userId)) return json({ error: 'bad request' }, 400);
      const deviceId = await rehash(env.PEPPER, `d:${raw.deviceId}`);
      const userId = await rehash(env.PEPPER, `u:${raw.userId}`);
      await env.DB.batch([
        env.DB.prepare('DELETE FROM users WHERE user_id = ?1').bind(userId),
        env.DB.prepare('DELETE FROM devices WHERE device_id = ?1 AND NOT EXISTS (SELECT 1 FROM users WHERE device_id = ?1)').bind(deviceId),
      ]);
      return json({ ok: true });
    }

    // Aggregates only, behind a key: active devices and users over 1/7/30 days, and counts by OS, version and engine mode.
    // Every attempt counts against a tight per-address limit, whether or not the key is right.
    const operatorGuard = async () => {
      if (env.RL_AUTH) {
        const { success } = await env.RL_AUTH.limit({ key: ip });
        if (!success) return json({ error: 'rate limited' }, 429, { 'retry-after': '60' });
      }
      if (!env.STATS_KEY || !(await safeEqual(request.headers.get('authorization') ?? '', `Bearer ${env.STATS_KEY}`))) return json({ error: 'unauthorized' }, 401);
      return null;
    };

    // The stored rows themselves, newest first, behind the same key: the device id is already a keyed hash, the payload is
    // the validated ping. Paged so one request stays small.
    if (request.method === 'GET' && url.pathname === '/v1/devices') {
      const denied = await operatorGuard();
      if (denied) return denied;
      const limit = intVar(url.searchParams.get('limit'), 200, 1, 500);
      const offset = intVar(url.searchParams.get('offset'), 0, 0, 1e7);
      const total = (await env.DB.prepare('SELECT COUNT(*) AS n FROM devices').first()).n;
      const rows = (await env.DB.prepare('SELECT device_id, first_seen, last_seen, payload FROM devices ORDER BY last_seen DESC LIMIT ?1 OFFSET ?2').bind(limit, offset).all()).results
        .map((r) => { let payload = null; try { payload = JSON.parse(r.payload); } catch { /* keep the row */ } return { id: r.device_id.slice(0, 12), firstSeen: r.first_seen, lastSeen: r.last_seen, payload }; });
      return json({ total, limit, offset, rows });
    }

    if (request.method === 'GET' && url.pathname === '/v1/stats') {
      const denied = await operatorGuard();
      if (denied) return denied;
      const now = Math.floor(Date.now() / 1000);
      const active = async (table, days) =>
        (await env.DB.prepare(`SELECT COUNT(*) AS n FROM ${table} WHERE last_seen >= ?1`).bind(now - days * 86400).first()).n;
      // The whole desktop stack as one key, because on Linux the parts combine in many ways.
      const combo = async (paths, limit = 40) =>
        (await env.DB.prepare(`SELECT ${paths.map((_, i) => `COALESCE(json_extract(payload, ?${i + 2}), '?')`).join(" || ' | ' || ")} AS k, COUNT(*) AS n FROM devices WHERE last_seen >= ?1 AND json_extract(payload, '$.os.platform') = 'linux' GROUP BY k ORDER BY n DESC LIMIT ${limit}`)
          .bind(now - 30 * 86400, ...paths).all()).results;
      const by = async (path) =>
        (await env.DB.prepare(`SELECT json_extract(payload, ?1) AS k, COUNT(*) AS n FROM devices WHERE last_seen >= ?2 GROUP BY k ORDER BY n DESC LIMIT 25`)
          .bind(path, now - 30 * 86400).all()).results;
      // The native app names itself. The Electron app never did, but it alone reports an Electron version.
      const byClient = (await env.DB.prepare("SELECT COALESCE(json_extract(payload, '$.app.client'), CASE WHEN json_extract(payload, '$.runtime.electron') IS NOT NULL THEN 'electron' ELSE 'unknown' END) AS k, COUNT(*) AS n FROM devices WHERE last_seen >= ?1 GROUP BY k ORDER BY n DESC").bind(now - 30 * 86400).all()).results;
      const dayOf = (t) => new Date(t * 1000).toISOString().slice(0, 10);
      // Many devices with an identical configuration are normal (the same laptop model), but a sudden large group is
      // what inflation by a script looks like, so the biggest groups are shown (hashed; a short sample for context).
      const groups = await Promise.all(((await env.DB.prepare('SELECT payload, COUNT(*) AS n FROM devices WHERE last_seen >= ?1 GROUP BY payload ORDER BY n DESC LIMIT 5')
        .bind(now - 30 * 86400).all()).results ?? []).map(async (r) => {
        let p = {};
        try { p = JSON.parse(r.payload); } catch { /* keep the group, drop the sample */ }
        return { id: hex(await sha256(r.payload)).slice(0, 12), count: r.n, sample: { platform: p.os?.platform, version: p.app?.version, cpu: p.cpu?.model, level: p.level } };
      }));
      const today = (await env.DB.prepare('SELECT new_devices FROM daily_counts WHERE day = ?1').bind(dayOf(now)).first())?.new_devices ?? 0;
      return json({
        devices: { d1: await active('devices', 1), d7: await active('devices', 7), d30: await active('devices', 30) },
        users: { d1: await active('users', 1), d7: await active('users', 7), d30: await active('users', 30) },
        byClient, byOs: await by('$.os.platform'), byVersion: await by('$.app.version'), byEngine: await by('$.engine.mode'),
        byRam: await by('$.memory.ramGB'), byNetwork: await by('$.network.downMbps'), byGpu: await by('$.gpu.vendor'), byIgpu: await by('$.gpu.igpu'), byDgpu: await by('$.gpu.dgpu'),
        byDistro: await by('$.os.distro'), byDesktop: await by('$.os.desktop'), bySession: await by('$.os.sessionType'), byWm: await by('$.os.wm'),
        byLinuxStack: await combo(['$.os.distro', '$.os.desktop', '$.os.wm', '$.os.sessionType', '$.gpu.vendor', '$.config.blurPath']),
        byConfig: (await env.DB.prepare("SELECT j.key || '=' || j.value AS k, COUNT(*) AS n FROM devices, json_each(json_extract(payload, '$.config')) AS j WHERE last_seen >= ?1 GROUP BY k ORDER BY j.key, n DESC LIMIT 400").bind(now - 30 * 86400).all()).results,
        byLossless: await by('$.config.lossless'), byQuality: await by('$.config.quality'), byCrossfade: await by('$.config.crossfade'),
        byTheme: await by('$.config.theme'), byBlur: await by('$.config.blur'), byGlassOpacity: await by('$.config.glassOpacity'),
        byZoom: await by('$.config.zoom'), byLaunchAtLogin: await by('$.config.launchAtLogin'), byAcrylic: await by('$.config.acrylic'), byBlurPath: await by('$.config.blurPath'),
        // Rows written before levels existed carry no level and were full payloads. Network speed and users are
        // known for standard devices only, so those figures undercount by the minimal share.
        byLevel: (await env.DB.prepare("SELECT COALESCE(json_extract(payload, '$.level'), 'standard') AS k, COUNT(*) AS n FROM devices WHERE last_seen >= ?1 GROUP BY k").bind(now - 30 * 86400).all()).results,
        newDevicesByDay: (await env.DB.prepare('SELECT day, new_devices AS n FROM daily_counts WHERE day >= ?1 ORDER BY day').bind(dayOf(now - 14 * 86400)).all()).results,
        lastSeenByDay: (await env.DB.prepare("SELECT date(last_seen, 'unixepoch') AS day, COUNT(*) AS n FROM devices WHERE last_seen >= ?1 GROUP BY day ORDER BY day").bind(now - 14 * 86400).all()).results,
        topPayloadGroups: groups,
        limits: { powBits: powBits(env), maxNewDevicesPerDay: intVar(env.MAX_NEW_DEVICES_PER_DAY, DEFAULT_MAX_NEW_DEVICES, 0, 1e9), newDevicesToday: today, paused: env.PAUSED === '1' },
      });
    }

    return json({ error: 'not found' }, 404);
}

export default {
  async fetch(request, env) {
    try {
      return await handle(request, env);
    } catch (e) {
      // A missing secret or a database error: answer in JSON, and say nothing about the cause.
      console.error('[telemetry] unhandled', e?.message);
      return json({ error: 'unavailable' }, 503, { 'retry-after': '300' });
    }
  },

  async scheduled(_event, env) {
    const cutoff = Math.floor(Date.now() / 1000) - RETENTION_DAYS * 86400;
    await env.DB.batch([
      env.DB.prepare('DELETE FROM users WHERE last_seen < ?1').bind(cutoff),
      env.DB.prepare('DELETE FROM devices WHERE last_seen < ?1').bind(cutoff),
      env.DB.prepare('DELETE FROM daily_counts WHERE day < ?1').bind(new Date(cutoff * 1000).toISOString().slice(0, 10)),
    ]);
  },
};
