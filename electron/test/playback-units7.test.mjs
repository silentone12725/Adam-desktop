// The playback handler on a page: the AAC (MSE) path with its gapless, crossfade, seek and recovery events, pre-warmed
// sessions, the click-time direct play, and the lossless player's intent handling.
import { fakeAudioParam } from './helpers/fake-audio-param.mjs';
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { live, mod } from './helpers/unit.mjs';
import { sent, song, until, sleep } from './helpers/app-page.mjs';

const app = await live({ engine: { codec: 'aac', durationMs: 100_000 }, setup(page) {
    page.route('GET', /\/api\/v1\/lyrics\//, () => new Response('', { status: 404 }));
    page.route('GET', /\/playback\/s\d+\/audio/, () => new Response(new Uint8Array(4)));
} });
const { page, engine, shared } = app;
const { document, mk } = page;
after(async () => { page.win?.adamClearSession?.(); await sleep(20); app.stop(); });
const core = await mod('core-playback');
const prewarm = await mod('prewarm-state');
const xf = await mod('crossfade');
const sound = await mod('sound-check');
// Crossfade fades through a gain node, so there has to be a Web Audio graph.
const node = () => ({ connect() {}, disconnect() {}, gain: fakeAudioParam() });
window.AudioContext = class {
    constructor() { this.state = 'running'; this.destination = {}; }
    get currentTime() { return performance.now() / 1000; }
    resume() { return Promise.resolve(); }
    createMediaElementSource() { return node(); }
    createGain() { return node(); }
    createAnalyser() { return { ...node(), fftSize: 64, getFloatTimeDomainData: (b) => b.fill(0.5) }; }
};
const level = () => sound._audioFadeGain?.gain.value ?? 1;
const audio = () => document.getElementById('apple-music-player');
const opens = () => sent(page, 'POST', /\/api\/v1\/playback$/);
const deleted = (id) => sent(page, 'DELETE', new RegExp(`/playback/${id}$`)).length;
const warm = (id, sessionId, codec = 'aac') => ({ adamId: id, sess: { sessionId, codec, durationMs: 100_000, capabilities: {} } });

await until(() => mk.listeners.nowPlayingItemDidChange?.length);
await sleep(50);

async function playTrack(id, extra) {
    const item = song(id, extra);
    mk.queue.items = [item, song('900000002')]; mk.queue.position = 0; mk.nowPlayingItem = item;
    shared._streamingQuality = 'high-quality';
    const ok = await core.handleTrackChange(mk);
    await sleep(60);
    return ok;
}

test('an AAC track: the element shows our play state, seeks are ours, the end advances the queue', async () => {
    await playTrack('900000001');
    const el = audio(), sb = shared._activeSb;
    assert.equal(el.paused, false);
    el.pause();
    assert.equal(el.paused, true);
    shared._msePaused = false;
    el.readyState = 1;
    sb.buffered = { length: 1, start: () => 2, end: () => 50 };
    el.dispatch('loadedmetadata');
    assert.equal(el.currentTime, 2, 'playback starts where the data does');
    shared._ourSeekPending = true; shared._ourSeekTarget = 10;
    el.dispatch('seeking');
    assert.equal(shared._ourSeekPending, false);
    sb.dispatch('error');
    assert.ok(page.logs.some(([m, t]) => m === 'error' && t.includes('SourceBuffer error')));
    let next = 0; const real = shared._adamNextRef;
    shared._adamNextRef = async () => { next++; };
    shared._allowCDNTransition = true;
    el.dispatch('ended');
    shared._allowCDNTransition = false;
    el.dispatch('ended');
    assert.equal(next, 1);
    shared._adamNextRef = real;
});

test('near the end the next stream is opened early and the tail is faded as the settings say', async () => {
    const run = async ({ mode, analysis, queue, repeat = 0, preserve = false, plan }) => {
        xf._xfSetMode('off');
        await playTrack('900000001');
        xf._xfSetMode(mode); xf._xfSetManualSec(3);
        const el = audio();
        shared._audioAnalysis = analysis ?? null;
        shared._xfPreserveGapless = preserve;
        shared._xfSkipNextFadeIn = false;
        mk.repeatMode = repeat;
        if (queue) { mk.queue.items = queue; mk.nowPlayingItem = queue[0]; }
        if (plan) await plan();
        if (sound._audioFadeGain) sound._audioFadeGain.gain.value = 1;
        el.duration = 100; el.volume = 1;
        el._time = 10; el.dispatch('timeupdate');
        assert.equal(level(), 1, 'nothing fades early');
        el._time = 99; el.dispatch('timeupdate'); el.dispatch('timeupdate');
        await sleep(400);
        assert.equal(el.volume, 1, 'the volume is the user\'s, not the fade\'s');
        return level();
    };
    assert.ok(await run({ mode: 'manual' }) < 1);
    assert.ok(await run({ mode: 'auto', analysis: { fadeOut: { startMs: 90_000, endMs: 99_000 } } }) < 1);
    assert.ok(await run({ mode: 'adaptive' }) < 1);
    const album = (id, n) => song(id, { attributes: { albumName: 'L', artistName: 'A', discNumber: 1, trackNumber: n } });
    assert.equal(await run({ mode: 'manual', preserve: true, queue: [album('900000001', 1), album('900000002', 2)] }), 1);
    assert.equal(shared._xfSkipNextFadeIn, true);
    assert.equal(await run({ mode: 'manual', queue: [song('900000001')] }), 1);
    assert.equal(await run({ mode: 'off' }), 1);
    shared._audioAnalysis = null; shared._xfSkipNextFadeIn = false; xf._xfSetMode('off');
});

test('a failed stream is resumed from where the buffer ends', async () => {
    let served = 0;
    page.route('GET', /\/playback\/s\d+\/audio/, () => (served++ === 0 ? new Response('', { status: 500 }) : new Response(new Uint8Array(1))));
    await playTrack('900000003');
    await until(() => served >= 2, 2000);
    served = 0;
    page.route('GET', /\/playback\/s\d+\/audio/, () => new Response('', { status: 500 }));
    await playTrack('900000004');
    await sleep(100);
    page.route('GET', /\/playback\/s\d+\/audio/, () => new Response(new Uint8Array(4)));
});

test('pre-warmed sessions are used for their own track and dropped for another', async () => {
    let n = opens().length;
    shared._nextAacSession = warm('900000010', 'warm-aac');
    await playTrack('900000010');
    assert.equal(shared._sessionId, 'warm-aac');
    assert.equal(opens().filter((r) => r.body.assetId === '900000010').length, 0);
    prewarm._hoverSessions.set('900000011', { isVideo: false, sess: warm('900000011', 'hovered').sess });
    await playTrack('900000011');
    assert.equal(shared._sessionId, 'hovered');
    shared._nextAlacSession = warm('1', 'old-alac', 'alac'); shared._nextAacSession = warm('2', 'old-aac'); shared._nextMvSession = warm('3', 'old-mv');
    await playTrack('900000012');
    assert.deepEqual([deleted('old-alac'), deleted('old-aac'), deleted('old-mv')], [1, 1, 1]);
    assert.ok(opens().length > n);
    n = opens().length;
    page.route('POST', /\/api\/v1\/playback$/, () => new Response('no', { status: 500 }));
    await playTrack('900000013');
    assert.ok(page.logs.some(([, t]) => t.includes('Session 500')));
});

test('a null item during a queue change waits for the real one', async () => {
    mk.nowPlayingItem = null;
    shared._allowCDNTransition = true;
    assert.equal(await core.handleTrackChange(mk), false);
    shared._allowCDNTransition = false;
    assert.equal(await core.handleTrackChange(mk), false);
    assert.equal(await core.handleTrackChange({ ...mk, nowPlayingItem: null }), false);
});

test('a click starts the AAC session before MusicKit announces the track', async () => {
    let answer = () => ({ sessionId: 'd1', codec: 'aac', durationMs: 100_000, capabilities: {} });
    page.route('POST', /\/api\/v1\/playback$/, () => answer());
    page.route('GET', /\/playback\/d\d\/audio/, () => new Response(new Uint8Array(4)));
    shared._streamingQuality = 'high-quality';
    mk.queue.items = []; mk.nowPlayingItem = null;
    await core._triggerDirectPlay('', mk);
    await core._triggerDirectPlay('900000020', mk);
    assert.equal(shared._sessionId, 'd1');
    answer = () => new Response('', { status: 503 });
    await core._triggerDirectPlay('900000021', mk);
    assert.equal(shared._directPlayAdamId, null);
    answer = () => { throw new Error('offline'); };
    await core._triggerDirectPlay('900000022', mk);
    assert.equal(shared._directPlayAdamId, null);
    answer = () => ({ sessionId: 'd2', codec: 'alac', durationMs: 1, capabilities: {} });
    await core._triggerDirectPlay('900000023', mk);
    assert.equal(deleted('d2'), 1, 'only AAC is started early');
    // a later request overtakes: the older session is released
    let release;
    answer = () => new Promise((r) => { release = r; });
    const first = core._triggerDirectPlay('900000024', mk);
    await until(() => release);
    shared._generation++;
    release(new Response(JSON.stringify({ sessionId: 'd3', codec: 'aac' })));
    await first;
    shared._directPlayAdamId = null;
    (await mod('session-queue'))._recordItemTypes([{ id: '900000025', type: 'music-videos' }]);
    const n = opens().length;
    await core._triggerDirectPlay('900000025', mk);
    assert.equal(opens().length, n, 'music videos are left to the announced change');
    shared._directPlayAdamId = '900000026'; shared._directPlayGen = shared._generation;
    mk.nowPlayingItem = song('900000026'); shared._savedAacApiRestore = () => {}; shared._savedGateTracingCleanup = () => {}; shared._externalPlayGateTimer = setTimeout(() => {}, 1);
    assert.equal(await core.handleTrackChange(mk), true);
    assert.equal(opens().length, n);
});

test('lossless: a pause asked for while loading is applied, and SDK pauses are not the user', async () => {
    page.route('POST', /\/api\/v1\/playback$/, () => ({ sessionId: 'v1', codec: 'alac', durationMs: 100_000, sampleRate: 44100, bitDepth: 16, capabilities: {} }));
    page.route('POST', /\/vlc\/(load|pause|resume|stop)$/, () => new Response('{}'));
    page.route('GET', /\/vlc\/time$/, () => ({ state: 'playing', posMs: 1000, lengthMs: 100_000, audioPlayed: Math.random() }));
    engine.codec = 'alac';
    shared._engineCaps = { lossless: true }; shared._streamingQuality = 'lossless';
    mk.queue.items = [song('900000030')]; mk.nowPlayingItem = mk.queue.items[0];
    shared._pendingVLCIntent = true;
    await core.handleTrackChange(mk);
    await until(() => sent(page, 'POST', /\/vlc\/pause$/).length);
    const el = audio();
    const pauses = () => sent(page, 'POST', /\/vlc\/pause$/).length;
    const before = pauses();
    el.pause();
    assert.equal(pauses(), before, 'the command is already in hand');
    shared._vlcPaused = false;
    el.dispatch('timeupdate');
    shared._vlcMode = false;
});
