// The Equalizer, Output presets, spatial output, Atmos popup, direct output and Backup sections, built against a DOM
// stand-in and a scripted engine.
import { test, mock, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { createDom, setGlobals, tick, El } from '../helpers/rich-dom.mjs';

const document = createDom();
const events = [];
const window = { addEventListener() {}, dispatchEvent: (e) => events.push(e), _adamSampleRate: () => 0 };
const drawn = [];
const ctx2d = new Proxy({}, { get: (t, k) => t[k] ?? ((...a) => drawn.push([k, ...a])), set: (t, k, v) => { t[k] = v; return true; } });
El.prototype.getContext = () => ctx2d;
setGlobals({
    document, window, getComputedStyle: () => ({ getPropertyValue: () => '' }),
    CustomEvent: class { constructor(type, o) { this.type = type; this.detail = o.detail; } },
    URL: Object.assign(class extends URL {}, { createObjectURL: () => 'blob:x', revokeObjectURL() {} }),
});
mock.timers.enable({ apis: ['setTimeout'] });

const { buildEqSection, buildDevicesSection, buildLayoutRow, eqEditor } = await import('../../src/engine/eq-settings.js');
const { showAtmosPopup } = await import('../../src/engine/atmos-settings.js');
const { buildDirectOutputRow, DEVICE_PREF, PREF, TEXT } = await import('../../src/engine/direct-output.js');
const { buildBackupSection } = await import('../../src/engine/backup-settings.js');
const { makeRow } = await import('../../src/engine/settings-ui-primitives.js');

const flush = async () => { for (let i = 0; i < 20; i++) await tick(); };
const all = (root, pred, out = []) => { if (pred(root)) out.push(root); for (const c of root.children ?? []) all(c, pred, out); return out; };
const button = (root, text, n = 0) => all(root, (e) => e.tagName === 'BUTTON' && e.textContent === text)[n];
const toggles = (root) => all(root, (e) => !!e._cb);
const text = (root) => root.textContent;
const selects = (root) => all(root, (e) => typeof e.addOption === 'function');

// A scripted engine: `routes` maps "METHOD /path" (query ignored) to a body, a function or an Error text.
function engine(routes) {
    const calls = [];
    const f = async (url, init = {}) => {
        const u = new URL(url), method = init.method || 'GET';
        const key = `${method} ${u.pathname.replace('/api/v1', '')}`;
        calls.push({ key, query: u.search, body: typeof init.body === 'string' && init.body.startsWith('{') ? JSON.parse(init.body) : init.body });
        let body = routes[key];
        if (typeof body === 'function') body = body(calls.at(-1));
        if (body instanceof Error) return { ok: false, status: 500, text: async () => body.message, json: async () => ({}) };
        return { ok: true, status: 200, json: async () => body ?? {}, text: async () => (typeof body === 'string' ? body : JSON.stringify(body)), blob: async () => new Blob(['x']) };
    };
    f.calls = calls;
    f.find = (k) => calls.filter((c) => c.key === k);
    return f;
}
const ENGINE = 'https://engine';
const band = { type: 'PK', freq: 1000, gain: -3, q: 1, enabled: true };
const mount = (el) => { document.body.appendChild(el); return el; };
beforeEach(() => { eqEditor.subs.clear(); eqEditor.target = 'manual'; document.body.replaceChildren(); });

test('the Equalizer section shows the stored EQ and saves edits after a pause', async () => {
    const f = engine({ 'GET /eq': { mode: 'manual', preamp: -2, bands: [band], manual: { preamp: -2, bands: [band] } } });
    let changed = 0;
    const wrap = mount(buildEqSection({ ENGINE, fetchFn: f, onChange: () => changed++ }));
    await flush();
    assert.match(text(wrap), /1 band, preamp -2\.0 dB/);
    assert.match(text(wrap), /Editing: Manual EQ/);
    assert.match(text(wrap), /Manual EQ · Lossless uses a 10-band approximation; drawn at 48 kHz/);
    assert.ok(drawn.some(([k]) => k === 'stroke'), 'the response curve is drawn');

    const nums = all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'number');
    const [pre, freq, gain] = nums;
    pre.value = '-4'; pre.oninput();
    freq.value = 'abc'; freq.oninput();                       // not a number: ignored
    gain.value = '2'; gain.oninput();
    const check = all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'checkbox')[0];
    check.checked = false; check.onchange();
    const type = selects(wrap)[0]; type.value = 'LSC'; type.onchange();
    mock.timers.tick(350); await flush();
    const put = f.find('PUT /eq');
    assert.equal(put.length, 1, 'one save for the burst of edits');
    assert.deepEqual(put[0].body, { preamp: -4, bands: [{ ...band, gain: 2, type: 'LSC', enabled: false }] });
    assert.match(text(wrap), /Saved\./);
    assert.match(text(wrap), /· Off ·/);

    button(wrap, 'Add band').onclick(); await flush();
    assert.equal(all(wrap, (e) => e.tagName === 'BUTTON' && e.textContent === 'Remove').length, 2);
    button(wrap, 'Remove', 1).onclick();
    assert.equal(all(wrap, (e) => e.tagName === 'BUTTON' && e.textContent === 'Remove').length, 1);
    for (let i = 0; i < 70; i++) button(wrap, 'Add band').onclick();
    assert.equal(all(wrap, (e) => e.tagName === 'BUTTON' && e.textContent === 'Remove').length, 64);
    assert.match(text(wrap), /At most 64 bands/);

    button(wrap, 'Reset').onclick(); await flush();
    assert.equal(f.find('DELETE /eq').length, 1);
    assert.equal(changed, 1);
    assert.match(text(wrap), /Equalizer turned off/);
});

