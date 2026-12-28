// Shared face coordinates of artists' header pictures, so that each picture is looked at by the face detector on a
// machine and not on every one: the first to look sends what it found, and everyone after is given that.
// The operator's override of a picture is served ahead of it, and no request can change one.
// A picture is given out only once two different networks sent agreeing coordinates, so one sender cannot decide it alone.
// No address, header or user id is stored: while a picture waits for its second sender, only a keyed hash of the first
// one's network is kept (PEPPER secret), and it goes when the picture is confirmed.
// Room for MAX_FACES boxes of the app's long decimals and a 1024-character address.
const MAX_BODY = 8192;
const MAX_FACES = 64;
// Anyone can make up picture addresses, so both tables have an end. A full waiting list drops its oldest row; a full list of
// confirmed pictures takes no more, so invented ones cannot push real ones out. Together at most about
// 360 MB at the very worst, inside D1's free 500 MB.
const MAX_ENTRIES = 50000;
const MAX_PENDING = 10000;
// How far two machines' boxes may differ and still agree, as a share of the picture's side.
const AGREE = 0.05;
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

// The same picture size and the same faces, give or take, in any order.
export function agree(a, b) {
  if (a.width !== b.width || a.height !== b.height || a.faces.length !== b.faces.length) return false;
  const slack = [a.width, a.height, a.width, a.height].map((side) => side * AGREE);
  const left = [...b.faces];
  return a.faces.every((f) => {
    const i = left.findIndex((g) => f.every((v, k) => Math.abs(v - g[k]) <= slack[k]));
    if (i < 0) return false;
    left.splice(i, 1);
    return true;
  });
}

// What counts as one network for agreeing: the provider (autonomous system) Cloudflare saw the request come from, so
// that one machine's IPv4 and IPv6 addresses, or two addresses at one provider, are not two senders. Without that
// (a local run) an IPv4 /24, an IPv6 /48.
function network(address, asn) {
  if (asn) return `as${asn}`;
  if (address.includes('.')) return address.split('.').slice(0, 3).join('.');
  return limiterKey(address).split(':').slice(0, 3).map((g) => g.toLowerCase().replace(/^0+(?=.)/, '')).join(':');
}

async function keyed(secret, text) {
  const enc = new TextEncoder();
  const key = await crypto.subtle.importKey('raw', enc.encode(secret), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return hex(await crypto.subtle.sign('HMAC', key, enc.encode(text)));
}

// Drops the oldest waiting rows so that one more fits. Rows are added at the top, so the rowid span bounds the count without a scan.
const trim = (env, table, max) => env.DB.prepare(
  `DELETE FROM ${table} WHERE rowid <= (SELECT COALESCE(MAX(rowid), 0) FROM ${table}) - ?1`).bind(max - 1).run();

async function submit(env, key, mine, net) {
  if (await env.DB.prepare('SELECT 1 AS n FROM entries WHERE key = ?1').bind(key).first()) return;
  const { results } = await env.DB.prepare('SELECT payload FROM pending WHERE key = ?1 AND net <> ?2 ORDER BY rowid DESC LIMIT 16')
    .bind(key, net).all();
  const seconded = results.find((r) => agree(mine, JSON.parse(r.payload)));
  if (seconded) {
    const { n } = await env.DB.prepare('SELECT COUNT(*) AS n FROM entries').bind().first();
    if (n < (Number(env.MAX_ENTRIES) || MAX_ENTRIES)) {
      await env.DB.prepare('INSERT OR IGNORE INTO entries (key, payload) VALUES (?1, ?2)').bind(key, seconded.payload).run();
    }
    await env.DB.prepare('DELETE FROM pending WHERE key = ?1').bind(key).run();
    return;
  }
  await trim(env, 'pending', Number(env.MAX_PENDING) || MAX_PENDING);
  // An update keeps the row where it is: replacing it would move it to the top, and a sender alternating two pictures
  // would walk the rowid span forward until everyone else's rows were dropped.
  await env.DB.prepare('INSERT INTO pending (key, net, payload) VALUES (?1, ?2, ?3) ON CONFLICT (key, net) DO UPDATE SET payload = excluded.payload')
    .bind(key, net, JSON.stringify(mine)).run();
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

  const address = request.headers.get('cf-connecting-ip') ?? 'unknown';
  const ip = limiterKey(address);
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
    // Uploads have their own, tighter limit.
    if (env.RL_POST) {
      const { success } = await env.RL_POST.limit({ key: ip });
      if (!success) return json({ error: 'rate limited' }, 429, { 'retry-after': '60' });
    }
    if (!env.PEPPER) return json({ error: 'not configured' }, 503, { 'retry-after': '3600' });
    const raw = await readJson(request);
    const mine = applePicture(raw?.url) ? clean(raw) : null;
    if (!mine) return json({ error: 'bad submission' }, 400);
    const key = await sha256(raw.url);
    await submit(env, key, mine, await keyed(env.PEPPER, `${key}:${network(address, request.cf?.asn)}`));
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
