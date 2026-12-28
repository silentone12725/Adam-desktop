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
    return { first: async () => statement().get(...args) ?? null, run: async () => statement().run(...args) };
  } }) };
  return { DB, db, ...vars };
}
const post = (e, body, headers = {}) => worker.fetch(new Request('https://f.example/v1/faces',
  { method: 'POST', headers: { 'x-adam-telemetry': '1', ...headers }, body: JSON.stringify(body) }), e);
const picture = (n) => `https://is1-ssl.mzstatic.com/image/thumb/${n}/1920x1920bb.jpg`;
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

test('the first submission stands and the table stops growing at its limit', async () => {
  const e = env({ MAX_ENTRIES: '3' });
  for (let i = 0; i < 5; i++) assert.equal((await post(e, { url: picture(i), width: 100, height: 100, faces: [] })).status, 200);
  assert.equal(rows(e), 3);
  await post(e, { url: picture(0), width: 200, height: 200, faces: [] });
  assert.match(e.db.prepare('SELECT payload FROM entries ORDER BY rowid LIMIT 1').get().payload, /"width":100/);
});

test('a submission with the most faces the app may send fits in the body limit', async () => {
  const e = env();
  const face = [100.1, -200.3, 300.7, 400.9].map(Math.fround);
  assert.equal((await post(e, { url: picture('x'.repeat(200)), width: 1920, height: 1920, faces: Array(64).fill(face) })).status, 200);
  assert.equal(rows(e), 1);
});

test('a compressed IPv6 address is limited by its /64, not by part of its host', async () => {
  const keys = [];
  const e = env({ RL: { limit: async ({ key }) => { keys.push(key); return { success: true }; } } });
  for (const ip of ['2001:db8::1', '2001:db8::2', '2001:db8:0:0:9:9:9:9']) await post(e, {}, { 'cf-connecting-ip': ip });
  await post(e, {}, { 'cf-connecting-ip': '203.0.113.9' });
  assert.deepEqual(keys, ['2001:db8:0:0', '2001:db8:0:0', '2001:db8:0:0', '203.0.113.9']);
});

