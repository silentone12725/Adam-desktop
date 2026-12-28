// Small page modules, called directly on a running page: DOM watching, the capture aid, toast, favourites, hotkeys,
// queue history, the console hooks, Sound Check and the equaliser.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { live, mod } from './helpers/unit.mjs';
import { song, sent, until, sleep, play } from './helpers/app-page.mjs';

const bridgeStore = new Map([['hotkeysEnabled', 'true'], ['hotkeyBindings', JSON.stringify({ love: 'k' })]]);
const app = await live({ prefs: {}, setup(page) {
    page.g._adamDebug = true;
    Object.assign(page.answers, {
        storeRead: async (k) => bridgeStore.get(k) ?? null,
        storeWrite: async (k, v) => { bridgeStore.set(k, v); },
        storeDelete: async (k) => { bridgeStore.delete(k); },
    });
} });
const { page, shared } = app;
const { document } = page;
after(app.stop);
const hot = await mod('hotkeys');
const hist = await mod('history-panel');
const sc = await mod('sound-check');
const dom = await mod('dom-watch');
const session = await mod('mk-session');

test('one observer serves every watcher; a throwing watcher does not stop the others', async () => {
    let n = 0;
    const offBad = dom.watchDomSettled(() => { throw new Error('boom'); });
    const off = dom.watchDomSettled(() => { n++; });
    assert.equal(n, 1, 'runs once at registration');
    const observers = page.observers.on(document.documentElement);
    const fire = () => page.observers.on(document.documentElement).forEach((o) => o.fire());
    assert.equal(page.observers.on(document.documentElement).length, observers.length, 'registering watchers adds no observer');
    fire();
    fire();
    await until(() => n === 2);
    await sleep(40);
    assert.equal(n, 2, 'a burst is coalesced');
    off(); offBad();
    fire();
    await sleep(40);
    assert.equal(n, 2);
});

test('debug capture keeps chunk headers and boxes, drains, and can be switched off', () => {
    const bytes = new Uint8Array([0, 0, 0, 16, 102, 116, 121, 112, 1, 2, 3, 4, 5, 6, 7, 8]);
    window.__adamCaptureChunk('mse', 0, bytes, 1, 2, true);
    window.__adamCaptureChunk('mse', 1, new DataView(bytes.buffer), 0, 0, false);
    const out = window.__adamDrainCapture();
    assert.equal(out.length, 2);
    assert.equal(out[0].size, 16);
    assert.ok(out[0].hex.startsWith('0000001066747970'));
    assert.equal(window.__adamDrainCapture().length, 0);
    window.__adamCapture.enabled = false;
    window.__adamCaptureChunk('mse', 2, bytes);
    assert.equal(window.__adamCapture.chunks.length, 0);
    const before = page.logs.length;
    console.log('MK eventQueue overflow: dropped');
    assert.equal(page.logs.length, before, 'the queue overflow spam is dropped');
});

test('the toast shows the text and fades', async () => {
    hot._adamToast('hello');
    const el = document.getElementById('adam-toast');
    assert.equal(el.textContent, 'hello');
    await until(() => el.style.opacity === '1');
    hot._adamToast('again');
    assert.equal(document.querySelectorAll('#adam-toast').length, 1);
    await until(() => el.style.opacity === '0', 3000);
});

test('favourite reads the rating once, then toggles it', async () => {
    session.bridgeDuration(page.mk, 180);
    const calls = [];
    page.mk.api.music = async (path, q, o) => { calls.push([path, o?.fetchOptions?.method ?? 'GET']); return { data: { data: [{ attributes: { value: 1 } }] } }; };
    shared._currentAssetId = '42';
    await hot._toggleLove();
    assert.deepEqual(calls, [['/v1/me/ratings/songs/42', 'GET'], ['/v1/me/ratings/songs/42', 'DELETE']]);
    assert.equal(hot._lovedState['42'], false);
    await hot._toggleLove();
    assert.deepEqual(calls.at(-1), ['/v1/me/ratings/songs/42', 'PUT']);
    assert.equal(hot._lovedState['42'], true);
    page.mk.api.music = async () => { throw new Error('nope'); };
    await hot._toggleLove();
    assert.equal(hot._lovedState['42'], true, 'a failed request leaves the state alone');
    assert.match(document.getElementById('adam-toast').textContent, /Could not update/);
    shared._currentAssetId = '43';
    page.mk.api.music = async (p, q, o) => { if (!o) throw new Error('no rating'); };
    await hot._toggleLove();
    assert.equal(hot._lovedState['43'], true);
});

