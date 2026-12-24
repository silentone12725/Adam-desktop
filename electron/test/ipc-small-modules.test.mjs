// The small IPC modules: app, miniplayer, mpris, eq, misc, drm, view, store and telemetry. Each registers on a
// fake ipcMain (helpers/electron-stub.mjs) and is called the way the page would call it, hostile arguments included.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, readFileSync, existsSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fake } from './helpers/electron-stub.mjs';

const { registerAppRestartIpc, registerAppAuthStateIpc, registerAppOpenExternalIpc } = await import('../ipc-app.mjs');
const { registerMiniplayerIpc } = await import('../ipc-miniplayer.mjs');
const { registerMprisIpc } = await import('../ipc-mpris.mjs');
const { registerEqIpc } = await import('../ipc-eq.mjs');
const { registerMiscIpc } = await import('../ipc-misc.mjs');
const { registerDrmIpc } = await import('../ipc-drm.mjs');
const { registerViewIpc } = await import('../ipc-view.mjs');
const { registerTelemetryIpc } = await import('../ipc-telemetry.mjs');

const str = (v, max = 256) => typeof v === 'string' && v.length > 0 && v.length <= max;
const safeName = (v) => String(v).replace(/[^\w .()-]/g, '_').slice(0, 64) || 'preset';
let dir;
beforeEach(() => {
    fake.ipc.reset();
    fake.app.relaunches = 0; fake.app.quits = 0;
    fake.shell.opened.length = 0;
    fake.dialog.showOpenDialog = async () => ({ canceled: true, filePaths: [] });
    fake.dialog.showSaveDialog = async () => ({ canceled: true });
    dir = mkdtempSync(path.join(os.tmpdir(), 'adam-ipc-'));
});

// ── ipc-app ──────────────────────────────────────────────────────────────────

test('app:restart relaunches then quits', () => {
    registerAppRestartIpc();
    fake.ipc.call('app:restart');
    assert.deepEqual([fake.app.relaunches, fake.app.quits], [1, 1]);
});

test('app:auth-state accepts only a literal true/false, and only acts on a change', () => {
    let signedIn = false, saved = null, themed = 0;
    registerAppAuthStateIpc({
        loadPrefs: () => ({}), savePrefs: (p) => { saved = p; },
        applyThemeMode: () => { themed++; }, getSignedIn: () => signedIn, setSignedIn: (v) => { signedIn = v; },
    });
    for (const v of [1, 'true', {}, null, undefined, []]) fake.ipc.call('app:auth-state', v);
    assert.equal(themed, 0, 'only a literal true counts as signed in; everything else equals "signed out" = no change');
    fake.ipc.call('app:auth-state', true);
    assert.deepEqual([signedIn, saved.signedIn, themed], [true, true, 1]);
    fake.ipc.call('app:auth-state', true);
    assert.equal(themed, 1, 'no change, no work');
    fake.ipc.call('app:auth-state', 'yes');
    assert.deepEqual([signedIn, saved.signedIn, themed], [false, false, 2], 'a non-true value signs out');
});

test('app:open-external opens https links only', () => {
    registerAppOpenExternalIpc();
    for (const u of ['http://x.test', 'file:///etc/passwd', 'javascript:alert(1)', 'ftp://x', '//x.test', 'HTTPS://X.TEST', 5, null, {}, 'https:/x']) fake.ipc.call('app:open-external', u);
    assert.deepEqual(fake.shell.opened, []);
    fake.ipc.call('app:open-external', 'https://listenbrainz.org/settings/');
    assert.deepEqual(fake.shell.opened, ['https://listenbrainz.org/settings/']);
});

// ── ipc-miniplayer ───────────────────────────────────────────────────────────

test('miniplayer channels: toggle, expand (closes the mini window) and command forwarding', () => {
    const log = [];
    let mini = { isDestroyed: () => false, close: () => log.push('close') };
    const sent = [];
    registerMiniplayerIpc({
        getWin: () => ({ webContents: { send: (...a) => sent.push(a) } }),
        getMiniWin: () => mini, setMiniWinNull: () => { mini = null; log.push('null'); },
        toggleMiniPlayer: () => log.push('toggle'), restoreMainFromMini: () => log.push('restore'),
    });
    fake.ipc.call('miniplayer:toggle');
    fake.ipc.call('miniplayer:expand');
    assert.deepEqual(log, ['toggle', 'restore', 'close', 'null']);
    fake.ipc.call('miniplayer:expand');
    assert.deepEqual(log.slice(4), ['restore'], 'no mini window left: nothing to close');
    fake.ipc.call('miniplayer:cmd', 'next');
    assert.deepEqual(sent, [['mpris:cmd', 'next']]);
});

test('miniplayer:cmd with no main window does not throw', () => {
    registerMiniplayerIpc({ getWin: () => null, getMiniWin: () => null, setMiniWinNull() {}, toggleMiniPlayer() {}, restoreMainFromMini() {} });
    assert.doesNotThrow(() => fake.ipc.call('miniplayer:cmd', 'next'));
});

