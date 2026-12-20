// Small renderer modules that had no tests: hotkeys, lyrics styling, DOM/cookie accessors, MSE helpers, the MV
// container wait, quality popup, deep links, auth wiring, gapless pre-cache logging, queue-history helpers and
// the transport-control overrides. Real modules, with a tiny DOM and fake timers.
import { test, mock, beforeEach, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { installDom, tick } from '../helpers/dom-stub.mjs';

const env = installDom();
const hot = await import('../../src/engine/hotkeys-util.js');
const lyr = await import('../../src/engine/lyrics-style.js');
const mkdom = await import('../../src/engine/mk-dom.js');
const mse = await import('../../src/engine/mse-buffer.js');
const mvc = await import('../../src/engine/mv-container.js');
const qp = await import('../../src/engine/quality-popup.js');
const dla = await import('../../src/engine/deep-link-actions.js');
const aw = await import('../../src/engine/auth-wiring.js');
const gp = await import('../../src/engine/gapless-prewarm.js');
const qh = await import('../../src/engine/queue-history-view.js');
const tc = await import('../../src/engine/transport-controls.js');

beforeEach(() => {
    env.document.body.children.slice().forEach((c) => c.remove());
    env.document.head.children.slice().forEach((c) => c.remove());
    env.document.cookie = '';
    env.window.adamBridge = undefined;
});
afterEach(() => { mock.restoreAll(); mock.timers.reset(); });

// ── hotkeys ───────────────────────────────────────────────────────────────────

test('hotkey labels: space, arrows and Escape are spelled out; letters upper-case; other names unchanged', () => {
    assert.equal(hot._hotkeyKeyLabel(' '), 'Space');
    assert.deepEqual(['ArrowRight', 'ArrowLeft', 'ArrowUp', 'ArrowDown', 'Escape'].map(hot._hotkeyKeyLabel), ['→', '←', '↑', '↓', 'Esc']);
    assert.equal(hot._hotkeyKeyLabel('k'), 'K');
    assert.equal(hot._hotkeyKeyLabel('1'), '1');
    assert.equal(hot._hotkeyKeyLabel('Enter'), 'Enter');
    assert.equal(hot._hotkeyKeyLabel('F5'), 'F5');
});

test('hotkey normalisation folds single characters only', () => {
    assert.equal(hot._hotkeyNormalize('K'), 'k');
    assert.equal(hot._hotkeyNormalize('k'), 'k');
    assert.equal(hot._hotkeyNormalize('ArrowLeft'), 'ArrowLeft');
    assert.equal(hot._hotkeyNormalize(' '), ' ');
});

test('keystrokes in text fields are recognised so hotkeys stay out of the way', () => {
    for (const tagName of ['INPUT', 'TEXTAREA', 'SELECT']) assert.ok(hot._hotkeyTypingTarget({ tagName }), tagName);
    assert.ok(hot._hotkeyTypingTarget({ tagName: 'DIV', isContentEditable: true }));
    assert.ok(!hot._hotkeyTypingTarget({ tagName: 'DIV' }));
    assert.ok(!hot._hotkeyTypingTarget({ tagName: 'BUTTON' }));
    assert.ok(!hot._hotkeyTypingTarget(null));
    assert.ok(!hot._hotkeyTypingTarget(undefined));
});

// ── lyrics ────────────────────────────────────────────────────────────────────

test('lyric timestamps parse as H:MM:SS, MM:SS or seconds, to milliseconds', () => {
    assert.equal(lyr._ttmlMs('1:02:03.5'), 3723500);
    assert.equal(lyr._ttmlMs('02:03.250'), 123250);
    assert.equal(lyr._ttmlMs('12.5'), 12500);
    assert.equal(lyr._ttmlMs('0'), 0);
    for (const none of ['', undefined, null]) assert.equal(lyr._ttmlMs(none), 0);
});

test('lyric lines: the active one is full and scrolled to, earlier ones fade most, later ones less', () => {
    const mk = () => { const e = env.document.createElement('div'); e.scrolled = 0; e.scrollIntoView = () => e.scrolled++; return e; };
    const [a, b, c] = [mk(), mk(), mk()];
    lyr._slApplyLineStyle(a, 0, 1); lyr._slApplyLineStyle(b, 1, 1); lyr._slApplyLineStyle(c, 2, 1);
    assert.equal(a.style.opacity, '0.15'); assert.equal(b.style.opacity, '1'); assert.equal(c.style.opacity, '0.22');
    assert.equal(b.style.transform, 'scale(1)');
    assert.deepEqual([a.scrolled, b.scrolled, c.scrolled], [0, 1, 0]);
    const plain = env.document.createElement('div'); delete plain.scrollIntoView;
    assert.doesNotThrow(() => lyr._slApplyLineStyle(plain, 1, 1));
});

test('lyric words: the current one is lit, finished ones dim, upcoming ones dimmer, and the last word stays lit', () => {
    const word = (posMs, w, wi, last) => { const sp = env.document.createElement('span'); lyr._slApplyWordStyle(sp, w, posMs, wi, last); return sp.style.color; };
    const w = { begin: 1000, end: 2000 };
    assert.equal(word(1500, w, 1, 3), '#fff');
    assert.equal(word(2500, w, 1, 3), 'rgb(var(--adam-ink,255 255 255) / 0.48)');
    assert.equal(word(500, w, 1, 3), 'rgb(var(--adam-ink,255 255 255) / 0.28)');
    assert.equal(word(2500, w, 3, 3), '#fff', 'the last word does not go dim');
    assert.equal(word(2000, w, 1, 3), 'rgb(var(--adam-ink,255 255 255) / 0.48)', 'end is exclusive');
});

// ── mk-dom ────────────────────────────────────────────────────────────────────

test('the audio element is found by id first, then by tag, else null', () => {
    assert.equal(mkdom.getMKAudio(), null);
    const bare = env.document.createElement('audio'); env.document.body.appendChild(bare);
    assert.equal(mkdom.getMKAudio(), bare);
    const named = env.document.createElement('div'); named.id = 'apple-music-player'; env.document.body.appendChild(named);
    assert.equal(mkdom.getMKAudio(), named);
});

test('the media user token is read from the cookie, decoded, and absent means empty', () => {
    assert.equal(mkdom.getMUT(), '');
    env.document.cookie = 'a=1; media-user-token=abc%2Bdef%3D%3D; b=2';
    assert.equal(mkdom.getMUT(), 'abc+def==');
    env.document.cookie = 'x-media-user-token=nope; other=1';
    assert.equal(mkdom.getMUT(), '', 'a similarly named cookie is not the token');
    env.document.cookie = 'media-user-token=';
    assert.equal(mkdom.getMUT(), '');
});

// ── MSE helpers ───────────────────────────────────────────────────────────────

class FakeSB extends EventTarget { constructor(updating) { super(); this.updating = updating; } }

test('waiting for a source buffer resolves at once when idle, and on updateend otherwise', async () => {
    await mse._sbWaitUpdate(new FakeSB(false), 1);
    const sb = new FakeSB(true);
    let done = false;
    const p = mse._sbWaitUpdate(sb, 2).then(() => { done = true; });
    await tick(); assert.equal(done, false);
    sb.dispatchEvent(new Event('updateend'));
    await p;
    assert.equal(done, true);
});

test('a source buffer error rejects with the chunk number, and a late updateend is ignored', async () => {
    const sb = new FakeSB(true);
    const p = mse._sbWaitUpdate(sb, 7);
    sb.dispatchEvent(new Event('error'));
    await assert.rejects(p, /SB error chunk 7/);
    assert.doesNotThrow(() => sb.dispatchEvent(new Event('updateend')));
});

function fwd({ ahead, state = 'open' }) {
    const audio = { currentTime: 100 };
    return { ms: { readyState: state }, sb: { buffered: { length: 1, end: () => audio.currentTime + ahead.v } }, audio, ahead };
}

test('the forward throttle waits while the buffer is far ahead and resumes when playback catches up', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    const f = fwd({ ahead: { v: 90 } });
    let done = false;
    const p = mse._throttleForward(f.ms, f.sb, f.audio, { aborted: false }, 30).then(() => { done = true; });
    await tick(); mock.timers.tick(500); await tick();
    assert.equal(done, false);
    f.ahead.v = 10;
    mock.timers.tick(500); await p;
    assert.equal(done, true);
});

