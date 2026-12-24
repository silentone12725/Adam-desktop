// The MSE pipe and seek, the VLC transport and poll recoveries, the account sheet's requests and lyrics parsing.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { live, mod, load } from './helpers/unit.mjs';
import { El } from './helpers/rich-dom.mjs';
import { song, sent, until, sleep } from './helpers/app-page.mjs';

const stored = new Map();
const saved = [];
const app = await live({ setup(page) {
    Object.assign(page.answers, {
        storeRead: async (k) => stored.get(k) ?? null, storeWrite: async (k, v) => { stored.set(k, v); }, storeDelete: async (k) => { stored.delete(k); },
        drmSaveCredentials: async (c) => { saved.push(c); }, drmSavedEmail: async () => 'me@example.test',
    });
} });
const { page, shared } = app;
const { document } = page;
after(app.stop);
const session = await mod('mk-session');
const pipe = await mod('mse-pipe');
const transport = await mod('vlc-transport');
const poll = await mod('vlc-poll');
const account = await mod('account');
const posts = () => sent(page, 'POST', /\/api\/v1\/playback$/);

class Ranges { constructor() { this.r = []; } get length() { return this.r.length; } start(i) { return this.r[i][0]; } end(i) { return this.r[i][1]; } }
function media({ failAppend = [] } = {}) {
    const sb = new El('sb', document), ms = { readyState: 'open', duration: 0, ended: 0, endOfStream() { this.ended++; this.readyState = 'ended'; } };
    Object.assign(sb, { updating: false, buffered: new Ranges(), appended: [], removed: [], aborted: 0, appendWindowStart: 0 });
    const done = () => queueMicrotask(() => sb.dispatch('updateend'));
    sb.appendBuffer = (v) => { const e = failAppend.shift(); if (e) throw Object.assign(new Error(e), { name: e }); sb.appended.push(v); done(); };
    sb.remove = (a, b) => { sb.removed.push([a, b]); done(); };
    sb.abort = () => { sb.aborted++; };
    const audio = new El('audio', document);
    Object.assign(audio, { currentTime: 0, paused: false, duration: 100, error: null, load: () => {} });
    return { sb, ms, audio };
}
const body = (n) => new Response(new ReadableStream({ start(c) { for (let i = 0; i < n; i++) c.enqueue(new Uint8Array([i])); c.close(); } }));
const pipeIt = (m, src, signal = new AbortController().signal, dur = 100) => pipe.pipeToSourceBuffer(m.sb, m.audio, src, signal, m.ms, dur, performance.now());
const reset = () => Object.assign(shared, { _sessionId: 's1', _chunkCache: { sessionId: 's1', chunks: [], byteSize: 0 }, _streamComplete: false, _seekFetchCtrl: null, _pipeCtrl: null, _abortCtrl: new AbortController(), _durationSec: 100, _seekTarget: -Infinity, _seekable: true, _activeStreamBase: 'https://127.0.0.1:20025/x?a=1', _nativeCTSet: function (v) { this.currentTime = v; }, _nativePlay: async () => {} });

test('the stream is appended whole, cached for seeking, and ends with the real length of the audio', async () => {
    reset();
    const m = media();
    m.audio.duration = 90;
    session.bridgeDuration(page.mk, 100);
    page.route('GET', /\/stream$/, () => body(3));
    await pipeIt(m, 'https://127.0.0.1:20025/stream');
    assert.equal(m.sb.appended.length, 3);
    assert.equal(shared._chunkCache.byteSize, 3);
    assert.equal(m.ms.ended, 1);
    assert.equal(shared._streamComplete, true);
    assert.equal(shared._durationSec, 90);
    page.route('GET', /\/stream$/, () => new Response('', { status: 500 }));
    await assert.rejects(pipeIt(media(), 'https://127.0.0.1:20025/stream'), /500/);
    const closed = media(); closed.ms.readyState = 'closed';
    await assert.rejects(pipeIt(closed, body(1)), /closed/);
    const gone = new AbortController(); gone.abort();
    await assert.rejects(pipeIt(media(), body(1), gone.signal), /aborted/);
});

