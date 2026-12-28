import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import worker, { applePicture, clean } from './worker.js';

// D1 as the worker uses it, over a real SQLite database with the worker's own schema.
function env(vars = {}) {
  const db = new DatabaseSync(':memory:');
  db.exec(readFileSync(new URL('./schema.sql', import.meta.url), 'utf8'));
  // The worker numbers its parameters in order and uses each once, so plain "?" binds the same on every Node version.
  const DB = { prepare: (sql) => ({ bind: (...args) => {
    const statement = () => db.prepare(sql.replace(/\?\d+/g, '?'));
    return { first: async () => statement().get(...args) ?? null, run: async () => statement().run(...args), all: async () => ({ results: statement().all(...args) }) };
  } }) };
  return { DB, db, PEPPER: 'pepper', ...vars };
}
const post = (e, body, headers = {}) => worker.fetch(new Request('https://f.example/v1/faces',
  { method: 'POST', headers: { 'x-adam-telemetry': '1', ...headers }, body: JSON.stringify(body) }), e);
const picture = (n) => `https://is1-ssl.mzstatic.com/image/thumb/${n}/1920x1920bb.jpg`;
const from = (ip) => ({ 'cf-connecting-ip': ip });
// Two networks sending the same thing.
const both = async (e, body) => { for (const ip of ['198.51.100.1', '203.0.113.1']) assert.equal((await post(e, body, from(ip))).status, 200); };
const get = async (e, url) => {
  const key = [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(url)))].map((b) => b.toString(16).padStart(2, '0')).join('');
  return worker.fetch(new Request(`https://f.example/v1/faces/${key}`, { headers: { 'x-adam-telemetry': '1' } }), e);
};
const rows = (e) => e.db.prepare('SELECT COUNT(*) AS n FROM entries').get().n;

test('only Apple picture addresses are taken', () => {
  assert.ok(applePicture('https://is1-ssl.mzstatic.com/image/thumb/AMCArtistImages/v4/a/1920x1920bb.jpg'));
  for (const bad of ['http://is1-ssl.mzstatic.com/image/thumb/a.jpg', 'https://evil.com/image/thumb/a.jpg',
    'https://mzstatic.com.evil.com/image/thumb/a.jpg', 'https://a.mzstatic.com/other', 7]) assert.equal(applePicture(bad), false, String(bad));
});

test('coordinates out of range are refused', () => {
  const ok = { width: 1920, height: 1920, faces: [[10, -40, 600, 800]] };
  assert.deepEqual(clean(ok), ok);
  assert.ok(clean({ width: 1920, height: 1920, faces: [] }));
  for (const bad of [{ ...ok, width: 0 }, { ...ok, faces: [[1, 2, 3]] }, { ...ok, faces: [[5000, 0, 10, 10]] },
    { ...ok, faces: [[0, 0, NaN, 10]] }, { ...ok, faces: Array(65).fill([0, 0, 10, 10]) }]) assert.equal(clean(bad), null);
});

test('a picture is given out only once two networks agree', async () => {
  const e = env();
  const url = picture(1);
  const body = (x) => ({ url, width: 1000, height: 1000, faces: [[x, 100, 200, 200]] });
  await post(e, body(100), from('198.51.100.1'));
  await post(e, body(100), from('198.51.100.77')); // the same /24
  assert.equal((await get(e, url)).status, 404);
  await post(e, body(600), from('203.0.113.1')); // another network, another answer
  assert.equal((await get(e, url)).status, 404);
  await post(e, body(130), from('192.0.2.1')); // within 5% of the first
  assert.equal((await (await get(e, url)).json()).faces[0][0], 100);
  assert.equal(e.db.prepare('SELECT COUNT(*) AS n FROM pending').get().n, 0);
  await post(e, body(600), from('203.0.113.1'));
  assert.equal((await (await get(e, url)).json()).faces[0][0], 100);
});

test('both tables stop growing: confirmed pictures stay, the oldest waiting row goes', async () => {
  const e = env({ MAX_ENTRIES: '3', MAX_PENDING: '2' });
  for (let i = 0; i < 5; i++) await both(e, { url: picture(i), width: 100, height: 100, faces: [] });
  assert.equal(rows(e), 3);
  assert.equal((await get(e, picture(0))).status, 200);
  assert.equal((await get(e, picture(4))).status, 404);
  for (let i = 10; i < 15; i++) await post(e, { url: picture(i), width: 100, height: 100, faces: [] });
  assert.equal(e.db.prepare('SELECT COUNT(*) AS n FROM pending').get().n, 2);
});

test('uploads have their own limit, and need the secret', async () => {
  const body = { url: picture(1), width: 100, height: 100, faces: [] };
  assert.equal((await post(env({ RL_POST: { limit: async () => ({ success: false }) } }), body)).status, 429);
  assert.equal((await post(env({ PEPPER: '' }), body)).status, 503);
});

test('a submission with the most faces the app may send fits in the body limit', async () => {
  const e = env();
  const face = [100.1, -200.3, 300.7, 400.9].map(Math.fround);
  await both(e, { url: picture('x'.repeat(200)), width: 1920, height: 1920, faces: Array(64).fill(face) });
  assert.equal(rows(e), 1);
});

test('a compressed IPv6 address is limited by its /64, not by part of its host', async () => {
  const keys = [];
  const e = env({ RL: { limit: async ({ key }) => { keys.push(key); return { success: true }; } } });
  for (const ip of ['2001:db8::1', '2001:db8::2', '2001:db8:0:0:9:9:9:9']) await post(e, {}, { 'cf-connecting-ip': ip });
  await post(e, {}, { 'cf-connecting-ip': '203.0.113.9' });
  assert.deepEqual(keys, ['2001:db8:0:0', '2001:db8:0:0', '2001:db8:0:0', '203.0.113.9']);
});


test('one provider is one sender, whatever its addresses', async () => {
  const e = env();
  const url = picture(1);
  const send = (ip, asn) => {
    const request = new Request('https://f.example/v1/faces', { method: 'POST', headers: { 'x-adam-telemetry': '1', ...from(ip) },
      body: JSON.stringify({ url, width: 100, height: 100, faces: [] }) });
    Object.defineProperty(request, 'cf', { value: { asn } });
    return worker.fetch(request, e);
  };
  await send('198.51.100.1', 64500);
  await send('2001:db8::1', 64500);
  assert.equal(rows(e), 0);
  await send('203.0.113.1', 64501);
  assert.equal(rows(e), 1);
});

test('resending from one address does not wipe the waiting list', async () => {
  const e = env({ MAX_PENDING: '10' });
  const body = (n) => ({ url: picture(n), width: 100, height: 100, faces: [] });
  for (let i = 0; i < 5; i++) await post(e, body('honest' + i), from(`10.0.${i}.1`));
  for (let i = 0; i < 20; i++) await post(e, body('again' + (i % 2)), from('198.51.100.9'));
  assert.equal(e.db.prepare('SELECT COUNT(*) AS n FROM pending').get().n, 7);
});
