// Resume, pre-warming, crossfade, integrations, synced lyrics, power budget and the account sheet's callbacks, called
// directly on a running page.
import { fakeAudioParam } from './helpers/fake-audio-param.mjs';
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { live, mod } from './helpers/unit.mjs';
import { El } from './helpers/rich-dom.mjs';
import { song, sent, until, sleep } from './helpers/app-page.mjs';

const stored = new Map();
let prefs = { 'crossfade-mode': 'auto', 'crossfade-sec': 4, 'xf-preserve-gapless': false, 'xf-station': false };
let battery, profile = 'balanced', deepLink;
const app = await live({ setup(page) {
    const bat = new El('battery', page.document);
    Object.assign(bat, { charging: false, level: 0.8 });
    battery = bat;
    page.g.navigator.getBattery = async () => bat;
    Object.assign(page.answers, {
        getPrefs: async () => prefs,
        getPowerProfile: async () => profile,
        storeRead: async (k) => stored.get(k) ?? null,
        storeWrite: async (k, v) => { stored.set(k, v); },
        storeDelete: async (k) => { stored.delete(k); },
        lastfmStatus: async () => ({ connected: true }), lbStatus: async () => ({ connected: true }),
    });
} });
const { page, shared } = app;
const { document } = page;
after(app.stop);
const session = await mod('mk-session');
const resume = await mod('resume');
const prewarm = await mod('prewarm');
const xf = await mod('crossfade');
const integ = await mod('integrations');
const power = await mod('power');
const prewarmState = await mod('prewarm-state');
const audio = () => document.getElementById('apple-music-player');
let rms = 0.5; // what the fake analyser hears; the audio graph is built once, by the first test that needs it
const posts = () => sent(page, 'POST', /\/api\/v1\/playback$/);
const playing = (id, extra) => { page.mk.nowPlayingItem = song(id, extra); shared._currentAssetId = id; session.bridgeDuration(page.mk, 200); };

test('the power budget follows charging, battery level and the system profile', async () => {
    profile = 'quiet';
    window.dispatchEvent({ type: 'focus' });
    await until(() => power._powerMode === 'reduced');
    battery.level = 0.1; battery.dispatch('levelchange');
    assert.equal(power._powerMode, 'reduced', 'a quiet profile never goes below reduced');
    profile = null; document.dispatch('visibilitychange');
    await until(() => power._powerMode === 'minimal');
    assert.equal(power.T().poll, 300);
    shared._vlcMode = true; shared._vlcPollTimer = 1;
    battery.charging = true; battery.dispatch('chargingchange');
    assert.equal(power._powerMode, 'full');
    shared._vlcMode = false; shared._vlcPollTimer = null;
    power._setPowerMode('reduced');
    assert.equal(power._powerMode, 'full', 'never throttled on mains power');
    profile = 'performance'; window.dispatchEvent({ type: 'focus' });
    await sleep(20);
    battery.charging = false; battery.level = 0.5; battery.dispatch('chargingchange');
    assert.equal(power._powerMode, 'full');
    profile = 'odd'; window.dispatchEvent({ type: 'focus' });
    await until(() => power._powerMode === 'reduced');
});

test('the resume snapshot holds the queue and position, and is written only when it changed', async () => {
    shared._resumeEnabled = true;
    playing('200');
    shared._sessionContainers = [{ items: ['200', '201'] }];
    shared._sessionContainerIdx = 0; shared._sessionItemIdx = 0; shared._vlcMode = false; shared._activeMvControls = null;
    audio()._time = 42.4;
    resume._resumeMark();
    await resume._resumeFlush();
    const saved = JSON.parse(stored.get('adam_resume_state'));
    assert.deepEqual(saved.containers, [{ items: ['200', '201'] }]);
    assert.equal(saved.positionSec, 42);
    assert.equal(saved.adamId, '200');
    stored.delete('adam_resume_state');
    await resume._resumeFlush();
    assert.equal(stored.has('adam_resume_state'), false);
    shared._vlcMode = true; shared._vlcPosMs = 9000;
    assert.equal(resume._resumeCurrentPositionSec(), 9);
    shared._vlcMode = false; shared._activeMvControls = { currentTime: 7, paused: true };
    assert.equal(resume._resumeCurrentPositionSec(), 7);
    assert.equal(integ._isPausedNow(), true);
    shared._activeMvControls = null;
    shared._resumeEnabled = false;
    resume._resumeMark();
    await resume._resumeFlush();
    assert.equal(stored.has('adam_resume_state'), false);
    shared._resumeEnabled = true;
    resume._resumeMark(); resume._resumeClear();
    await resume._resumeFlush();
    assert.equal(stored.has('adam_resume_state'), false);
});

