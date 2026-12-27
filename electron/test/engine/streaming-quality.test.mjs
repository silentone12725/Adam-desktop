import test from 'node:test';
import assert from 'node:assert/strict';
import { copyFileSync, existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { ensurePrivateDir } from '../../private-fs.mjs';
import { writeFileAtomicSync } from '../../atomic-write.mjs';
import vm from 'node:vm';
import { installDom } from '../helpers/dom-stub.mjs';

const env = installDom();
const primitives = await import('../../src/engine/settings-ui-primitives.js');
const { ensureDropdownStyles } = await import('../../src/engine/themed-select.js');
const src = f => readFileSync(new URL(`../../src/playback/${f}`, import.meta.url), 'utf8');
const panel = src('settings-panel.js'), flagsSource = src('prewarm-state.js'), bootSource = src('setup.js');
function body(name) {
    const start = panel.indexOf(`        function ${name}(`);
    return panel.slice(start, panel.indexOf('\n        }', start) + 10);
}
function setup(prefs, ready = true, bridge = {}) {
    const toggles = [], resets = [], writes = [], flags = [];
    env.window.adamBridge = { ...bridge, setTweak(key, value) { writes.push([key, value]); bridge.setTweak?.(key, value); } };
    const context = vm.createContext({
        ...primitives, ensureDropdownStyles, document: env.document, window: env.window,
        _svgReset: '', fetch: async () => ({ json: async () => ({}) }), ENGINE: '',
        buildDirectOutputRow: () => env.document.createElement('div'), buildLayoutRow: () => env.document.createElement('div'),
        makeRow: (_label, control) => { const row = env.document.createElement('div'); row.appendChild(control); return row; },
        makeSection: () => { const wrap = env.document.createElement('div'); return { wrap, body: wrap }; },
        canEnableAtOnce: () => false, showAtmosPopup() {}, _atmosRefresh() {}, shared: { _streamingQuality: prefs['streaming-quality'] ?? 'lossless' },
        _syncQualityFlags: () => flags.push(context.shared._streamingQuality),
        _adamIOSToggle: (on, callback) => {
            const toggle = primitives._adamIOSToggle(on, callback);
            toggles.push(toggle);
            return toggle;
        },
        _adamMiniBtn: callback => {
            const button = primitives._adamMiniBtn(callback, '');
            resets.push(button);
            return button;
        },
    });
    vm.runInContext(body('_adamMakeQualityDropdown') + '\n' + body('_buildAudioSection'), context);
    const section = context._buildAudioSection(prefs, ready, ready);
    function choose(value) {
        const item = section.wrap.querySelectorAll('.adam-qdrop-item').find(item => item.dataset.value === value);
        assert(item);
        item.dispatch('mousedown');
    }
    return { context, section, toggle: toggles[0], reset: resets[0], choose, prefs, writes, flags };
}

test('enabling Lossless Audio replaces an AAC preference with a saved lossless selection', () => {
    const s = setup({ 'streaming-quality': 'high-quality' });
    assert.equal(s.toggle._cb.checked, false, 'AAC must not be presented as enabled lossless');
    s.toggle.click();
    assert.equal(s.context.shared._streamingQuality, 'lossless');
    assert.equal(s.prefs['streaming-quality'], 'lossless');
    assert(s.writes.some(([key, value]) => key === 'streaming-quality' && value === 'lossless'));
    assert.equal(s.flags.at(-1), 'lossless');
});

test('off and on restore the latest dropdown choice instead of the settings-open snapshot', () => {
    const s = setup({ 'streaming-quality': 'lossless' });
    s.choose('hi-res-lossless');
    s.toggle.click();
    assert.equal(s.context.shared._streamingQuality, 'high-quality');
    s.toggle.click();
    assert.equal(s.context.shared._streamingQuality, 'hi-res-lossless');
    assert.equal(s.prefs['streaming-quality'], 'hi-res-lossless');
});

test('choosing AAC switches Lossless Audio off, and enabling it again restores Hi-Res', () => {
    const s = setup({ 'streaming-quality': 'hi-res-lossless' });
    s.choose('high-quality');
    s.choose('high-quality'); // picking AAC twice must not forget the tier
    assert.equal(s.toggle._cb.checked, false);
    assert(s.writes.some(([key, value]) => key === 'lossless-enabled' && value === false));
    s.toggle.click();
    assert.equal(s.context.shared._streamingQuality, 'hi-res-lossless');
    assert.equal(s.prefs['streaming-quality'], 'hi-res-lossless');
    assert.equal(s.flags.at(-1), 'hi-res-lossless');
});

test('a later explicit plain Lossless choice replaces the remembered Hi-Res tier', () => {
    const s = setup({ 'streaming-quality': 'hi-res-lossless' });
    s.choose('high-quality');
    s.toggle.click();
    s.choose('lossless');
    s.choose('high-quality');
    s.toggle.click();
    assert.equal(s.context.shared._streamingQuality, 'lossless');
});

test('reset becomes the remembered lossless choice for subsequent toggles', () => {
    const s = setup({ 'streaming-quality': 'hi-res-lossless' });
    s.reset.onclick();
    s.toggle.click();
    s.toggle.click();
    assert.equal(s.context.shared._streamingQuality, 'lossless');
});

test('an unavailable DRM session leaves the saved hi-res preference intact', () => {
    const s = setup({ 'streaming-quality': 'hi-res-lossless' }, false);
    assert.equal(s.toggle._cb.checked, false);
    assert.equal(s.toggle.style.pointerEvents, 'none');
    assert.equal(s.prefs['streaming-quality'], 'hi-res-lossless');
    assert.deepEqual(s.writes, []);
});


function profile(t) {
    const dir = mkdtempSync(path.join(tmpdir(), 'adam-quality-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = f => readFileSync(new URL(`../../${f}`, import.meta.url), 'utf8');
    const store = vm.createContext({ CONFIG_DIR: dir, PREF_FILE: path.join(dir, 'prefs.json'),
        readFile: readFileSync, ensurePrivateDir, writeFileAtomicSync, buildTweakCSS: () => '', win: null });
    Object.assign(store, { existsSync, copyFileSync, applyTweakCSS() {}, sendMiniState() {} });
    for (const [from, name] of [['main-store.mjs', 'loadPrefs'], ['main-store.mjs', 'savePrefs'], ['main-view.mjs', 'applyTweak']]) {
        const text = file(from), start = text.indexOf('function ' + name + '(');
        vm.runInContext(text.slice(start, text.indexOf('\n}', start) + 2), store);
    }
    const bridge = { getPrefs: async () => store.loadPrefs(), setTweak: store.applyTweak };
    return async function restart(ready = true) {
        const s = setup(store.loadPrefs(), ready, bridge);
        let drm;
        s.context.window._adamEngine = { on(name, handler) { if (name === 'drm') drm = handler; } };
        Object.assign(s.context, { ENGINE: '', console, syncDirectOutput: async () => {}, registerEqEvents() {},
            _accountSheet: () => ({ onSnapshot() {} }) });
        Object.assign(s.context.shared, { _streamingQuality: 'lossless', _engineCaps: { lossless: ready },
            _snapshotEventId: -1, _credentialChallengeShown: false, _losslessWaitDone: true });
        const flags = flagsSource.indexOf('function _syncQualityFlags(');
        vm.runInContext(flagsSource.slice(flags, flagsSource.indexOf('\n}', flags) + 2), s.context);
        const boot = bootSource.indexOf('window.adamBridge?.getPrefs().then(p =>', bootSource.indexOf('// Push saved cache config'));
        const auth = bootSource.indexOf("window._adamEngine?.on('drm'", boot);
        await vm.runInContext(bootSource.slice(boot, auth), s.context);
        vm.runInContext(bootSource.slice(auth, bootSource.indexOf('\n    });', auth) + 8), s.context);
        return { ...s, drm, saved: store.loadPrefs };
    };
}

test('fresh renderers restore the disabled and re-enabled Hi-Res choice from disk', async t => {
    const restart = profile(t);
    const first = await restart();
    first.choose('hi-res-lossless');
    first.toggle.click();
    const off = await restart();
    assert.equal(off.toggle._cb.checked, false);
    assert.equal(off.context.shared._streamingQuality, 'high-quality');
    assert.equal(off.saved()['streaming-quality'], 'hi-res-lossless');
    off.toggle.click();
    const on = await restart();
    assert.equal(on.toggle._cb.checked, true);
    assert.equal(on.context.window._adamHiRes, true);
});

test('explicit AAC survives restart and enabling Lossless restores the Hi-Res tier', async t => {
    const restart = profile(t);
    const first = await restart();
    first.choose('hi-res-lossless');
    first.choose('high-quality');
    const aac = await restart();
    assert.equal(aac.saved()['streaming-quality'], 'high-quality');
    assert.equal(aac.context.window._adamLossless, false);
    aac.toggle.click();
    const lossless = await restart();
    assert.equal(lossless.context.window._adamLossless, true);
    assert.equal(lossless.context.window._adamHiRes, true);
    assert.equal(lossless.saved()['streaming-quality'], 'hi-res-lossless');
});

test('sign-out, a signed-out restart and reauthentication preserve the on-disk Hi-Res choice', async t => {
    const restart = profile(t);
    const signedIn = await restart();
    signedIn.choose('hi-res-lossless');
    signedIn.drm({ payload: { state: { session: 'expired' }, capabilities: { cbcs: false } } });
    assert.equal(signedIn.context.window._adamLossless, false);
    const signedOut = await restart(false);
    assert.equal(signedOut.toggle._cb.checked, false);
    assert.equal(signedOut.context.window._adamLossless, false);
    signedOut.drm({ payload: { state: { session: 'valid' }, capabilities: { cbcs: true } } });
    assert.equal(signedOut.context.window._adamHiRes, true);
    assert.deepEqual(signedOut.writes, []);
    assert.equal(signedOut.saved()['streaming-quality'], 'hi-res-lossless');
    assert.equal((await restart()).toggle._cb.checked, true);
});