test('the forward throttle returns at once when not ahead, when nothing is buffered, or when the media source closed', async () => {
    await mse._throttleForward(fwd({ ahead: { v: 5 } }).ms, fwd({ ahead: { v: 5 } }).sb, { currentTime: 100 }, { aborted: false }, 30);
    const empty = { buffered: { length: 0 } };
    await mse._throttleForward({ readyState: 'open' }, empty, { currentTime: 0 }, { aborted: false }, 30);
    const f = fwd({ ahead: { v: 500 }, state: 'closed' });
    await mse._throttleForward(f.ms, f.sb, f.audio, { aborted: false }, 30);
});

test('the forward throttle stops with "aborted" when the signal fires while waiting', async () => {
    const f = fwd({ ahead: { v: 500 } });
    await assert.rejects(mse._throttleForward(f.ms, f.sb, f.audio, { aborted: true }, 30), /aborted/);
});

test('guarding source buffer methods swallows InvalidStateError only', () => {
    const invalid = () => new DOMException('detached', 'InvalidStateError');
    class SB {
        get buffered() { if (SB.mode === 'invalid') throw invalid(); if (SB.mode === 'other') throw new RangeError('x'); return 'real'; }
        remove() { throw invalid(); }
        abort() { throw new TypeError('other'); }
        appendBuffer(b) { return b; }
    }
    globalThis.SourceBuffer = SB;
    const empty = { length: 0 };
    const real = env.document.createElement;
    env.document.createElement = (t) => (t === 'audio' ? { buffered: empty } : real.call(env.document, t));
    try {
        mse._guardSourceBufferMethods();
        const sb = new SB();
        SB.mode = 'ok'; assert.equal(sb.buffered, 'real');
        SB.mode = 'invalid'; assert.equal(sb.buffered, empty, 'a detached source buffer reads as empty');
        SB.mode = 'other'; assert.throws(() => sb.buffered, RangeError);
        assert.equal(sb.remove(), undefined, 'InvalidStateError is swallowed');
        assert.throws(() => sb.abort(), TypeError);
        assert.equal(sb.appendBuffer('data'), 'data');
    } finally { env.document.createElement = real; delete globalThis.SourceBuffer; }
});