const chip = () => document.getElementById('adam-resume-chip');
const snapshot = (over = {}) => ({ v: 2, adamId: '201', name: 'N <x>', artist: 'A', artworkUrl: 'https://a/1.jpg', positionSec: 65, durationSec: 200, containers: [{ items: ['200', '201'] }], containerIdx: 0, itemIdx: 1, shuffle: true, repeat: 2, savedAt: Date.now(), ...over });
async function offer(over) {
    chip()?.remove();
    stored.set('adam_resume_state', JSON.stringify(snapshot(over)));
    await resume._resumeSetup(page.mk);
}

test('a saved session is offered, restored with its queue and modes, and sought once it can be', async () => {
    const calls = [];
    const queued = page.mk.queue.items;
    const keep = { setQueue: page.mk.setQueue, changeToMediaAtIndex: page.mk.changeToMediaAtIndex, seekToTime: page.mk.seekToTime, play: page.mk.play };
    Object.assign(page.mk, { setQueue: async (d) => { calls.push(['setQueue', d]); page.mk.queue.items = (d.songs ?? [d.song]).map((id) => ({ id })); }, changeToMediaAtIndex: async (i) => calls.push(['jump', i]), seekToTime: (t) => calls.push(['seek', t]), play: async () => calls.push(['play']) });
    await offer();
    assert.match(chip().querySelector('div').innerHTML, /Resume from 1:05 · 2 tracks/);
    await offer({});
    const [, , playBtn] = chip().children.length === 4 ? chip().children.slice(0, 4) : [null, null, chip().querySelector('button')];
    playBtn.onmouseenter(); playBtn.onmouseleave();
    playBtn.click();
    await until(() => calls.some(([n]) => n === 'jump'));
    assert.deepEqual(calls.slice(0, 2), [['setQueue', { songs: ['200', '201'] }], ['jump', 1]]);
    assert.equal(page.mk.shuffleMode, 1);
    assert.equal(page.mk.repeatMode, 2);
    shared._currentAssetId = '201'; shared._durationSec = 200; shared._activeSb = null; shared._streamComplete = true;
    await until(() => calls.some(([n]) => n === 'seek'), 2000);
    assert.deepEqual(calls.find(([n]) => n === 'seek'), ['seek', 65]);

    calls.length = 0;
    await offer({ containers: [], adamId: '300' });
    chip().querySelector('button').click();
    await until(() => calls.some(([n]) => n === 'play'));
    assert.deepEqual(calls[0], ['setQueue', { song: '300' }]);

    calls.length = 0;
    page.mk.setQueue = async (d) => { calls.push(['setQueue', d]); if (d.songs) throw new Error('no'); };
    await offer();
    chip().querySelector('button').click();
    await until(() => calls.some(([n]) => n === 'play'));
    assert.deepEqual(calls.map(([n]) => n), ['setQueue', 'setQueue', 'play']);
    page.mk.setQueue = async () => { throw new Error('gone'); };
    await offer();
    chip().querySelector('button').click();
    await sleep(20);
    Object.assign(page.mk, keep);
    page.mk.queue.items = queued;
});