test('engine refusals are reported: save, reset, toggle, and an unreachable engine', async () => {
    const f = engine({ 'GET /eq': { mode: 'device', device: 'd1', bands: [] }, 'PUT /eq': new Error('nope'), 'DELETE /eq': new Error(''), 'PUT /eq/active': new Error('refused') });
    const wrap = mount(buildEqSection({ ENGINE, fetchFn: f }));
    await flush();
    assert.match(text(wrap), /\(device\)/);
    assert.match(text(wrap), /Not playing on this output/);
    all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'number')[0].oninput();
    mock.timers.tick(350); await flush();
    assert.match(text(wrap), /nope/);
    button(wrap, 'Reset').onclick(); await flush();
    assert.match(text(wrap), /HTTP 500/);
    toggles(wrap)[0].dispatch('click'); await flush();
    assert.match(text(wrap), /refused/);
    button(wrap, 'Back to this output').onclick();
    assert.equal(eqEditor.target, 'd1');

    const down = mount(buildEqSection({ ENGINE, fetchFn: async () => { throw new Error('down'); } }));
    await flush();
    assert.match(text(down), /Unavailable/);
});

test('turning the equalizer on with nothing stored says so; a device target edits that device', async () => {
    let mode = 'bypass';
    const f = engine({ 'GET /eq': () => ({ mode, bands: [] }), 'GET /eq/devices/bt%3A1': { alias: 'Buds', settings: { preamp: 1, bands: [band] } }, 'PUT /eq/devices/x': {} });
    const bridge = { tweaks: [], setTweak(k, v) { this.tweaks.push([k, v]); }, getPrefs: async () => ({ showEqButton: true }) };
    window.adamBridge = bridge;
    const wrap = mount(buildEqSection({ ENGINE, fetchFn: f }));
    await flush();
    assert.match(text(wrap), /\(bypassed\)/);
    const [on, quick] = toggles(wrap);
    assert.equal(quick._cb.checked, true);
    on.dispatch('click'); await flush();
    assert.deepEqual(f.find('PUT /eq/active')[0].body, { mode: 'restore' });
    assert.match(text(wrap), /no equalizer to turn on yet/);
    quick.dispatch('click');
    assert.deepEqual(bridge.tweaks, [['showEqButton', false]]);
    assert.equal(events.at(-1).type, 'adam-eq-button-pref');

    eqEditor.set('bt:1'); await flush();
    assert.match(text(wrap), /Editing: Buds/);
    assert.match(text(wrap), /Device: Buds · Not playing on this output/);
    delete window.adamBridge;
});

