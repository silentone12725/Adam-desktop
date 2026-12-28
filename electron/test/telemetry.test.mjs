import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import {
    readMachineId, deriveIds, ramBucket, detectWm, windowsVersion, gpuSummary, configSummary, blurPath, bandwidthBucket, buildPing, pingIsSendable,
    isGranted, needsPrompt, isDue, createTelemetry, solvePow, parseChallenge, leadingZeroBits, POW_MAX_BITS, levelOf, CONSENT_VERSION, PING_INTERVAL_MS, PROBE_BYTES,
} from '../telemetry.mjs';

const hex64 = (c) => c.repeat(64);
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

const CHALLENGE = `1700000000.8.${'a'.repeat(32)}.${'b'.repeat(64)}`;
const challengeReply = (bits = 8, challenge = CHALLENGE) => ({ ok: true, status: 200, json: async () => ({ challenge, bits }) });

function harness({ endpoint = 'https://t.example', prefs = {}, respond, challenge, userAgent } = {}) {
    let stored = prefs;
    const calls = [];
    let clock = 1_000_000_000_000;
    const fetch = async (url, init) => {
        calls.push({ url, init });
        if (url.endsWith('/v1/challenge')) return challenge ?? challengeReply();
        return respond ? respond(url, init) : { ok: true, status: 200, arrayBuffer: async () => new ArrayBuffer(PROBE_BYTES) };
    };
    const t = createTelemetry({
        loadPrefs: () => stored, savePrefs: (p) => { stored = p; },
        collect: async () => ({ app: { version: '1.5.0' }, os: { platform: 'linux' } }),
        identity: () => ({ machineId: MID, username: 'alice' }),
        fetch, endpoint, now: () => clock, userAgent,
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

// ── levels: Standard and Minimal ─────────────────────────────────────────────

const FULL_INPUT = () => ({
    ...deriveIds({ machineId: MID, username: 'alice' }),
    app: { version: '1.5.0', channel: 'nightly', installKind: 'appimage' },
    os: { platform: 'linux', release: '6.7.1-arch1', arch: 'x64', distro: 'arch 2026', desktop: 'KDE', sessionType: 'wayland' },
    cpu: { model: 'AMD Ryzen 7 5800X 8-Core Processor', cores: 16 },
    memory: { ramGB: '16' },
    gpu: { vendor: 'AMD' },
    display: { count: 2, width: 2560, height: 1440, scale: 1.25 },
    runtime: { electron: '43.1.0', chromium: '140.0.1' },
    engine: { mode: 'lossless' },
    network: { downMbps: '25-100' },
    locale: { language: 'en-US' },
});

test('a ping is Standard unless asked otherwise, and says so', () => {
    for (const ping of [buildPing(FULL_INPUT()), buildPing(FULL_INPUT(), 'standard'), buildPing(FULL_INPUT(), 'anything-else')]) {
        assert.equal(ping.level, 'standard');
        assert.match(ping.userId, /^[0-9a-f]{64}$/);
        assert.equal(ping.network.downMbps, '25-100');
        assert.equal(ping.locale.language, 'en-US');
        assert.equal(ping.app.installKind, 'appimage');
    }
});

test('Minimal is Standard without the user id, the speed, the language and the install type, and nothing else (settings included)', () => {
    const min = buildPing(FULL_INPUT(), 'minimal');
    assert.equal(min.level, 'minimal');
    assert.deepEqual(Object.keys(min).sort(), ['app', 'config', 'consentVersion', 'cpu', 'deviceId', 'display', 'engine', 'gpu', 'idSource', 'level', 'memory', 'os', 'runtime', 'schema'].sort());
    assert.deepEqual(min.app, { version: '1.5.0', channel: 'nightly' });
    assert.deepEqual(min.os, { platform: 'linux', release: '6.7.1-arch1', arch: 'x64', distro: 'arch 2026', desktop: 'KDE', sessionType: 'wayland' });
    assert.deepEqual(min.cpu, { model: 'AMD Ryzen 7 5800X 8-Core Processor', cores: 16 });
    assert.deepEqual(min.memory, { ramGB: '16' });
    assert.deepEqual(min.gpu, { vendor: 'AMD' });
    assert.deepEqual(min.display, { count: 2, width: 2560, height: 1440, scale: 1.25 });
    assert.deepEqual(min.runtime, { electron: '43.1.0', chromium: '140.0.1' });
    assert.deepEqual(min.engine, { mode: 'lossless' });
    const std = buildPing(FULL_INPUT(), 'standard');
    for (const k of ['cpu', 'memory', 'gpu', 'display', 'runtime', 'engine', 'os', 'config', 'deviceId', 'idSource']) assert.deepEqual(min[k], std[k], k);
    const text = JSON.stringify(min);
    assert.ok(!text.includes('userId') && !text.includes('downMbps') && !text.includes('language') && !text.includes('installKind'));
});

test('Minimal still drops malformed values and cannot be widened by extra input', () => {
    const input = { ...FULL_INPUT(), email: 'a@b.c', app: { version: '../x', channel: 'nightly', installKind: 'appimage' } };
    const min = buildPing(input, 'minimal');
    assert.equal(min.email, undefined);
    assert.deepEqual(min.app, { channel: 'nightly' });
});

test('a Minimal ping is sendable without a user id; a Standard one is not', () => {
    assert.equal(pingIsSendable(buildPing({ ...FULL_INPUT(), userId: undefined }, 'minimal')), true);
    assert.equal(pingIsSendable(buildPing({ ...FULL_INPUT(), userId: undefined }, 'standard')), false);
    assert.equal(pingIsSendable(buildPing({ ...FULL_INPUT(), deviceId: undefined }, 'minimal')), false);
});

test('levelOf: the granted level, Standard for an older grant without one, nothing otherwise', () => {
    const ok = (extra) => ({ consent: { decision: 'granted', version: CONSENT_VERSION, ...extra } });
    assert.equal(levelOf(ok({ level: 'minimal' })), 'minimal');
    assert.equal(levelOf(ok({ level: 'standard' })), 'standard');
    assert.equal(levelOf(ok({})), 'standard');
    assert.equal(levelOf(ok({ level: 'bogus' })), 'standard');
    assert.equal(levelOf({ consent: { decision: 'declined', version: CONSENT_VERSION } }), undefined);
    assert.equal(levelOf({ consent: { decision: 'granted', version: CONSENT_VERSION - 1, level: 'minimal' } }), undefined);
    assert.equal(levelOf(undefined), undefined);
});

test('setConsent refuses anything but true, false, "standard" and "minimal"', async () => {
    const h = harness();
    for (const bad of ['full', 'MINIMAL', 1, 0, null, undefined, {}, []]) assert.equal(await h.t.setConsent(bad), false, String(bad));
    assert.equal(h.prefs.telemetry, undefined, 'nothing is recorded');
    assert.equal(h.calls.length, 0);
    for (const good of [true, false, 'standard', 'minimal']) assert.equal(await h.t.setConsent(good), true, String(good));
});

test('true stands for Standard, and the level is recorded beside the decision', async () => {
    const h = harness();
    await h.t.setConsent(true);
    assert.deepEqual([h.prefs.telemetry.consent.decision, h.prefs.telemetry.consent.level], ['granted', 'standard']);
    await h.t.setConsent('minimal');
    assert.deepEqual([h.prefs.telemetry.consent.decision, h.prefs.telemetry.consent.level], ['granted', 'minimal']);
    await h.t.setConsent(false);
    assert.equal(h.prefs.telemetry.consent.decision, 'declined');
    assert.equal(h.prefs.telemetry.consent.level, undefined);
});

test('a Minimal ping has no user id and makes no speed-probe request', async () => {
    const h = harness();
    await h.t.setConsent('minimal');
    assert.equal(await h.t.maybePing(), true);
    assert.ok(!h.calls.some((c) => c.url.endsWith('/v1/probe')), 'no probe');
    const sent = JSON.parse(h.calls.find((c) => c.url.endsWith('/v1/ping')).init.body);
    assert.equal(sent.level, 'minimal');
    assert.equal(sent.userId, undefined);
    assert.equal(sent.network, undefined);
    assert.equal(sent.locale, undefined);
    assert.match(sent.deviceId, /^[0-9a-f]{64}$/);
    assert.equal(sent.os.platform, 'linux');
    assert.ok(!JSON.stringify(sent).includes('alice') && !JSON.stringify(sent).includes(MID));
});

test('a Standard ping still probes and carries the user id and level', async () => {
    const h = harness();
    await h.t.setConsent('standard');
    await h.t.maybePing();
    assert.ok(h.calls.some((c) => c.url.endsWith('/v1/probe')));
    const sent = JSON.parse(h.calls.find((c) => c.url.endsWith('/v1/ping')).init.body);
    assert.equal(sent.level, 'standard');
    assert.match(sent.userId, /^[0-9a-f]{64}$/);
    assert.ok(sent.network.downMbps);
});

test('a grant stored before levels existed sends the Standard payload', async () => {
    const h = harness({ prefs: { telemetry: { consent: { decision: 'granted', version: CONSENT_VERSION } } } });
    assert.equal(await h.t.maybePing(), true);
    const sent = JSON.parse(h.calls.find((c) => c.url.endsWith('/v1/ping')).init.body);
    assert.equal(sent.level, 'standard');
    assert.ok(sent.userId);
});

test('going from Standard to Minimal forgets the device first, then a Minimal ping goes out the same day', async () => {
    const h = harness();
    await h.t.setConsent('standard');
    assert.equal(await h.t.maybePing(), true);
    const before = h.calls.length;
    assert.equal(await h.t.maybePing(), false, 'already pinged today');
    await h.t.setConsent('minimal');
    const forgetAt = h.calls.findIndex((c, i) => i >= before && c.url.endsWith('/v1/forget'));
    assert.ok(forgetAt >= 0, 'asked the server to delete the standard data');
    assert.equal(await h.t.maybePing(), true, 'the level change makes a ping due');
    const pingAt = h.calls.findIndex((c, i) => i > forgetAt && c.url.endsWith('/v1/ping'));
    assert.ok(pingAt > forgetAt, 'the delete is finished before the minimal ping is sent');
    assert.equal(JSON.parse(h.calls[pingAt].init.body).level, 'minimal');
});

test('going from Minimal to Standard does not forget, and makes a Standard ping due at once', async () => {
    const h = harness();
    await h.t.setConsent('minimal');
    await h.t.maybePing();
    const before = h.calls.length;
    await h.t.setConsent('standard');
    assert.ok(!h.calls.slice(before).some((c) => c.url.endsWith('/v1/forget')));
    assert.equal(await h.t.maybePing(), true);
    assert.equal(JSON.parse(h.calls.filter((c) => c.url.endsWith('/v1/ping')).at(-1).init.body).level, 'standard');
});

test('choosing the level that is already set changes nothing and sends nothing', async () => {
    const h = harness();
    await h.t.setConsent('minimal');
    await h.t.maybePing();
    const sentAt = h.prefs.telemetry.lastPingAt;
    const before = h.calls.length;
    await h.t.setConsent('minimal');
    assert.equal(h.calls.length, before);
    assert.equal(h.prefs.telemetry.lastPingAt, sentAt);
    assert.equal(await h.t.maybePing(), false);
});

test('opting out from Minimal forgets as well', async () => {
    const h = harness();
    await h.t.setConsent('minimal');
    await h.t.setConsent(false);
    assert.ok(h.calls.some((c) => c.url.endsWith('/v1/forget')));
    assert.equal(await h.t.maybePing(), false);
});

test('describe reports the level and both payloads, with the current level first', async () => {
    const h = harness();
    let d = await h.t.describe();
    assert.equal(d.level, null);
    assert.equal(d.payload.level, 'standard', 'undecided shows what Standard would send');
    assert.equal(d.payloads.minimal.level, 'minimal');
    assert.equal(d.payloads.minimal.userId, undefined);
    assert.ok(d.payloads.standard.userId);
    await h.t.setConsent('minimal');
    d = await h.t.describe();
    assert.equal(d.level, 'minimal');
    assert.equal(d.payload.level, 'minimal');
    assert.equal(d.decision, 'granted');
    assert.ok(!h.calls.some((c) => c.url.endsWith('/v1/probe')), 'describing never probes');
});

// ── Upgrade path: nobody who updates from an older Adam has a recorded decision, so everyone is asked once ─────

// A prefs file as an older release wrote it: plenty of unrelated settings and no "telemetry" key at all.
const OLD_PREFS = Object.freeze({
    glassBlur: 20, glassOpacity: 0.07, bgBlur: 18, zoomFactor: 1, themeMode: 'blur', themeVersion: 3, signedIn: true,
    persistLimitMB: 2048, persistTTLDays: 30, prewarmLimitMB: 256, launchAtLogin: false, startMinimized: false,
    themePresets: [{ name: 'mine', palette: { accent: '#fc3c44' } }], winAcrylic: { material: 'acrylic', tint: 0.4 },
});
const CURRENT = (extra = {}) => ({ decision: 'granted', version: CONSENT_VERSION, decidedAt: 1, ...extra });

async function describeWith(prefs, opts = {}) {
    return (await harness({ prefs: structuredClone(prefs), ...opts }).t.describe());
}

test('upgrade: an old prefs file with many settings and no telemetry key is asked', async () => {
    const d = await describeWith(OLD_PREFS);
    assert.equal(d.available, true);
    assert.equal(d.needsPrompt, true);
    assert.equal(d.decision, null);
    assert.equal(d.level, null);
});

test('upgrade: only a fallback id (written before any decision) still counts as undecided', async () => {
    const d = await describeWith({ ...OLD_PREFS, telemetry: { fallbackId: 'ab'.repeat(16) } });
    assert.equal(d.needsPrompt, true);
    assert.equal(d.decision, null);
});

test('upgrade: a ping time or probe bucket without a decision does not count as consent', async () => {
    const h = harness({ prefs: { ...OLD_PREFS, telemetry: { lastPingAt: 5, lastProbeAt: 5, lastBucket: '25-100' } } });
    assert.equal((await h.t.describe()).needsPrompt, true);
    assert.equal(await h.t.maybePing(), false);
    assert.equal(h.calls.length, 0, 'nothing is sent without a recorded decision');
});

test('upgrade: a decision recorded under an older consent version asks again, and sends nothing meanwhile', async () => {
    for (const decision of ['granted', 'declined']) {
        const h = harness({ prefs: { ...OLD_PREFS, telemetry: { consent: { decision, level: 'standard', version: CONSENT_VERSION - 1, decidedAt: 1 } } } });
        const d = await h.t.describe();
        assert.equal(d.needsPrompt, true, decision);
        assert.equal(d.level, null, 'an old grant is not honoured for the new field set');
        assert.equal(await h.t.maybePing(), false, decision);
        assert.equal(h.calls.length, 0, decision);
    }
});

test('upgrade: a decision from a different (newer) consent version also asks, so a downgrade cannot reuse it', async () => {
    const d = await describeWith({ telemetry: { consent: CURRENT({ version: CONSENT_VERSION + 1 }) } });
    assert.equal(d.needsPrompt, true);
});

test('upgrade: every current decision is respected and not asked again', async () => {
    for (const consent of [
        CURRENT({ level: 'standard' }), CURRENT({ level: 'minimal' }),
        CURRENT(), // a grant stored before levels existed counts as full
        CURRENT({ decision: 'declined' }),
    ]) {
        const d = await describeWith({ ...OLD_PREFS, telemetry: { consent } });
        assert.equal(d.needsPrompt, false, JSON.stringify(consent));
    }
});

test('upgrade: with no endpoint configured nobody is asked, whatever the prefs say', async () => {
    for (const telemetry of [undefined, { fallbackId: 'x' }, { consent: CURRENT({ version: CONSENT_VERSION - 1 }) }]) {
        const d = await describeWith({ ...OLD_PREFS, ...(telemetry ? { telemetry } : {}) }, { endpoint: '' });
        assert.equal(d.available, false);
        assert.equal(d.needsPrompt, false);
    }
});

test('upgrade: answering the first prompt keeps every unrelated setting', async () => {
    const h = harness({ prefs: structuredClone(OLD_PREFS) });
    await h.t.setConsent('minimal');
    for (const [k, v] of Object.entries(OLD_PREFS)) assert.deepEqual(h.prefs[k], v, k);
    assert.equal((await h.t.describe()).needsPrompt, false);
    assert.equal(h.prefs.telemetry.consent.level, 'minimal');
});

test('upgrade: bumping CONSENT_VERSION is what re-asks (the field set is versioned, not the app version)', () => {
    assert.ok(Number.isInteger(CONSENT_VERSION) && CONSENT_VERSION >= 1);
    assert.equal(needsPrompt({ consent: CURRENT({ version: CONSENT_VERSION - 1 }) }), true);
    assert.equal(needsPrompt({ consent: CURRENT() }), false);
});

// ── proof of work and the collector protocol ────────────────────────────────────

test('solvePow finds a counter whose hash meets the difficulty, and the work is bound to the device id', async () => {
    for (const bits of [8, 12]) {
        const counter = await solvePow({ challenge: CHALLENGE, deviceId: hex64('a'), bits });
        const digest = crypto.createHash('sha256').update(`${CHALLENGE}:${hex64('a')}:${counter}`).digest();
        assert.ok(leadingZeroBits(digest) >= bits, `${bits} bits`);
        const other = crypto.createHash('sha256').update(`${CHALLENGE}:${hex64('b')}:${counter}`).digest();
        if (bits === 12) assert.ok(leadingZeroBits(other) < bits || counter === 0, 'a solution for one device is not one for another (overwhelmingly)');
    }
});

test('solvePow works in slices and yields between them so the main thread is never blocked for long', async () => {
    let yields = 0;
    const counter = await solvePow({ challenge: CHALLENGE, deviceId: hex64('a'), bits: 12, slice: 100, yieldTurn: async () => { yields++; } });
    assert.ok(Number.isInteger(counter));
    assert.ok(yields >= 1, `yielded ${yields} times`);
    assert.equal(yields, Math.floor(counter / 100), 'one yield per finished slice');
});

test('solvePow gives up when the time budget runs out and refuses difficulties outside the allowed range', async () => {
    let t = 0;
    const result = await solvePow({ challenge: CHALLENGE, deviceId: hex64('a'), bits: 24, maxMs: 50, slice: 10, now: () => (t += 20), yieldTurn: async () => {} });
    assert.equal(result, null);
    for (const bits of [7, 25, 1.5, NaN, '12', undefined]) {
        assert.equal(await solvePow({ challenge: CHALLENGE, deviceId: hex64('a'), bits }), null, String(bits));
    }
    assert.equal(POW_MAX_BITS, 24);
});

test('parseChallenge accepts only the exact shape and a sane difficulty', () => {
    assert.deepEqual(parseChallenge({ challenge: CHALLENGE, bits: 18 }), { challenge: CHALLENGE, bits: 18 });
    for (const bad of [null, 'x', {}, { challenge: CHALLENGE }, { challenge: CHALLENGE, bits: 30 }, { challenge: CHALLENGE, bits: 4 },
        { challenge: CHALLENGE, bits: '18' }, { challenge: 'abc', bits: 18 }, { challenge: CHALLENGE + 'x', bits: 18 },
        { challenge: CHALLENGE.toUpperCase(), bits: 18 }, { challenge: 5, bits: 18 }]) {
        assert.equal(parseChallenge(bad), null, JSON.stringify(bad));
    }
});

test('a ping asks for a challenge first, solves it for this device, and sends the proof with the app headers', async () => {
    const h = harness({ prefs: { telemetry: { consent: { decision: 'granted', level: 'minimal', version: CONSENT_VERSION } } }, userAgent: 'Adam/1.5.0 telemetry' });
    assert.equal(await h.t.maybePing(), true);
    const urls = h.calls.map((c) => c.url.replace('https://t.example', ''));
    assert.deepEqual(urls, ['/v1/challenge', '/v1/ping'], 'minimal: no probe');
    const [chal, ping] = h.calls;
    assert.equal(chal.init.headers['x-adam-telemetry'], '1');
    assert.equal(chal.init.headers['user-agent'], 'Adam/1.5.0 telemetry');
    assert.equal(ping.init.headers['content-type'], 'application/json');
    assert.equal(ping.init.headers['x-adam-telemetry'], '1');
    const body = JSON.parse(ping.init.body);
    assert.equal(body.pow.challenge, CHALLENGE);
    const digest = crypto.createHash('sha256').update(`${CHALLENGE}:${body.deviceId}:${body.pow.counter}`).digest();
    assert.ok(leadingZeroBits(digest) >= 8);
    assert.ok(!JSON.stringify(h.t.describe ? await h.t.describe() : {}).includes('"pow"'), 'the proof is not part of the data shown to the user');
});

test('no challenge, a bad challenge or an absurd difficulty means no ping, never a throw or a hang', async () => {
    const granted = { telemetry: { consent: { decision: 'granted', level: 'minimal', version: CONSENT_VERSION } } };
    for (const reply of [{ ok: false, status: 503 }, { ok: true, json: async () => ({ challenge: 'x', bits: 8 }) }, challengeReply(40), { ok: true, json: async () => { throw new Error('bad json'); } }]) {
        const h = harness({ prefs: structuredClone(granted), challenge: reply });
        assert.equal(await h.t.maybePing(), false);
        assert.ok(!h.calls.some((c) => c.url.endsWith('/v1/ping')), 'nothing posted');
        assert.equal(h.prefs.telemetry.lastPingAt, undefined, 'it will be tried again');
    }
});

test('a refusal from the collector (daily limit, pause, proof rejected) is just a failed attempt', async () => {
    for (const status of [403, 429, 503]) {
        const h = harness({ prefs: { telemetry: { consent: { decision: 'granted', level: 'minimal', version: CONSENT_VERSION } } },
            respond: (url) => (url.endsWith('/v1/ping') ? { ok: false, status } : { ok: true }) });
        assert.equal(await h.t.maybePing(), false, String(status));
        assert.equal(h.prefs.telemetry.lastPingAt, undefined);
    }
});

test('forget carries the app headers too', async () => {
    const h = harness({ prefs: { telemetry: { consent: { decision: 'granted', level: 'standard', version: CONSENT_VERSION } } } });
    await h.t.forget();
    const c = h.calls.find((x) => x.url.endsWith('/v1/forget'));
    assert.equal(c.init.headers['x-adam-telemetry'], '1');
    assert.equal(c.init.headers['content-type'], 'application/json');
});

test('opting out while the ping is being prepared drops the ping and deletes nothing that was never written', async () => {
    let h;
    let optOut;
    // The challenge request is where the app waits on the network: the user opts out during it.
    h = harness({ challenge: undefined });
    h.t.setConsent(true);
    const realCalls = h.calls;
    const original = h.calls.push.bind(h.calls);
    realCalls.push = (c) => { if (c.url.endsWith('/v1/challenge')) optOut = h.t.setConsent(false); return original(c); };
    assert.equal(await h.t.maybePing(), false);
    await optOut;
    assert.equal(realCalls.filter((c) => c.url.endsWith('/v1/ping')).length, 0, 'no ping may be sent after the opt-out');
    assert.ok(realCalls.some((c) => c.url.endsWith('/v1/forget')), 'the opt-out still asks the server to forget');
    assert.equal(h.prefs.telemetry.consent.decision, 'declined');
});

test('opting out while the ping request is in flight asks the server to delete the row it just wrote', async () => {
    let h;
    let optOut;
    h = harness({
        respond: (url) => {
            if (url.endsWith('/v1/ping')) optOut = h.t.setConsent(false); // the decision is made while the POST is outstanding
            return { ok: true, status: 200, arrayBuffer: async () => new ArrayBuffer(PROBE_BYTES) };
        },
    });
    h.t.setConsent(true);
    assert.equal(await h.t.maybePing(), false, 'a ping that raced an opt-out does not count as sent');
    await optOut;
    const forgets = h.calls.filter((c) => c.url.endsWith('/v1/forget'));
    assert.ok(forgets.length >= 1);
    assert.equal(h.prefs.telemetry.lastPingAt, undefined, 'no "last sent" time is recorded');
});

test('XDG_CURRENT_DESKTOP values with a colon (ubuntu:GNOME) are kept', () => {
    const ping = buildPing({ ...deriveIds({ machineId: MID, username: 'u' }), os: { platform: 'linux', desktop: 'ubuntu:GNOME' } });
    assert.equal(ping.os.desktop, 'ubuntu:GNOME');
    assert.equal(buildPing({ ...deriveIds({ machineId: MID, username: 'u' }), os: { desktop: '../etc' } }).os.desktop, undefined);
});

test('detectWm names the compositor from the environment, Linux only', () => {
    assert.equal(detectWm({ HYPRLAND_INSTANCE_SIGNATURE: 'x', XDG_CURRENT_DESKTOP: 'Hyprland' }), 'Hyprland');
    assert.equal(detectWm({ SWAYSOCK: '/run/sway.sock', XDG_CURRENT_DESKTOP: 'sway' }), 'sway');
    assert.equal(detectWm({ XDG_CURRENT_DESKTOP: 'KDE' }), 'KWin');
    assert.equal(detectWm({ XDG_CURRENT_DESKTOP: 'ubuntu:GNOME' }), 'Mutter');
    assert.equal(detectWm({ DESKTOP_SESSION: 'bspwm' }), 'bspwm');
    assert.equal(detectWm({ DESKTOP_SESSION: '/usr/share/xsessions/../evil' }), undefined);
    assert.equal(detectWm({}), undefined);
    assert.equal(detectWm({ SWAYSOCK: 'x' }, 'win32'), undefined);
});

test('a window manager name travels in the os section and nothing odd does', () => {
    const ok = buildPing({ os: { platform: 'linux', wm: 'Hyprland' } }, 'standard');
    assert.equal(ok.os.wm, 'Hyprland');
    assert.equal(buildPing({ os: { platform: 'linux', wm: '<script>' } }, 'standard').os.wm, undefined);
});

test('configSummary reduces settings to on/off, names and coarse levels, and drops everything else', () => {
    const c = configSummary({ 'lossless-enabled': true, 'streaming-quality': 'lossless', 'crossfade-mode': 'auto', themeMode: 'blur', artTheme: false,
        bgBlur: 40, glassOpacity: 0.5, zoomFactor: 1.25, launchAtLogin: true, winAcrylic: { material: 'mica' }, 'crossfade-sec': 6,
        persistLimitMB: 20000, persistTTLDays: 3, 'dl-quality': 'alac', 'dl-artwork-size': 1200, 'explicit-enabled': false,
        'download-album-folder': '/home/me/x', 'ffmpeg-path': '/usr/bin/ffmpeg', 'dl-filename-track': '{artist}' }, 'win32', undefined,
    { discord: true, lastfm: false, listenbrainz: true });
    assert.deepEqual({ ...c }, { ...c, lossless: 'on', quality: 'lossless', crossfade: 'auto', theme: 'blur', artTheme: 'off', blur: 'high', glassOpacity: 'mid', zoom: 'larger',
        launchAtLogin: 'on', acrylic: 'mica', crossfadeLength: 'mid', cacheSize: 'high', cacheTtl: 'low', dlQuality: 'alac', dlArtSize: '1200', explicit: 'off',
        discord: 'on', lastfm: 'off', listenbrainz: 'on' });
    const text = JSON.stringify(buildPing({ config: c }, 'standard').config);
    assert.ok(!text.includes('/home') && !text.includes('ffmpeg') && !text.includes('artist'));
    assert.equal(configSummary({ themeMode: '../x/y' }).theme, undefined);
    assert.equal(configSummary({ bgBlur: 0 }).blur, 'off');
    assert.equal(configSummary({}, 'linux').acrylic, undefined);
    assert.equal(configSummary({ 'lossless-enabled': 'yes' }).lossless, undefined);
});

test('settings are part of both levels', () => {
    const input = { config: { lossless: 'on', blur: 'mid', blurPath: 'kde-native' } };
    assert.deepEqual(buildPing(input, 'standard').config, { lossless: 'on', blur: 'mid', blurPath: 'kde-native' });
    assert.deepEqual(buildPing(input, 'minimal').config, { lossless: 'on', blur: 'mid', blurPath: 'kde-native' });
    assert.equal(buildPing({ config: { blurPath: '/home/me' } }, 'minimal').config.blurPath, undefined);
});

test('blurPath follows the same precedence as the window setup', () => {
    const L = { platform: 'linux' };
    assert.equal(blurPath({ ...L, hyprland: true, softBlur: true }), 'hyprland-wallpaper');
    assert.equal(blurPath({ ...L, desktop: 'GNOME', softBlur: true }), 'gnome-wallpaper');
    assert.equal(blurPath({ ...L, desktop: 'sway', softBlur: true }), 'screenshot');
    assert.equal(blurPath({ ...L, desktop: 'KDE', kde: true }), 'kde-native');
    assert.equal(blurPath({ ...L, desktop: 'KDE', kde: true, wayland: true }), 'kde-wayland');
    assert.equal(blurPath({ ...L, desktop: 'KDE', kde: true, softBlur: true }), 'screenshot');
    assert.equal(blurPath({ platform: 'win32', acrylicKind: 'composition' }), 'acrylic-system');
    assert.equal(blurPath({ platform: 'win32', acrylicKind: 'accent' }), 'acrylic-accent');
    assert.equal(blurPath({ ...L, desktop: 'i3' }), 'none');
    assert.equal(configSummary({}, 'linux', { desktop: 'KDE', kde: true }).blurPath, 'kde-native');
    assert.equal(configSummary({}, 'linux').blurPath, undefined);
});

test('windowsVersion names the product and build from os.release(), and ignores anything else', () => {
    assert.equal(windowsVersion('10.0.26100'), 'windows 11 26100');
    assert.equal(windowsVersion('10.0.22000'), 'windows 11 22000');
    assert.equal(windowsVersion('10.0.19045'), 'windows 10 19045');
    for (const bad of ['6.7.1-arch1', '6.1.7601', '', undefined, null, '10.0.abc']) assert.equal(windowsVersion(bad), undefined);
});

test('gpuSummary reports an integrated and a discrete GPU separately, vendor being the one doing the work', () => {
    assert.deepEqual(gpuSummary([{ vendor: 'Intel', kind: 'integrated' }, { vendor: 'NVIDIA', kind: 'discrete' }]),
        { vendor: 'NVIDIA', igpu: 'Intel', dgpu: 'NVIDIA' });
    assert.deepEqual(gpuSummary([{ vendor: 'AMD', kind: 'integrated' }]), { vendor: 'AMD', igpu: 'AMD' });
    assert.deepEqual(gpuSummary([{ vendor: 'NVIDIA', kind: 'discrete' }]), { vendor: 'NVIDIA', dgpu: 'NVIDIA' });
    assert.deepEqual(gpuSummary([{ vendor: 'Other', kind: 'unknown' }]), { vendor: 'Other' });
    for (const none of [undefined, null, [], 'x', [{}], [{ vendor: '' , kind: 'discrete' }]]) assert.equal(gpuSummary(none), undefined);
});