test('no offer for a stale or trivial snapshot; dismissing and playing something else remove it', async () => {
    await offer({ savedAt: 1 });
    assert.equal(chip(), null);
    assert.equal(stored.has('adam_resume_state'), false);
    await offer({ containers: [{ items: ['201'] }], positionSec: 2 });
    assert.equal(chip(), null);
    stored.set('adam_mem_reload', String(Date.now()));
    await offer();
    assert.equal(chip().dataset.keep, '1');
    page.mk.isPlaying = false; await page.mk.emit('playbackStateDidChange');
    page.mk.isPlaying = true; await page.mk.emit('playbackStateDidChange');
    await until(() => !chip(), 2000);
    assert.equal(stored.has('adam_mem_reload'), false);
    page.mk.isPlaying = false;
    await offer();
    chip().querySelectorAll('button')[1].click();
    await until(() => !chip(), 2000);
    stored.set('resumeEnabled', 'false');
    await offer();
    assert.equal(chip(), null);
    stored.delete('resumeEnabled');
    shared._resumeEnabled = true;
    stored.set('adam_resume_state', '{');
    await resume._resumeSetup(page.mk);
    assert.equal(chip(), null);
    for (const f of page.winListeners.pagehide ?? []) f();
    document.hidden = true; document.dispatch('visibilitychange'); document.hidden = false;
    page.bridgeHandlers.onFlushAndQuit();
    audio().dispatch('pause');
});

const queue = (items, position = 0) => { page.mk.queue.items = items; page.mk.queue.position = position; };

test('the next lossless track is prepared, retried on a transient failure, and not on a permanent one', async () => {
    shared._engineCaps = { lossless: true }; shared._streamingQuality = 'lossless';
    shared._nextAlacSession = null; shared._nextAlacTried = true; shared._nextAlacRetries = 0;
    queue([song('1'), song('2')]);
    playing('1');
    await prewarm._prewarmNextAlac();
    assert.equal(shared._nextAlacSession.adamId, '2');
    await until(() => sent(page, 'POST', /\/precache$/).length);
    shared._nextAlacSession = null;
    const warns = () => page.logs.filter(([m, s]) => m === 'warn' && s.includes('Gapless')).length;
    let status = 500;
    page.route('POST', /\/api\/v1\/playback$/, () => new Response('', { status }));
    await prewarm._prewarmNextAlac();
    assert.equal(shared._nextAlacRetries, 1);
    status = 403;
    await prewarm._prewarmNextAlac();
    assert.equal(shared._nextAlacRetries, 1, 'permanent failures are not retried');
    status = 500;
    for (let i = 0; i < 4; i++) await prewarm._prewarmNextAlac();
    assert.equal(shared._nextAlacRetries, 3);
    assert.ok(warns() > 0);
    page.route('POST', /\/api\/v1\/playback$/, () => ({ sessionId: 'aacx', codec: 'aac', durationMs: 1000 }));
    await prewarm._prewarmNextAlac();
    await until(() => sent(page, 'DELETE', /\/playback\/aacx$/).length);
    page.route('POST', /\/api\/v1\/playback$/, () => { throw new Error('offline'); });
    shared._nextAlacRetries = 0;
    await prewarm._prewarmNextAlac();
    assert.equal(shared._nextAlacRetries, 1);
    shared._nextAlacSession = null; shared._nextAlacTried = true;
    await sleep(5100);
    assert.ok(shared._nextAlacTried === false || page.logs.some(([, s]) => String(s).includes('attempt=2')), 'the retry re-arms the trigger');
    const n = posts().length;
    queue([song('1')]); await prewarm._prewarmNextAlac();
    queue([song('1'), song('2', { type: 'music-videos' })]); await prewarm._prewarmNextAlac();
    shared._streamingQuality = 'high-quality';
    queue([song('1'), song('2')]); await prewarm._prewarmNextAlac();
    assert.equal(posts().length, n);
});

