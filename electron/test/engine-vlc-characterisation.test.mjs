// Black-box characterisation of the lossless (VLC) state machine and of handleTrackChange, driven through the built
// bundle: what the page asks of the engine and what it makes MusicKit's audio element report.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, sent, play, song, until, sleep } from './helpers/app-page.mjs';

async function boot(t, opts = {}) {
    const page = fakePage(opts);
    const engine = fakeEngine(page, opts);
    t.after(async () => { page.g.adamClearSession?.(); page.win?.adamClearSession?.(); await sleep(20); page.stop(); });
    injectBundle(page);
    await until(() => page.mk.listeners.nowPlayingItemDidChange?.length);
    await sleep(50);
    const events = [];
    for (const type of ['playing', 'pause', 'waiting', 'timeupdate', 'volumechange', 'ended']) {
        page.audio.addEventListener(type, () => events.push(type));
    }
    return { page, engine, events };
}
const loads = (page) => sent(page, 'POST', /\/vlc\/load$/);
const volumes = (page) => sent(page, 'POST', /\/vlc\/volume$/);
async function lossless(t, opts) {
    const b = await boot(t, opts);
    await play(b.page, song('111'));
    await until(() => b.events.includes('playing') && b.page.audio.currentTime === 1);
    return b;
}

test('a lossless track opens a session, loads it in VLC and mirrors its position', async (t) => {
    const { page, engine } = await lossless(t);
    const [open] = sent(page, 'POST', /\/api\/v1\/playback$/);
    assert.equal(open.body.assetId, '111');
    assert.equal(open.body.capabilities.lossless, true);
    assert.deepEqual(loads(page)[0].body, { sessionId: 's1', assetId: '111', startMs: 0 });
    assert.equal(volumes(page)[0].body.volume, 100);
    assert.equal(page.audio.paused, false);
    engine.status.posMs = 42000;
    await until(() => page.audio.currentTime === 42);
});

test('pause and resume follow the states VLC reports', async (t) => {
    const { page, engine, events } = await lossless(t);
    engine.status.state = 'paused';
    await until(() => events.includes('pause'));
    assert.equal(page.audio.paused, true);
    events.length = 0;
    engine.status.state = 'playing';
    await until(() => page.audio.paused === false);
    await sleep(300);
    assert.ok(!events.includes('playing'), 'resuming from a pause does not announce playing a second time');
});

test('volume and mute on the audio element reach the engine, and the mixer is mirrored back', async (t) => {
    const { page, engine, events } = await lossless(t);
    page.audio.volume = 0.5;
    assert.equal(volumes(page).at(-1).body.volume, 50);
    assert.equal(page.store.get('_adam_vlc_volume') ?? [...page.store.values()].find((v) => v === '50'), '50');
    page.audio.muted = true;
    assert.equal(volumes(page).at(-1).body.volume, 0);
    assert.equal(page.audio.muted, true);
    page.audio.muted = false;
    assert.equal(volumes(page).at(-1).body.volume, 50);
    events.length = 0;
    await sleep(1600);
    engine.status.volume = 80;
    await until(() => page.audio.volume === 0.8);
    assert.ok(events.includes('volumechange'));
});

test('a premature end reloads from the reached position', async (t) => {
    const { page, engine } = await lossless(t);
    engine.status.posMs = 50000;
    await until(() => page.audio.currentTime === 50);
    engine.status.state = 'error';
    await until(() => loads(page).length === 2);
    assert.equal(loads(page)[1].body.startMs, 50000);
    assert.equal(loads(page)[1].body.sessionId, 's1');
});

test('the real end of the data does not reload', async (t) => {
    const { page, engine } = await lossless(t);
    engine.status.posMs = 179900;
    await until(() => page.audio.currentTime === 179.9);
    Object.assign(engine.status, { state: 'ended', eof: true });
    await sleep(700);
    assert.equal(loads(page).length, 1);
});

