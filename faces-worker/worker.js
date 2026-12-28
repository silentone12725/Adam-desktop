// Shared face coordinates of artists' header pictures, so that each picture is looked at by the face detector on a
// machine and not on every one: the first to look sends what it found, and everyone after is given that.
// The operator's override of a picture is served ahead of it, and no request can change one.
// No address, header or user id is stored.
// Room for MAX_FACES boxes of the app's long decimals and a 1024-character address.
const MAX_BODY = 8192;
const MAX_FACES = 64;
// Anyone can make up picture addresses, so the table has an end: at most this many pictures (about 300 MB at the very
// worst, inside D1's free 500 MB). Once full, lookups and overrides go on and new pictures are not stored.
const MAX_ENTRIES = 50000;
const KEY_RE = /^\/v1\/faces\/([0-9a-f]{64})$/;

const json = (body, status = 200, extra = {}) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', 'cache-control': 'no-store', ...extra } });

const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, '0')).join('');
const sha256 = async (text) => hex(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)));

// Only pictures from Apple's own picture servers.
export function applePicture(url) {
  if (typeof url !== 'string' || url.length > 1024) return false;
  try {
    const u = new URL(url);
    return u.protocol === 'https:' && u.hostname.endsWith('.mzstatic.com') && u.pathname.startsWith('/image/thumb/') && !u.username && !u.port;
  } catch {
    return false;
  }
}

// The stored form of a submission, or null when anything is out of range. A face may reach a little past the picture.
export function clean(p) {
  const { width, height, faces } = p ?? {};
  const side = (v) => Number.isInteger(v) && v >= 16 && v <= 8192;
  if (!side(width) || !side(height) || !Array.isArray(faces) || faces.length > MAX_FACES) return null;
  const inRange = (v, lo, hi) => typeof v === 'number' && Number.isFinite(v) && v >= lo && v <= hi;
  const ok = faces.every((f) => Array.isArray(f) && f.length === 4
    && inRange(f[0], -width / 2, width) && inRange(f[1], -height / 2, height)
    && inRange(f[2], 1, width * 1.5) && inRange(f[3], 1, height * 1.5));
  return ok ? { width, height, faces } : null;
}

async function readJson(request) {
  if (Number(request.headers.get('content-length')) > MAX_BODY) return null;
  const reader = request.body?.getReader();
  if (!reader) return null;
  const decoder = new TextDecoder();
  let text = '', size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > MAX_BODY) { await reader.cancel(); return null; }
    text += decoder.decode(value, { stream: true });
  }
  try { return JSON.parse(text + decoder.decode()); } catch { return null; }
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
  // An app endpoint: no browser traffic, and only requests that carry the app's header.
  if (request.headers.has('origin') || request.headers.has('sec-fetch-site')) return json({ error: 'browser requests are not accepted' }, 403);
  if (request.headers.get('x-adam-telemetry') !== '1') return json({ error: 'bad request' }, 400);

  const ip = limiterKey(request.headers.get('cf-connecting-ip') ?? 'unknown');
  if (env.RL) {
    const { success } = await env.RL.limit({ key: ip });
    if (!success) return json({ error: 'rate limited' }, 429, { 'retry-after': '60' });
  }

  const wanted = KEY_RE.exec(url.pathname);
  if (request.method === 'GET' && wanted) {
    const row = await env.DB.prepare('SELECT payload FROM overrides WHERE key = ?1').bind(wanted[1]).first()
      ?? await env.DB.prepare('SELECT payload FROM entries WHERE key = ?1').bind(wanted[1]).first();
    return row ? new Response(row.payload, { headers: { 'content-type': 'application/json' } }) : json({ error: 'not found' }, 404);
  }

  if (request.method === 'POST' && url.pathname === '/v1/faces') {
    if (env.PAUSED === '1') return json({ error: 'paused' }, 503, { 'retry-after': '3600' });
    const raw = await readJson(request);
    const mine = applePicture(raw?.url) ? clean(raw) : null;
    if (!mine) return json({ error: 'bad submission' }, 400);
    const key = await sha256(raw.url);
    // The first submission stands; a wrong one is corrected by an override.
    // Rows are only ever added here, so the highest rowid is the count, read without scanning the table.
    await env.DB.prepare('INSERT OR IGNORE INTO entries (key, payload) SELECT ?1, ?2 WHERE (SELECT COALESCE(MAX(rowid), 0) FROM entries) < ?3')
      .bind(key, JSON.stringify(mine), Number(env.MAX_ENTRIES) || MAX_ENTRIES).run();
    return json({ ok: true });
  }

  return json({ error: 'not found' }, 404);
}

export default {
  async fetch(request, env) {
    try {
      return await handle(request, env);
    } catch (e) {
      console.error('[faces] unhandled', e?.message);
      return json({ error: 'unavailable' }, 503, { 'retry-after': '300' });
    }
  },
};