test('the next AAC track and music video are prepared and the audio stream pre-opened', async () => {
    let made = 0;
    page.route('POST', /\/api\/v1\/playback$/, ({ body }) => ({ sessionId: `p${++made}`, assetId: body.assetId, codec: 'aac', durationMs: 1000 }));
    page.route('GET', /\/playback\/p\d+\/audio$/, () => new Response('abc'));
    shared._streamingQuality = 'high-quality';
    queue([song('1'), song('2')]);
    await prewarm._prewarmNextAac();
    assert.equal(shared._nextAacSession.adamId, '2');
    shared._nextAacStreamResp = null;
    prewarm._prefetchNextAacStream();
    prewarm._prefetchNextAacStream();
    await until(() => shared._nextAacStreamResp);
    assert.equal(shared._nextAacStreamResp.sessionId, 'p1');
    prewarm._discardNextAacStream();
    assert.equal(shared._nextAacStreamResp, null);
    prewarm._prefetchNextAacStream();
    prewarm._discardNextAacStream();
    await sleep(20);
    assert.equal(shared._nextAacStreamResp, null, 'an aborted pre-open leaves nothing');
    page.route('GET', /\/playback\/p\d+\/audio$/, () => new Response('', { status: 500 }));
    prewarm._prefetchNextAacStream();
    await sleep(20);
    assert.equal(shared._nextAacStreamResp, null);
    queue([song('1'), song('3', { type: 'music-videos' })]);
    await prewarm._prewarmNextMv();
    assert.equal(shared._nextMvSession.adamId, '3');
    assert.equal(posts().at(-1).body.capabilities.video, true);
    const n = posts().length;
    await prewarm._prewarmNextAac();
    shared._engineCaps = { lossless: true }; shared._streamingQuality = 'lossless';
    queue([song('1'), song('2')]); await prewarm._prewarmNextAac();
    await prewarm._prewarmNextMv();
    assert.equal(posts().length, n);
    shared._streamingQuality = 'high-quality';
    page.route('POST', /\/api\/v1\/playback$/, () => { throw new Error('offline'); });
    await prewarm._prewarmNextAac();
    queue([song('1'), song('3', { type: 'music-videos' })]);
    await prewarm._prewarmNextMv();
    page.route('POST', /\/api\/v1\/playback$/, () => new Response('', { status: 500 }));
    await prewarm._prewarmNextMv();
    queue([song('1'), song('2')]); await prewarm._prewarmNextAac();
});

