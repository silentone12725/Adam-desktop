import { DatabaseSync } from 'node:sqlite';
import { readFileSync } from 'node:fs';
// The collector Worker against a fake D1: both levels, validation, forget, stats and the auth check, plus the abuse
// controls (browser filter, proof of work, replay suppression, daily new-device cap, kill switch, rate limits).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import worker from '../../telemetry-worker/worker.js';
import { solvePow } from '../telemetry.mjs';

const DAY = 86400;

function fakeEnv(vars = {}) {
    const log = [];
    const devices = new Map(); // device_id -> { first_seen, last_seen, payload (JSON text) }
    const users = new Map();   // user_id -> { device, last_seen }
    const daily = new Map();   // day -> new_devices
    let prepared = 0, batches = 0;
    const parsed = () => [...devices.values()].map((d) => ({ ...d, p: JSON.parse(d.payload) }));
    const group = (rows, key) => {
        const out = new Map();
        for (const r of rows) out.set(key(r), (out.get(key(r)) ?? 0) + 1);
        return [...out].map(([k, n]) => ({ k, n })).sort((a, b) => b.n - a.n);
    };
    const run = (sql, args) => {
        if (/^SELECT last_seen, payload FROM devices/.test(sql)) { const d = devices.get(args[0]); return { first: d ? { last_seen: d.last_seen, payload: d.payload } : null }; }
        if (/^SELECT last_seen FROM users WHERE user_id/.test(sql)) { const u = users.get(args[0]); return { first: u ? { last_seen: u.last_seen } : null }; }
        if (/^SELECT COUNT\(\*\) AS n FROM users WHERE device_id/.test(sql)) return { first: { n: [...users.values()].filter((u) => u.device === args[0]).length } };
        if (/^SELECT new_devices FROM daily_counts/.test(sql)) return { first: daily.has(args[0]) ? { new_devices: daily.get(args[0]) } : null };
        if (/^INSERT INTO daily_counts.*WHERE new_devices < \?2 RETURNING/.test(sql)) {
            const n = daily.get(args[0]) ?? 0;
            if (n && n >= args[1]) return { first: null };
            daily.set(args[0], n + 1);
            return { first: { new_devices: n + 1 } };
        }
        if (/^SELECT COUNT\(\*\) AS n FROM devices/.test(sql)) return { first: { n: parsed().filter((d) => d.last_seen >= args[0]).length } };
        if (/^SELECT COUNT\(\*\) AS n FROM users/.test(sql)) return { first: { n: users.size } };
        if (/FROM daily_counts WHERE day >=/.test(sql)) return { all: [...daily].filter(([day]) => day >= args[0]).map(([day, n]) => ({ day, n })).sort((a, b) => a.day.localeCompare(b.day)) };
        if (/date\(last_seen/.test(sql)) return { all: group(parsed().filter((d) => d.last_seen >= args[0]), (d) => new Date(d.last_seen * 1000).toISOString().slice(0, 10)).map((r) => ({ day: r.k, n: r.n })) };
        if (/GROUP BY payload/.test(sql)) return { all: group(parsed(), (d) => d.payload).slice(0, 5).map((r) => ({ payload: r.k, n: r.n })) };
        if (/\$\.app\.client/.test(sql)) return { all: group(parsed(), (d) => d.p.app?.client ?? (d.p.runtime?.electron ? 'electron' : 'unknown')) };
        if (/COALESCE\(json_extract\(payload, '\$\.level'\)/.test(sql)) return { all: group(parsed(), (d) => d.p.level ?? 'standard') };
        if (/json_extract\(payload, \?1\)/.test(sql)) {
            const path = args[0].slice(2).split('.');
            return { all: group(parsed(), (d) => path.reduce((o, k) => o?.[k], d.p)) };
        }
        return { first: null, all: [] };
    };
    const DB = {
        prepare: (sql) => {
            prepared++;
            return { sql, bind: (...args) => ({ sql, args, first: async () => run(sql, args).first, all: async () => ({ results: run(sql, args).all ?? [] }) }) };
        },
        batch: async (list) => {
            batches++;
            for (const { sql, args } of list) {
                log.push({ sql, args });
                if (/^INSERT INTO devices/.test(sql)) devices.set(args[0], { first_seen: devices.get(args[0])?.first_seen ?? args[1], last_seen: args[1], payload: args[2] });
                else if (/^INSERT INTO users/.test(sql)) {
                    if (users.has(args[0]) || [...users.values()].filter((u) => u.device === args[1]).length < args[3]) users.set(args[0], { device: args[1], last_seen: args[2] });
                }
                else if (/^DELETE FROM users/.test(sql)) users.delete(args[0]);
                else if (/^DELETE FROM devices/.test(sql)) { if (![...users.values()].some((u) => u.device === args[0])) devices.delete(args[0]); }
            }
            return [];
        },
    };
    const limiter = (state) => ({ limit: async () => ({ success: state.ok }) });
    const rl = { ok: true }, rlAuth = { ok: true };
    const env = { PEPPER: 'pepper', STATS_KEY: 'key', DB, POW_BITS: '8', RL: limiter(rl), RL_AUTH: limiter(rlAuth), ...vars };
    return { env, log, devices, users, daily, rl, rlAuth, counts: () => ({ prepared, batches }) };
}

const hex = (c) => c.repeat(64);
const full = (extra = {}) => ({
    schema: 1, deviceId: hex('a'), userId: hex('b'), idSource: 'machine',
    app: { version: '1.5.0', channel: 'nightly', installKind: 'appimage' },
    os: { platform: 'linux', release: '6.7', arch: 'x64', distro: 'arch', desktop: 'KDE', sessionType: 'wayland' },
    cpu: { model: 'AMD Ryzen', cores: 16 }, memory: { ramGB: '16' }, gpu: { vendor: 'AMD' },
    display: { count: 1, width: 2560, height: 1440, scale: 1 }, runtime: { electron: '43', chromium: '140' },
    engine: { mode: 'lossless' }, network: { downMbps: '25-100' }, locale: { language: 'en-US' },
    ...extra,
});

const URL_BASE = 'https://t.example';
const APP_HEADERS = { 'content-type': 'application/json', 'x-adam-telemetry': '1' };
const get = (env, path, headers = {}) => worker.fetch(new Request(URL_BASE + path, { headers }), env);
// A POST with the headers the app sends and no proof of work: for the negative cases.
const postRaw = (env, path, body, headers = APP_HEADERS) => worker.fetch(new Request(URL_BASE + path, { method: 'POST', headers, body: JSON.stringify(body) }), env);
// A ping exactly as the app sends it: fetch a challenge, solve it for this device, attach the proof.
async function post(env, path, body, { headers = APP_HEADERS, pow = true } = {}) {
    if (path !== '/v1/ping' || !pow) return postRaw(env, path, body, headers);
    const { challenge, bits } = await (await get(env, '/v1/challenge')).json();
    const counter = await solvePow({ challenge, deviceId: body.deviceId, bits, now: () => 0 });
    return postRaw(env, path, { ...body, pow: { challenge, counter } }, headers);
}

test('a standard ping (and an old client\'s ping with no level) stores the device and the user', async () => {
    const { env, devices, users } = fakeEnv();
    for (const level of [{ level: 'standard' }, {}]) {
        assert.equal((await post(env, '/v1/ping', full(level))).status, 200);
    }
    const [row] = [...devices.values()].map((d) => JSON.parse(d.payload));
    assert.equal(row.level, 'standard');
    assert.equal(row.network.downMbps, '25-100');
    assert.equal(row.locale.language, 'en-US');
    assert.equal(row.app.installKind, 'appimage');
    assert.equal(row.pow, undefined, 'the proof of work is never stored');
    assert.equal(users.size, 1);
});

test('a standard ping without a user id is refused', async () => {
    const { env, devices } = fakeEnv();
    const body = full({ level: 'standard' });
    delete body.userId;
    assert.equal((await post(env, '/v1/ping', body)).status, 400);
    assert.equal(devices.size, 0);
});

test('a minimal ping needs no user id, keeps the hardware, and stores no user, speed, language or install type', async () => {
    const { env, devices, users } = fakeEnv();
    const body = full({ level: 'minimal' });
    delete body.userId;
    assert.equal((await post(env, '/v1/ping', body)).status, 200);
    const row = JSON.parse([...devices.values()][0].payload);
    assert.equal(row.level, 'minimal');
    assert.deepEqual(row.app, { version: '1.5.0', channel: 'nightly' });
    assert.deepEqual(row.os, full().os);
    assert.deepEqual(row.cpu, full().cpu);
    assert.deepEqual(row.memory, full().memory);
    assert.deepEqual(row.gpu, full().gpu);
    assert.deepEqual(row.display, full().display);
    assert.deepEqual(row.runtime, full().runtime);
    assert.deepEqual(row.engine, full().engine);
    assert.equal(row.network, undefined);
    assert.equal(row.locale, undefined);
    assert.equal(users.size, 0, 'no users row for a minimal ping');
});

test('a minimal ping that carries a user id anyway does not store it', async () => {
    const { env, users, log } = fakeEnv();
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal' }))).status, 200);
    assert.equal(users.size, 0);
    assert.ok(!log.some((l) => /INSERT INTO users/.test(l.sql)));
    assert.ok(!JSON.stringify(log).includes(hex('b')), 'the raw user id is never bound');
});

test('minimal does not let a forged request widen it: extra sections and keys are dropped', async () => {
    const { env, devices } = fakeEnv();
    const body = full({ level: 'minimal', secret: 'x', app: { version: '1.5.0', channel: 'nightly', installKind: 'appimage', home: '/home/me' } });
    await post(env, '/v1/ping', body);
    const row = JSON.parse([...devices.values()][0].payload);
    assert.equal(row.secret, undefined);
    assert.deepEqual(Object.keys(row.app).sort(), ['channel', 'version']);
});

test('an unknown level, a wrong schema, bad ids and an oversized body are refused', async () => {
    const { env, devices } = fakeEnv();
    assert.equal((await post(env, '/v1/ping', full({ level: 'full' }))).status, 400);
    assert.equal((await post(env, '/v1/ping', full({ level: 'MINIMAL' }))).status, 400);
    assert.equal((await post(env, '/v1/ping', full({ schema: 2 }))).status, 400);
    assert.equal((await post(env, '/v1/ping', full({ deviceId: 'nope', level: 'minimal' }))).status, 400);
    assert.equal((await post(env, '/v1/ping', full({ idSource: 'x', level: 'minimal' }))).status, 400);
    assert.equal((await worker.fetch(new Request(`${URL_BASE}/v1/ping`, { method: 'POST', headers: APP_HEADERS, body: 'x'.repeat(5000) }), env)).status, 400);
    assert.equal(devices.size, 0);
});

test('a minimal ping replaces the standard row of the same device (one device, counted once)', async () => {
    const { env, devices } = fakeEnv();
    await post(env, '/v1/ping', full({ level: 'standard' }));
    await post(env, '/v1/ping', full({ level: 'minimal' }));
    assert.equal(devices.size, 1);
    const row = JSON.parse([...devices.values()][0].payload);
    assert.equal(row.level, 'minimal');
    assert.equal(row.network, undefined);
});

test('forget removes the user and the device', async () => {
    const { env, devices, users } = fakeEnv();
    await post(env, '/v1/ping', full({ level: 'standard' }));
    assert.equal((await post(env, '/v1/forget', { deviceId: hex('a'), userId: hex('b') })).status, 200);
    assert.equal(users.size, 0);
    assert.equal(devices.size, 0);
    assert.equal((await post(env, '/v1/forget', { deviceId: 'x', userId: 'y' })).status, 400);
});

test('stats need the key; the probe returns a fixed-size body and needs no app headers', async () => {
    const { env } = fakeEnv();
    assert.equal((await get(env, '/v1/stats')).status, 401);
    assert.equal((await get(env, '/v1/stats', { authorization: 'Bearer wrong' })).status, 401);
    await post(env, '/v1/ping', full({ level: 'standard' }));
    await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex('c') }));
    const ok = await get(env, '/v1/stats', { authorization: 'Bearer key' });
    assert.equal(ok.status, 200);
    const stats = await ok.json();
    assert.deepEqual(stats.devices, { d1: 2, d7: 2, d30: 2 });
    assert.deepEqual(stats.users, { d1: 1, d7: 1, d30: 1 }, 'only the standard device has a user row');
    assert.deepEqual(Object.fromEntries(stats.byLevel.map((r) => [r.k, r.n])), { standard: 1, minimal: 1 });
    const probe = await get(env, '/v1/probe');
    assert.equal((await probe.arrayBuffer()).byteLength, 512 * 1024);
});

