// theme:* IPC channels, driven through a fake ipcMain (helpers/electron-stub.mjs).
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fake } from './helpers/electron-stub.mjs';

const { registerThemeIpc } = await import('../ipc-theme.mjs');
const { BUILTIN_PRESETS, defaultPalette } = await import('../theme-presets.mjs');

const HEX = /^#[0-9a-f]{6}$/i;
const str = (v, max = 256) => typeof v === 'string' && v.length > 0 && v.length <= max;
const safeName = (v) => String(v).replace(/[^\w .()-]/g, '_').slice(0, 64) || 'preset';
// A stand-in validator: the handler's job is to call it and honour its answer (main.mjs's own is tested in main-pure.test.mjs).
const paletteEntryOk = (k, v) => ['accent', 'bgColor'].includes(k) && typeof v === 'string' && HEX.test(v);

let prefs, calls, dir, acrylic;
function setup(extra = {}) {
    fake.ipc.reset();
    prefs = {};
    calls = [];
    acrylic = null;
    const rec = (name) => (...a) => { calls.push([name, ...a]); };
    registerThemeIpc({
        loadPrefs: () => prefs, savePrefs: (p) => { prefs = p; calls.push(['save']); },
        getWin: () => ({}), getDesktop: () => 'GNOME', getIsHyprland: () => false,
        getAcrylicBackend: () => acrylic, acrylicSettings: () => ({ material: 'acrylic' }),
        applyThemeVars: rec('applyThemeVars'), clearThemeVars: rec('clearThemeVars'), applyThemeMode: rec('applyThemeMode'),
        injectCustomCss: async (p) => { calls.push(['injectCustomCss', p]); },
        clearCustomCss: async () => { calls.push(['clearCustomCss']); },
        injectCustomFallbackBg: rec('fallbackBg'), applyNavAlpha: rec('applyNavAlpha'),
        str, safeName, paletteEntryOk, ...extra,
    });
}
beforeEach(() => {
    setup();
    dir = mkdtempSync(path.join(os.tmpdir(), 'adam-theme-'));
    fake.dialog.showOpenDialog = async () => ({ canceled: true, filePaths: [] });
    fake.dialog.showSaveDialog = async () => ({ canceled: true });
});

test('every theme channel is registered', () => {
    assert.deepEqual(fake.ipc.channels().filter((c) => c.startsWith('theme:')), [
        'theme:apply-preset', 'theme:delete-preset', 'theme:export-preset', 'theme:get-info', 'theme:import-css',
        'theme:import-preset', 'theme:reset-palette', 'theme:save-preset', 'theme:set-appearance', 'theme:set-mode', 'theme:set-palette',
    ]);
});

test('theme:get-info lists builtins first, then saved presets, and reports no acrylic without a backend', async () => {
    prefs = { themePresets: [{ name: 'mine', palette: { accent: '#111111' } }] };
    const info = await fake.ipc.call('theme:get-info');
    assert.equal(info.desktop, 'GNOME');
    assert.equal(info.themeMode, 'accent');
    assert.deepEqual(info.themePresets.map((p) => p.name), [...Object.keys(BUILTIN_PRESETS), 'mine']);
    assert.ok(info.themePresets.slice(0, -1).every((p) => p.builtin === true));
    assert.equal(info.acrylic, null);
    assert.deepEqual(info.defaultPalette, defaultPalette());
});

test('theme:get-info includes acrylic settings when a backend exists', async () => {
    acrylic = { materials: ['acrylic', 'mica'] };
    const info = await fake.ipc.call('theme:get-info');
    assert.deepEqual(info.acrylic.materials, ['acrylic', 'mica']);
    assert.equal(info.acrylic.material, 'acrylic');
});

test('theme:set-mode ignores anything but blur, accent and custom', async () => {
    for (const bad of ['', 'dark', 'ACCENT', null, undefined, 3, {}, ['blur']]) fake.ipc.call('theme:set-mode', bad);
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(calls, []);
});

test('theme:set-mode accent saves the default palette once and applies it', async () => {
    fake.ipc.call('theme:set-mode', 'accent');
    await new Promise((r) => setImmediate(r));
    assert.equal(prefs.themeMode, 'accent');
    assert.deepEqual(prefs.themePalette, defaultPalette());
    assert.deepEqual(calls.map((c) => c[0]), ['save', 'clearCustomCss', 'applyThemeVars', 'applyNavAlpha']);
});

test('theme:set-mode blur and custom clear what the other left behind', async () => {
    fake.ipc.call('theme:set-mode', 'blur');
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(calls.map((c) => c[0]), ['save', 'clearCustomCss', 'clearThemeVars', 'applyNavAlpha']);
    calls.length = 0;
    prefs.customCssPath = '/x/theme.css';
    fake.ipc.call('theme:set-mode', 'custom');
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(calls.map((c) => c[0]), ['save', 'clearThemeVars', 'fallbackBg', 'injectCustomCss', 'applyNavAlpha']);
});

