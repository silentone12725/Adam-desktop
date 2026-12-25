// A stand-in for the music.apple.com page: DOM, media elements, MusicKit, the engine's HTTP API and adamBridge,
// enough to inject the whole renderer bundle (or import its source) and drive it from the outside.
import { readFileSync, mkdtempSync, rmSync } from 'node:fs';
import path from 'node:path';
import { buildSync } from 'esbuild';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { El, createDom, fakeObservers } from './rich-dom.mjs';

// The page dispatches real Event objects; the stand-in's dispatch() takes a type.
El.prototype.dispatchEvent ??= function (ev) { return !this.dispatch(ev.type, { detail: ev.detail }).defaultPrevented; };

// Markup assigned to innerHTML becomes elements, so that the page's own querySelector calls find them.
const VOID = new Set(['input', 'img', 'br', 'hr', 'meta', 'link', 'source', 'path', 'circle', 'rect', 'line', 'stop']);
const decode = (t) => t.replace(/&(amp|lt|gt|quot|#39|nbsp);/g, (_, e) => ({ amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'", nbsp: ' ' }[e]));
const camel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
function build(parent, html) {
    const stack = [parent];
    for (const [token, close, tag, attrs, selfClose, text] of String(html).replace(/<!--[\s\S]*?-->/g, '')
        .matchAll(/<(\/)?([a-zA-Z][\w-]*)((?:[^>"']|"[^"]*"|'[^']*')*?)(\/)?>|([^<]+|<)/g)) {
        const top = stack.at(-1);
        if (text !== undefined) { if (token.trim()) top.append(parent.ownerDocument.createTextNode(decode(token))); continue; }
        if (close) { const i = stack.findLastIndex((e) => e.tagName === tag.toUpperCase()); if (i > 0) stack.length = i; continue; }
        const el = parent.ownerDocument.createElement(tag);
        for (const [, name, a, b, c] of attrs.matchAll(/([^\s=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g)) {
            const value = decode(a ?? b ?? c ?? '');
            el.setAttribute(name, value);
            if (name === 'style') el.style.cssText = value;
            else if (name.startsWith('data-')) el.dataset[camel(name.slice(5))] = value;
            else if (['checked', 'selected', 'disabled', 'hidden'].includes(name)) el[name] = true;
            else if (['value', 'type', 'src', 'href', 'title', 'name', 'min', 'max', 'step', 'placeholder'].includes(name)) el[name] = value;
        }
        top.append(el);
        if (!selfClose && !VOID.has(tag.toLowerCase())) stack.push(el);
    }
}
Object.defineProperty(El.prototype, 'innerHTML', {
    configurable: true,
    get() { return this._html; },
    set(v) { this._detachAll(); this._text = ''; this._html = ''; if (this.ownerDocument) build(this, v); this._html = String(v); },
});

// A canvas that accepts every drawing call; reading pixels gives a flat colourful image.
El.prototype.getContext = function () {
    const data = (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4).map((_, i) => (i % 4 === 3 ? 255 : (i % 4) * 60 + 40)) });
    const calls = { getImageData: (_x, _y, w, h) => data(w, h), createImageData: data, measureText: (t) => ({ width: String(t).length * 6 }),
        createLinearGradient: () => ({ addColorStop() {} }), createRadialGradient: () => ({ addColorStop() {} }) };
    return new Proxy(calls, { get: (o, k) => (k in o ? o[k] : () => {}), set: () => true });
};
El.prototype.toDataURL = () => 'data:image/png;base64,AA==';
El.prototype.removeAttribute ??= function (k) { delete this._attrs[k]; };
El.prototype.getBoundingClientRect = function () { return this.rect ?? { top: 0, left: 0, x: 0, y: 0, width: 200, height: 40, right: 200, bottom: 40 }; };

El.prototype.insertAdjacentElement ??= function (where, el) {
    if (where === 'afterbegin') this.prepend(el); else if (where === 'beforeend') this.append(el);
    else this.parentNode?.insertBefore(el, where === 'beforebegin' ? this : this.parentNode.children[this.parentNode.children.indexOf(this) + 1] ?? null);
    return el;
};
for (const [name, value] of [['offsetHeight', 500], ['offsetWidth', 900], ['clientWidth', 900], ['clientHeight', 500]]) {
    Object.defineProperty(El.prototype, name, { configurable: true, get() { return this['_' + name] ?? value; }, set(v) { this['_' + name] = v; } });
}
/** Gives `el` an open shadow root filled with `html`. */
export function shadow(el, html = '') {
    const root = el.ownerDocument.createElement('shadow-root');
    root.parentNode = null;
    root.getElementById = (id) => root.querySelector('#' + id);
    root.innerHTML = html;
    el.shadowRoot = root;
    return root;
}

// Held here: importSource() replaces the process's globals with the page's, which are built on these.
const real = { setTimeout, clearTimeout, setInterval, clearInterval };
export const sleep = (ms) => new Promise((r) => real.setTimeout(r, ms));
export async function until(cond, ms = 4000) {
    const end = Date.now() + ms;
    for (;;) { const v = cond(); if (v) return v; if (Date.now() > end) throw new Error('timed out: ' + cond); await sleep(5); }
}

function mediaClass() {
    class Media extends El {
        constructor(tag, doc) {
            super(tag, doc);
            Object.assign(this, { _paused: true, ended: false, readyState: 4, volume: 1, muted: false, duration: 180,
                playbackRate: 1, buffered: { length: 0, start: () => 0, end: () => 0 }, seeking: false,
                _src: '', _time: 0, played: 0, loads: 0, videoWidth: 0, videoHeight: 0, textTracks: Object.assign([], { addEventListener() {}, removeEventListener() {} }) });
        }
        get src() { return this._src; }
        set src(v) { this._src = String(v); }
        get currentSrc() { return this._src; }
        get currentTime() { return this._time; }
        set currentTime(v) { this._time = v; this.dispatch('seeking'); }
        get paused() { return this._paused; }
        play() { this._paused = false; this.played++; this.dispatch('play'); this.dispatch('playing'); return Promise.resolve(); }
        pause() { this._paused = true; this.dispatch('pause'); }
        load() { this.loads++; }
        canPlayType() { return 'probably'; }
        addTextTrack() { return { mode: 'hidden', cues: [], addCue(c) { this.cues.push(c); }, removeCue() {} }; }
        requestFullscreen() { return Promise.resolve(); }
        removeAttribute(k) { if (k === 'src') this._src = ''; else delete this._attrs[k]; }
    }
    return Media;
}

/** A MusicKit instance with a settable queue. */
export function fakeMusicKit() {
    const listeners = {};
    const mk = {
        storefrontId: 'us', developerToken: 'dev', musicUserToken: 'mut', playbackState: 0, volume: 1,
        currentPlaybackTime: 0, currentPlaybackDuration: 0, shuffleMode: 0, repeatMode: 0, isPlaying: false,
        nowPlayingItem: null, calls: [],
        queue: { items: [], position: -1, addEventListener() {}, removeEventListener() {} },
        addEventListener(t, f) { (listeners[t] ??= []).push(f); },
        removeEventListener(t, f) { listeners[t] = (listeners[t] ?? []).filter((x) => x !== f); },
        async emit(t, ev) { for (const f of [...(listeners[t] ?? [])]) await f(ev); },
        listeners,
    };
    for (const name of ['play', 'pause', 'stop', 'seekToTime', 'setQueue', 'changeToMediaAtIndex', 'skipToNextItem', 'skipToPreviousItem']) {
        mk[name] = async (...a) => { mk.calls.push([name, ...a]); };
    }
    mk.api = { v3: { music: async () => ({ data: { data: [] } }) }, music: async () => ({ data: { data: [] } }) };
    return mk;
}

export const song = (id, extra = {}) => ({ id, type: 'songs', attributes: { name: `Song ${id}`, artistName: 'A', albumName: 'B', durationInMillis: 180000, artwork: { url: 'https://x/{w}x{h}.jpg' }, playParams: { id, kind: 'song' } }, ...extra });

/** Builds the globals of a page. `routes` maps [method, path regexp] to a handler returning a body or Response. */
export function fakePage({ prefs = {}, capabilities = { lossless: true, atmos: false }, storage = {} } = {}) {
    const document = createDom();
    const Media = mediaClass();
    const create = document.createElement;
    class Dialog extends El { showModal() { this.open = true; } close() { this.open = false; this.dispatch('close'); } }
    document.createElement = (tag) => (/^(audio|video)$/i.test(tag) ? new Media(tag, document) : /^dialog$/i.test(tag) ? new Dialog(tag, document) : create(tag));
    document.createElementNS = (_, tag) => document.createElement(tag);
    const audio = document.createElement('audio');
    audio.id = 'apple-music-player';
    document.body.append(audio);

    const requests = [];
    const routes = [];
    const route = (method, re, handler) => routes.unshift([method, re, handler]);
    const fetch = async (url, opts = {}) => {
        const u = new URL(url, 'https://music.apple.com');
        const method = (opts.method ?? 'GET').toUpperCase();
        let body = opts.body;
        try { body = JSON.parse(body); } catch {}
        requests.push({ method, path: u.pathname, query: u.searchParams, body, url: String(url) });
        const hit = routes.find(([m, re]) => m === method && re.test(u.pathname));
        const out = hit ? await hit[2]({ url: u, body, opts }) : {};
        if (out instanceof Response) return out;
        return new Response(JSON.stringify(out ?? {}), { status: 200, headers: { 'Content-Type': 'application/json' } });
    };

    const bridgeCalls = [];
    const bridgeHandlers = {};
    const answers = { getPrefs: async () => prefs, getThemeInfo: async () => ({ mode: 'preset', palette: {}, themePresets: [] }) };
    const bridge = new Proxy({}, {
        get(assigned, name) {
            if (name in assigned) return assigned[name];
            if (name === 'isDev' || name === 'debug') return false;
            if (name === 'platform') return 'linux';
            if (typeof name !== 'string' || name === 'then') return undefined;
            return (...args) => {
                bridgeCalls.push([name, ...args]);
                if (/^on[A-Z]/.test(name)) { bridgeHandlers[name] = args[0]; return () => {}; }
                return (answers[name] ?? (async () => null))(...args);
            };
        },
    });

    const store = new Map(Object.entries(storage));
    const localStorage = new Proxy({
        getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => { store.set(k, String(v)); },
        removeItem: (k) => { store.delete(k); }, clear: () => store.clear(), key: (i) => [...store.keys()][i] ?? null,
        get length() { return store.size; },
    }, { ownKeys: () => [...store.keys()], getOwnPropertyDescriptor: () => ({ enumerable: true, configurable: true }) });

    const sse = {};
    const engine = {
        on(t, f) { (sse[t] ??= []).push(f); return () => {}; }, off() {},
        emit(t, msg) { for (const f of sse[t] ?? []) f(msg); },
        waitFor: async () => ({ meta: { id: 1, generation: 1, reason: 'start' }, payload: { snapshot: { capabilities, drm: { session: 'valid' } } } }),
    };

    class SourceBuffer extends El {
        constructor() { super('sourcebuffer', document); this.updating = false; this.appended = []; this.mode = 'segments'; this.timestampOffset = 0; this.buffered = { length: 0, start: () => 0, end: () => 0 }; }
        appendBuffer(b) { this.appended.push(b); this.updating = true; queueMicrotask(() => { this.updating = false; this.dispatch('updateend'); }); }
        remove() { queueMicrotask(() => this.dispatch('updateend')); }
        abort() {}
    }
    class MediaSource extends El {
        static isTypeSupported() { return true; }
        constructor() { super('mediasource', document); this.readyState = 'closed'; this.sourceBuffers = []; this.duration = NaN; MediaSource.all.push(this); }
        open() { this.readyState = 'open'; this.dispatch('sourceopen'); }
        addSourceBuffer() { const sb = new SourceBuffer(); this.sourceBuffers.push(sb); return sb; }
        removeSourceBuffer() {} endOfStream() { this.readyState = 'ended'; }
    }
    MediaSource.all = [];
    let blobs = 0;
    class PageURL extends URL {}
    PageURL.createObjectURL = (ms) => { const u = `blob:page/${++blobs}`; if (ms?.open) setTimeout(() => ms.open(), 0); return u; };
    PageURL.revokeObjectURL = () => {};

    const Observer = fakeObservers();
    const winListeners = {};
    const logs = [];
    const console_ = {};
    for (const m of ["log", "warn", "error", "info", "debug"]) console_[m] = (...a) => { logs.push([m, a.map(String).join(" ")]); if (process.env.PAGE_LOG) process.stderr.write(a.map((x) => x?.stack ?? String(x)).join(' ') + '\n'); };

    const timers = new Set();
    const intervals = new Set();
    const mk = fakeMusicKit();
    const g = {
        document, localStorage, fetch, console: console_,
        adamBridge: bridge, _adamEngine: engine,
        MusicKit: { getInstance: () => mk, PlaybackStates: { none: 0, loading: 1, playing: 2, paused: 3, stopped: 4, ended: 5, seeking: 6, waiting: 8, stalled: 9, completed: 10 } },
        HTMLMediaElement: Media, HTMLAudioElement: Media, HTMLVideoElement: Media, HTMLDialogElement: document.createElement('dialog').constructor, HTMLElement: El, Element: El, Node: El,
        SourceBuffer, MediaSource, URL: PageURL, URLSearchParams, Response, Request, Headers, Blob, AbortController, AbortSignal,
        TextEncoder, TextDecoder, ReadableStream, performance, structuredClone, queueMicrotask, atob, btoa, crypto: globalThis.crypto,
        MutationObserver: Observer, ResizeObserver: Observer, IntersectionObserver: Observer,
        Audio: function () { return document.createElement('audio'); },
        VTTCue: class { constructor(s, e, t) { this.startTime = s; this.endTime = e; this.text = t; } },
        Event: class { constructor(type, o) { this.type = type; Object.assign(this, o); } },
        CustomEvent: class { constructor(type, o) { this.type = type; this.detail = o?.detail; } },
        KeyboardEvent: class { constructor(type, o) { Object.assign(this, o, { type }); } },
        DOMParser: class { parseFromString() { return createDom(); } },
        navigator: { userAgent: 'test', platform: 'Linux', mediaSession: { setActionHandler() {}, setPositionState() {}, metadata: null, playbackState: 'none' }, clipboard: { writeText: async () => {} } },
        location: { href: 'https://music.apple.com/us/new', pathname: '/us/new', origin: 'https://music.apple.com', search: '', assign() {}, reload() {} },
        history: { pushState() {}, replaceState() {}, back() {} },
        requestAnimationFrame: (f) => { const t = real.setTimeout(() => f(performance.now()), 16); timers.add(t); return t; },
        cancelAnimationFrame: (t) => real.clearTimeout(t),
        setTimeout: (f, ms, ...a) => { const t = real.setTimeout(() => { timers.delete(t); f(...a); }, ms); timers.add(t); return t; },
        clearTimeout: (t) => { real.clearTimeout(t); timers.delete(t); },
        setInterval: (f, ms, ...a) => { const t = real.setInterval(f, ms, ...a); intervals.add(t); return t; },
        clearInterval: (t) => { real.clearInterval(t); intervals.delete(t); },
        getComputedStyle: () => new Proxy({ getPropertyValue: () => '' }, { get: (o, k) => o[k] ?? '' }),
        matchMedia: () => ({ matches: false, addEventListener() {}, addListener() {} }),
        addEventListener: (t, f) => { (winListeners[t] ??= []).push(f); },
        removeEventListener: (t, f) => { winListeners[t] = (winListeners[t] ?? []).filter((x) => x !== f); },
        dispatchEvent: (e) => { for (const f of [...(winListeners[e.type] ?? [])]) f(e); return true; },
        scrollTo() {}, open() {}, innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
    };
    const stop = () => { for (const t of timers) real.clearTimeout(t); for (const t of intervals) real.clearInterval(t); };
    return { g, document, audio, mk, engine, bridge, bridgeCalls, bridgeHandlers, answers, requests, route, logs, observers: Observer, winListeners, store, MediaSource, stop };
}

export const electronFile = (rel) => fileURLToPath(new URL(`../../${rel}`, import.meta.url));

// The same esbuild run as scripts/build-renderer.sh, with a source map and wrapped in `with (page)`, then loaded with
// require: every page gets fresh module state, and coverage is counted against src/ (run with --enable-source-maps).
// The injection test keeps running the committed engine-bundle.js itself in a vm context, and bundle-sync keeps it fresh.
let mapped;
function mappedBundle() {
    if (!mapped) {
        // Inside the package, or the coverage report drops it before applying the source map; removed on exit.
        const dir = mkdtempSync(electronFile('.test-bundle-'));
        process.on('exit', () => rmSync(dir, { recursive: true, force: true }));
        const file = path.join(dir, 'engine-bundle.cjs');
        buildSync({ entryPoints: [electronFile('src/engine-playback.js')], bundle: true, format: 'iife', outfile: file, sourcemap: 'inline', logLevel: 'error',
            banner: { js: 'module.exports = function (__page) { with (__page) {' }, footer: { js: '} };' } });
        mapped = createRequire(import.meta.url)(file);
    }
    return mapped;
}

// Identifiers the page does not define come from this process: the page's globals shadow them.
function runInPage(page) {
    const g = page.g;
    g.window = g.self = g.globalThis = g;
    mappedBundle()(g);
    page.win = g;
    return g;
}

/** Injects the renderer bundle into a fresh page, as main.mjs does with executeJavaScript. */
export function injectBundle(page, { built = false } = {}) {
    if (!built) return runInPage(page);
    const context = vm.createContext(page.g);
    context.window = context.self = context;
    const file = electronFile('engine-bundle.js');
    vm.runInContext(readFileSync(file, 'utf8'), context, { filename: pathToFileURL(file).href });
    page.win = context;
    return context;
}

/** An engine that resolves every id to a session of `codec` and reports `status` to the VLC poll. */
export function fakeEngine(page, { codec = 'alac', durationMs = 180000 } = {}) {
    const state = { codec, durationMs, status: { state: 'playing', posMs: 1000, lengthMs: durationMs, volume: 100, muted: false, eof: false, audioPlayed: 1 }, opened: [] };
    let n = 0;
    page.route('POST', /\/api\/v1\/playback$/, ({ body }) => {
        const sess = { sessionId: `s${++n}`, assetId: body.assetId, codec: state.codec, durationMs: state.durationMs, sampleRate: 44100, bitDepth: 16, capabilities: {} };
        state.opened.push(sess);
        return sess;
    });
    page.route('GET', /\/api\/v1\/vlc\/time$/, () => {
        if (state.status.advance) state.status.audioPlayed += 1;
        return { ...state.status };
    });
    state.status.advance = true;
    return state;
}

export const sent = (page, method, re) => page.requests.filter((r) => r.method === method && re.test(r.path));

/** Puts `item` in MusicKit and announces it, as Apple's player does. */
export async function play(page, item, queue = [item]) {
    page.mk.queue.items = queue;
    page.mk.queue.position = queue.indexOf(item);
    page.mk.nowPlayingItem = item;
    page.mk.playbackState = 2;
    await page.mk.emit('nowPlayingItemDidChange', { item });
}