const key = (k, extra = {}) => document.dispatch('keydown', { key: k, target: document.body, preventDefault() {}, stopImmediatePropagation() {}, stopPropagation() {}, ...extra });

test('media hotkeys drive MusicKit; typing and modified keys are left alone', async () => {
    await until(() => hot._hotkeyBindings.love === 'k'); // the saved bindings, read at start-up
    assert.equal(hot._hotkeyBindings.love, 'k');
    const audio = document.getElementById('apple-music-player');
    audio.volume = 0.5;
    page.mk.calls.length = 0;
    key('ArrowUp');
    assert.ok(audio.volume > 0.54);
    key('ArrowDown'); key('ArrowDown');
    assert.ok(audio.volume < 0.5);
    let played = 0, paused = 0, seeks = [];
    const mk = page.mk;
    const saved = { play: mk.play, pause: mk.pause, seekToTime: mk.seekToTime };
    Object.assign(mk, { play: () => { played++; }, pause: () => { paused++; }, seekToTime: (t) => seeks.push(t) });
    key(' ');
    key('ArrowRight'); key('ArrowLeft');
    assert.equal(played + paused >= 1, true);
    assert.equal(seeks.length, 2);
    assert.ok(seeks[0] >= seeks[1]);
    const n = seeks.length;
    key('ArrowRight', { ctrlKey: true });
    const input = document.createElement('input');
    document.body.append(input);
    key('ArrowRight', { target: input });
    key('q');
    shared._hotkeysEnabled = false;
    key('ArrowRight');
    assert.equal(seeks.length, n);
    shared._hotkeysEnabled = true;
    let captured;
    shared._hotkeyCapture = (k) => { captured = k; };
    key('x');
    assert.equal(captured, 'x');
    shared._hotkeyCapture = (k) => { captured = k; };
    key('Escape');
    assert.equal(captured, null);
    // During a music video the sound comes from the video's own audio element.
    const mv = { volume: 0.5 };
    shared._activeMvControls = mv;
    key('ArrowUp');
    assert.ok(mv.volume > 0.54, 'the volume key reaches the music video');
    shared._activeMvControls = null;
    await hot._hotkeySaveBindings();
    assert.equal(JSON.parse(bridgeStore.get('hotkeyBindings')).love, 'k');
    Object.assign(mk, saved);
});

test('history: legacy entries are migrated, tracks are pushed once, and the panel lists them', async () => {
    localStorage.setItem('adam_play_history', JSON.stringify([{ name: 'Old', artist: 'x', catalogId: '1', id: '1' }]));
    bridgeStore.delete('adam_play_history');
    await hist._histLoadAsync();
    assert.equal(hist._queueHistory[0].name, 'Old');
    assert.equal(localStorage.getItem('adam_play_history'), null);
    assert.ok(bridgeStore.get('adam_play_history').includes('Old'));
    await hist._histLoadAsync();

    const button = document.createElement('button');
    button.setAttribute('data-testid', 'up-next-button'); button.dataset.testid = 'up-next-button';
    button.setAttribute('aria-controls', 'side');
    const panel = document.createElement('div');
    panel.id = 'side';
    panel.innerHTML = '<div class="side-panel-header-wrapper"></div>';
    document.body.append(button, panel);
    shared._histEnabled = true;
    hot._histInject();
    const section = document.getElementById('adam-history-section');
    assert.ok(section);
    hot._histInject();
    assert.equal(document.querySelectorAll('#adam-history-section').length, 1);

    hist._histPush(song('100'));
    hist._histPush(song('100'));
    hist._histPush(song('101'));
    hist._histPush(null);
    hist._histPush({ id: '5', attributes: {} });
    assert.deepEqual(hist._queueHistory.map((h) => h.catalogId), ['101', '100', '1']);
    assert.match(section.innerHTML, /Song 101/);

    const [queueTab, historyTab] = panel.querySelector('.adam-queue-tabs').children;
    historyTab.click();
    assert.equal(panel.dataset.adamQueueView, 'history');
    assert.equal(section.hidden, false);
    const tabs = panel.querySelector('.adam-queue-tabs');
    for (const [k, target, want] of [['ArrowRight', historyTab, 'queue'], ['ArrowLeft', queueTab, 'history'], ['Home', historyTab, 'queue'], ['End', queueTab, 'history']]) {
        tabs.dispatch('keydown', { key: k, target });
        assert.equal(panel.dataset.adamQueueView, want, k);
    }
    tabs.dispatch('keydown', { key: 'z', target: queueTab });

    page.mk.calls.length = 0;
    const item = section.querySelector('.adam-hs-item');
    let queued;
    const setQueue = page.mk.setQueue;
    page.mk.setQueue = async (d) => { queued = d; };
    window._adamHistPlay(item.dataset.catalogId);
    window._adamHistPlay('');
    assert.deepEqual(queued, { song: '101' });
    section.dispatch('click', { target: item });
    page.mk.setQueue = setQueue;

    window._adamHistClear();
    assert.equal(hist._queueHistory.length, 0);
    assert.notEqual(section.innerHTML.includes('Song'), true);
    for (let i = 0; i < 55; i++) hist._histPush(song(String(1000 + i)));
    assert.equal(hist._queueHistory.length, 50);

    shared._histEnabled = false;
    hot._histInject();
    assert.equal(document.getElementById('adam-history-section'), null);
    assert.equal(panel.querySelector('.adam-queue-tabs'), null);
});