test('headphone search lists every match and applies one', async () => {
    const f = engine({
        'GET /eq': { mode: 'manual', bands: [] },
        'GET /eq/targets': ['Harman'],
        'GET /eq/models': (c) => (c.query.includes('zz') ? { total: 0, models: [] } : c.query.includes('bad') ? new Error('offline') : { total: 2, models: [{ name: 'HD 650', source: 's', form: 'over-ear', rig: 'r' }] }),
        'POST /eq/apply': (c) => (c.body.name === 'fail' ? new Error('no data') : {}),
    });
    const wrap = mount(buildEqSection({ ENGINE, fetchFn: f }));
    await flush();
    const search = all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'search')[0];
    search.onfocus(); search.onfocus(); await flush();
    assert.equal(f.find('GET /eq/targets').length, 1);
    const run = async (q) => { search.value = q; search.oninput(); mock.timers.tick(300); await flush(); };
    await run('h');
    assert.equal(f.find('GET /eq/models').length, 0, 'one letter is not searched');
    await run('hd');
    assert.match(text(wrap), /2 matches, showing the first 1 \(narrow the search\)/);
    button(wrap, 'Apply').onclick(); await flush();
    assert.deepEqual(f.find('POST /eq/apply')[0].body, { name: 'HD 650', source: 's', form: 'over-ear', rig: 'r', target: '' });
    assert.match(text(wrap), /Applied the correction for HD 650\./);
    await run('zz');
    assert.match(text(wrap), /No headphones found/);
    await run('bad');
    assert.match(text(wrap), /Search failed: offline/);
});

test('import and export use the EqualizerAPO endpoints of the edited target', async () => {
    let importFails = false, exportFails = false;
    const f = engine({ 'GET /eq': { mode: 'manual', bands: [] }, 'POST /eq/import': () => (importFails ? new Error('bad file') : {}), 'GET /eq/export': () => (exportFails ? new Error('no eq') : 'text') });
    const wrap = mount(buildEqSection({ ENGINE, fetchFn: f }));
    await flush();
    const file = all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'file')[0];
    let picked = 0; file.click = () => picked++;
    button(wrap, 'Import…').onclick();
    assert.equal(picked, 1);
    file.files = []; await file.onchange();
    assert.equal(f.find('POST /eq/import').length, 0);
    file.files = [{ name: 'a.txt', text: async () => 'Preamp: -1 dB' }];
    await file.onchange(); await flush();
    assert.equal(f.find('POST /eq/import')[0].body, 'Preamp: -1 dB');
    assert.match(text(wrap), /Imported a\.txt/);
    importFails = true; await file.onchange(); await flush();
    assert.match(text(wrap), /Import failed: bad file/);
    button(wrap, 'Export').onclick(); await flush();
    mock.timers.tick(4000);
    assert.equal(f.find('GET /eq/export').length, 1);
    exportFails = true; button(wrap, 'Export').onclick(); await flush();
    assert.match(text(wrap), /Export failed: no eq/);
});