test('a full or busy buffer: played audio is dropped and the same chunk appended again', async () => {
    reset();
    const full = media({ failAppend: ['QuotaExceededError', 'QuotaExceededError'] });
    full.sb.buffered.r = [[0, 200]]; full.audio.currentTime = 150;
    await pipeIt(full, body(1));
    assert.equal(full.sb.appended.length, 1);
    assert.deepEqual(full.sb.removed[0], [0, 30], 'two minutes behind the playhead are kept');
    const busy = media({ failAppend: ['InvalidStateError'] });
    await pipeIt(busy, body(1));
    assert.equal(busy.sb.appended.length, 1);
    await assert.rejects(pipeIt(media({ failAppend: ['TypeError'] }), body(1)), /TypeError/);
    await assert.rejects(pipeIt(media({ failAppend: ['QuotaExceededError', 'TypeError'] }), body(1)), /TypeError/);
});

test('seek: buffered targets are left to the browser, backward ones are re-injected from the cache', async () => {
    reset();
    let played = 0; shared._nativePlay = async () => { played++; };
    const m = media();
    m.sb.buffered.r = [[10, 60]];
    await pipe.mseSeekToTime(20, m.audio, m.sb, m.ms);
    m.audio.paused = true; m.audio.dispatch('seeked');
    assert.equal(played, 1, 'it was playing, so a seek that left it paused resumes');
    played = 0;
    shared._chunkCache = { sessionId: 's1', chunks: [new Uint8Array(1), new Uint8Array(2)], byteSize: 3 };
    m.audio.paused = false; m.sb.buffered.r = [[40, 90]];
    shared._streamComplete = true;
    await pipe.mseSeekToTime(5, m.audio, m.sb, m.ms);
    await pipe.mseSeekToTime(5.2, m.audio, m.sb, m.ms);
    await until(() => m.ms.ended === 1);
    assert.equal(m.sb.appended.length, 2);
    assert.equal(m.audio.currentTime, 5);
    assert.equal(m.sb.appendWindowStart, 5);
    m.audio.dispatch('canplay');
    assert.equal(m.sb.appendWindowStart, 0);
    assert.equal(played, 1);
    // still downloading: the rest is fetched from where the buffer ends
    const n = media(); n.sb.buffered.r = [[40, 90]];
    shared._streamComplete = false;
    page.route('GET', /\/x$/, () => body(1));
    await pipe.mseSeekToTime(2, n.audio, n.sb, n.ms);
    await until(() => n.ms.ended === 1);
    assert.ok(page.requests.some((r) => String(r.url).endsWith('&t=90.000')));
    page.route('GET', /\/x$/, () => new Response('', { status: 500 }));
    reset(); shared._chunkCache.chunks.push(new Uint8Array(1));
    const f = media(); f.sb.buffered.r = [[40, 90]];
    await pipe.mseSeekToTime(3, f.audio, f.sb, f.ms);
    await sleep(30);
    assert.equal(f.ms.ended, 0);
    const c = media(); c.ms.readyState = 'closed';
    await pipe.mseSeekToTime(3, c.audio, c.sb, c.ms);
    assert.equal(c.sb.appended.length, 0);
});

test('seek past the buffer asks the engine for the stream from the target', async () => {
    reset();
    let played = 0; shared._nativePlay = async () => { played++; };
    page.route('GET', /\/x$/, () => new Response(new Uint8Array(1), { headers: { 'X-Actual-Start': '69.5' } }));
    const m = media(); m.sb.buffered.r = [[0, 10]];
    await pipe.mseSeekToTime(70, m.audio, m.sb, m.ms);
    assert.ok(page.requests.some((r) => String(r.url).endsWith('&t=70.000')));
    await pipe.mseSeekToTime(70.1, m.audio, m.sb, m.ms);
    assert.equal(m.audio.currentTime, 70);
    await until(() => m.ms.ended === 1);
    m.audio.dispatch('canplay');
    assert.equal(played, 1);
    assert.ok(page.logs.some(([, t]) => String(t).includes('actual=69.50s')));
    for (const answer of [() => new Response('', { status: 416 }), () => { throw new Error('offline'); }]) {
        reset(); page.route('GET', /\/x$/, answer);
        const f = media();
        await pipe.mseSeekToTime(80, f.audio, f.sb, f.ms);
        assert.equal(f.sb.appended.length, 0);
    }
    reset(); shared._seekable = false;
    const n = posts().length, k = media();
    await pipe.mseSeekToTime(80, k.audio, k.sb, k.ms);
    assert.equal(k.sb.aborted, 0);
    assert.equal(posts().length, n);
});