test('guarding does nothing when the platform has no buffered property', () => {
    globalThis.SourceBuffer = class {};
    try { assert.doesNotThrow(() => mse._guardSourceBufferMethods()); } finally { delete globalThis.SourceBuffer; }
});

// ── MV container ──────────────────────────────────────────────────────────────

function mvDom(container) {
    const host = { shadowRoot: { querySelector: (s) => (s === 'amp-window-takeover' ? { querySelector: (c) => (c === '.container.takeover' ? container : null) } : null) } };
    env.document.querySelector = (s) => (s === 'apple-music-video-player' ? host : null);
}

test('the MV container resolves as soon as it has a size, polling until then', async () => {
    mock.timers.enable({ apis: ['setTimeout', 'Date'] });
    const c = { offsetHeight: 0 };
    mvDom(c);
    const p = mvc.getMVContainer(new AbortController().signal, 10000);
    mock.timers.tick(300);
    c.offsetHeight = 720;
    mock.timers.tick(100);
    assert.equal(await p, c);
    mock.timers.reset();
});

test('the MV container wait gives up after the timeout', async () => {
    mock.timers.enable({ apis: ['setTimeout', 'Date'] });
    mvDom({ offsetHeight: 0 });
    const p = mvc.getMVContainer(new AbortController().signal, 500);
    mock.timers.tick(700);
    await assert.rejects(p, /MV container not found/);
    mock.timers.reset();
});

test('the MV container wait stops when aborted and does not keep polling', async () => {
    mock.timers.enable({ apis: ['setTimeout', 'Date'] });
    mvDom(null);
    const ac = new AbortController();
    const p = mvc.getMVContainer(ac.signal, 10000);
    ac.abort();
    await assert.rejects(p, /aborted/);
    mock.timers.tick(5000);
    mock.timers.reset();
});

// ── quality popup ─────────────────────────────────────────────────────────────

test('the quality popup is created once, hidden, and reused', () => {
    const a = qp._buildQualityPopup();
    assert.equal(a.id, 'adam-quality-popup');
    assert.equal(a.style.display, 'none');
    assert.equal(a.style.pointerEvents, 'none');
    assert.equal(qp._buildQualityPopup(), a);
    assert.equal(env.document.body.children.length, 1);
});