// ── abuse controls ───────────────────────────────────────────────────────────

test('a request from a browser is refused on every route, and no CORS headers are ever sent', async () => {
    const { env, devices } = fakeEnv();
    for (const path of ['/v1/probe', '/v1/challenge', '/v1/stats']) {
        assert.equal((await get(env, path, { origin: 'https://evil.example' })).status, 403, path);
        assert.equal((await get(env, path, { 'sec-fetch-site': 'cross-site' })).status, 403, path);
    }
    for (const headers of [{ ...APP_HEADERS, origin: 'https://evil.example' }, { ...APP_HEADERS, 'sec-fetch-site': 'same-origin' }]) {
        assert.equal((await post(env, '/v1/ping', full({ level: 'minimal' }), { headers })).status, 403);
        assert.equal((await post(env, '/v1/forget', { deviceId: hex('a'), userId: hex('b') }, { headers })).status, 403);
    }
    assert.equal(devices.size, 0);
    const pre = await worker.fetch(new Request(`${URL_BASE}/v1/ping`, { method: 'OPTIONS', headers: { 'access-control-request-method': 'POST' } }), env);
    assert.equal(pre.status, 405);
    for (const res of [pre, await get(env, '/v1/probe'), await get(env, '/v1/challenge')]) {
        assert.equal([...res.headers.keys()].some((k) => k.startsWith('access-control-')), false);
    }
});

