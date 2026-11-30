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
  app: ['version', 'channel', 'installKind'],
  os: ['platform', 'release', 'arch', 'distro', 'desktop', 'sessionType'],
  cpu: ['model', 'cores'],
  memory: ['ramGB'],
  gpu: ['vendor'],
  display: ['count', 'width', 'height', 'scale'],
  runtime: ['electron', 'chromium'],
  engine: ['mode'],
  network: ['downMbps'],
  locale: ['language'],
};
// 'minimal' is 'standard' without anything about the person: no user id, no connection speed, no language, no install type.
const MINIMAL_DROPPED_SECTIONS = ['network', 'locale'];
const MINIMAL_APP_KEYS = ['version', 'channel'];
const LEVELS = ['standard', 'minimal'];
const BUCKETS = { ramGB: ['4', '8', '16', '32', '64', '64+'], downMbps: ['<5', '5-25', '25-100', '100-500', '500+'] };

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

async function rehash(pepper, value) {
  const key = await crypto.subtle.importKey('raw', new TextEncoder().encode(pepper), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const sig = await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(value));
  return [...new Uint8Array(sig)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

// Re-validates the shape; the client already allowlists, but the server trusts nothing.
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
      if (BUCKETS[k] && !BUCKETS[k].includes(v)) continue;
      if (typeof v === 'number' && Number.isFinite(v)) out[k] = v;
      else if (typeof v === 'string' && v.length <= 64 && /^[\x20-\x7E]+$/.test(v)) out[k] = v;
    }
    clean[section] = out;
  }
  return clean;
}

async function readJson(request) {
  if (Number(request.headers.get('content-length')) > MAX_BODY) return null;
  const text = await request.text();
  if (text.length > MAX_BODY) return null;
  try { return JSON.parse(text); } catch { return null; }
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);

    // Optional abuse limit: bind a Cloudflare rate limiter as RL (see README). The client address is only the limiter's
    // key for this request; it is not stored or logged.
    if (env.RL) {
      const { success } = await env.RL.limit({ key: request.headers.get('cf-connecting-ip') ?? 'unknown' });
      if (!success) return json({ error: 'rate limited' }, 429, { 'retry-after': '60' });
    }

    if (request.method === 'GET' && url.pathname === '/v1/probe') {
      return new Response(new Uint8Array(512 * 1024), { headers: { 'content-type': 'application/octet-stream', 'cache-control': 'no-store' } });
    }

    if (request.method === 'POST' && url.pathname === '/v1/ping') {
      const raw = await readJson(request);
      const clean = validate(raw);
      if (!clean) return json({ error: 'bad ping' }, 400);
      const deviceId = await rehash(env.PEPPER, `d:${raw.deviceId}`);
      const now = Math.floor(Date.now() / 1000);
      const statements = [
        env.DB.prepare('INSERT INTO devices (device_id, first_seen, last_seen, payload) VALUES (?1, ?2, ?2, ?3) ON CONFLICT(device_id) DO UPDATE SET last_seen = ?2, payload = ?3')
          .bind(deviceId, now, JSON.stringify(clean)),
      ];
      // A minimal ping carries no user id, so no users row is written for it.
      if (clean.level === 'standard') {
        const userId = await rehash(env.PEPPER, `u:${raw.userId}`);
        statements.push(env.DB.prepare('INSERT INTO users (user_id, device_id, last_seen) VALUES (?1, ?2, ?3) ON CONFLICT(user_id) DO UPDATE SET last_seen = ?3')
          .bind(userId, deviceId, now));
      }
      await env.DB.batch(statements);
      return json({ ok: true });
    }

    if (request.method === 'POST' && url.pathname === '/v1/forget') {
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
    if (request.method === 'GET' && url.pathname === '/v1/stats') {
      if (!env.STATS_KEY || !(await safeEqual(request.headers.get('authorization') ?? '', `Bearer ${env.STATS_KEY}`))) return json({ error: 'unauthorized' }, 401);
      const now = Math.floor(Date.now() / 1000);
      const active = async (table, days) =>
        (await env.DB.prepare(`SELECT COUNT(*) AS n FROM ${table} WHERE last_seen >= ?1`).bind(now - days * 86400).first()).n;
      const by = async (path) =>
        (await env.DB.prepare(`SELECT json_extract(payload, ?1) AS k, COUNT(*) AS n FROM devices WHERE last_seen >= ?2 GROUP BY k ORDER BY n DESC LIMIT 25`)
          .bind(path, now - 30 * 86400).all()).results;
      return json({
        devices: { d1: await active('devices', 1), d7: await active('devices', 7), d30: await active('devices', 30) },
        users: { d1: await active('users', 1), d7: await active('users', 7), d30: await active('users', 30) },
        byOs: await by('$.os.platform'), byVersion: await by('$.app.version'), byEngine: await by('$.engine.mode'),
        byRam: await by('$.memory.ramGB'), byNetwork: await by('$.network.downMbps'), byGpu: await by('$.gpu.vendor'),
        // Rows written before levels existed carry no level and were full payloads. Network speed and users are
        // known for standard devices only, so those figures undercount by the minimal share.
        byLevel: (await env.DB.prepare("SELECT COALESCE(json_extract(payload, '$.level'), 'standard') AS k, COUNT(*) AS n FROM devices WHERE last_seen >= ?1 GROUP BY k").bind(now - 30 * 86400).all()).results,
      });
    }

    return json({ error: 'not found' }, 404);
  },

  async scheduled(_event, env) {
    const cutoff = Math.floor(Date.now() / 1000) - RETENTION_DAYS * 86400;
    await env.DB.batch([
      env.DB.prepare('DELETE FROM users WHERE last_seen < ?1').bind(cutoff),
      env.DB.prepare('DELETE FROM devices WHERE last_seen < ?1').bind(cutoff),
    ]);
  },
};