test('Output presets lists connected and remembered outputs and manages their presets', async () => {
    let devices = { fallback: 'off', enabled: true, devices: { 'bt:1': { name: 'Buds', alias: 'My buds', settings: {}, preset: { model: 'Buds Pro' } }, 'dev:gone': { name: 'Old DAC' } } };
    let manual = { preamp: 0, bands: [] };
    const f = engine({
        'GET /eq/devices': () => devices, 'GET /eq': () => ({ manual }), 'PUT /eq/output-settings': (c) => (c.body.fallback === 'manual' ? new Error('ro') : {}),
        'PUT /eq/devices/bt%3A1/alias': {}, 'DELETE /eq/devices/bt%3A1': {}, 'PUT /eq/devices/usb': (c) => c.body && {},
    });
    const bridge = { audioOutputs: async () => [{ key: 'bt:1', name: 'Buds', bluetooth: true, isDefault: true }, { key: 'usb', name: 'USB DAC' }] };
    const wrap = mount(buildDevicesSection({ ENGINE, bridge, fetchFn: f }));
    await flush();
    assert.match(text(wrap), /My buds/);
    assert.match(text(wrap), /Bluetooth · Buds Pro · in use/);
    assert.match(text(wrap), /Wired · None · not connected/);

    button(wrap, 'Set up…', 0).onclick();
    assert.equal(eqEditor.target, 'bt:1');

    button(wrap, 'Copy my manual EQ', 0).onclick(); await flush();
    assert.match(text(wrap), /no enabled bands to copy/);
    manual = { preamp: 0, bands: [band] };
    button(wrap, 'Copy my manual EQ', 0).onclick(); await flush();
    assert.equal(f.find('PUT /eq/devices/usb').length, 1);

    button(wrap, 'Rename', 0).onclick();
    let inp = all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'text')[0];
    inp.value = 'Renamed'; inp.onkeydown({ key: 'Enter' }); await flush();
    assert.deepEqual(f.find('PUT /eq/devices/bt%3A1/alias')[0].body, { alias: 'Renamed' });
    button(wrap, 'Rename', 0).onclick();
    inp = all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'text')[0];
    inp.onkeydown({ key: 'Escape' }); await flush();
    assert.equal(all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'text').length, 0);

    button(wrap, 'Remove preset').onclick(); await flush();
    assert.equal(f.find('DELETE /eq/devices/bt%3A1').length, 1);

    const sel = selects(wrap)[0];
    assert.equal(sel.value, 'off');
    sel.value = 'manual'; sel.onchange(); await flush();
    assert.match(text(wrap), /ro/);
    const [toggle] = toggles(wrap);
    assert.equal(toggle._cb.checked, true);
    toggle.dispatch('click'); await flush();
    assert.match(text(wrap), /Presets are off/);

    devices = { fallback: 'off', devices: {} };
    bridge.audioOutputs = async () => { throw new Error('no pactl'); };
    eqEditor.set('manual'); await flush();
    assert.match(text(wrap), /No audio outputs found/);
    const down = mount(buildDevicesSection({ ENGINE, bridge, fetchFn: async () => { throw new Error('down'); } }));
    await flush();
    assert.match(text(down), /Unavailable/);
});

test('the spatial output row appears only when Cavern renders, and sends the chosen layout', async () => {
    const f = engine({ 'GET /spatial': { cavern: true, layout: 'binaural', layouts: [{ name: 'binaural' }, { name: '5.1', channels: 6 }] }, 'PUT /spatial': {} });
    const row = buildLayoutRow({ ENGINE, makeRow, fetchFn: f });
    await flush();
    assert.equal(row.style.display, '');
    assert.match(text(row), /5\.1 speakers \(6 channels\)/);
    const sel = selects(row)[0]; sel.value = '5.1'; sel.onchange();
    assert.deepEqual(f.find('PUT /spatial')[0].body, { layout: '5.1' });
    const hidden = buildLayoutRow({ ENGINE, makeRow, fetchFn: engine({ 'GET /spatial': { cavern: false } }) });
    await flush();
    assert.equal(hidden.style.display, 'none');
});