test('a POST must be JSON and carry the app header (a cross-site "simple" request cannot)', async () => {
    const { env, devices } = fakeEnv();
    const body = full({ level: 'minimal' });
    assert.equal((await post(env, '/v1/ping', body, { headers: { 'content-type': 'text/plain', 'x-adam-telemetry': '1' } })).status, 415);
    assert.equal((await post(env, '/v1/ping', body, { headers: { 'x-adam-telemetry': '1' } })).status, 415);
    assert.equal((await post(env, '/v1/ping', body, { headers: { 'content-type': 'application/json' } })).status, 400);
    assert.equal((await post(env, '/v1/ping', body, { headers: { ...APP_HEADERS, 'x-adam-telemetry': '2' } })).status, 400);
    assert.equal((await post(env, '/v1/forget', { deviceId: hex('a'), userId: hex('b') }, { headers: { 'content-type': 'application/json' } })).status, 400);
    assert.equal((await post(env, '/v1/ping', body, { headers: { ...APP_HEADERS, 'content-type': 'application/json; charset=utf-8' } })).status, 200);
    assert.equal(devices.size, 1);
});

test('the challenge advertises the configured difficulty, clamped to what the app can solve (24), defaulting to 18 when unset or empty', async () => {
    for (const [var_, bits] of [['8', 8], ['20', 20], ['2', 8], ['99', 24], ['26', 24], ['abc', 18], ['', 18], ['  ', 18], [undefined, 18]]) {
        const { env } = fakeEnv({ POW_BITS: var_ });
        const body = await (await get(env, '/v1/challenge')).json();
        assert.equal(body.bits, bits, String(var_));
        assert.match(body.challenge, /^\d{9,12}\.\d{1,2}\.[0-9a-f]{32}\.[0-9a-f]{64}$/);
    }
});