// ── ipc-mpris ────────────────────────────────────────────────────────────────

function mprisHarness(overrides = {}) {
    const s = { status: 'Stopped', player: null, stoppedAt: null, reloadOnPause: false, reloads: 0, mini: [], win: [], replays: 0,
        applied: [], destroyed: 0, meta: null, pos: 0, shuffle: null, repeat: null, created: 0 };
    registerMprisIpc({
        getMprisPlayer: () => s.player, setMprisPlayer: (p) => { s.player = p; },
        createMprisPlayer: () => { s.created++; return overrides.player === undefined ? { seeked: (p) => s.applied.push(['seeked', p]) } : overrides.player; },
        applyMprisData: (d) => { if (overrides.throwOnApply) throw new Error('dbus gone'); s.applied.push(['apply', d]); },
        replayMprisState: () => { s.replays++; }, destroyMprisPlayer: () => { s.destroyed++; s.player = null; },
        getLastMprisStatus: () => s.status, setLastMprisStatus: (v) => { s.status = v; }, setPlayStoppedAt: (t) => { s.stoppedAt = t; },
        getReloadEngineOnPause: () => s.reloadOnPause, setReloadEngineOnPause: (v) => { s.reloadOnPause = v; }, reloadEngine: () => { s.reloads++; },
        setLastMprisMetadata: (m) => { s.meta = m; }, setLastMprisPosition: (p) => { s.pos = p; }, getLastMprisPosition: () => s.pos,
        setLastMprisShuffle: (v) => { s.shuffle = v; }, setLastMprisRepeat: (v) => { s.repeat = v; },
        sendMiniState: (d) => s.mini.push(d), getWinIntegration: () => ({ update: (d) => s.win.push(d) }),
    });
    return s;
}

test('mpris:update ignores non-object payloads instead of throwing into the main process', () => {
    const s = mprisHarness();
    for (const bad of [undefined, null, 'x', 7, true]) assert.doesNotThrow(() => fake.ipc.call('mpris:update', bad));
    assert.equal(s.mini.length, 0);
    assert.equal(s.created, 0);
});

test('the first update creates the player and defers property writes; later ones apply them', () => {
    const s = mprisHarness();
    fake.ipc.call('mpris:update', { status: 'Playing', metadata: { t: 1 }, position: 5, shuffle: false, repeat: 'None' });
    assert.deepEqual([s.created, s.replays, s.applied.length], [1, 1, 0]);
    assert.deepEqual([s.meta, s.pos, s.shuffle, s.repeat, s.status], [{ t: 1 }, 5, false, 'None', 'Playing']);
    fake.ipc.call('mpris:update', { status: 'Playing' });
    assert.equal(s.applied.at(-1)[0], 'apply');
    assert.equal(s.created, 1);
    assert.equal(s.mini.length, 2);
    assert.equal(s.win.length, 2);
});

test('position 0 and shuffle false are real values, not "missing"', () => {
    const s = mprisHarness();
    s.pos = 9; s.shuffle = true;
    fake.ipc.call('mpris:update', { position: 0, shuffle: false });
    assert.deepEqual([s.pos, s.shuffle], [0, false]);
});

test('leaving Playing records when playback stopped, and a pending engine reload runs once on pause', () => {
    const s = mprisHarness();
    s.status = 'Playing';
    s.reloadOnPause = true;
    fake.ipc.call('mpris:update', { status: 'Paused' });
    assert.equal(typeof s.stoppedAt, 'number');
    assert.deepEqual([s.reloads, s.reloadOnPause], [1, false]);
    fake.ipc.call('mpris:update', { status: 'Stopped' });
    assert.equal(s.reloads, 1);
});

test('Seeked is emitted only when requested and a position is known', () => {
    const s = mprisHarness();
    fake.ipc.call('mpris:update', { status: 'Playing' });
    s.applied.length = 0;
    fake.ipc.call('mpris:update', { seeked: true });
    assert.equal(s.applied.some((a) => a[0] === 'seeked'), false, 'position is 0: nothing to anchor');
    fake.ipc.call('mpris:update', { seeked: true, position: 42 });
    assert.deepEqual(s.applied.at(-1), ['seeked', 42]);
});

test('a failing D-Bus write destroys the player so the next update reconnects', () => {
    const s = mprisHarness({ throwOnApply: true });
    fake.ipc.call('mpris:update', { status: 'Playing' });
    fake.ipc.call('mpris:update', { status: 'Playing' });
    assert.equal(s.destroyed, 1);
    assert.equal(s.player, null);
});

test('without D-Bus (createMprisPlayer returns null) updates still reach the mini player and do nothing else', () => {
    const s = mprisHarness({ player: null });
    fake.ipc.call('mpris:update', { status: 'Playing' });
    assert.deepEqual([s.mini.length, s.replays, s.applied.length], [1, 0, 0]);
});

