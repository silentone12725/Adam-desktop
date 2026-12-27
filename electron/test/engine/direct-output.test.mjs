import test from 'node:test';
import assert from 'node:assert/strict';
import { DEVICE_PREF, PREF, TEXT, describe, fetchStatus, setEngineEnabled, syncToEngine } from '../../src/engine/direct-output.js';

const ENGINE = 'https://engine';

function fakeFetch(responses) {
    const calls = [];
    const f = async (url, init) => {
        calls.push({ url, init });
        const r = responses.shift();
        if (r instanceof Error) throw r;
        return { ok: r.ok ?? true, json: async () => r.body };
    };
    f.calls = calls;
    return f;
}

test('the saved choice is off by default and the key is the one the settings write', () => {
    assert.equal(PREF, 'direct-audio-output');
});

test('an engine that does not answer, or has no device layer, is shown as not available', () => {
    assert.deepEqual(describe(null), { subtitle: TEXT.unavailable, usable: false });
    assert.deepEqual(describe({ supported: false }), { subtitle: TEXT.unsupported, usable: false });
});

test('switched off it explains itself; switched on and idle it says what happens next', () => {
    const off = describe({ supported: true, enabled: false });
    assert.equal(off.usable, true);
    assert.match(off.subtitle, /Off: VLC plays it/);
    const on = describe({ supported: true, enabled: true, active: false });
    assert.match(on.subtitle, /^On\. Plays the next lossless track directly/);
    assert.doesNotMatch(on.subtitle, /exclusive/);
});

test('while playing it names the label, the format and the device, and warns about exclusive mode on Windows', () => {
    const d = describe({
        supported: true, enabled: true, active: true, backend: 'wasapi',
        label: 'exclusive, integer, native rate',
        negotiated: { rate: 96000, bits: 24, device: 'Speakers (USB DAC)', exclusive: true },
    });
    assert.match(d.subtitle, /Playing: exclusive, integer, native rate \(24-bit \/ 96 kHz\) on Speakers \(USB DAC\)\./);
    assert.match(d.subtitle, /other apps are silent/);
});

test('a fall back to VLC shows the engine\'s reason', () => {
    const d = describe({ supported: true, enabled: true, active: false, fallback_reason: 'the audio device is in use by another client' });
    assert.match(d.subtitle, /^VLC is playing this track: the audio device is in use by another client\./);
});

test('the status is read from GET and a failure is null, never a throw', async () => {
    const ok = fakeFetch([{ body: { supported: true } }]);
    assert.deepEqual(await fetchStatus(ENGINE, ok), { supported: true });
    assert.equal(ok.calls[0].url, `${ENGINE}/api/v1/audio/output`);
    assert.equal(await fetchStatus(ENGINE, fakeFetch([{ ok: false }])), null);
    assert.equal(await fetchStatus(ENGINE, fakeFetch([new Error('down')])), null);
});

test('switching on or off is a PUT with the flag, and a refusal is null', async () => {
    const f = fakeFetch([{ body: { enabled: true } }, { ok: false, body: {} }]);
    assert.deepEqual(await setEngineEnabled(ENGINE, true, f), { enabled: true });
    assert.equal(f.calls[0].init.method, 'PUT');
    assert.deepEqual(JSON.parse(f.calls[0].init.body), { enabled: true });
    assert.equal(await setEngineEnabled(ENGINE, true, f), null);
});

test('at start-up only a saved "on" reaches the engine', async () => {
    const f = fakeFetch([{ body: { enabled: true } }]);
    assert.equal(await syncToEngine(ENGINE, {}, f), null);
    assert.equal(await syncToEngine(ENGINE, { [PREF]: false }, f), null);
    assert.equal(f.calls.length, 0, 'off by default: the engine is not even asked');
    assert.deepEqual(await syncToEngine(ENGINE, { [PREF]: true }, f), { enabled: true });
    assert.equal(JSON.parse(f.calls[0].init.body).enabled, true);
});

test('the saved output device goes with the start-up switch, and a refused one falls back to the automatic choice', async () => {
    const f = fakeFetch([{ body: { enabled: true } }]);
    await syncToEngine(ENGINE, { [PREF]: true, [DEVICE_PREF]: 'dac' }, f);
    assert.deepEqual(JSON.parse(f.calls[0].init.body), { enabled: true, device_id: 'dac' });
    const gone = fakeFetch([{ ok: false }, { body: { enabled: true } }]);
    assert.deepEqual(await syncToEngine(ENGINE, { [PREF]: true, [DEVICE_PREF]: 'gone' }, gone), { enabled: true });
    assert.deepEqual(JSON.parse(gone.calls[1].init.body), { enabled: true });
    const off = fakeFetch([{ body: { enabled: false } }]);
    await syncToEngine(ENGINE, { [DEVICE_PREF]: 'dac' }, off);
    assert.deepEqual(JSON.parse(off.calls[0].init.body), { device_id: 'dac' });
});