test('quick mode changes run one after another, never interleaved', async () => {
    const order = [];
    let release;
    setup({
        clearCustomCss: () => new Promise((r) => { release = () => { order.push('clear-done'); r(); }; order.push('clear-start'); }),
        applyThemeVars: () => order.push('vars'),
        clearThemeVars: () => order.push('clearVars'),
    });
    fake.ipc.call('theme:set-mode', 'accent');
    fake.ipc.call('theme:set-mode', 'blur');
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(order, ['clear-start'], 'the second change waits for the first');
    release();
    await new Promise((r) => setImmediate(r));
    release();
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(order, ['clear-start', 'clear-done', 'vars', 'clear-start', 'clear-done', 'clearVars']);
});

test('a failing mode change is swallowed and the next one still runs', async () => {
    let n = 0;
    setup({ clearCustomCss: async () => { if (n++ === 0) throw new Error('boom'); } });
    fake.ipc.call('theme:set-mode', 'blur');
    fake.ipc.call('theme:set-mode', 'blur');
    await new Promise((r) => setImmediate(r));
    await new Promise((r) => setImmediate(r));
    assert.equal(n, 2);
});

test('theme:set-palette stores only validated entries', () => {
    fake.ipc.call('theme:set-palette', 'accent', '#ff0000');
    assert.deepEqual(prefs.themePalette, { accent: '#ff0000' });
    assert.equal(calls.filter((c) => c[0] === 'applyThemeVars').length, 1);
    for (const [k, v] of [['accent', 'red'], ['accent', '#12345'], ['accent', 5], ['__proto__', '#fff'], ['unknown', '#fff'], [null, '#fff']]) {
        fake.ipc.call('theme:set-palette', k, v);
    }
    assert.deepEqual(prefs.themePalette, { accent: '#ff0000' });
    assert.equal(Object.getPrototypeOf(prefs.themePalette), Object.prototype);
});

test('theme:reset-palette restores the default and returns it', async () => {
    prefs.themePalette = { accent: '#000000' };
    const out = await fake.ipc.call('theme:reset-palette');
    assert.deepEqual(out, defaultPalette());
    assert.deepEqual(prefs.themePalette, defaultPalette());
});

test('theme:import-css does nothing when the dialog is cancelled and records the chosen file otherwise', async () => {
    assert.equal(await fake.ipc.call('theme:import-css'), null);
    assert.equal(prefs.customCssPath, undefined);
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: ['/home/u/my.css'] });
    assert.equal(await fake.ipc.call('theme:import-css'), '/home/u/my.css');
    assert.equal(prefs.customCssPath, '/home/u/my.css');
    assert.deepEqual(calls.at(-1), ['injectCustomCss', '/home/u/my.css']);
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [] });
    assert.equal(await fake.ipc.call('theme:import-css'), null);
});

test('theme:save-preset validates the name, replaces a same-named preset and returns the list', async () => {
    prefs.themePalette = { accent: '#123456' };
    assert.deepEqual(await fake.ipc.call('theme:save-preset', ''), []);
    assert.deepEqual(await fake.ipc.call('theme:save-preset', 'x'.repeat(65)), []);
    assert.deepEqual(await fake.ipc.call('theme:save-preset', 42), []);
    let list = await fake.ipc.call('theme:save-preset', 'one');
    assert.deepEqual(list, [{ name: 'one', palette: { accent: '#123456' } }]);
    prefs.themePalette = { accent: '#654321' };
    list = await fake.ipc.call('theme:save-preset', 'one');
    assert.equal(list.length, 1);
    assert.equal(list[0].palette.accent, '#654321');
});

test('theme:save-preset stops at 100 presets but still lets one be replaced', async () => {
    prefs.themePalette = { accent: '#111111' };
    prefs.themePresets = Array.from({ length: 100 }, (_, i) => ({ name: `p${i}`, palette: {} }));
    const list = await fake.ipc.call('theme:save-preset', 'new-one');
    assert.equal(list.length, 100);
    assert.ok(!list.some((p) => p.name === 'new-one'), 'a new name is refused at the cap');
    assert.equal(calls.filter((c) => c[0] === 'save').length, 0);
    const replaced = await fake.ipc.call('theme:save-preset', 'p5');
    assert.equal(replaced.length, 100);
    assert.equal(replaced.at(-1).name, 'p5');
});