// ── ipc-eq ───────────────────────────────────────────────────────────────────

test('eq:save-file refuses bad payloads and writes the content to the chosen path', async () => {
    registerEqIpc({ getWin: () => ({}), str, safeName });
    for (const arg of [undefined, null, {}, { content: 5 }, { content: 'x'.repeat(5 * 1024 * 1024 + 1) }]) assert.equal(await fake.ipc.call('eq:save-file', arg), false);
    assert.equal(await fake.ipc.call('eq:save-file', { filename: 'a.txt', content: 'x' }), false, 'dialog cancelled');
    const out = path.join(dir, 'eq.txt');
    let opts;
    fake.dialog.showSaveDialog = async (_w, o) => { opts = o; return { canceled: false, filePath: out }; };
    assert.equal(await fake.ipc.call('eq:save-file', { filename: '../../etc/passwd', content: 'Preamp: -3 dB' }), true);
    assert.equal(readFileSync(out, 'utf8'), 'Preamp: -3 dB');
    assert.equal(opts.defaultPath, 'passwd', 'only the base name survives');
    fake.dialog.showSaveDialog = async () => ({ canceled: false, filePath: path.join(dir, 'missing-dir', 'x.txt') });
    assert.equal(await fake.ipc.call('eq:save-file', { content: 'x' }), false, 'a write error returns false instead of throwing');
    rmSync(dir, { recursive: true, force: true });
});

test('eq:open-file returns the file text, rejects oversize and unreadable files, and validates caller filters', async () => {
    registerEqIpc({ getWin: () => ({}), str, safeName });
    assert.equal(await fake.ipc.call('eq:open-file'), null);
    const small = path.join(dir, 's.txt'); writeFileSync(small, 'hello');
    const big = path.join(dir, 'b.txt'); writeFileSync(big, Buffer.alloc(5 * 1024 * 1024 + 1));
    let seen;
    fake.dialog.showOpenDialog = async (_w, o) => { seen = o; return { canceled: false, filePaths: [small] }; };
    assert.equal(await fake.ipc.call('eq:open-file', { filters: [{ name: 'EQ', extensions: ['txt'] }] }), 'hello');
    assert.deepEqual(seen.filters, [{ name: 'EQ', extensions: ['txt'] }]);
    for (const filters of [[{ name: 'x', extensions: ['../x'] }], [{ name: '', extensions: ['txt'] }], 'txt', Array(9).fill({ name: 'x', extensions: ['a'] }), [{ name: 'x', extensions: Array(17).fill('a') }], [{ name: 'x', extensions: ['waytoolongext'] }]]) {
        await fake.ipc.call('eq:open-file', { filters });
        assert.ok(seen.filters.some((f) => f.extensions.includes('csv')), 'invalid filters fall back to the defaults');
    }
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [big] });
    assert.equal(await fake.ipc.call('eq:open-file'), null);
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path.join(dir, 'nope.txt')] });
    assert.equal(await fake.ipc.call('eq:open-file'), null);
    rmSync(dir, { recursive: true, force: true });
});

// ── ipc-misc ─────────────────────────────────────────────────────────────────

function miscHarness(extra = {}) {
    const s = { prefs: {}, sent: [], startupSets: [], schemeSets: [], acrylicApplied: 0, atomic: [], files: {} };
    registerMiscIpc({
        loadPrefs: () => s.prefs, savePrefs: (p) => { s.prefs = p; },
        getWin: () => ({ webContents: { send: (...a) => s.sent.push(a) } }),
        startup: { get: () => ({ launchAtLogin: false }), set: (k, v) => { s.startupSets.push([k, v]); return { [k]: v }; } },
        linkSchemes: { list: () => ['music'], set: (k, v) => { s.schemeSets.push([k, v]); return { [k]: v }; } },
        trayInfo: () => ({ ok: true }),
        getAcrylicBackend: () => extra.backend ?? null, acrylicSettings: () => ({ material: 'acrylic', tint: 1 }),
        applyAcrylic: () => { s.acrylicApplied++; },
        normalizeAcrylic: (v, materials) => ({ ...v, normalizedWith: materials }),
        exportPickedFile: path.join(dir, 'picked'),
        existsSync, readFileSync, writeFileAtomicSync: (f, d) => { s.atomic.push([f, d]); writeFileSync(f, d); },
    });
    return s;
}

test('prefs:get returns the saved prefs', async () => {
    const s = miscHarness();
    s.prefs = { a: 1 };
    assert.deepEqual(await fake.ipc.call('prefs:get'), { a: 1 });
});