test('the Atmos popup: cancel, missing tools, already installed, and an install that succeeds or fails', async () => {
    const dialog = () => all(document.body, (e) => e.tagName === 'DIALOG')[0];
    const opened = [];
    let p = showAtmosPopup({ ENGINE, status: { supported: false }, openUrl: (u) => opened.push(u) });
    assert.match(text(dialog()), /not available on this system/);
    assert.equal(button(dialog(), 'Agree and download').disabled, true);
    for (const a of all(dialog(), (e) => e.tagName === 'A')) a.onclick();
    assert.equal(opened.length, 2);
    assert.equal(dialog().dispatch('cancel').defaultPrevented, true, 'Escape does not dismiss it');
    button(dialog(), 'Cancel').onclick();
    assert.equal(await p, false);
    assert.equal(dialog(), undefined);

    El.prototype.showModal = () => { throw new Error('already open'); };
    p = showAtmosPopup({ ENGINE, status: {}, openUrl() {} });
    assert.match(text(dialog()), /git is needed/);
    assert.match(text(dialog()), /\.NET SDK 8\.0 is needed/);
    assert.equal(dialog().getAttribute('open'), '');
    button(dialog(), 'Cancel').onclick();
    await p;
    delete El.prototype.showModal;

    p = showAtmosPopup({ ENGINE, status: { installed: true }, openUrl() {} });
    await button(dialog(), 'I agree').onclick();
    assert.equal(await p, true);

    const status = { git: true, dotnet: true };
    const step = async () => { mock.timers.tick(2000); await flush(); };
    const phases = [{ install: { phase: 'running', message: 'cloning' } }, { installed: true, install: { phase: 'done' } }];
    const ok = engine({ 'POST /cavern/install': {}, 'GET /cavern': () => phases.shift() });
    p = showAtmosPopup({ ENGINE, status, openUrl() {}, fetchFn: ok });
    button(dialog(), 'Agree and download').onclick(); await flush();
    await step();
    assert.match(text(dialog()), /cloning…/);
    await step();
    assert.equal(await p, true);

    for (const [routes, message] of [
        [{ 'POST /cavern/install': new Error('disk full') }, /Install failed: disk full/],
        [{ 'POST /cavern/install': {}, 'GET /cavern': { install: { phase: 'failed', message: 'build error' } } }, /Install failed: build error/],
        [{ 'POST /cavern/install': {}, 'GET /cavern': {} }, /the install did not finish/],
    ]) {
        p = showAtmosPopup({ ENGINE, status, openUrl() {}, fetchFn: engine(routes) });
        button(dialog(), 'Agree and download').onclick(); await flush();
        await step();
        assert.match(text(dialog()), message);
        button(dialog(), 'Close').onclick();
        assert.equal(await p, false);
    }
});

test('the direct output toggle follows the engine, and goes back when the engine refuses', async () => {
    const tweaks = [];
    const bridge = { setTweak: (k, v) => tweaks.push([k, v]) };
    let put = { supported: true, enabled: true, active: false };
    const f = engine({ 'GET /audio/output': { supported: true, enabled: false }, 'PUT /audio/output': () => put });
    const row = buildDirectOutputRow({ engine: ENGINE, bridge, prefs: { [PREF]: true }, fetchFn: f });
    await flush();
    const [toggle] = toggles(row);
    assert.equal(toggle._cb.checked, false, 'the engine says off');
    assert.match(text(row), /Off: VLC plays it/);
    toggle.dispatch('click'); await flush();
    assert.match(text(row), /On\. Plays the next lossless track directly/);
    put = new Error('busy');
    toggle.dispatch('click'); await flush();                 // off, refused: still on
    assert.equal(toggle._cb.checked, true);
    assert.deepEqual(tweaks, [[PREF, true]], 'a refused change is not saved');
    put = { supported: true, enabled: false };
    toggle.dispatch('click'); await flush();
    put = new Error('busy');
    toggle.dispatch('click'); await flush();                 // on, refused: back to off
    assert.equal(toggle._cb.checked, false);
    assert.deepEqual(tweaks, [[PREF, true], [PREF, false]]);
    await row.refresh();
    assert.match(text(row), /Off/);
    const down = buildDirectOutputRow({ engine: ENGINE, prefs: {}, fetchFn: engine({ 'GET /audio/output': new Error('x') }) });
    await flush();
    assert.match(text(down), new RegExp(TEXT.unavailable));
    assert.equal(toggles(down)[0].style.pointerEvents, 'none');
});