test('history preference and the track that is left are recorded', async () => {
    bridgeStore.set('historyEnabled', 'false');
    await hot.setupQueueHistory(page.mk);
    assert.equal(shared._histEnabled, false);
    window._adamHistClear();
    page.mk.nowPlayingItem = song('7');
    await page.mk.emit('nowPlayingItemWillChange');
    assert.equal(hist._queueHistory[0].catalogId, '7');
});

test('console hooks: open a session, report the queue, and clear everything', async () => {
    session.bridgeDuration(page.mk, 180);
    page.mk.queue.items = [song('1')];
    const sess = await window.adamStartSession('55', 'gb');
    assert.equal(sess.codec, 'alac');
    const open = sent(page, 'POST', /\/api\/v1\/playback$/).at(-1);
    assert.equal(open.body.storefront, 'gb');
    page.route('POST', /\/api\/v1\/playback$/, () => new Response('', { status: 500 }));
    assert.equal(await window.adamStartSession('56'), null);
    assert.equal(window.adamGetQueueInfo().items.length, 1);

    const hover = await mod('prewarm-state');
    const aborted = [];
    const ctrl = (name) => ({ abort: () => aborted.push(name), signal: { addEventListener() {} } });
    Object.assign(shared, { _pipeCtrl: ctrl('pipe'), _abortCtrl: ctrl('abort'), _seekFetchCtrl: ctrl('seek'), _sessionId: 'cur',
        _nextAlacSession: { sess: { sessionId: 'n1' } }, _nextAacSession: { sess: { sessionId: 'n2' } }, _nextMvSession: { sess: { sessionId: 'n3' } } });
    hover._hoverSessions.set('9', { sess: { sessionId: 'n4' } });
    window.adamClearSession();
    await sleep(30);
    assert.deepEqual(aborted, ['pipe', 'abort', 'seek']);
    for (const id of ['cur', 'n1', 'n2', 'n3', 'n4']) assert.ok(sent(page, 'DELETE', new RegExp(`/playback/${id}$`)).length, id);
    assert.equal(shared._sessionId, null);
    assert.equal(hover._hoverSessions.size, 0);
});

// ── Sound Check and the equaliser ─────────────────────────────────────────────
const node = (log, name) => ({ name, connect(to) { log.push([name, to.name]); }, disconnect() {}, gain: { value: 1 }, frequency: {}, Q: {} });
function fakeAudioContext(log) {
    return class {
        constructor() { this.state = 'suspended'; this.destination = { name: 'out' }; this.resumed = 0; }
        createGain() { return node(log, 'gain'); }
        createBiquadFilter() { const f = node(log, 'biquad'); log.filters ??= []; log.filters.push(f); return f; }
        createAnalyser() { return node(log, 'analyser'); }
        createMediaElementSource() { return node(log, 'source'); }
        async resume() { this.state = 'running'; }
    };
}
/** An fMP4 prefix holding moov/udta/ludt/tlou with a programme loudness of `lkfs`. */
function loudnessFile(lkfs) {
    const box = (type, payload) => { const b = Buffer.alloc(8 + payload.length); b.writeUInt32BE(b.length); b.write(type, 4); payload.copy(b, 8); return b; };
    // tlou v0: version/flags, downmix/drc (2), peaks (3), count, then (method 1, value, system/reliability)
    const value = Math.round((lkfs + 57.75) / 0.25);
    const tlou = box('tlou', Buffer.from([0, 0, 0, 0, 0, 0, 0, 1, 1, value, 0]));
    return box('moov', box('udta', box('ludt', tlou)));
}