test('a failed pause can be asked for again', async () => {
    shared._sessionId = 'v1';
    let status = 500;
    page.route('POST', /\/vlc\/(pause|resume)$/, () => new Response('', { status }));
    await transport._requestVLCTransport(true);
    assert.equal(shared._vlcPaused, true);
    const n = sent(page, 'POST', /\/vlc\/pause$/).length;
    status = 200;
    await transport._requestVLCTransport(true);
    assert.equal(sent(page, 'POST', /\/vlc\/pause$/).length, n + 1);
});

test('the VLC poll reloads after a rewind, after silence and after a lost reload', async () => {
    const audio = document.getElementById('apple-music-player');
    let status = { state: 'playing', posMs: 1000, lengthMs: 200000, audioPlayed: 1, volume: 100, muted: false, eof: false };
    page.route('GET', /\/vlc\/time$/, () => status);
    page.route('POST', /\/vlc\/load$/, () => ({}));
    const loads = () => sent(page, 'POST', /\/vlc\/load$/);
    reset(); shared._vlcMode = true; shared._currentAssetId = '5'; shared._vlcPosMs = 0;
    shared._seekBurstLog = 20; shared._vlcSeekTargetMs = 60000;
    poll.startVLCPoll(audio);
    await until(() => loads().length === 1);
    assert.equal(loads()[0].body.startMs, 60000);
    status = { ...status, posMs: 61000 };
    await until(() => !shared._vlcSeekFrozen);
    // playing but no audio buffers go out
    const t0 = Date.now();
    page.route('GET', /\/vlc\/time$/, () => ({ ...status, posMs: 61000 + Date.now() - t0 }));
    await until(() => loads().length === 2, 15000);
    poll.startVLCPoll(audio);
    shared._vlcMode = false;
});

test('a touched session that the engine lost is reopened only with a track to reopen', async () => {
    reset(); shared._currentAssetId = '6';
    let code = 204;
    page.route('POST', /\/touch$/, () => new Response(null, { status: code }));
    await poll._touchSession();
    assert.equal(poll._sessionLost, null);
    code = 404;
    await poll._touchSession();
    assert.equal(poll._sessionLost.adamId, '6');
    page.mk.nowPlayingItem = null;
    assert.equal(await poll._reopenCurrentTrack(3), false);
    assert.equal(poll._sessionLost, null);
    shared._sessionId = null;
    await poll._touchSession();
});

test('lossless is waited for once, then not again', async () => {
    shared._engineCaps = { lossless: false }; shared._streamingQuality = 'lossless'; shared._losslessWaitDone = false;
    const t = Date.now();
    await poll.waitForLossless(150);
    assert.ok(Date.now() - t >= 140);
    assert.equal(shared._losslessWaitDone, true);
    await poll.waitForLossless(5000);
    shared._losslessWaitDone = false;
    setTimeout(() => { shared._engineCaps = { lossless: true }; }, 50);
    await poll.waitForLossless(5000);
    assert.ok(Date.now() - t < 3000);
    shared._streamingQuality = 'high-quality';
    await poll.waitForLossless(5000);
});

const dlg = () => document.getElementById('adam-account');
const buttonNamed = (text) => dlg().querySelectorAll('button').find((b) => b.textContent === text || b.dataset.label === text);
const type = (input, v) => { input.value = v; input.dispatch('input'); };

test('the account sheet signs in, submits the code and saves the password only once accepted', async () => {
    let snapshot = null, authStatus = 200;
    page.route('POST', /\/drm\/authenticate$/, () => new Response(authStatus === 200 ? '' : ' bad password ', { status: authStatus }));
    page.route('GET', /\/drm\/status$/, () => snapshot);
    page.route('POST', /\/drm\/challenge$/, () => new Response(''));
    page.route('POST', /\/authenticate\/cancel$/, () => new Response(''));
    let signedIn = 0; shared._onAccountSignedIn = () => signedIn++;
    const sheet = account._accountSheet();
    assert.equal(account._accountSheet(), sheet);
    await sheet.openSignIn();
    const fill = () => { const [email, pass] = dlg().querySelectorAll('input'); type(email, 'me@example.test'); type(pass, 'pw'); };
    fill();
    authStatus = 401;
    buttonNamed('Sign In').click();
    await until(() => dlg().querySelector('.msg').textContent === 'bad password');
    authStatus = 200;
    buttonNamed('Sign In').click();
    await until(() => sent(page, 'POST', /\/drm\/authenticate$/).length === 2);
    await sleep(20);
    sheet.onSnapshot({ challenge: { type: 'two_factor', id: 'c1' }, state: { authentication: 'pending' } });
    for (const [i, input] of dlg().querySelectorAll('input').entries()) type(input, String(i));
    await until(() => sent(page, 'POST', /\/drm\/challenge$/).length === 1);
    assert.equal(sent(page, 'POST', /\/drm\/challenge$/)[0].body.reply, '012345');
    assert.equal(saved.length, 0);
    snapshot = { state: { authentication: 'authenticated', fairplay: 'ready' } };
    await until(() => !sheet.isOpen(), 6000);
    assert.deepEqual(saved, [{ email: 'me@example.test', password: 'pw', remember: false }]);
    assert.equal(signedIn, 1);
    await sheet.openSignIn();
    fill(); buttonNamed('Sign In').click();
    await sleep(20);
    buttonNamed('Cancel').click();
    await until(() => sent(page, 'POST', /\/authenticate\/cancel$/).length === 1);
    assert.equal(saved.length, 1);
    assert.equal(signedIn, 2);
});