// ── deep links ────────────────────────────────────────────────────────────────

function fakeMk(over = {}) {
    const calls = [];
    return { calls, storefrontId: 'us',
        changeUserStorefront: async (sf) => calls.push(['sf', sf]),
        setQueue: async (q) => calls.push(['queue', q]),
        play: async () => calls.push(['play']), ...over };
}

test('each deep-link type queues the right item and plays it', async () => {
    mock.method(console, 'log', () => {});
    for (const [type, key] of [['song', 'song'], ['album', 'album'], ['playlist', 'playlist'], ['music-video', 'musicVideo']]) {
        const mk = fakeMk();
        await dla._deepLinkOpen(mk, { type, id: '42' });
        assert.deepEqual(mk.calls, [['queue', { [key]: '42' }], ['play']], type);
    }
});

test('a deep link without an id does nothing', async () => {
    const mk = fakeMk();
    await dla._deepLinkOpen(mk, { type: 'song' });
    assert.deepEqual(mk.calls, []);
});

test('the storefront is switched only when it differs, and a failed switch does not stop playback', async () => {
    mock.method(console, 'log', () => {});
    const same = fakeMk();
    await dla._deepLinkOpen(same, { type: 'song', id: '1', sf: 'us' });
    assert.ok(!same.calls.some((c) => c[0] === 'sf'));
    const diff = fakeMk();
    await dla._deepLinkOpen(diff, { type: 'song', id: '1', sf: 'gb' });
    assert.deepEqual(diff.calls[0], ['sf', 'gb']);
    const broken = fakeMk({ changeUserStorefront: async () => { throw new Error('no'); } });
    await dla._deepLinkOpen(broken, { type: 'song', id: '1', sf: 'gb' });
    assert.deepEqual(broken.calls, [['queue', { song: '1' }], ['play']]);
});

test('an unknown type warns and a failing queue is caught', async () => {
    mock.method(console, 'log', () => {});
    const warn = mock.method(console, 'warn', () => {});
    const err = mock.method(console, 'error', () => {});
    const mk = fakeMk();
    await dla._deepLinkOpen(mk, { type: 'podcast', id: '1' });
    assert.equal(warn.mock.callCount(), 1);
    assert.deepEqual(mk.calls, []);
    await dla._deepLinkOpen(fakeMk({ setQueue: async () => { throw new Error('boom'); } }), { type: 'song', id: '1' });
    assert.equal(err.mock.callCount(), 1);
});

test('an artist link goes through the web player router', async () => {
    mock.method(console, 'log', () => {});
    const pushed = [], events = [];
    globalThis.history = { pushState: (...a) => pushed.push(a) };
    globalThis.PopStateEvent = class { constructor(t) { this.type = t; } };
    env.window.dispatchEvent = (e) => events.push(e.type);
    try {
        const mk = fakeMk();
        await dla._deepLinkOpen(mk, { type: 'artist', id: '77' });
        assert.deepEqual(pushed, [[{}, '', '/artist/77']]);
        assert.deepEqual(events, ['popstate']);
        assert.deepEqual(mk.calls, []);
    } finally { delete globalThis.history; delete globalThis.PopStateEvent; delete env.window.dispatchEvent; }
});

// ── auth wiring ───────────────────────────────────────────────────────────────

function authMk(status) {
    const handlers = [];
    return { authorizationStatus: status, addEventListener: (t, f) => handlers.push([t, f]), handlers };
}

test('signed in: the main process is told and the page takes the saved theme mode', async () => {
    const told = [];
    env.window.adamBridge = { authState: (v) => told.push(v), getPrefs: async () => ({ themeMode: 'solid' }) };
    const mk = authMk(3);
    aw._authStateSetup(mk);
    await tick();
    assert.deepEqual(told, [true]);
    assert.equal(env.document.body.getAttribute('data-adam-mode'), 'solid');
    assert.equal(mk.handlers[0][0], 'authorizationStatusDidChange');
});