test('pref:set accepts only the three known keys with a finite value in 0..1e7', () => {
    const s = miscHarness();
    for (const [k, v] of [['persistLimitMB', -1], ['persistLimitMB', NaN], ['persistLimitMB', Infinity], ['persistLimitMB', '5'], ['persistLimitMB', 1e7 + 1], ['__proto__', 5], ['evil', 5], ['constructor', 5], [null, 5]]) fake.ipc.call('pref:set', k, v);
    assert.deepEqual(s.prefs, {});
    fake.ipc.call('pref:set', 'persistTTLDays', 30);
    fake.ipc.call('pref:set', 'prewarmLimitMB', 0);
    fake.ipc.call('pref:set', 'persistLimitMB', 1e7);
    assert.deepEqual(s.prefs, { persistTTLDays: 30, prewarmLimitMB: 0, persistLimitMB: 1e7 });
});

test('media:cmd forwards only the fixed transport commands and a sane setPosition', () => {
    const s = miscHarness();
    for (const c of ['play', 'pause', 'playpause', 'next', 'previous', { type: 'setPosition', ms: 1500 }, { type: 'setPosition', ms: 0 }]) fake.ipc.call('media:cmd', c);
    assert.equal(s.sent.length, 7);
    s.sent.length = 0;
    for (const c of ['stop', 'PLAY', '', 'rm -rf', { type: 'setPosition', ms: -1 }, { type: 'setPosition', ms: NaN }, { type: 'setPosition', ms: '5' }, { type: 'seek', ms: 5 }, null, undefined, 5, []]) fake.ipc.call('media:cmd', c);
    assert.deepEqual(s.sent, []);
});

test('startup and link-scheme setters validate their arguments; bad ones throw so the page sees the error', async () => {
    const s = miscHarness();
    assert.deepEqual(await fake.ipc.call('startup:get'), { launchAtLogin: false, tray: { ok: true } });
    assert.deepEqual(await fake.ipc.call('startup:set', 'launchAtLogin', true), { launchAtLogin: true, tray: { ok: true } });
    assert.throws(() => fake.ipc.call('startup:set', 'launchAtLogin', 'yes'), /invalid startup setting/);
    assert.throws(() => fake.ipc.call('startup:set', 'autoUpdate', true), /invalid startup setting/);
    assert.throws(() => fake.ipc.call('startup:set', '__proto__', true), /invalid/);
    assert.deepEqual(s.startupSets, [['launchAtLogin', true]]);
    assert.deepEqual(await fake.ipc.call('links:get'), ['music']);
    assert.throws(() => fake.ipc.call('links:set', 5, true), /bad arguments/);
    assert.throws(() => fake.ipc.call('links:set', 'music', 'on'), /bad arguments/);
    assert.deepEqual(await fake.ipc.call('links:set', 'music', false), { music: false });
});

test('acrylic:set returns null without a backend and merges, normalises and applies with one', async () => {
    assert.equal(await (miscHarness(), fake.ipc.call('acrylic:set', { tint: 5 })), null);
    fake.ipc.reset();
    const s = miscHarness({ backend: { materials: ['acrylic', 'mica'] } });
    const out = await fake.ipc.call('acrylic:set', { tint: 5 });
    assert.deepEqual(out, { material: 'acrylic', tint: 5, normalizedWith: ['acrylic', 'mica'] });
    assert.equal(s.acrylicApplied, 1);
    assert.deepEqual((await fake.ipc.call('acrylic:set', 'junk')).material, 'acrylic', 'a non-object patch is ignored');
    assert.deepEqual((await fake.ipc.call('acrylic:set', null)).tint, 1);
});

test('dialog:choose-download-dir records a chosen folder once, keeps the last 8, and survives a write error', async () => {
    const s = miscHarness();
    const picked = path.join(dir, 'picked');
    assert.deepEqual(await fake.ipc.call('dialog:choose-download-dir'), { canceled: true, filePaths: [] });
    assert.equal(existsSync(picked), false);
    for (let i = 0; i < 10; i++) {
        fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [`/music/${i}`] });
        await fake.ipc.call('dialog:choose-download-dir');
    }
    assert.deepEqual(readFileSync(picked, 'utf8').trim().split('\n'), Array.from({ length: 8 }, (_, i) => `/music/${i + 2}`));
    const before = s.atomic.length;
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: ['/music/9'] });
    await fake.ipc.call('dialog:choose-download-dir');
    assert.equal(s.atomic.length, before, 'a folder that is already recorded is not rewritten');
    fake.ipc.reset();
    registerMiscIpc({ loadPrefs: () => ({}), savePrefs() {}, getWin: () => ({}), startup: {}, linkSchemes: {}, trayInfo() {}, getAcrylicBackend() {}, acrylicSettings() {}, applyAcrylic() {}, normalizeAcrylic() {},
        exportPickedFile: picked, existsSync, readFileSync, writeFileAtomicSync() { throw new Error('disk full'); } });
    fake.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: ['/music/new'] });
    assert.deepEqual((await fake.ipc.call('dialog:choose-download-dir')).filePaths, ['/music/new']);
    rmSync(dir, { recursive: true, force: true });
});