test('resting on a track opens one session for it; the oldest is released beyond four', async () => {
    let made = 0;
    page.route('POST', /\/api\/v1\/playback$/, ({ body }) => ({ sessionId: `h${++made}`, assetId: body.assetId, codec: 'aac', durationMs: 1000 }));
    prewarm._installHoverPrewarm();
    prewarmState._hoverSessions.clear();
    shared._sessionId = 'h1';
    const over = (el) => document.dispatch('pointerenter', { target: el });
    for (let i = 1; i <= 6; i++) {
        const el = document.createElement('div');
        el.dataset.id = `a.90000000${i}`;
        over(el); over(el);
        await until(() => prewarmState._hoverSessions.has(`90000000${i}`), 3000);
    }
    assert.equal(prewarmState._hoverSessions.size, 4);
    assert.equal(sent(page, 'DELETE', /\/playback\/h1$/).length, 0, 'the playing session is kept');
    assert.equal(sent(page, 'DELETE', /\/playback\/h2$/).length, 1);
    const a = document.createElement('a');
    a.href = 'https://music.apple.com/us/music-video/x/900000099';
    const inner = document.createElement('span'); a.append(inner);
    over(inner);
    await until(() => prewarmState._hoverSessions.get('900000099')?.isVideo);
    const n = posts().length;
    over(document.createElement('div')); over(a);
    await sleep(500);
    assert.equal(posts().length, n);
    await prewarm._fetchAudioAnalysis('1', 'us');
    shared._currentAssetId = '1';
    page.route('GET', /\/audioanalysis\//, () => ({ fadeOut: { startMs: 1, endMs: 2 }, bpm: 100 }));
    await prewarm._fetchAudioAnalysis('1');
    assert.equal(shared._audioAnalysis.bpm, 100);
    page.route('GET', /\/audioanalysis\//, () => new Response(null, { status: 204 }));
    await prewarm._fetchAudioAnalysis('1');
    page.route('GET', /\/audioanalysis\//, () => { throw new Error('x'); });
    await prewarm._fetchAudioAnalysis('1');
    page.route('GET', /\/api\/v1\/spatial$/, () => ({ available: true, renderers: ['ffmpeg'] }));
    prefs = { ...prefs, 'atmos-enabled': true };
    await prewarmState._atmosRefresh();
    page.route('GET', /\/api\/v1\/spatial$/, () => { throw new Error('x'); });
    await prewarmState._atmosRefresh();
});

test('crossfade: settings, the decision for each kind of queue, and the volume ramps', async () => {
    await xf._xfSetup();
    assert.equal(xf._crossfadeMode, 'auto');
    assert.equal(xf._crossfadeSec, 6);
    assert.equal(shared._xfStationEnabled, false);
    xf._xfSetMode('manual');
    assert.equal(xf._crossfadeSec, 4);
    xf._xfSetManualSec(99);
    assert.equal(xf._crossfadeSec, 12);
    xf._xfSetManualSec(1);
    xf._xfSetMode('adaptive');
    assert.equal(xf._crossfadeSec, 10);
    playing('1');
    page.mk.repeatMode = 0;
    queue([song('1'), song('2')]);
    assert.equal(xf._xfDecision(), 'fade');
    shared._xfPreserveGapless = true;
    const track = (id, n) => song(id, { attributes: { albumName: 'L', artistName: 'A', discNumber: 1, trackNumber: n } });
    page.mk.nowPlayingItem = track('1', 1); queue([track('1', 1), track('2', 2)]);
    assert.equal(xf._xfDecision(), 'skip-gapless');
    queue([song('1'), song('2', { type: 'music-videos' })]);
    assert.equal(xf._xfDecision(), 'skip');
    queue([song('1')]);
    assert.equal(xf._xfDecision(), 'skip');
    shared._xfStationEnabled = true;
    assert.equal(xf._xfDecision(), 'wait');
    page.mk.repeatMode = 1;
    assert.equal(xf._xfDecision(), 'skip');
    page.mk.repeatMode = 0; queue([], -1);
    assert.equal(xf._xfDecision(), 'skip');

    // The fade has its own gain node: the user's volume is never written.
    const gains = [];
    const node = () => ({ connect() {}, disconnect() {}, gain: fakeAudioParam() });
    window.AudioContext = class {
        constructor() { this.state = 'running'; this.destination = {}; }
        get currentTime() { return performance.now() / 1000; }
        resume() { return Promise.resolve(); }
        createMediaElementSource() { return node(); }
        createAnalyser() { return { ...node(), fftSize: 64, getFloatTimeDomainData: (b) => b.fill(rms) }; }
        createGain() { const g = node(); gains.push(g); return g; }
    };
    xf._xfSetMode('manual'); xf._xfSetManualSec(1);
    const el = audio();
    el.volume = 0.8;
    xf._xfFadeIn(el);
    const fade = gains[1].gain; // [0] is the loudness gain
    assert.ok(fade.value < 0.01, 'the fade-in starts from silence');
    await until(() => fade.value === 1, 3000);
    xf._xfFadeOut(el, 0.4);
    await until(() => fade.value === 0, 3000);
    shared._xfSkipNextFadeIn = true;
    xf._xfFadeIn(el);
    assert.equal(fade.value, 1);
    xf._xfFadeOut(el, 30, 1);
    xf._xfSetMode('off');
    assert.equal(xf._crossfadeSec, 0);
    assert.equal(fade.value, 1, 'turning it off restores full level');
    assert.equal(xf._xfDecision(), 'skip');
    assert.equal(el.volume, 0.8);
    prefs = { 'crossfade-sec': 0 };
    await xf._xfSetup();
    assert.equal(xf._crossfadeMode, 'off');
    prefs = { 'crossfade-sec': 3 };
    await xf._xfSetup();
    assert.equal(xf._crossfadeMode, 'manual');
});

test('adaptive crossfade: the plan follows how the track ends, live sampling the current level', async () => {
    let tail = () => 0.5, fail = false;
    const node = () => ({ connect() {}, disconnect() {}, gain: fakeAudioParam() });
    window.AudioContext = class {
        constructor() { this.state = 'suspended'; this.destination = {}; }
        get currentTime() { return performance.now() / 1000; }
        resume() { this.state = 'running'; return Promise.resolve(); }
        createMediaElementSource() { return node(); }
        createGain() { return node(); }
        createAnalyser() { return { ...node(), fftSize: 64, getFloatTimeDomainData: (b) => b.fill(rms) }; }
        async decodeAudioData() {
            if (fail) throw new Error('bad');
            const data = Float32Array.from({ length: 12000 }, (_, i) => tail(i / 12000));
            return { sampleRate: 1000, duration: 12, getChannelData: () => data };
        }
    };
    xf._xfSetMode('adaptive');
    let id = 0;
    const plan = async (shape) => {
        tail = shape; shared._chunkCache = { sessionId: `c${++id}`, chunks: [new Uint8Array(4), new Uint8Array(4)] };
        await xf._xfPlanAdaptive();
        await xf._xfPlanAdaptive();
        return xf._xfPlannedSec;
    };
    assert.equal(await plan(() => 0.5), 10);
    assert.equal(await plan((t) => (t > 0.9 ? 0.05 : 0.5)), 2);
    assert.equal(await plan(() => 0), 2);
    assert.equal(await plan((t) => (t > 0.9 ? 0.25 : 0.5)), 6);
    fail = true;
    assert.equal(await plan(() => 1), 6, 'an undecodable track keeps the previous plan');
    shared._chunkCache = null;
    await xf._xfPlanAdaptive();
    assert.equal(xf._xfAdaptiveDuration(), 10);
    rms = 0.25;
    assert.equal(xf._xfAdaptiveDuration(), 6);
    rms = 0.001;
    assert.equal(xf._xfAdaptiveDuration(), 2);
    xf._xfSetMode('off');
});

test('Discord gets the track with its link and times; a pause clears the times', async () => {
    shared._discordEnabled = true;
    playing('77');
    shared._durationSec = 100; shared._vlcMode = true; shared._vlcPosMs = 10_000; shared._vlcPaused = false;
    integ._discordUpdateNow();
    const last = () => page.bridgeCalls.filter(([n]) => n === 'discordUpdate').at(-1)[1];
    assert.equal(last().appleUrl, 'https://music.apple.com/us/song/song-77/77');
    assert.equal(last().endsAtMs - last().startedAtMs, 100_000);
    shared._vlcPaused = true;
    integ._discordUpdateNow();
    assert.equal(last().startedAtMs, 0);
    stored.set('discordEnabled', 'true');
    await integ._discordSetup();
    assert.equal(shared._discordEnabled, true);
    shared._vlcMode = false;
    integ._deepLinkSetup(page.mk);
    let queued;
    const setQueue = page.mk.setQueue;
    page.mk.setQueue = async (d) => { queued = d; };
    page.bridgeHandlers.onOpenUrl({ action: 'play', type: 'album', id: '5' });
    await sleep(20);
    page.mk.setQueue = setQueue;
    void deepLink; void queued;
});

test('a scrobble is sent after half the track has actually played, not while paused', async (t) => {
    await integ._scrobbleSetup();
    assert.equal(shared._lastfmConnected, true);
    t.mock.timers.enable({ apis: ['Date'] });
    const realSet = globalThis.setInterval, realClear = globalThis.clearInterval;
    let tick;
    globalThis.setInterval = (f) => { tick = f; return 'timer'; };
    globalThis.clearInterval = () => { tick = null; };
    try {
        playing('88');
        shared._durationSec = 40; shared._vlcMode = true; shared._vlcPaused = false;
        integ._scrobbleOnTrackChange();
        const sentScrobbles = () => page.bridgeCalls.filter(([n]) => n === 'lastfmScrobble');
        assert.ok(page.bridgeCalls.some(([n, m]) => n === 'lastfmNowPlaying' && m.track === 'Song 88'));
        for (let i = 0; i < 10; i++) { t.mock.timers.tick(1000); tick?.(); }
        shared._vlcPaused = true;
        for (let i = 0; i < 30; i++) { t.mock.timers.tick(1000); tick?.(); }
        assert.equal(sentScrobbles().length, 0);
        shared._vlcPaused = false;
        for (let i = 0; i < 11; i++) { t.mock.timers.tick(1000); tick?.(); }
        assert.equal(sentScrobbles().length, 1);
        assert.ok(page.bridgeCalls.some(([n]) => n === 'lbScrobble'));
        shared._durationSec = 20;
        integ._scrobbleOnTrackChange();
        assert.equal(sentScrobbles().length, 1);
        page.mk.nowPlayingItem = { attributes: {} };
        integ._scrobbleOnTrackChange();
    } finally { globalThis.setInterval = realSet; globalThis.clearInterval = realClear; shared._vlcMode = false; }
});