test('a ping without a valid proof of work is refused and writes nothing', async () => {
    const { env, devices, counts } = fakeEnv();
    const body = full({ level: 'minimal' });
    assert.equal((await post(env, '/v1/ping', body, { pow: false })).status, 403, 'no proof at all');
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { challenge: 'x', counter: 1 } })).status, 403, 'junk challenge');

    const { challenge, bits } = await (await get(env, '/v1/challenge')).json();
    const counter = await solvePow({ challenge, deviceId: body.deviceId, bits, now: () => 0 });
    const tampered = challenge.replace(/.$/, (c) => (c === '0' ? '1' : '0'));
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { challenge: tampered, counter } })).status, 403, 'tampered mac');
    for (const bad of [-1, 1.5, '12', null, undefined, 2 ** 60]) {
        assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { challenge, counter: bad } })).status, 403, String(bad));
    }
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { counter } })).status, 403, 'no challenge field');
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: 'x' })).status, 403, 'pow not an object');
    assert.equal(devices.size, 0);
    assert.equal(counts().batches, 0);
});

test('a proof is bound to its device: work done for one device id is no good for another', async () => {
    const { env, devices } = fakeEnv({ POW_BITS: '12' });
    const { challenge, bits } = await (await get(env, '/v1/challenge')).json();
    const counter = await solvePow({ challenge, deviceId: hex('a'), bits, now: () => 0 });
    assert.equal((await postRaw(env, '/v1/ping', { ...full({ level: 'minimal' }), deviceId: hex('c'), pow: { challenge, counter } })).status, 403);
    assert.equal(devices.size, 0);
    assert.equal((await postRaw(env, '/v1/ping', { ...full({ level: 'minimal' }), pow: { challenge, counter } })).status, 200);
});