// ── ipc-drm ──────────────────────────────────────────────────────────────────

function drmHarness({ keep = true } = {}) {
    const store = {};
    const s = { store, flushes: 0, now: 0, reloads: 0, forgot: 0, kept: [] };
    registerDrmIpc({
        storeLoad: async () => store, storeDirtyFlush: () => { s.flushes++; }, storeFlushNow: async () => { s.now++; return s.flushOk !== false; },
        keepPassword: (st, pw) => { s.kept.push(pw); if (keep) st.drm_password = pw; return keep; },
        forgetPassword: (st) => { s.forgot++; delete st.drm_password; delete st.drm_password_enc; },
        drmFilesDirPath: () => dir, reloadEngine: () => { s.reloads++; },
    });
    return s;
}

test('drm:save-credentials stores the email, keeps the password only when asked, and rejects bad input', async () => {
    const s = drmHarness();
    for (const bad of [null, {}, { email: 5 }, { email: 'e'.repeat(257) }]) assert.deepEqual(await fake.ipc.call('drm:save-credentials', bad), { ok: false });
    assert.deepEqual(await fake.ipc.call('drm:save-credentials', { email: ' a@b.c ', password: 'pw', remember: true }), { ok: true });
    assert.deepEqual([s.store.drm_email, s.store.drm_password, s.store.drm_verified], ['a@b.c', 'pw', true]);
    await fake.ipc.call('drm:save-credentials', { email: 'a@b.c', password: 'pw', remember: false });
    assert.equal(s.store.drm_password, undefined, 'not remembered: forgotten');
    await fake.ipc.call('drm:save-credentials', { email: 'a@b.c', password: 'pw', remember: 'true' });
    assert.equal(s.store.drm_password, undefined, 'remember must be literally true');
    await fake.ipc.call('drm:save-credentials', { email: 'a@b.c', password: '', remember: true });
    await fake.ipc.call('drm:save-credentials', { email: 'a@b.c', password: 'p'.repeat(257), remember: true });
    assert.equal(s.store.drm_password, undefined);
});

test('a password that cannot be sealed is not kept', async () => {
    const s = drmHarness({ keep: false });
    await fake.ipc.call('drm:save-credentials', { email: 'a@b.c', password: 'pw', remember: true });
    assert.equal(s.store.drm_password, undefined);
    assert.equal(s.store.drm_email, 'a@b.c');
});

test('drm:saved-email returns the email only for a verified sign-in', async () => {
    const s = drmHarness();
    assert.equal(await fake.ipc.call('drm:saved-email'), '');
    s.store.drm_email = 'a@b.c';
    assert.equal(await fake.ipc.call('drm:saved-email'), '');
    s.store.drm_verified = true;
    assert.equal(await fake.ipc.call('drm:saved-email'), 'a@b.c');
    s.store.drm_email = 5;
    assert.equal(await fake.ipc.call('drm:saved-email'), '');
});

test('drm:clear-credentials signs out: credentials gone, engine reloaded, no backstop written', async () => {
    const s = drmHarness();
    Object.assign(s.store, { drm_email: 'a@b.c', drm_password: 'pw', drm_verified: true });
    assert.deepEqual(await fake.ipc.call('drm:clear-credentials'), { ok: true });
    assert.deepEqual(Object.keys(s.store), []);
    assert.deepEqual([s.reloads, s.now], [1, 1]);
    assert.deepEqual(await (async () => { try { return readFileSync(dir); } catch (e) { return e.code; } })(), 'EISDIR');
    rmSync(dir, { recursive: true, force: true });
});

test('an abandoned sign-in ({reload:false}) forgets credentials without restarting the engine', async () => {
    const s = drmHarness();
    s.store.drm_email = 'x';
    assert.deepEqual(await fake.ipc.call('drm:clear-credentials', { reload: false }), { ok: true });
    assert.equal(s.reloads, 0);
});

test('a valid backstop is recorded first as a uniquely named request file; an invalid one is ignored', async () => {
    const s = drmHarness();
    await fake.ipc.call('drm:clear-credentials', { backstop: 'device' });
    const files = (await import('node:fs')).readdirSync(dir);
    assert.equal(files.length, 1);
    assert.match(files[0], /^logout-pending\.backstop-[0-9a-f]{32}$/);
    assert.equal(readFileSync(path.join(dir, files[0]), 'utf8'), 'device');
    assert.equal(s.reloads, 1);
    const before = (await import('node:fs')).readdirSync(dir).length;
    await fake.ipc.call('drm:clear-credentials', { backstop: '../../etc' });
    await fake.ipc.call('drm:clear-credentials', { backstop: { toString: () => 'account' } });
    assert.equal((await import('node:fs')).readdirSync(dir).length, before, 'unknown scopes never reach the disk');
    rmSync(dir, { recursive: true, force: true });
});