test('a track change releases the old session and stops VLC before an AAC track', async (t) => {
    const { page, engine } = await lossless(t);
    engine.codec = 'aac';
    await play(page, song('222'));
    await until(() => sent(page, 'POST', /\/vlc\/stop$/).length);
    await until(() => sent(page, 'DELETE', /\/api\/v1\/playback\/s1$/).length);
    await until(() => sent(page, 'GET', /\/api\/v1\/playback\/s2\/audio/).length);
    engine.status.posMs = 99000;
    await sleep(600);
    assert.notEqual(page.audio.currentTime, 99, 'the VLC poll no longer drives the element');
});

test('a VLC load failure releases the track and restores load()', async (t) => {
    const { page } = await boot(t);
    page.route('POST', /\/vlc\/load$/, () => new Response('no decoder', { status: 500 }));
    await play(page, song('111'));
    await until(() => page.logs.some(([m, s]) => m === 'error' && s.includes('VLC load: no decoder')));
    await sleep(50);
    assert.equal(Object.hasOwn(page.audio, 'load'), false);
});

test('a session the engine refuses is reported and nothing is loaded', async (t) => {
    const { page } = await boot(t);
    page.route('POST', /\/api\/v1\/playback$/, () => new Response('down', { status: 503 }));
    await play(page, song('111'));
    await until(() => page.logs.some(([m, s]) => m === 'error' && s.includes('Session 503')));
    assert.equal(loads(page).length, 0);
});

test('a superseded track change never loads its own session', async (t) => {
    const { page } = await boot(t);
    let release;
    const gate = new Promise((r) => { release = r; });
    page.route('POST', /\/api\/v1\/playback$/, async ({ body }) => {
        if (body.assetId === '111') await gate;
        return { sessionId: 'for-' + body.assetId, codec: 'alac', durationMs: 180000, capabilities: {} };
    });
    const first = play(page, song('111'));
    await until(() => sent(page, 'POST', /\/api\/v1\/playback$/).length === 1);
    const second = play(page, song('222'));
    await until(() => loads(page).length === 1);
    release();
    await Promise.all([first, second]);
    await until(() => sent(page, 'DELETE', /\/playback\/for-111$/).length);
    assert.deepEqual(loads(page).map((r) => r.body.assetId), ['222']);
});

test('the next lossless track is prepared as soon as VLC reports the length', async (t) => {
    const { page } = await boot(t);
    const [a, b] = [song('111'), song('222')];
    await play(page, a, [a, b]);
    await until(() => sent(page, 'POST', /\/api\/v1\/playback$/).some((r) => r.body.assetId === '222'));
    await sleep(100);
    await play(page, b, [a, b]);
    await until(() => loads(page).length === 2);
    assert.equal(sent(page, 'POST', /\/api\/v1\/playback$/).filter((r) => r.body.assetId === '222').length, 1, 'the prepared session is used');
    assert.equal(loads(page)[1].body.sessionId, 's2');
});

test('a live radio station plays through the radio route, without a playback session', async (t) => {
    const { page } = await boot(t);
    const station = { id: 'ra.1', type: 'stations', attributes: { name: 'Live', isLive: true, playParams: { id: 'ra.1', format: 'stream', stationHash: 'h' } } };
    await play(page, station);
    await until(() => sent(page, 'POST', /\/radio\/play$/).length);
    assert.deepEqual(sent(page, 'POST', /\/radio\/play$/)[0].body, { stationId: 'ra.1', stationHash: 'h', token: 'dev', mediaUserToken: 'mut' });
    assert.equal(sent(page, 'POST', /\/api\/v1\/playback$/).length, 0);
});

test('a null item is waited out and then ignored', async (t) => {
    const { page } = await boot(t);
    await play(page, null, []);
    await sleep(300);
    assert.equal(sent(page, 'POST', /\/api\/v1\/playback$/).length, 0);
});
