import test from 'node:test';
import assert from 'node:assert/strict';
import {
    readMachineId, deriveIds, ramBucket, bandwidthBucket, buildPing, pingIsSendable,
    isGranted, needsPrompt, isDue, createTelemetry, CONSENT_VERSION, PING_INTERVAL_MS, PROBE_BYTES,
} from '../telemetry.mjs';

const MID = '0123456789abcdef0123456789abcdef';

test('the device id is stable across reinstalls and differs between machines', () => {
    const a = deriveIds({ machineId: MID, username: 'alice' });
    const again = deriveIds({ machineId: MID, username: 'alice' });
    const other = deriveIds({ machineId: 'f'.repeat(32), username: 'alice' });
    assert.equal(a.deviceId, again.deviceId);
    assert.notEqual(a.deviceId, other.deviceId);
    assert.match(a.deviceId, /^[0-9a-f]{64}$/);
    assert.equal(a.idSource, 'machine');
});

test('another OS user on the same machine is a new user but the same device', () => {
    const a = deriveIds({ machineId: MID, username: 'alice' });
    const b = deriveIds({ machineId: MID, username: 'bob' });
    assert.equal(a.deviceId, b.deviceId);
    assert.notEqual(a.userId, b.userId);
});

test('neither the raw machine id nor the user name appear in the ids', () => {
    const { deviceId, userId } = deriveIds({ machineId: MID, username: 'alice' });
    for (const id of [deviceId, userId]) { assert.ok(!id.includes(MID)); assert.ok(!id.includes('alice')); }
});

test('without a machine id a random fallback is used and flagged', () => {
    const r = deriveIds({ fallbackId: 'abc', username: 'u' });
    assert.equal(r.idSource, 'random');
    assert.notEqual(r.deviceId, deriveIds({ fallbackId: 'abd', username: 'u' }).deviceId);
});

test('readMachineId accepts a real id and rejects placeholders and unreadable files', () => {
    const read = (map) => (f) => { if (f in map) return map[f]; throw new Error('ENOENT'); };
    assert.equal(readMachineId({ platform: 'linux', readFileSync: read({ '/etc/machine-id': MID + '\n' }) }), MID);
    assert.equal(readMachineId({ platform: 'linux', readFileSync: read({ '/etc/machine-id': '0'.repeat(32) }) }), undefined);
    assert.equal(readMachineId({ platform: 'linux', readFileSync: read({ '/etc/machine-id': 'uninitialized' }) }), undefined);
    assert.equal(readMachineId({ platform: 'linux', readFileSync: read({ '/var/lib/dbus/machine-id': MID }) }), MID);
    assert.equal(readMachineId({ platform: 'linux', readFileSync: read({}) }), undefined);
});

test('readMachineId reads the Windows MachineGuid and ignores other output', () => {
    const guid = '12345678-1234-1234-1234-123456789abc';
    const ok = () => `\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Cryptography\r\n    MachineGuid    REG_SZ    ${guid}\r\n`;
    assert.equal(readMachineId({ platform: 'win32', execFileSync: ok }), guid);
    assert.equal(readMachineId({ platform: 'win32', execFileSync: () => 'nothing here' }), undefined);
    assert.equal(readMachineId({ platform: 'win32', execFileSync: () => { throw new Error('x'); } }), undefined);
});

test('buckets are coarse and reject nonsense', () => {
    assert.equal(ramBucket(15.6 * 2 ** 30), '16');
    assert.equal(ramBucket(7.6 * 2 ** 30), '8');
    assert.equal(ramBucket(128 * 2 ** 30), '64+');
    assert.equal(ramBucket(NaN), undefined);
    assert.equal(bandwidthBucket(3), '<5');
    assert.equal(bandwidthBucket(60), '25-100');
    assert.equal(bandwidthBucket(900), '500+');
    assert.equal(bandwidthBucket(-1), undefined);
});