test('if the credentials cannot be deleted the sign-out reports failure and does not reload', async () => {
    const s = drmHarness();
    s.flushOk = false;
    const res = await fake.ipc.call('drm:clear-credentials');
    assert.deepEqual(res, { ok: false, error: 'credentials' });
    assert.equal(s.reloads, 0);
});

// ── ipc-view ─────────────────────────────────────────────────────────────────

function viewHarness(mode = 'blur') {
    const s = { prefs: { glassBlur: 20, glassOpacity: 0.07 }, zoom: [], glass: [], tweaks: [], vars: 0, nav: 0, js: [], wall: 0 };
    registerViewIpc({
        getWin: () => ({ webContents: { executeJavaScript: (c) => { s.js.push(c); return Promise.resolve(); } } }),
        loadPrefs: () => s.prefs, savePrefs: (p) => { s.prefs = p; },
        setZoom: (z) => s.zoom.push(z), applyGlassEffect: (b, o) => s.glass.push([b, o]), refreshWallpaperBlur: () => { s.wall++; },
        applyTweak: (k, v) => s.tweaks.push([k, v]), resolveThemeModeLocal: () => mode,
        applyThemeVars: () => { s.vars++; }, applyNavAlpha: () => { s.nav++; },
    });
    return s;
}

test('view:zoom ignores non-numbers and clamps the rest to 0.25..5', () => {
    const s = viewHarness();
    for (const z of ['abc', NaN, Infinity, null, undefined, {}, [], true]) fake.ipc.call('view:zoom', z);
    assert.deepEqual(s.zoom, []);
    for (const z of [1.25, 0, -3, 100, '2']) fake.ipc.call('view:zoom', z);
    assert.deepEqual(s.zoom, [1.25, 0.25, 0.25, 5, 2]);
});

test('view:bg-blur only ever writes a clamped whole number into the CSS it injects', () => {
    const s = viewHarness();
    for (const b of ['abc', NaN, Infinity, null, undefined, {}]) fake.ipc.call('view:bg-blur', b);
    assert.equal(s.js.length, 0);
    fake.ipc.call('view:bg-blur', 24);
    assert.equal(s.prefs.bgBlur, 24);
    assert.match(s.js[0], /--adam-bg-blur','24px'\)$/);
    assert.equal(s.wall, 1);
    fake.ipc.call('view:bg-blur', '10px;} body{display:none');
    fake.ipc.call('view:bg-blur', 1e9);
    fake.ipc.call('view:bg-blur', -5);
    for (const code of s.js.slice(1)) assert.match(code, /'\d{1,3}px'\)$/, 'no page-supplied text reaches executeJavaScript');
    assert.deepEqual(s.js.slice(1).map((c) => c.match(/'(\d+)px'/)[1]), ['10', '100', '0']);
});

test('view:tweak passes plain pref keys and refuses main-owned, malformed and oversized ones', () => {
    const s = viewHarness();
    fake.ipc.call('view:tweak', 'hideRadio', true);
    fake.ipc.call('view:tweak', 'someString', 'x'.repeat(1024));
    fake.ipc.call('view:tweak', 'someNull', null);
    assert.equal(s.tweaks.length, 3);
    s.tweaks.length = 0;
    for (const k of ['themePalette', 'telemetry', 'signedIn', 'zoomFactor', 'customCssPath', 'launchAtLogin', 'winAcrylic']) fake.ipc.call('view:tweak', k, true);
    for (const k of ['', '1abc', 'has space', 'a'.repeat(65), '__proto__x/y', null, 5, {}]) fake.ipc.call('view:tweak', k, true);
    for (const v of ['x'.repeat(1025), {}, [], NaN, Infinity, undefined, () => 1]) fake.ipc.call('view:tweak', 'okKey', v);
    assert.deepEqual(s.tweaks, []);
});

test('view:glass-blur forwards to applyGlassEffect with the saved opacity', () => {
    const s = viewHarness();
    fake.ipc.call('view:glass-blur', 32);
    assert.deepEqual(s.glass, [[32, 0.07]]);
});

test('view:nav-opacity writes the pref that belongs to the current theme', () => {
    let s = viewHarness('blur');
    fake.ipc.call('view:nav-opacity', 0.5);
    assert.equal(s.glass.length, 1, 'blur theme: the glass veil changes');
    assert.equal(s.prefs.themeNavBgAlpha, undefined);
    assert.equal(s.nav, 1);
    fake.ipc.reset();
    s = viewHarness('accent');
    s.prefs.themePalette = { accent: '#fff' };
    fake.ipc.call('view:nav-opacity', 0.5);
    assert.equal(typeof s.prefs.themeNavBgAlpha, 'number');
    assert.equal(s.glass.length, 0, 'accent theme: the sidebar colour changes, the veil does not');
    assert.equal(s.vars, 1);
    assert.equal(s.nav, 1);
});