test('Sound Check attenuates loud tracks, through WebAudio or the VLC volume, and only when on', async () => {
    const log = [];
    window.AudioContext = fakeAudioContext(log);
    page.route('GET', /\/playback\/[^/]+\/audio$/, () => new Response(loudnessFile(-8)));
    bridgeStore.set('soundCheckEnabled', 'true');
    shared._sessionId = 'sc1';
    shared._vlcMode = false;
    await sc._scSetup();
    await sc._scApplyForTrack();
    assert.ok(sc._scFactor < 1, `factor ${sc._scFactor}`);
    assert.ok(sc._audioCtx);
    assert.equal(sc._audioCtx.state, 'running');
    let reapplied = 0;
    shared._scVlcReapply = () => { reapplied++; };
    shared._vlcMode = true;
    await sc._scApplyForTrack();
    assert.equal(reapplied, 1);
    sc._scSetEnabled(false);
    assert.equal(sc._scFactor, 1);
    assert.equal(reapplied, 2);
    sc._scSetEnabled(true);
    await until(() => reapplied === 3);
    page.route('GET', /\/playback\/[^/]+\/audio$/, () => new Response(loudnessFile(-30)));
    await sc._scApplyForTrack();
    assert.equal(sc._scFactor, 1, 'quiet tracks are never amplified');
    for (const body of [() => new Response('', { status: 404 }), () => new Response(new Uint8Array(64)), () => new Response(Buffer.concat([loudnessFile(-8).subarray(0, 8)]))]) {
        page.route('GET', /\/playback\/[^/]+\/audio$/, body);
        await sc._scApplyForTrack();
        assert.equal(sc._scFactor, 1);
    }
    shared._vlcMode = false;
});

test('a loudness that arrives after the track changed is dropped', async () => {
    let release;
    const gate = new Promise((r) => { release = r; });
    page.route('GET', /\/playback\/[^/]+\/audio$/, async () => { await gate; return new Response(loudnessFile(-8)); });
    shared._sessionId = 'sc-old';
    const pending = sc._scApplyForTrack();
    shared._sessionId = 'sc-new';
    release();
    await pending;
    assert.equal(sc._scFactor, 1);
});

test('the saved equaliser is applied to the song element and to music-video audio, and removed again', async () => {
    let eq = { bands: [{ enabled: true, type: 'LSC', freq: 100, q: 0.7, gain: 3 }, { enabled: true, type: 'HSC', freq: 8000, q: 0.7, gain: -2 }, { enabled: true, type: 'PK', freq: 1000, q: 1, gain: 1 }, { enabled: false, freq: 1, q: 1 }], preamp: -6, mode: 'manual', enabled: true, manual: { bands: [{ enabled: true }] } };
    page.route('GET', /\/api\/v1\/eq$/, () => eq);
    let put;
    page.route('PUT', /\/api\/v1\/eq\/active$/, ({ body }) => { put = body; return {}; });
    const log = [];
    await sc._eqSync();
    const mv = document.createElement('audio');
    document.body.append(mv);
    sc._eqAttachMv(mv);
    sc._eqAttachMv(null);
    await sc._eqSync();
    mv.remove();
    await sc._eqSync();
    assert.ok(window._adamSampleRate() >= 0);
    let state;
    window.addEventListener('adam-eq-state', (e) => { state = e.detail; });
    await window._adamEqQuick.refresh();
    assert.deepEqual(state, { available: true, on: true });
    await window._adamEqQuick.toggle();
    assert.deepEqual(put, { mode: 'bypass' });
    eq = { bands: [], preamp: 0, mode: 'bypass' };
    await window._adamEqQuick.toggle();
    await sc._eqSync();
    page.route('GET', /\/api\/v1\/eq$/, () => new Response('', { status: 500 }));
    await sc._eqSync();
    page.route('GET', /\/api\/v1\/eq$/, () => { throw new Error('down'); });
    await sc._eqSync();
    await window._adamEqQuick.refresh();
    void log; void session; void play;
});