test('buildPing keeps only allowlisted, well-formed fields', () => {
    const ids = deriveIds({ machineId: MID, username: 'alice' });
    const ping = buildPing({
        ...ids,
        app: { version: '1.5.0', channel: 'nightly', installKind: 'appimage', secretToken: 'x' },
        os: { platform: 'linux', release: '6.7.1-arch1', arch: 'x64', home: '/home/alice', sessionType: 'wayland' },
        cpu: { model: 'AMD Ryzen 7 5800X 8-Core Processor', cores: 16 },
        memory: { ramGB: '16' },
        display: { count: 2, width: 2560, height: 1440, scale: 1.25 },
        engine: { mode: 'lossless' },
        network: { downMbps: '25-100' },
        locale: { language: 'en-US' },
        email: 'a@b.c',
    });
    assert.equal(ping.email, undefined);
    assert.equal(ping.app.secretToken, undefined);
    assert.equal(ping.os.home, undefined);
    assert.equal(ping.cpu.cores, 16);
    assert.equal(ping.display.scale, 1.25);
    assert.ok(pingIsSendable(ping));
    assert.ok(!JSON.stringify(ping).includes('alice'));
});

test('buildPing drops values of the wrong shape and refuses a ping without ids', () => {
    const bad = buildPing({ app: { version: '../../etc/passwd' }, memory: { ramGB: '3' }, os: { platform: 'plan9' }, deviceId: 'nope' });
    assert.equal(bad.app.version, undefined);
    assert.equal(bad.memory.ramGB, undefined);
    assert.equal(bad.os.platform, undefined);
    assert.equal(pingIsSendable(bad), false);
});

test('consent: granted only for the current consent version; an older decision asks again', () => {
    assert.equal(needsPrompt(undefined), true);
    assert.equal(isGranted({ consent: { decision: 'granted', version: CONSENT_VERSION } }), true);
    assert.equal(isGranted({ consent: { decision: 'declined', version: CONSENT_VERSION } }), false);
    assert.equal(isGranted({ consent: { decision: 'granted', version: CONSENT_VERSION - 1 } }), false);
    assert.equal(needsPrompt({ consent: { decision: 'declined', version: CONSENT_VERSION } }), false);
    assert.equal(needsPrompt({ consent: { decision: 'granted', version: CONSENT_VERSION - 1 } }), true);
});

test('isDue: first time, after the interval, and when the clock went backwards', () => {
    assert.equal(isDue(undefined, 100, 1000), true);
    assert.equal(isDue(950, 100, 1000), false);
    assert.equal(isDue(900, 100, 1000), true);
    assert.equal(isDue(2000, 100, 1000), true);
});

function harness({ endpoint = 'https://t.example', prefs = {}, respond } = {}) {
    let stored = prefs;
    const calls = [];
    let clock = 1_000_000_000_000;
    const fetch = async (url, init) => {
        calls.push({ url, init });
        return respond ? respond(url, init) : { ok: true, status: 200, arrayBuffer: async () => new ArrayBuffer(PROBE_BYTES) };
    };
    const t = createTelemetry({
        loadPrefs: () => stored, savePrefs: (p) => { stored = p; },
        collect: async () => ({ app: { version: '1.5.0' }, os: { platform: 'linux' } }),
        identity: () => ({ machineId: MID, username: 'alice' }),
        fetch, endpoint, now: () => clock,
    });
    return { t, calls, get prefs() { return stored; }, advance: (ms) => { clock += ms; } };
}

test('nothing is sent before consent, or when no endpoint is configured', async () => {
    const h = harness();
    assert.equal(await h.t.maybePing(), false);
    assert.equal(h.calls.length, 0);
    const none = harness({ endpoint: '', prefs: { telemetry: { consent: { decision: 'granted', version: CONSENT_VERSION } } } });
    assert.equal(none.t.available, false);
    assert.equal(await none.t.maybePing(), false);
    assert.equal(none.calls.length, 0);
    assert.equal((await none.t.describe()).needsPrompt, false);
});