test('a challenge expires after ten minutes and one stamped in the future is refused', async (t) => {
    const { env, devices } = fakeEnv();
    const real = Date.now();
    const body = full({ level: 'minimal' });
    const { challenge, bits } = await (await get(env, '/v1/challenge')).json();
    const counter = await solvePow({ challenge, deviceId: body.deviceId, bits, now: () => 0 });
    const clock = t.mock.method(Date, 'now', () => real + 601_000);
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { challenge, counter } })).status, 403, 'expired');
    clock.mock.mockImplementation(() => real + 599_000);
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { challenge, counter } })).status, 200, 'still valid just under ten minutes');
    devices.clear();
    clock.mock.mockImplementation(() => real - 120_000);
    assert.equal((await postRaw(env, '/v1/ping', { ...body, pow: { challenge, counter } })).status, 403, 'issued in the future');
});

test('raising POW_BITS makes challenges issued earlier unacceptable at once', async () => {
    const env0 = fakeEnv({ POW_BITS: '8' });
    const body = full({ level: 'minimal' });
    const { challenge, bits } = await (await get(env0.env, '/v1/challenge')).json();
    const counter = await solvePow({ challenge, deviceId: body.deviceId, bits, now: () => 0 });
    env0.env.POW_BITS = '14';
    assert.equal((await postRaw(env0.env, '/v1/ping', { ...body, pow: { challenge, counter } })).status, 403);
    assert.equal(env0.devices.size, 0);
    assert.equal((await post(env0.env, '/v1/ping', body)).status, 200, 'a fresh challenge at the new difficulty works');
});

test('an identical ping for a known device within six hours is acknowledged without a write', async (t) => {
    const { env, devices, counts } = fakeEnv();
    const real = Date.now();
    const clock = t.mock.method(Date, 'now', () => real);
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal' }))).status, 200);
    const afterFirst = counts().batches;
    clock.mock.mockImplementation(() => real + 3600_000);
    const again = await post(env, '/v1/ping', full({ level: 'minimal' }));
    assert.equal(again.status, 200);
    assert.deepEqual(await again.json(), { ok: true, unchanged: true });
    assert.equal(counts().batches, afterFirst, 'no write');
    assert.equal([...devices.values()][0].last_seen, Math.floor(real / 1000), 'last_seen did not move');
    // a changed payload is written straight away
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal', cpu: { model: 'AMD Ryzen', cores: 8 } }))).status, 200);
    assert.equal(counts().batches, afterFirst + 1);
    // after six hours the same payload is written again
    clock.mock.mockImplementation(() => real + 7 * 3600_000);
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal', cpu: { model: 'AMD Ryzen', cores: 8 } }))).status, 200);
    assert.equal(counts().batches, afterFirst + 2);
    assert.equal([...devices.values()][0].last_seen, Math.floor((real + 7 * 3600_000) / 1000));
});

test('the daily new-device cap refuses new devices but lets known ones keep updating, and resets the next UTC day', async (t) => {
    const { env, devices, daily } = fakeEnv({ MAX_NEW_DEVICES_PER_DAY: '2' });
    const real = Date.UTC(2026, 10, 30, 12, 0, 0);
    const clock = t.mock.method(Date, 'now', () => real);
    for (const c of ['a', 'b']) assert.equal((await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex(c) }))).status, 200);
    const refused = await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex('c') }));
    assert.equal(refused.status, 503);
    assert.equal(refused.headers.get('retry-after'), '3600');
    assert.equal(devices.size, 2);
    assert.equal(daily.get('2026-11-30'), 2);
    // a device that is already known still updates
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex('a'), cpu: { model: 'x', cores: 2 } }))).status, 200);
    assert.equal(daily.get('2026-11-30'), 2, 'an update is not a new device');
    clock.mock.mockImplementation(() => real + DAY * 1000);
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex('c') }))).status, 200);
    assert.equal(daily.get('2026-12-01'), 1);
});