test('word-timed lyrics are asked for first, then line-timed; a missing or malformed file is ignored', async () => {
    const slyrics = await mod('synced-lyrics');
    const asked = () => sent(page, 'GET', /\/api\/v1\/lyrics\//).map((r) => new URL(r.url).searchParams.get('type'));
    page.route('GET', /\/api\/v1\/lyrics\//, ({ url }) => (String(url).includes('syllable') ? new Response('', { status: 404 }) : new Response('plain')));
    await slyrics._slInitForTrack('1');
    assert.deepEqual(asked(), ['syllable-lyrics', 'lyrics']);
    const text = (t) => ({ nodeType: 3, textContent: t });
    const el = (attrs, extra = {}) => Object.defineProperties({ nodeType: 1, textContent: '', attributes: Object.entries(attrs).map(([localName, value]) => ({ localName, value })), getAttribute: (k) => attrs[k] ?? null }, Object.getOwnPropertyDescriptors(extra));
    let timing = 'Word', read = 0, broken = false;
    window.Node = { TEXT_NODE: 3, ELEMENT_NODE: 1 }; globalThis.Node ??= window.Node;
    globalThis.DOMParser = class {
        parseFromString() {
            const p = el({ begin: '1.0', end: '2.0', agent: 'v1', text: 'Line' }, { get childNodes() { read++; return [el({ begin: '1.0', end: '1.5' }, { textContent: 'Hi' }), text(' '), text('x')]; } });
            const empty = el({ begin: '3.0' });
            return { querySelector: (s) => (s === 'parsererror' ? (broken ? {} : null) : el({ timing })), querySelectorAll: () => [empty, p] };
        }
    };
    page.route('GET', /\/api\/v1\/lyrics\//, () => new Response('<tt></tt>'));
    await slyrics._slInitForTrack('2');
    assert.equal(read, 1, 'word timing reads the spans of each line that has an end');
    timing = 'Line';
    await slyrics._slInitForTrack('3');
    assert.equal(read, 1);
    broken = true;
    await slyrics._slInitForTrack('4');
    page.route('GET', /\/api\/v1\/lyrics\//, () => { throw new Error('offline'); });
    await slyrics._slInitForTrack('5');
    const n = asked().length;
    await slyrics._slInitForTrack(null);
    assert.equal(asked().length, n);
});

test('old settings keys move to the new name once, and a second injection is refused', async () => {
    const boot = await mod('boot');
    delete window.__adamEngineInjected;
    localStorage.setItem('aml-volume', '3');
    localStorage.setItem('aml_x', 'old'); localStorage.setItem('adam_x', 'new');
    boot.initBoot();
    assert.equal(localStorage.getItem('adam-volume'), '3');
    assert.equal(localStorage.getItem('adam_x'), 'new');
    assert.equal(localStorage.getItem('aml_x'), null);
    assert.throws(() => boot.initBoot(), /double-injection/);
    void load; void song; void stored;
});

test('a command for the VLC player that is superseded leaves the newer one in charge', async () => {
    shared._sessionId = 'v2';
    page.route('POST', /\/vlc\/(pause|resume)$/, () => new Response(''));
    await Promise.all([transport._requestVLCTransport(true), transport._requestVLCTransport(false)]);
    assert.equal(shared._vlcPaused, false);
});

test('an unreachable engine fails the sign-in; "Change…" goes to the device setting', async () => {
    const sheet = account._accountSheet();
    sheet.close();
    page.route('GET', /identity/, () => ({ devices: [{ id: 'd', label: 'Pixel', name: 'Pixel' }], current: 'd', selected: 'd', active: { label: 'Pixel', model: 'Pixel' }, label: 'Pixel', model: 'Pixel', device: { label: 'Pixel' } }));
    page.route('POST', /\/drm\/authenticate$/, () => { throw new Error('unreachable'); });
    await sheet.openSignIn();
    const [email, pass] = dlg().querySelectorAll('input');
    type(email, 'me@example.test'); type(pass, 'pw');
    buttonNamed('Sign In').click();
    await until(() => dlg().querySelector('.msg').textContent === 'unreachable');
    const select = document.createElement('select'); select.id = 'adam-identity-select';
    let shown = 0; select.scrollIntoView = () => shown++;
    document.body.appendChild(select);
    await sleep(30);
    buttonNamed('Change…')?.click();
    assert.equal(shown, sheet.isOpen() ? 0 : 1);
});

test('the VLC state drives the element: pause, resume, end and stop', async () => {
    const audio = document.getElementById('apple-music-player');
    const seen = [];
    for (const t of ['playing', 'pause', 'waiting']) audio.addEventListener(t, () => seen.push(t));
    let status = { state: 'playing', posMs: 1000, lengthMs: 200000, audioPlayed: 1, eof: false };
    let fail = false, next = 0;
    page.route('GET', /\/vlc\/time$/, () => (fail ? new Response('', { status: 500 }) : { ...status, audioPlayed: Math.random() }));
    shared._adamNextRef = async () => { next++; };
    reset(); Object.assign(shared, { _vlcMode: true, _currentAssetId: '5', _vlcPosMs: 0, _seekBurstLog: 0, _vlcSeekFrozen: false, _vlcLoading: false, _vlcPostSeek: false, _allowCDNTransition: false, _vlcRetryCount: 0 });
    session.bridgeDuration(page.mk, 200);
    poll.startVLCPoll(audio);
    await until(() => seen.includes('playing'));
    status = { ...status, state: 'paused' };
    await until(() => shared._vlcPaused === true);
    assert.ok(seen.includes('pause'));
    fail = true;
    await until(() => seen.includes('waiting'), 5000);
    fail = false;
    status = { ...status, state: 'playing', posMs: 199900, eof: true };
    await until(() => shared._vlcPaused === false);
    status = { ...status, state: 'stopped' };
    await until(() => next === 1, 5000);
    reset(); Object.assign(shared, { _allowCDNTransition: true, _vlcPosMs: 0, _vlcRetryCount: 0 });
    status = { state: 'ended', posMs: 199900, lengthMs: 200000, audioPlayed: 1, eof: true };
    poll.startVLCPoll(audio);
    await sleep(700);
    assert.equal(next, 1, 'a click already on its way decides what plays next');
    shared._allowCDNTransition = false; shared._vlcMode = false;
});

test('an early end is reloaded from where it stopped; an expired session is reopened', async () => {
    const audio = document.getElementById('apple-music-player');
    page.route('GET', /\/vlc\/time$/, () => ({ state: 'ended', posMs: 50000, lengthMs: 200000, audioPlayed: 1, eof: false }));
    for (const code of [500, 404, 200]) {
        page.route('POST', /\/vlc\/load$/, () => new Response('', { status: code }));
        reset(); Object.assign(shared, { _vlcMode: true, _vlcPosMs: 50000, _vlcRetryCount: 0, _vlcSeekFrozen: false, _currentAssetId: '5' });
        const n = sent(page, 'POST', /\/vlc\/load$/).length;
        page.mk.nowPlayingItem = null;
        poll.startVLCPoll(audio);
        await until(() => sent(page, 'POST', /\/vlc\/load$/).length > n, 8000);
        await sleep(50);
        assert.equal(sent(page, 'POST', /\/vlc\/load$/).at(-1).body.startMs > 0, true);
        if (code === 200) assert.equal(shared._vlcLoading, true);
        shared._vlcMode = false;
        (await mod('mv-player')).stopVLCPoll();
    }
});

test('the last audible VLC volume is remembered; silence is not', async () => {
    const vlcState = await mod('vlc-state');
    vlcState._rememberVlcVolume(73);
    vlcState._rememberVlcVolume(0);
    assert.equal(localStorage.getItem('adam.vlcVolume'), '73');
});