test('an http endpoint is not accepted', () => {
    assert.equal(harness({ endpoint: 'http://t.example' }).t.available, false);
});

test('after consent: one ping per day, with a bandwidth probe, and the payload carries no raw ids', async () => {
    const h = harness();
    h.t.setConsent(true);
    assert.equal(await h.t.maybePing(), true);
    const ping = h.calls.find((c) => c.url.endsWith('/v1/ping'));
    assert.ok(h.calls.some((c) => c.url.endsWith('/v1/probe')));
    const body = JSON.parse(ping.init.body);
    assert.match(body.deviceId, /^[0-9a-f]{64}$/);
    assert.ok(body.network.downMbps);
    assert.ok(!ping.init.body.includes('alice') && !ping.init.body.includes(MID));
    const before = h.calls.length;
    assert.equal(await h.t.maybePing(), false);
    assert.equal(h.calls.length, before, 'a second ping the same day must not be sent');
    h.advance(PING_INTERVAL_MS + 1);
    assert.equal(await h.t.maybePing(), true);
});

test('a failed ping is not recorded, so it is retried', async () => {
    const h = harness({ respond: (url) => (url.endsWith('/v1/ping') ? { ok: false, status: 500 } : { ok: true, arrayBuffer: async () => new ArrayBuffer(PROBE_BYTES) }) });
    h.t.setConsent(true);
    assert.equal(await h.t.maybePing(), false);
    assert.equal(h.prefs.telemetry.lastPingAt, undefined);
});

test('a network error never throws', async () => {
    const h = harness({ respond: () => { throw new Error('offline'); } });
    h.t.setConsent(true);
    assert.equal(await h.t.maybePing(), false);
});

test('opting out stops pings and asks the server to forget the device', async () => {
    const h = harness();
    h.t.setConsent(true);
    h.t.setConsent(false);
    await new Promise((r) => setImmediate(r));
    assert.ok(h.calls.some((c) => c.url.endsWith('/v1/forget')));
    assert.equal(await h.t.maybePing(), false);
    assert.equal(h.prefs.telemetry.consent.decision, 'declined');
});

test('declining before ever granting sends nothing at all', async () => {
    const h = harness();
    h.t.setConsent(false);
    await new Promise((r) => setImmediate(r));
    assert.equal(h.calls.length, 0);
});

test('describe offers the prompt only while undecided', async () => {
    const h = harness();
    assert.equal((await h.t.describe()).needsPrompt, true);
    h.t.setConsent(false);
    assert.equal((await h.t.describe()).needsPrompt, false);
});

test('without a readable machine id a random fallback is created once and reused', async () => {
    let stored = { telemetry: { consent: { decision: 'granted', version: CONSENT_VERSION } } };
    const t = createTelemetry({
        loadPrefs: () => stored, savePrefs: (p) => { stored = p; }, collect: async () => ({}),
        identity: () => ({ machineId: undefined, username: 'u' }), fetch: async () => ({ ok: true }), endpoint: 'https://t.example',
    });
    const a = await t.describe();
    const fb = stored.telemetry.fallbackId;
    assert.match(fb, /^[0-9a-f]{32}$/);
    const b = await t.describe();
    assert.equal(a.payload.deviceId, b.payload.deviceId);
    assert.equal(stored.telemetry.fallbackId, fb);
    assert.equal(a.payload.idSource, 'random');
});

test('a probe response larger than expected is discarded, not buffered', async () => {
    const big = new ReadableStream({ start(c) { for (let i = 0; i < 8; i++) c.enqueue(new Uint8Array(PROBE_BYTES)); c.close(); } });
    const h = harness({ respond: (url) => (url.endsWith('/v1/probe') ? { ok: true, status: 200, body: big } : { ok: true, status: 200 }) });
    h.t.setConsent(true);
    await h.t.maybePing();
    const ping = JSON.parse(h.calls.find((c) => c.url.endsWith('/v1/ping')).init.body);
    assert.equal(ping.network.downMbps, undefined);
});