test('the kill switch refuses pings without touching the database; other routes still answer', async () => {
    const { env, counts } = fakeEnv({ PAUSED: '1' });
    const res = await post(env, '/v1/ping', full({ level: 'minimal' }));
    assert.equal(res.status, 503);
    assert.equal(res.headers.get('retry-after'), '3600');
    assert.equal(counts().prepared, 0);
    assert.equal((await get(env, '/v1/probe')).status, 200);
    assert.equal((await get(env, '/v1/challenge')).status, 200);
    const off = fakeEnv({ PAUSED: '0' });
    assert.equal((await post(off.env, '/v1/ping', full({ level: 'minimal' }))).status, 200);
});

test('the rate limiter answers 429 on every route when it says no; stats have their own stricter limiter', async () => {
    const { env, rl, rlAuth } = fakeEnv();
    rl.ok = false;
    for (const path of ['/v1/probe', '/v1/challenge', '/v1/stats']) assert.equal((await get(env, path)).status, 429, path);
    assert.equal((await post(env, '/v1/ping', full({ level: 'minimal' }), { pow: false })).status, 429);
    rl.ok = true;
    rlAuth.ok = false;
    const res = await get(env, '/v1/stats', { authorization: 'Bearer key' });
    assert.equal(res.status, 429, 'even the right key is refused once the stats limiter trips');
    assert.equal(res.headers.get('retry-after'), '60');
    assert.equal((await get(env, '/v1/probe')).status, 200, 'the stats limiter only guards the stats route');
    // without the bindings (a local run) nothing is limited
    const bare = fakeEnv();
    delete bare.env.RL; delete bare.env.RL_AUTH;
    assert.equal((await get(bare.env, '/v1/stats', { authorization: 'Bearer key' })).status, 200);
});

test('stats show new devices per day, daily activity, the largest identical-payload groups and the operator limits', async (t) => {
    const { env } = fakeEnv({ MAX_NEW_DEVICES_PER_DAY: '50', POW_BITS: '9' });
    const real = Date.UTC(2026, 10, 30, 12, 0, 0);
    t.mock.method(Date, 'now', () => real);
    for (const c of ['a', 'b', 'c']) await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex(c) })); // identical configuration
    await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex('d'), cpu: { model: 'Intel', cores: 4 } }));
    const stats = await (await get(env, '/v1/stats', { authorization: 'Bearer key' })).json();
    assert.deepEqual(stats.newDevicesByDay, [{ day: '2026-11-30', n: 4 }]);
    assert.deepEqual(stats.lastSeenByDay, [{ day: '2026-11-30', n: 4 }]);
    assert.equal(stats.topPayloadGroups[0].count, 3);
    assert.match(stats.topPayloadGroups[0].id, /^[0-9a-f]{12}$/);
    assert.deepEqual(stats.topPayloadGroups[0].sample, { platform: 'linux', version: '1.5.0', cpu: 'AMD Ryzen', level: 'minimal' });
    assert.ok(!JSON.stringify(stats.topPayloadGroups).includes(hex('a')), 'no ids in the groups');
    assert.deepEqual(stats.limits, { powBits: 9, maxNewDevicesPerDay: 50, newDevicesToday: 4, paused: false });
});

test('forget needs no proof of work but does need the app headers', async () => {
    const { env, devices } = fakeEnv();
    await post(env, '/v1/ping', full({ level: 'standard' }));
    assert.equal(devices.size, 1);
    assert.equal((await postRaw(env, '/v1/forget', { deviceId: hex('a'), userId: hex('b') }, { 'content-type': 'application/json' })).status, 400);
    assert.equal(devices.size, 1);
    assert.equal((await postRaw(env, '/v1/forget', { deviceId: hex('a'), userId: hex('b') })).status, 200);
    assert.equal(devices.size, 0);
});

test('the retention job also removes old daily counts', async () => {
    const { env, log } = fakeEnv();
    const sql = [];
    env.DB.batch = async (list) => { sql.push(...list.map((l) => l.sql)); return []; };
    await worker.scheduled({}, env);
    assert.ok(sql.some((s) => /DELETE FROM daily_counts/.test(s)));
    assert.ok(sql.some((s) => /DELETE FROM devices/.test(s)));
    assert.equal(log.length, 0);
});

test('an unknown route is a 404 JSON answer', async () => {
    const { env } = fakeEnv();
    assert.equal((await get(env, '/v1/nope')).status, 404);
    assert.equal((await worker.fetch(new Request(`${URL_BASE}/v1/ping`), env)).status, 404, 'GET on a POST route');
});

