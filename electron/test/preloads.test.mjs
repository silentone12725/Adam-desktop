// The preload scripts: what each one exposes to its page, on which origins, and which IPC channel every method uses.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createDom, runScript, fakeObservers } from './helpers/rich-dom.mjs';

// Values built inside the script's context have other prototypes; compare them as plain data.
const plain = (a) => a.map((v) => (v && typeof v === 'object' ? JSON.parse(JSON.stringify(v)) : v));

function load(rel, { url = 'https://music.apple.com/us/home', argv = [], readyState = 'complete', noRoot = false } = {}) {
    const exposed = {}, sent = [], invoked = [], listeners = {}, timers = [], winListeners = {};
    const ipcRenderer = {
        send: (...a) => sent.push(plain(a)),
        invoke: (...a) => { invoked.push(plain(a)); return Promise.resolve(); },
        on: (ch, fn) => { listeners[ch] = fn; },
    };
    const document = createDom();
    document.readyState = readyState;
    const Observer = fakeObservers();
    const scripts = [];
    const root = document.documentElement;
    const append = root.appendChild.bind(root);
    root.appendChild = (n) => { if (n.tagName === 'SCRIPT') scripts.push(n.textContent); return append(n); };
    if (noRoot) document.documentElement = null;
    const u = new URL(url);
    const window = {
        addEventListener: (t, fn) => { winListeners[t] = fn; },
        removeEventListener: (t, fn) => { if (winListeners[t] === fn) delete winListeners[t]; },
    };
    const context = runScript(rel, {
        require: (name) => { assert.equal(name, 'electron'); return { contextBridge: { exposeInMainWorld: (k, v) => { exposed[k] = v; } }, ipcRenderer }; },
        location: u, document, window, MutationObserver: Observer, console: { log() {}, warn() {} },
        process: { defaultApp: true, platform: 'linux', argv },
        setTimeout: (fn, ms) => { timers.push({ fn, ms }); return timers.length; }, clearTimeout() {},
        setInterval: (fn, ms) => { timers.push({ fn, ms, interval: true }); return timers.length; }, clearInterval() {},
        Date,
    });
    return { exposed, sent, invoked, listeners, document, root, Observer, scripts, timers, winListeners, context };
}

test('the sign-in popup preload exposes nothing', () => {
    const { exposed } = load('auth-preload.cjs');
    assert.equal(Object.keys(exposed).length, 0);
});

test('the mini player gets exactly its four bridge functions, each on its own channel', () => {
    const { exposed, sent, listeners } = load('miniplayer-preload.cjs');
    assert.equal(Object.keys(exposed).join(), 'bridge');
    const b = exposed.bridge;
    let got = null;
    b.onUpdate((d) => { got = d; });
    listeners['miniplayer:state']({}, { name: 'x' });
    assert.deepEqual(got, { name: 'x' });
    b.cmd('next'); b.expand(); b.close();
    assert.deepEqual(sent, [['miniplayer:cmd', 'next'], ['miniplayer:expand'], ['miniplayer:toggle']]);
});

test('adamBridge is exposed only to https://music.apple.com', () => {
    for (const url of ['http://music.apple.com/', 'https://music.apple.com.evil.example/', 'https://beta.music.apple.com/', 'https://idmsa.apple.com/']) {
        const { exposed } = load('preload.cjs', { url });
        assert.equal(exposed.adamBridge, undefined, url);
        assert.equal(typeof exposed.adamReady, 'function', url);
    }
});

test('a non-Apple page gets neither the DRM patch nor the page styles', () => {
    const { scripts, document } = load('preload.cjs', { url: 'https://apple.com.evil.example/' });
    assert.equal(scripts.length, 0);
    assert.equal(document.getElementById('adam-style'), null);
});