// ── ipc-store ────────────────────────────────────────────────────────────────

// One module instance (a ?run= copy per test would be dropped from the coverage report); the size tracker is keyed by
// store object, so each harness's new store starts empty.
async function storeHarness() {
    fake.ipc.reset();
    const mod = await import('../ipc-store.mjs');
    const store = {};
    let flushes = 0;
    mod.registerStoreIpc({ storeLoad: async () => store, storeDirtyFlush: () => { flushes++; } });
    return { store, flushes: () => flushes };
}

test('store:write and store:read round-trip, and store:delete removes', async () => {
    const h = await storeHarness();
    await fake.ipc.call('store:write', 'history', { a: [1, 2] });
    assert.deepEqual(await fake.ipc.call('store:read', 'history'), { a: [1, 2] });
    await fake.ipc.call('store:delete', 'history');
    assert.equal(await fake.ipc.call('store:read', 'history'), null);
    assert.equal(h.flushes(), 2);
});

test('store keys are restricted; hostile and inherited names never match', async () => {
    const h = await storeHarness();
    for (const k of ['', '1abc', '../x', 'a b', 'a/b', 'k'.repeat(129), null, 5, {}, ['a']]) {
        assert.equal(await fake.ipc.call('store:read', k), null, String(k));
        await fake.ipc.call('store:write', k, 1);
        await fake.ipc.call('store:delete', k);
    }
    assert.deepEqual(h.store, {});
    for (const k of ['constructor', 'toString', 'hasOwnProperty', 'valueOf']) assert.equal(await fake.ipc.call('store:read', k), null, `${k} is inherited, not stored`);
    await fake.ipc.call('store:write', 'constructor', 'mine');
    assert.equal(await fake.ipc.call('store:read', 'constructor'), 'mine', 'an own key with an inherited name still works');
});

test('the page can neither read nor change the keys the main process keeps for itself', async () => {
    const h = await storeHarness();
    h.store.drm_password = 'hunter2'; h.store.lastfm_sk = 'sk'; h.store.lb_token = 'tok';
    for (const k of ['drm_password', 'DRM_email', 'lastfm_secret', 'lastfm_sk', 'lb_token']) {
        assert.equal(await fake.ipc.call('store:read', k), null, `${k} must not be readable`);
        await fake.ipc.call('store:write', k, 'pwned');
        await fake.ipc.call('store:delete', k);
    }
    assert.deepEqual(h.store, { drm_password: 'hunter2', lastfm_sk: 'sk', lb_token: 'tok' });
    assert.equal(h.flushes(), 0);
});

test('store:write enforces the per-value, key-count and total caps', async () => {
    const h = await storeHarness();
    await fake.ipc.call('store:write', 'huge', 'x'.repeat(256 * 1024 + 10));
    assert.equal('huge' in h.store, false);
    await fake.ipc.call('store:write', 'circ', (() => { const o = {}; o.o = o; return o; })());
    assert.equal('circ' in h.store, false, 'unserialisable values are refused, not thrown');
    for (let i = 0; i < 2000; i++) h.store[`k${i}`] = 1;
    await fake.ipc.call('store:write', 'oneMore', 1);
    assert.equal('oneMore' in h.store, false, 'the 2001st key is refused');
    await fake.ipc.call('store:write', 'k5', 2);
    assert.equal(h.store.k5, 2, 'an existing key can still be updated at the cap');
});

// ── ipc-telemetry (consent handling) ─────────────────────────────────────────

test('telemetry IPC: consent must be a literal boolean; the decision is persisted; the payload carries no raw ids', async () => {
    delete process.env.ADAM_TELEMETRY_URL;
    let prefs = {};
    registerTelemetryIpc({
        loadPrefs: () => prefs, savePrefs: (p) => { prefs = p; },
        buildInfo: { version: '1.5.0', channel: 'nightly' }, engineRequest: async () => null,
    });
    assert.deepEqual(fake.ipc.channels(), ['telemetry:describe', 'telemetry:set-consent']);
    for (const bad of ['true', 1, 0, null, undefined, {}, []]) assert.equal(await fake.ipc.call('telemetry:set-consent', bad), false);
    assert.equal(prefs.telemetry, undefined, 'nothing is recorded for a non-boolean');
    const info = await fake.ipc.call('telemetry:describe');
    assert.equal(info.available, false, 'no endpoint configured: nothing can be sent');
    assert.equal(info.needsPrompt, false, 'no prompt without an endpoint');
    assert.equal(info.decision, null);
    assert.equal(info.payload.engine.mode, 'unavailable');
    assert.match(info.payload.deviceId, /^[0-9a-f]{64}$/);
    assert.equal(info.payload.app.version, '1.5.0');
    assert.ok(!JSON.stringify(info.payload).includes(os.userInfo().username) || os.userInfo().username.length < 3);
    assert.equal(await fake.ipc.call('telemetry:set-consent', true), true);
    assert.equal(prefs.telemetry.consent.decision, 'granted');
    assert.equal(await fake.ipc.call('telemetry:set-consent', false), true);
    assert.equal(prefs.telemetry.consent.decision, 'declined');
    assert.equal((await fake.ipc.call('telemetry:describe')).decision, 'declined');
});