test('another OS user on the same machine is recorded even when the device payload is identical (replay window)', async () => {
    const { env, devices, users } = fakeEnv();
    assert.equal((await post(env, '/v1/ping', full({ userId: hex('b') }))).status, 200);
    const second = await post(env, '/v1/ping', full({ userId: hex('c') }));
    assert.equal(second.status, 200);
    assert.notDeepEqual(await second.json(), { ok: true, unchanged: true });
    assert.equal(devices.size, 1, 'still one device');
    assert.equal(users.size, 2, 'two OS users');
    // the same user again inside the window is a replay
    assert.deepEqual(await (await post(env, '/v1/ping', full({ userId: hex('c') }))).json(), { ok: true, unchanged: true });
});

test('an empty MAX_NEW_DEVICES_PER_DAY means the default, not zero', async () => {
    for (const v of ['', '   ', undefined]) {
        const { env, devices } = fakeEnv({ MAX_NEW_DEVICES_PER_DAY: v });
        assert.equal((await post(env, '/v1/ping', full())).status, 200, JSON.stringify(v));
        assert.equal(devices.size, 1);
    }
});

test('field values are checked by type, enum and range: numbers in string fields, wrong enums and markup are dropped', async () => {
    const { env, devices } = fakeEnv();
    const bad = full({
        app: { version: 1e308, channel: '<script>', installKind: 'appimage' },
        os: { platform: 'plan9', release: '6.7<b>', arch: 'x64', distro: 'arch', desktop: 'ubuntu:GNOME', sessionType: 'wayland' },
        cpu: { model: 'AMD Ryzen', cores: '16' },
        display: { count: 1, width: 1e9, height: 1440, scale: 100 },
        engine: { mode: 'quantum' },
    });
    assert.equal((await post(env, '/v1/ping', bad)).status, 200);
    const row = JSON.parse([...devices.values()][0].payload);
    assert.equal(row.app.version, undefined, 'a number is not a version');
    assert.equal(row.app.channel, undefined);
    assert.equal(row.os.platform, undefined);
    assert.equal(row.os.release, undefined, 'markup is dropped');
    assert.equal(row.os.desktop, 'ubuntu:GNOME');
    assert.equal(row.cpu.cores, undefined, 'a string is not a core count');
    assert.equal(row.display.width, undefined);
    assert.equal(row.display.scale, undefined);
    assert.equal(row.display.height, 1440);
    assert.equal(row.engine.mode, undefined);
});

test('an unexpected failure (a missing secret) is a JSON 503, not a platform error page', async () => {
    const { env } = fakeEnv({ PEPPER: undefined });
    const res = await get(env, '/v1/challenge');
    assert.equal(res.status, 503);
    assert.deepEqual(await res.json(), { error: 'unavailable' });
});

test('a chunked body over the cap is refused while it is read, whatever its content-length says', async () => {
    const { env, devices } = fakeEnv();
    const { challenge, bits } = await (await get(env, '/v1/challenge')).json();
    const counter = await solvePow({ challenge, deviceId: hex('a'), bits, now: () => 0 });
    const big = JSON.stringify({ ...full(), pow: { challenge, counter }, pad: 'x'.repeat(10_000) });
    const stream = new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode(big.slice(0, 5000))); c.enqueue(new TextEncoder().encode(big.slice(5000))); c.close(); } });
    const res = await worker.fetch(new Request(URL_BASE + '/v1/ping', { method: 'POST', headers: APP_HEADERS, body: stream, duplex: 'half' }), env);
    assert.equal(res.status, 400);
    assert.equal(devices.size, 0);
});

test('IPv6 addresses share one rate-limit key per /64', async () => {
    const keys = [];
    const { env } = fakeEnv();
    env.RL = { limit: async ({ key }) => { keys.push(key); return { success: true }; } };
    for (const ip of ['2001:db8:1:2:aaaa:bbbb:cccc:dddd', '2001:db8:1:2:1111:2222:3333:4444', '203.0.113.9']) {
        await worker.fetch(new Request(URL_BASE + '/v1/probe', { headers: { 'cf-connecting-ip': ip } }), env);
    }
    assert.equal(keys[0], keys[1]);
    assert.equal(keys[0], '2001:db8:1:2');
    assert.equal(keys[2], '203.0.113.9');
});