test('every adamBridge method reaches the channel it names', () => {
    const { exposed, sent, invoked, listeners } = load('preload.cjs', { argv: ['--adam-debug=1'] });
    const b = exposed.adamBridge;
    assert.equal(b.isDev, true);
    assert.equal(b.debug, true);
    assert.equal(b.platform, 'linux');
    exposed.adamReady();
    assert.deepEqual(sent.pop(), ['app:ui-ready']);

    const invokes = {
        getPrefs: 'prefs:get', getThemeInfo: 'theme:get-info', audioOutputs: 'audio:outputs', settingsBackup: 'settings:backup',
        settingsRestore: 'settings:restore', getTelemetry: 'telemetry:describe', setTelemetryConsent: 'telemetry:set-consent',
        deleteAllData: 'app:delete-all-data', identitySaveFile: 'identity:save-file', identityOpenFile: 'identity:open-file',
        resetThemePalette: 'theme:reset-palette', importThemeCss: 'theme:import-css', saveThemePreset: 'theme:save-preset',
        exportThemePreset: 'theme:export-preset', importThemePreset: 'theme:import-preset', setAcrylic: 'acrylic:set',
        chooseDownloadDir: 'dialog:choose-download-dir', startupGet: 'startup:get', startupSet: 'startup:set', linksGet: 'links:get',
        linksSet: 'links:set', storeRead: 'store:read', storeWrite: 'store:write', storeDelete: 'store:delete',
        getPowerProfile: 'system:powerProfile', drmSaveCredentials: 'drm:save-credentials', drmSavedEmail: 'drm:saved-email',
        lastfmStatus: 'lastfm:status', lastfmSetCredentials: 'lastfm:set-credentials', lastfmAuth: 'lastfm:auth',
        lastfmSession: 'lastfm:session', lastfmDisconnect: 'lastfm:disconnect', lbStatus: 'lb:status',
        lbSetToken: 'lb:set-token', lbDisconnect: 'lb:disconnect',
    };
    for (const [method, channel] of Object.entries(invokes)) { b[method]('a', 'b'); assert.equal(invoked.pop()[0], channel, method); }

    const sends = {
        setPref: 'pref:set', setZoom: 'view:zoom', setGlassBlur: 'view:glass-blur', setBgBlur: 'view:bg-blur', setTweak: 'view:tweak',
        setThemeMode: 'theme:set-mode', setThemeAppearance: 'theme:set-appearance', setThemePalette: 'theme:set-palette',
        deleteThemePreset: 'theme:delete-preset', applyThemePreset: 'theme:apply-preset', setNavOpacity: 'view:nav-opacity',
        mprisUpdate: 'mpris:update', mediaCmd: 'media:cmd', appRestart: 'app:restart', discordUpdate: 'discord:update',
        discordClear: 'discord:clear', discordDisable: 'discord:disable', lastfmNowPlaying: 'lastfm:nowplaying',
        lastfmScrobble: 'lastfm:scrobble', lbNowPlaying: 'lb:nowplaying', lbScrobble: 'lb:scrobble',
        toggleMiniPlayer: 'miniplayer:toggle', openExternal: 'app:open-external',
    };
    for (const [method, channel] of Object.entries(sends)) { b[method]('a', 'b'); assert.equal(sent.pop()[0], channel, method); }

    b.authState('yes'); assert.deepEqual(sent.pop(), ['app:auth-state', false], 'only the boolean true counts as signed in');
    b.authState(true); assert.deepEqual(sent.pop(), ['app:auth-state', true]);
    b.eqSaveFile('a.txt', 'body'); assert.deepEqual(invoked.pop(), ['eq:save-file', { filename: 'a.txt', content: 'body' }]);
    b.eqOpenFile(); assert.deepEqual(invoked.pop(), ['eq:open-file', undefined]);
    b.eqOpenFile(['f']); assert.deepEqual(invoked.pop(), ['eq:open-file', { filters: ['f'] }]);
    b.drmClearCredentials(); assert.deepEqual(invoked.pop(), ['drm:clear-credentials', { reload: true, backstop: null }]);
    b.drmClearCredentials({ reload: false, backstop: 5 }); assert.deepEqual(invoked.pop(), ['drm:clear-credentials', { reload: false, backstop: 5 }]);

    const seen = [];
    b.onMprisCmd((c) => seen.push(c)); listeners['mpris:cmd']({}, 'play');
    b.onMiniSync(() => seen.push('sync')); listeners['miniplayer:sync']();
    b.onFlushAndQuit(() => seen.push('quit')); listeners['app:flush-and-quit']();
    b.onOpenUrl((i) => seen.push(i)); listeners['adam:open']({}, { kind: 'song' });
    assert.deepEqual(seen, ['play', 'sync', 'quit', { kind: 'song' }]);
});