test('the direct output toggle shows an engine that is on by itself, and takes one change at a time', async () => {
    let answer;
    const f = engine({
        'GET /audio/output': { supported: true, enabled: true, devices: [] },
        'PUT /audio/output': () => ({ supported: true, enabled: false, devices: [] }),
    });
    const slow = (url, init) => (init?.method === 'PUT' ? new Promise((r) => { answer = () => r(f(url, init)); }) : f(url, init));
    const row = buildDirectOutputRow({ engine: ENGINE, prefs: {}, fetchFn: slow });
    await flush();
    const [toggle] = toggles(row);
    const select = all(row, (e) => e.className === 'adam-themed-select')[0];
    assert.equal(toggle._cb.checked, true);
    toggle.dispatch('click'); await flush();
    assert.equal(toggle.style.pointerEvents, 'none');
    assert.equal(select.disabled, true);
    await row.refresh();                                     // no older status over the change on its way
    assert.equal(toggle._cb.checked, false);
    answer(); await flush();
    assert.equal(toggle.style.pointerEvents, '');
    assert.equal(select.disabled, false);
    assert.equal(toggle._cb.checked, false);
});

test('switching on with a saved device that is gone uses the automatic choice', async () => {
    const f = engine({
        'GET /audio/output': { supported: true, enabled: false, devices: [] },
        'PUT /audio/output': (c) => (c.body.device_id ? new Error('gone') : { supported: true, enabled: true, devices: [] }),
    });
    const tweaks = [];
    const row = buildDirectOutputRow({ engine: ENGINE, bridge: { setTweak: (k, v) => tweaks.push([k, v]) }, prefs: { [DEVICE_PREF]: 'gone' }, fetchFn: f });
    await flush();
    const [toggle] = toggles(row);
    toggle.dispatch('click'); await flush();
    assert.equal(toggle._cb.checked, true);
    assert.deepEqual(tweaks, [[PREF, true]]);
});

test('the output device list shows the engine devices and saves only an accepted choice', async () => {
    const tweaks = [];
    const bridge = { setTweak: (k, v) => tweaks.push([k, v]) };
    const status = { supported: true, enabled: true, devices: [{ id: 'dac', name: 'USB DAC' }] };
    let put = status;
    const f = engine({ 'GET /audio/output': status, 'PUT /audio/output': () => put });
    const row = buildDirectOutputRow({ engine: ENGINE, bridge, prefs: { [DEVICE_PREF]: 'gone' }, fetchFn: f });
    await flush();
    const select = all(row, (e) => e.className === 'adam-themed-select')[0];
    assert.equal(select.value, 'gone');
    assert.match(text(row), new RegExp(TEXT.deviceUnavailable));
    assert.match(text(row), /USB DAC/);
    select.value = 'dac';
    await select.onchange();
    assert.deepEqual(tweaks, [[DEVICE_PREF, 'dac']]);
    assert.doesNotMatch(text(row), new RegExp(TEXT.deviceUnavailable));
    put = new Error('refused');
    select.value = '';
    await select.onchange();
    assert.equal(select.value, 'dac');
    assert.equal(tweaks.length, 1);
    assert.match(text(row), new RegExp(TEXT.deviceFailed));
});