test('stats tell the native app from the Electron one', async () => {
    const { env, devices } = fakeEnv();
    const native = full({ deviceId: hex('c'), app: { version: '0.1.0', channel: 'nightly', client: 'native' }, runtime: undefined });
    for (const body of [full(), native]) {
        const { challenge, bits } = await (await get(env, '/v1/challenge')).json();
        const counter = await solvePow(challenge, bits, body.deviceId);
        assert.equal((await post(env, '/v1/ping', { ...body, pow: { challenge, counter } })).status, 200);
    }
    assert.equal(devices.size, 2);
    const stats = await (await get(env, '/v1/stats', { authorization: 'Bearer key' })).json();
    assert.deepEqual(stats.byClient.map((r) => r.k).sort(), ['electron', 'native']);
});

test('one device records at most 16 OS users, however many ids one proof of work is replayed with', async () => {
    const { env, devices, users } = fakeEnv();
    for (let i = 0; i < 20; i++) {
        assert.equal((await post(env, '/v1/ping', full({ userId: i.toString(16).padStart(64, '0') }))).status, 200);
    }
    assert.equal(users.size, 16);
    assert.equal(devices.size, 1);
});

test('a user whose pings repeat another user\'s payload still has their own last-seen time renewed', async (t) => {
    t.mock.timers.enable({ apis: ['Date'], now: 1_800_000_000_000 });
    const { env, users } = fakeEnv();
    await post(env, '/v1/ping', full({ userId: hex('b') }));
    await post(env, '/v1/ping', full({ userId: hex('c') }));
    const before = [...users.values()].map((u) => u.last_seen);
    t.mock.timers.tick(7 * 3600 * 1000);
    await post(env, '/v1/ping', full({ userId: hex('b') })); // renews the device
    t.mock.timers.tick(3600 * 1000);
    await post(env, '/v1/ping', full({ userId: hex('c') }));
    const after = [...users.values()].map((u) => u.last_seen);
    assert.ok(after[1] > before[1], 'the second user is seen again');
});

test('a compressed IPv6 address is limited by its /64, not by part of its host', async () => {
    const keys = [];
    const { env } = fakeEnv({ RL: { limit: async ({ key }) => { keys.push(key); return { success: true }; } } });
    for (const ip of ['2001:db8::1', '2001:db8::2', '2001:db8:0:0:9:9:9:9', '2001:db8:0:0::abcd:1']) {
        await get(env, '/v1/challenge', { 'cf-connecting-ip': ip });
    }
    assert.deepEqual([...new Set(keys)], ['2001:db8:0:0']);
});

test('a changed payload replayed inside ten minutes is not written; turning down to minimal is', async (t) => {
    t.mock.timers.enable({ apis: ['Date'], now: 1_800_000_000_000 });
    const { env, devices, counts } = fakeEnv();
    const stored = () => JSON.parse([...devices.values()][0].payload);
    await post(env, '/v1/ping', full());
    const writes = counts().batches;
    const changed = full({ memory: { ramGB: '32' } });
    assert.deepEqual(await (await post(env, '/v1/ping', changed)).json(), { ok: true, unchanged: true });
    assert.equal(counts().batches, writes);
    await post(env, '/v1/ping', full({ level: 'minimal' }));
    assert.equal(stored().level, 'minimal');
    await post(env, '/v1/ping', changed); // and back up again waits
    assert.equal(stored().level, 'minimal');
    t.mock.timers.tick(601 * 1000);
    await post(env, '/v1/ping', changed);
    assert.equal(stored().memory.ramGB, '32');
});

test('the per-device user cap holds in the real statement, and a recorded user is still renewed at the cap', async () => {
    const source = readFileSync(new URL('../../telemetry-worker/worker.js', import.meta.url), 'utf8');
    const sql = /'(INSERT INTO users [^']+)'/.exec(source)[1].replace(/\?(\d)/g, ':p$1');
    const db = new DatabaseSync(':memory:');
    db.exec(readFileSync(new URL('../../telemetry-worker/schema.sql', import.meta.url), 'utf8'));
    const insert = (user, now) => db.prepare(sql).run({ p1: user, p2: 'device', p3: now, p4: 2 });
    for (const u of ['a', 'b', 'c']) insert(u, 1);
    insert('a', 5);
    assert.deepEqual(db.prepare('SELECT user_id, last_seen FROM users ORDER BY user_id').all().map((r) => [r.user_id, r.last_seen]), [['a', 5], ['b', 1]]);
});