test('signed in without a saved mode uses accent; a failing prefs read also falls back to accent', async () => {
    env.window.adamBridge = { authState() {}, getPrefs: async () => ({}) };
    aw._authStateSetup(authMk(3)); await tick();
    assert.equal(env.document.body.getAttribute('data-adam-mode'), 'accent');
    env.window.adamBridge = { authState() {}, getPrefs: async () => { throw new Error('ipc'); } };
    env.document.body.setAttribute('data-adam-mode', 'x');
    aw._authStateSetup(authMk(3)); await tick();
    assert.equal(env.document.body.getAttribute('data-adam-mode'), 'accent');
});

test('signed out always uses the blur mode, even without a bridge', async () => {
    aw._authStateSetup(authMk(0)); await tick();
    assert.equal(env.document.body.getAttribute('data-adam-mode'), 'blur');
    const told = [];
    env.window.adamBridge = { authState: (v) => told.push(v) };
    aw._authStateSetup(authMk(2)); await tick();
    assert.deepEqual(told, [false]);
});

test('a later status change is reported again', async () => {
    const told = [];
    env.window.adamBridge = { authState: (v) => told.push(v), getPrefs: async () => ({}) };
    const mk = authMk(0);
    aw._authStateSetup(mk); await tick();
    mk.authorizationStatus = 3;
    mk.handlers[0][1](); await tick();
    assert.deepEqual(told, [false, true]);
    assert.equal(env.document.body.getAttribute('data-adam-mode'), 'accent');
});

// ── gapless pre-cache ─────────────────────────────────────────────────────────

test('the engine reply to a pre-cache request is logged by status', () => {
    const log = mock.method(console, 'log', () => {});
    const warn = mock.method(console, 'warn', () => {});
    gp._prewarmHandlePrecache({ status: 204 });
    gp._prewarmHandlePrecache({ status: 202 });
    assert.equal(log.mock.callCount(), 2);
    assert.match(log.mock.calls[0].arguments[0], /already populated/);
    assert.match(log.mock.calls[1].arguments[0], /started/);
    gp._prewarmHandlePrecache({ status: 500 });
    assert.match(warn.mock.calls[0].arguments[0], /unexpected 500/);
});

// ── queue history ─────────────────────────────────────────────────────────────

test('history helpers: artwork size, HTML escaping, duration, one-time styles', () => {
    assert.equal(qh._histArtUrl({ url: 'https://x/{w}x{h}.jpg' }), 'https://x/48x48.jpg');
    assert.equal(qh._histArtUrl({ url: 'https://x/{w}x{h}.jpg' }, 96), 'https://x/96x96.jpg');
    assert.equal(qh._histArtUrl({}), null);
    assert.equal(qh._histArtUrl(undefined), null);
    assert.equal(qh._histEscape('<b a="1">&</b>'), '&lt;b a=&quot;1&quot;&gt;&amp;&lt;/b&gt;');
    assert.equal(qh._histEscape(null), '');
    assert.equal(qh._histEscape(0), '');
    assert.equal(qh._histEscape("it's"), "it's");
    assert.equal(qh._histFmtDur(0), '');
    assert.equal(qh._histFmtDur(undefined), '');
    assert.equal(qh._histFmtDur(65000), '1:05');
    assert.equal(qh._histFmtDur(59600), '1:00');
    assert.equal(qh._histFmtDur(3600000), '60:00');
    qh._histInjectStyles(); qh._histInjectStyles();
    assert.equal(env.document.head.children.length, 1);
    assert.match(env.document.head.children[0].textContent, /adam-history-section/);
});

// ── transport controls ────────────────────────────────────────────────────────

class FakeObserver { constructor(cb) { this.cb = cb; FakeObserver.last = this; this.connected = false; } observe() { this.connected = true; } disconnect() { this.connected = false; } }

function transport(state) {
    globalThis.MutationObserver = FakeObserver;
    const d = env.document;
    const mkHost = (tag, attrs = {}) => {
        const h = d.createElement(tag);
        for (const [k, v] of Object.entries(attrs)) h.setAttribute(k, v);
        const native = d.createElement('button'); native.style.display = 'flex';
        h.appendChild(native); d.body.appendChild(h);
        return { host: h, native };
    };
    const play = mkHost('amp-playback-controls-play');
    const prev = mkHost('amp-playback-controls-item-skip', { direction: 'previous' });
    const next = mkHost('amp-playback-controls-item-skip', { direction: 'next' });
    const sent = [];
    const ctl = tc.installTransportControls({ root: d, state: () => state, command: (c) => sent.push(c) });
    const ours = (h) => h.host.querySelector('[data-aml-transport]');
    return { play, prev, next, sent, ctl, ours };
}
afterEach(() => { delete globalThis.MutationObserver; });