test('with an https endpoint configured the prompt is offered once, and never after a decision', async () => {
    process.env.ADAM_TELEMETRY_URL = 'https://telemetry.invalid';
    try {
        let prefs = {};
        registerTelemetryIpc({ loadPrefs: () => prefs, savePrefs: (p) => { prefs = p; }, buildInfo: { version: '1', channel: 'dev' }, engineRequest: async () => ({ json: { capabilities: { lossless: true } } }) });
        const first = await fake.ipc.call('telemetry:describe');
        assert.equal(first.available, true);
        assert.equal(first.needsPrompt, true);
        assert.equal(first.payload.engine.mode, 'lossless');
        const realFetch = globalThis.fetch;
        globalThis.fetch = async () => { throw new Error('no network in tests'); };
        try { await fake.ipc.call('telemetry:set-consent', false); } finally { globalThis.fetch = realFetch; }
        assert.equal((await fake.ipc.call('telemetry:describe')).needsPrompt, false);
    } finally { delete process.env.ADAM_TELEMETRY_URL; }
});

test('telemetry IPC: only a boolean, "standard" or "minimal" is accepted, and the level is persisted', async () => {
    delete process.env.ADAM_TELEMETRY_URL;
    let prefs = {};
    registerTelemetryIpc({
        loadPrefs: () => prefs, savePrefs: (p) => { prefs = p; },
        buildInfo: { version: '1.5.0', channel: 'nightly' }, engineRequest: async () => null,
    });
    for (const bad of ['full', 'Minimal', 'MINIMAL', 'yes', 2, {}, [], null, undefined]) {
        assert.equal(await fake.ipc.call('telemetry:set-consent', bad), false, String(bad));
    }
    assert.equal(prefs.telemetry?.consent, undefined, 'nothing is recorded for an invalid choice');
    assert.equal(await fake.ipc.call('telemetry:set-consent', 'minimal'), true);
    assert.deepEqual([prefs.telemetry.consent.decision, prefs.telemetry.consent.level], ['granted', 'minimal']);
    const d = await fake.ipc.call('telemetry:describe');
    assert.equal(d.level, 'minimal');
    assert.equal(d.payload.level, 'minimal');
    assert.equal(d.payload.userId, undefined);
    assert.equal(d.payloads.standard.level, 'standard');
    assert.ok(d.payload.os.platform && d.payload.cpu.cores, 'hardware stays in Minimal');
    assert.equal(d.payload.locale, undefined);
    assert.equal(d.payload.network, undefined);
    assert.equal(d.payload.app.installKind, undefined);
    assert.equal(await fake.ipc.call('telemetry:set-consent', 'standard'), true);
    assert.equal(prefs.telemetry.consent.level, 'standard');
    assert.equal(await fake.ipc.call('telemetry:set-consent', true), true);
    assert.equal(prefs.telemetry.consent.level, 'standard');
    assert.equal(await fake.ipc.call('telemetry:set-consent', false), true);
    assert.equal(prefs.telemetry.consent.decision, 'declined');
});

test('upgrade through the real IPC: a user who updates from an older release is asked once and keeps every setting', async () => {
    process.env.ADAM_TELEMETRY_URL = 'https://telemetry.invalid';
    try {
        const oldPrefs = { glassBlur: 20, zoomFactor: 1.25, themeMode: 'blur', signedIn: true, persistLimitMB: 4096, launchAtLogin: true };
        let prefs = structuredClone(oldPrefs);
        registerTelemetryIpc({ loadPrefs: () => prefs, savePrefs: (p) => { prefs = p; }, buildInfo: { version: '1.6.0', channel: 'release' }, engineRequest: async () => null });
        const before = await fake.ipc.call('telemetry:describe');
        assert.equal(before.available, true);
        assert.equal(before.needsPrompt, true, 'no decision recorded by the older release');
        assert.equal(before.decision, null);
        const realFetch = globalThis.fetch;
        globalThis.fetch = async () => { throw new Error('no network in tests'); };
        try { assert.equal(await fake.ipc.call('telemetry:set-consent', 'minimal'), true); } finally { globalThis.fetch = realFetch; }
        for (const [k, v] of Object.entries(oldPrefs)) assert.deepEqual(prefs[k], v, `${k} survives the first decision`);
        const after = await fake.ipc.call('telemetry:describe');
        assert.equal(after.needsPrompt, false);
        assert.equal(after.level, 'minimal');
    } finally { delete process.env.ADAM_TELEMETRY_URL; }
});