test('the DRM probe patch is injected at once, or as soon as <html> appears', () => {
    const now = load('preload.cjs');
    assert.equal(now.scripts.length, 1);
    assert.match(now.scripts[0], /requestMediaKeySystemAccess/);

    const late = load('preload.cjs', { noRoot: true, readyState: 'loading' });
    assert.equal(late.scripts.length, 0);
    const obs = late.Observer.all.find((o) => o.targets.some((t) => t.target === late.document));
    obs.fire();
    assert.equal(late.scripts.length, 0, 'still no root');
    late.document.documentElement = late.root;
    obs.fire();
    assert.equal(late.scripts.length, 1);
    assert.equal(obs.connected, false);
});

test('the lossless mark goes into the player title, hides PREVIEW badges, and returns after the player is rebuilt', () => {
    const h = load('preload.cjs', { readyState: 'loading' });
    const { document, Observer, timers } = h;
    const badge = document.createElement('cwc-badge'); badge.textContent = ' preview ';
    document.body.appendChild(badge);
    h.document.dispatch('DOMContentLoaded');
    assert.ok(document.getElementById('adam-style'));

    const bodyObs = Observer.on(document.body)[0];
    bodyObs.fire();
    timers.filter((t) => t.ms === 80).pop().fn();           // no player bar yet: keeps watching
    assert.equal(document.getElementById('adam-lossless-icon'), null);
    assert.equal(badge.style.display, 'none');

    const anchor = document.createElement('div'); anchor.className = 'web-chrome-playback-lcd__track-name-wrapper';
    document.body.appendChild(anchor);
    Observer.on(document.body)[0].fire();
    timers.filter((t) => t.ms === 80).pop().fn();
    const icon = document.getElementById('adam-lossless-icon');
    assert.equal(icon.parentNode, anchor);

    const parentObs = Observer.on(anchor)[0];
    parentObs.fire([], parentObs);
    assert.equal(parentObs.connected, true, 'still attached: nothing to do');
    icon.remove();
    parentObs.fire([], parentObs);
    assert.equal(document.getElementById('adam-lossless-icon').parentNode, anchor, 'injected again');
    Observer.on(document.body)[0].fire();
    timers.filter((t) => t.ms === 80).pop().fn();           // already there: no second copy
    assert.equal(anchor.children.length, 1);
});

test('a sidebar click before the app has started is held and replayed once the player bar exists', () => {
    const { document, winListeners, timers } = load('preload.cjs');
    const nav = document.createElement('nav');
    const link = document.createElement('a'); link.setAttribute('href', '/us/new');
    nav.appendChild(link); document.body.appendChild(nav);
    let replayed = 0; link.addEventListener('click', () => replayed++);

    const click = (over = {}) => {
        const e = { button: 0, target: link, prevented: false, preventDefault() { this.prevented = true; }, stopImmediatePropagation() {}, ...over };
        winListeners.click(e);
        return e;
    };
    assert.equal(click({ ctrlKey: true }).prevented, false, 'modified clicks pass');
    assert.equal(click({ target: document.body }).prevented, false, 'clicks outside the sidebar pass');
    assert.equal(click().prevented, true);
    assert.equal(click().prevented, true, 'a second early click does not start a second poll');
    const polls = timers.filter((t) => t.interval);
    assert.equal(polls.length, 1);
    polls[0].fn();                                          // not ready yet
    assert.equal(replayed, 0);
    const bar = document.createElement('div'); bar.className = 'player-lcd'; document.body.appendChild(bar);
    polls[0].fn();
    assert.equal(winListeners.click, undefined, 'the guard removes itself');
    timers.filter((t) => t.ms === 50 && !t.interval).pop().fn();
    assert.equal(replayed, 1);
});

test('the click guard gives up after ten seconds, and steps aside once the app is ready', (t) => {
    let now = 1000;
    t.mock.method(Date, 'now', () => now);
    const h = load('preload.cjs');
    const nav = h.document.createElement('nav');
    const link = h.document.createElement('a'); link.setAttribute('href', '/x');
    nav.appendChild(link); h.document.body.appendChild(nav);
    const e = { button: 0, target: link, preventDefault() {}, stopImmediatePropagation() {} };
    h.winListeners.click(e);
    now += 11000;
    h.timers.find((x) => x.interval).fn();
    h.winListeners.click(e);                                // gave up: a new click starts a new poll
    assert.equal(h.timers.filter((x) => x.interval).length, 2);
    const bar = h.document.createElement('div'); bar.className = 'player-lcd'; h.document.body.appendChild(bar);
    h.winListeners.click(e);
    assert.equal(h.winListeners.click, undefined);
});
