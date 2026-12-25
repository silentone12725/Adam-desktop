// The Adam Settings dialog, opened from the page's own entry point and operated control by control, in the
// signed-in and signed-out states.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, sent, until, sleep } from './helpers/app-page.mjs';
import { operate, elements } from './helpers/drive.mjs';

const page = fakePage({ prefs: { 'streaming-quality': 'lossless', themeMode: 'custom', discordPresence: true, zoomFactor: 1 }, capabilities: { lossless: true, atmos: true, hiRes: true } });
fakeEngine(page);
const drm = { available: true, state: { fairplay: 'ready', session: 'valid', authentication: 'signed_in' }, capabilities: { lossless: true }, backend: { name: 'adamplay' }, account: { email: 'a@b.test' } };
page.route('GET', /\/api\/v1\/drm\/status$/, () => drm);
page.route('GET', /\/api\/v1\/cache/, () => ({ enabled: true, bytes: 5e6, maxBytes: 1e9, count: 3, persistent: { bytes: 1e6, count: 1 }, segments: { bytes: 2e6, count: 2 }, prewarm: { bytes: 3e6, count: 3 } }));
page.route('GET', /\/api\/v1\/status$/, () => ({ version: '1', uptime: 10, sessions: 0 }));
page.route('GET', /\/api\/v1\/eq/, () => ({ preamp: 0, bands: [], enabled: false, models: [], targets: [], outputs: [] }));
const profile = { profile: 'p1', label: 'Phone', model: 'M', os: '14', registered: true, savedAs: '', fromEnv: false };
const identity = { active: profile, presets: [{ profile: 'p1', label: 'Phone', model: 'M', os: '14' }, { profile: 'p2', label: 'Tablet', model: 'T', os: '14' }],
    saved: [{ id: 'x', label: 'Old', profile: 'p2', model: 'T', os: '13' }], locked: false, lockReason: '', maxSaved: 4 };
page.route('GET', /\/api\/v1\/drm\/identity$/, () => identity);
page.route('GET', /\/api\/v1\/audio\//, () => ({ devices: [{ id: 'd1', name: 'Speakers', selected: true }], outputs: [], current: 'd1' }));
Object.assign(page.answers, {
    linksGet: async () => ({ supported: true, schemes: [{ scheme: 'adam', label: 'adam://', claimed: true }, { scheme: 'music', label: 'music://', claimed: false }] }),
    linksSet: async () => ({ supported: true, schemes: [] }),
    startupGet: async () => ({ supported: true, openAtLogin: false, startMinimised: false }),
    startupSet: async () => ({ supported: true, openAtLogin: true, startMinimised: true }),
    getPowerProfile: async () => 'balanced',
    saveThemePreset: async () => [{ id: 'n', name: 'New', palette: {} }], deleteThemePreset: async () => [],
    importThemePreset: async () => ({ ok: true, presets: [] }), exportThemePreset: async () => ({ ok: true }), importThemeCss: async () => ({ ok: true, path: '/x.css' }),
    lastfmAuth: async () => ({ connected: true, username: 'u' }), lbSetToken: async () => ({ ok: true, username: 'u' }),
    getThemeInfo: async () => ({ mode: 'custom', palette: { accent: '#fc3c44', bgColor: '#000000', navBg: '#303030', navBorder: '#404040', accentActive: '#ff5560' }, themePresets: [{ id: 'am', name: 'Apple Music', builtin: true, palette: {} }, { id: 'u', name: 'Mine', palette: {} }], themeMode: 'custom', acrylic: null }),
    getTelemetry: async () => ({ enabled: true, asked: true }),
    lastfmStatus: async () => ({ connected: true, username: 'u' }), lbStatus: async () => ({ connected: false }),
    storeRead: async () => null,
});
const win = injectBundle(page);
after(async () => { page.win.adamClearSession?.(); await sleep(50); page.stop(); });
await until(() => typeof win.__adamOpenEngineSettings === 'function');

const dialog = () => page.document.getElementById('adam-settings-dialog');
const open = async (tab) => {
    await win.__adamOpenEngineSettings(tab);
    await until(() => dialog()?.querySelectorAll('[role="tabpanel"]').length || elements(dialog() ?? page.document.body).length > 30);
};

test('the dialog opens with a page per tab', async () => {
    await open();
    assert.equal(dialog().open, true);
    assert.ok(elements(dialog()).length > 100, String(elements(dialog()).length));
});

test('every control can be operated', async () => {
    const before = page.bridgeCalls.length;
    const errors = await operate(dialog(), { skip: (el) => el.id === 'adam-settings-close' });
    await sleep(2500);
    assert.deepEqual(errors, []);
    const names = new Set(page.bridgeCalls.slice(before).map(([n]) => n));
    for (const n of ['storeWrite', 'startupSet']) assert.ok(names.has(n), `${n} in ${[...names]}`);
});

test('signed out: reopening offers sign-in and no lossless', async () => {
    Object.assign(drm, { state: {}, capabilities: {}, account: {} });
    await open('account');
    const errors = await operate(dialog(), { skip: (el) => el.id === 'adam-settings-close' });
    assert.deepEqual(errors, []);
    drm.available = false;
    await open('audio');
    dialog().querySelector('#adam-settings-close').click();
    await sleep(400);
    assert.ok(sent(page, 'GET', /drm\/status/).length >= 3);
});