test('inactive session: Apple\'s own buttons are left alone and nothing is added', () => {
    const t = transport({ active: false });
    assert.equal(t.play.native.style.display, 'flex');
    assert.equal(t.ours(t.play), null);
});

test('active session: native buttons are hidden and replaced; play shows the right icon and label', () => {
    const state = { active: true, paused: true, canPrevious: false, canNext: true };
    const t = transport(state);
    assert.equal(t.play.native.style.display, 'none');
    const btn = t.ours(t.play);
    assert.equal(btn.getAttribute('aria-label'), 'Play');
    state.paused = false; t.ctl.sync();
    assert.equal(btn.getAttribute('aria-label'), 'Pause');
    assert.equal(t.play.host.querySelectorAll('[data-aml-transport]').length, 1, 'sync does not stack buttons');
});

test('skip buttons follow canPrevious / canNext', () => {
    const t = transport({ active: true, paused: false, canPrevious: false, canNext: true });
    const p = t.ours(t.prev), n = t.ours(t.next);
    assert.equal(p.disabled, true); assert.equal(p.style.opacity, '0.35');
    assert.equal(n.disabled, false); assert.equal(n.style.opacity, '');
    assert.equal(p.getAttribute('aria-label'), 'Previous track');
    assert.equal(n.getAttribute('aria-label'), 'Next track');
    assert.equal(p.dataset.amlTransport, 'previous');
});

test('clicking sends play/pause for the current state, or the skip direction, and swallows the event', () => {
    const state = { active: true, paused: true, canPrevious: true, canNext: true };
    const t = transport(state);
    const ev = t.ours(t.play).dispatch('click');
    assert.equal(ev.defaultPrevented, true);
    state.paused = false;
    t.ours(t.play).click(); t.ours(t.prev).click(); t.ours(t.next).click();
    assert.deepEqual(t.sent, ['play', 'pause', 'previous', 'next']);
});

test('a click after the session ended sends nothing', () => {
    const state = { active: true, paused: false, canPrevious: true, canNext: true };
    const t = transport(state);
    const btn = t.ours(t.play);
    state.active = false;
    btn.click();
    assert.deepEqual(t.sent, []);
});

test('the session ending restores the native buttons and removes ours; dispose does the same and stops observing', () => {
    const state = { active: true, paused: false, canPrevious: true, canNext: true };
    const t = transport(state);
    state.active = false; t.ctl.sync();
    assert.equal(t.play.native.style.display, 'flex');
    assert.equal(t.ours(t.play), null);
    state.active = true; t.ctl.sync();
    assert.equal(t.play.native.style.display, 'none');
    t.ctl.dispose();
    assert.equal(t.play.native.style.display, 'flex');
    assert.equal(t.ours(t.next), null);
    assert.equal(FakeObserver.last.connected, false);
});

test('a replaced transport subtree re-applies the overrides; unrelated mutations do not', () => {
    const state = { active: true, paused: true, canPrevious: true, canNext: true };
    const t = transport(state);
    state.paused = false;
    FakeObserver.last.cb([{ addedNodes: [{ nodeType: 1, matches: () => false, querySelector: () => null }], removedNodes: [] }]);
    assert.equal(t.ours(t.play).getAttribute('aria-label'), 'Play', 'an unrelated node changes nothing');
    const fresh = env.document.createElement('button');
    FakeObserver.last.cb([{ addedNodes: [fresh], removedNodes: [] }]);
    assert.equal(t.ours(t.play).getAttribute('aria-label'), 'Pause');
});

test('a native button that was replaced by the page is hidden again on the next sync', () => {
    const t = transport({ active: true, paused: false, canPrevious: true, canNext: true });
    const replacement = env.document.createElement('button'); replacement.style.display = 'flex';
    t.play.host.appendChild(replacement);
    t.ctl.sync();
    assert.equal(replacement.style.display, 'none');
});