test('theme:delete-preset removes by name and ignores bad names', () => {
    prefs.themePresets = [{ name: 'a', palette: {} }, { name: 'b', palette: {} }];
    fake.ipc.call('theme:delete-preset', 7);
    fake.ipc.call('theme:delete-preset', '');
    assert.equal(prefs.themePresets.length, 2);
    fake.ipc.call('theme:delete-preset', 'a');
    assert.deepEqual(prefs.themePresets.map((p) => p.name), ['b']);
});

test('theme:apply-preset applies a builtin or a saved preset and ignores unknown names', () => {
    fake.ipc.call('theme:apply-preset', 'New Blue');
    assert.equal(prefs.themePalette.accent, '#5ac8f5');
    prefs.themePresets = [{ name: 'mine', palette: { accent: '#abcdef' } }];
    fake.ipc.call('theme:apply-preset', 'mine');
    assert.equal(prefs.themePalette.accent, '#abcdef');
    const before = calls.length;
    fake.ipc.call('theme:apply-preset', 'does not exist');
    fake.ipc.call('theme:apply-preset', null);
    assert.equal(calls.length, before);
});

test('theme:export-preset writes the preset, using a sanitised default file name', async () => {
    const out = path.join(dir, 'out.json');
    let asked;
    fake.dialog.showSaveDialog = async (_w, opts) => { asked = opts; return { canceled: false, filePath: out }; };
    prefs.themePresets = [{ name: '../evil/name', palette: { accent: '#101010' } }];
    assert.equal(await fake.ipc.call('theme:export-preset', '../evil/name'), true);
    assert.match(asked.defaultPath, /^adam-theme-[\w .()-]+\.json$/);
    assert.ok(!asked.defaultPath.includes('/'));
    assert.deepEqual(JSON.parse(readFileSync(out, 'utf8')), { name: '../evil/name', palette: { accent: '#101010' } });
    assert.equal(await fake.ipc.call('theme:export-preset', ''), false);
    fake.dialog.showSaveDialog = async () => ({ canceled: true });
    assert.equal(await fake.ipc.call('theme:export-preset', 'whatever'), false);
});

test('theme:export-preset falls back to the current palette for an unsaved name', async () => {
    const out = path.join(dir, 'cur.json');
    fake.dialog.showSaveDialog = async () => ({ canceled: false, filePath: out });
    prefs.themePalette = { accent: '#222222' };
    assert.equal(await fake.ipc.call('theme:export-preset', 'current'), true);
    assert.deepEqual(JSON.parse(readFileSync(out, 'utf8')).palette, { accent: '#222222' });
});

test('theme:import-preset accepts a clean preset and drops hostile colours and bad files', async () => {
    const pick = (file) => { fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [file] }); };
    const good = path.join(dir, 'good.json');
    writeFileSync(good, JSON.stringify({ name: 'Imported', palette: { accent: '#00ff00', bgColor: 'url(http://evil/x)', evil: 1 } }));
    pick(good);
    const preset = await fake.ipc.call('theme:import-preset');
    assert.equal(preset.name, 'Imported');
    assert.equal(preset.palette.accent, '#00ff00');
    assert.equal(preset.palette.bgColor, undefined);
    assert.equal(preset.palette.evil, undefined);
    assert.equal(prefs.themePresets.length, 1);

    const junk = path.join(dir, 'junk.json');
    writeFileSync(junk, '{not json');
    pick(junk);
    assert.equal(await fake.ipc.call('theme:import-preset'), null);
    pick(path.join(dir, 'missing.json'));
    assert.equal(await fake.ipc.call('theme:import-preset'), null);
    fake.dialog.showOpenDialog = async () => ({ canceled: true, filePaths: [] });
    assert.equal(await fake.ipc.call('theme:import-preset'), null);
    rmSync(dir, { recursive: true, force: true });
});

test('theme:import-preset refuses a new name once 100 presets are saved', async () => {
    prefs.themePresets = Array.from({ length: 100 }, (_, i) => ({ name: `p${i}`, palette: {} }));
    const f = path.join(dir, 'p.json');
    writeFileSync(f, JSON.stringify({ name: 'extra', palette: { accent: '#010101' } }));
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [f] });
    assert.equal(await fake.ipc.call('theme:import-preset'), null);
    assert.equal(prefs.themePresets.length, 100);
    rmSync(dir, { recursive: true, force: true });
});

test('theme:set-appearance stores light, dark or system and re-applies the theme; anything else is ignored', () => {
    for (const bad of ['', 'LIGHT', 'auto', null, undefined, 3, {}]) fake.ipc.call('theme:set-appearance', bad);
    assert.equal(prefs.themeAppearance, undefined);
    assert.deepEqual(calls, []);
    fake.ipc.call('theme:set-appearance', 'light');
    assert.equal(prefs.themeAppearance, 'light');
    assert.deepEqual(calls.map(c => c[0]), ['save', 'applyThemeMode']);
});

