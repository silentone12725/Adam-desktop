// The collector Worker against a fake D1: both levels, validation, forget, stats and the auth check.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import worker from '../../telemetry-worker/worker.js';

function fakeEnv() {
    const log = [];
    const devices = new Map(); // device_id -> payload
    const users = new Map();   // user_id -> device_id
    const stmt = (sql) => ({
        bind: (...args) => ({
            sql, args,
            first: async () => ({ n: /FROM users/.test(sql) ? users.size : devices.size }),
            all: async () => ({ results: /'\$\.level'/.test(sql) ? [...devices.values()].reduce((acc, p) => {
                const row = acc.find((r) => r.k === (p.level ?? 'standard'));
                if (row) row.n++; else acc.push({ k: p.level ?? 'standard', n: 1 });
                return acc;
            }, []) : [] }),
        }),
        sql,
    });
    const DB = {
        prepare: stmt,
        batch: async (list) => {
            for (const { sql, args } of list) {
                log.push({ sql, args });
                if (/^INSERT INTO devices/.test(sql)) devices.set(args[0], JSON.parse(args[2]));
                else if (/^INSERT INTO users/.test(sql)) users.set(args[0], args[1]);
                else if (/^DELETE FROM users/.test(sql)) users.delete(args[0]);
                else if (/^DELETE FROM devices/.test(sql)) {
                    if (![...users.values()].includes(args[0])) devices.delete(args[0]);
                }
            }
            return [];
        },
    };
    return { env: { PEPPER: 'pepper', STATS_KEY: 'key', DB }, log, devices, users };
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
const post = (env, path, body) => worker.fetch(new Request(`https://t.example${path}`, { method: 'POST', body: JSON.stringify(body) }), env);

test('a standard ping (and an old client\'s ping with no level) stores the device and the user', async () => {
    const { env, devices, users } = fakeEnv();
    for (const level of [{ level: 'standard' }, {}]) {
        assert.equal((await post(env, '/v1/ping', full(level))).status, 200);
    }
    const [row] = [...devices.values()];
    assert.equal(row.level, 'standard');
    assert.equal(row.network.downMbps, '25-100');
    assert.equal(row.locale.language, 'en-US');
    assert.equal(row.app.installKind, 'appimage');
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
    const [row] = [...devices.values()];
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
    const [row] = [...devices.values()];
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
    assert.equal((await worker.fetch(new Request('https://t.example/v1/ping', { method: 'POST', body: 'x'.repeat(5000) }), env)).status, 400);
    assert.equal(devices.size, 0);
});

test('a minimal ping replaces the standard row of the same device (one device, counted once)', async () => {
    const { env, devices } = fakeEnv();
    await post(env, '/v1/ping', full({ level: 'standard' }));
    await post(env, '/v1/ping', full({ level: 'minimal' }));
    assert.equal(devices.size, 1);
    assert.equal([...devices.values()][0].level, 'minimal');
    assert.equal([...devices.values()][0].network, undefined);
});

test('forget removes the user and the device', async () => {
    const { env, devices, users } = fakeEnv();
    await post(env, '/v1/ping', full({ level: 'standard' }));
    assert.equal((await post(env, '/v1/forget', { deviceId: hex('a'), userId: hex('b') })).status, 200);
    assert.equal(users.size, 0);
    assert.equal(devices.size, 0);
    assert.equal((await post(env, '/v1/forget', { deviceId: 'x', userId: 'y' })).status, 400);
});

test('stats need the key; the probe returns a fixed-size body', async () => {
    const { env } = fakeEnv();
    assert.equal((await worker.fetch(new Request('https://t.example/v1/stats'), env)).status, 401);
    assert.equal((await worker.fetch(new Request('https://t.example/v1/stats', { headers: { authorization: 'Bearer wrong' } }), env)).status, 401);
    await post(env, '/v1/ping', full({ level: 'standard' }));
    await post(env, '/v1/ping', full({ level: 'minimal', deviceId: hex('c') }));
    const ok = await worker.fetch(new Request('https://t.example/v1/stats', { headers: { authorization: 'Bearer key' } }), env);
    assert.equal(ok.status, 200);
    const stats = await ok.json();
    assert.deepEqual(stats.devices, { d1: 2, d7: 2, d30: 2 });
    assert.deepEqual(stats.users, { d1: 1, d7: 1, d30: 1 }, 'only the standard device has a user row');
    assert.deepEqual(Object.fromEntries(stats.byLevel.map((r) => [r.k, r.n])), { standard: 1, minimal: 1 });
    const probe = await worker.fetch(new Request('https://t.example/v1/probe'), env);
    assert.equal((await probe.arrayBuffer()).byteLength, 512 * 1024);
});