test('the device row follows the engine: hidden without a list, the chosen device goes with the switch', async () => {
    const tweaks = [];
    const bridge = { setTweak: (k, v) => tweaks.push([k, v]) };
    const devices = [{ id: 'dac', name: 'USB DAC' }];
    let status = { supported: true, enabled: false };
    const f = engine({
        'GET /audio/output': () => status,
        'PUT /audio/output': ({ body }) => ({ ...status, enabled: body.enabled ?? status.enabled }),
    });
    const row = buildDirectOutputRow({ engine: ENGINE, bridge, prefs: { [PREF]: false, [DEVICE_PREF]: 'dac' }, fetchFn: f });
    const deviceRow = row.children[1];
    assert.equal(deviceRow.style.display, 'none', 'not shown before the engine answers');
    await flush();
    assert.equal(deviceRow.style.display, 'none', 'an engine that lists no devices has no row');

    status = { supported: true, enabled: false, devices };
    await row.refresh();
    const select = all(row, (e) => e.className === 'adam-themed-select')[0];
    assert.equal(deviceRow.style.display, 'flex');
    assert.equal(select.value, 'dac');

    const [toggle] = toggles(row);
    toggle.dispatch('click'); await flush();
    assert.deepEqual(f.find('PUT /audio/output').at(-1).body, { enabled: true, device_id: 'dac' });
    // Switching off sends the switch alone: the engine lets the track playing finish.
    toggle.dispatch('click'); await flush();
    assert.deepEqual(f.find('PUT /audio/output').at(-1).body, { enabled: false });
    assert.deepEqual(tweaks, [[PREF, true], [PREF, false]]);
    assert.deepEqual([...new Set(f.calls.map((c) => c.key))], ['GET /audio/output', 'PUT /audio/output']);

    select.value = '';
    await select.onchange();
    assert.deepEqual(f.find('PUT /audio/output').at(-1).body, { device_id: '' });
    assert.deepEqual(tweaks.at(-1), [DEVICE_PREF, '']);
    assert.match(text(deviceRow), new RegExp(TEXT.deviceNext));
});

test('Backup saves a file and restores one, reporting failures', async () => {
    let fail = false;
    const bridge = {
        settingsBackup: async () => { if (fail) throw new Error('disk'); return '{}'; },
        settingsRestore: async (t) => { if (fail) throw new Error('parse'); return t === 'ok' ? { ok: true } : { ok: false, error: 'Not a backup' }; },
    };
    const wrap = mount(buildBackupSection(bridge));
    await button(wrap, 'Back up…').onclick();
    mock.timers.tick(4000);
    assert.match(text(wrap), /It holds no sign-in or tokens/);
    const file = all(wrap, (e) => e.tagName === 'INPUT')[0];
    let picked = 0; file.click = () => picked++;
    button(wrap, 'Restore…').onclick();
    assert.equal(picked, 1);
    file.files = []; await file.onchange();
    const pick = async (body) => { file.files = [{ text: async () => body }]; await file.onchange(); };
    await pick('ok'); assert.match(text(wrap), /restarting/);
    await pick('junk'); assert.match(text(wrap), /Not a backup/);
    fail = true;
    await pick('ok'); assert.match(text(wrap), /Restore failed: parse/);
    await button(wrap, 'Back up…').onclick(); assert.match(text(wrap), /Backup failed: disk/);
});

test('a pending save keeps the target its bands were loaded for', async () => {
    const f = engine({ 'GET /eq': { mode: 'manual', bands: [], manual: { preamp: 0, bands: [band] } }, 'GET /eq/devices/d2': { alias: 'Two', settings: { preamp: 1, bands: [] } }, 'PUT /eq': {}, 'PUT /eq/devices/d2': {} });
    const wrap = mount(buildEqSection({ ENGINE, fetchFn: f }));
    await flush();
    all(wrap, (e) => e.tagName === 'INPUT' && e.type === 'number')[0].oninput(); // edit the manual EQ
    eqEditor.set('d2'); await flush();                                           // switch before the save fires
    mock.timers.tick(350); await flush();
    assert.equal(f.find('PUT /eq/devices/d2').length, 0, 'the other device is not overwritten');
    assert.deepEqual(f.find('PUT /eq')[0].body.bands, [band]);
});
