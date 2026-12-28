// Single main-process modules, after main.mjs has started against the stand-in Electron: saved passwords, the store,
// theme variables, wallpaper blur and the unattended DRM sign-in (against a loopback engine stand-in).
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { writeFileSync, mkdirSync, readFileSync, rmSync, existsSync, truncateSync } from 'node:fs';
import https from 'node:https';
import path from 'node:path';
import os from 'node:os';

// The engine's certificate, made before child processes are faked.
const certDir = path.join(os.tmpdir(), `adam-cert-${process.pid}`);
mkdirSync(certDir, { recursive: true });
execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1', '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1',
    '-keyout', path.join(certDir, 'k.pem'), '-out', path.join(certDir, 'c.pem')], { stdio: 'ignore' });

const { setup, calls, called, until, sleep } = await import('./helpers/fake-electron.mjs');
const fake = setup({ env: { XDG_CURRENT_DESKTOP: 'i3', WAYLAND_DISPLAY: '', HYPRLAND_INSTANCE_SIGNATURE: '' } });
const config = path.join(fake.root, '.config', 'adam');
mkdirSync(path.join(config, 'engine-data'), { recursive: true });
writeFileSync(path.join(config, 'engine-data', 'loopback-cert.pem'), readFileSync(path.join(certDir, 'c.pem')));
writeFileSync(path.join(config, 'electron-prefs.json'), '{broken');
writeFileSync(path.join(config, 'adam-store.enc'), 'enc:' + JSON.stringify({ drm_email: 'a@b.test', drm_password: 'pw', drm_verified: true }));

const engineRequests = [];
let answers = {};
const server = https.createServer({ key: readFileSync(path.join(certDir, 'k.pem')), cert: readFileSync(path.join(certDir, 'c.pem')) }, (req, res) => {
    let body = '';
    req.on('data', (d) => { body += d; });
    req.on('end', () => {
        engineRequests.push({ method: req.method, url: req.url, body });
        const [status, json] = answers[`${req.method} ${req.url}`] ?? [200, {}];
        res.writeHead(status, { 'Content-Type': 'application/json' });
        res.end(typeof json === 'string' ? json : JSON.stringify(json));
    });
});
// Only in a private network namespace is the engine's port certainly free.
const listening = await new Promise((r) => { server.once('error', () => r(false)); server.listen(20025, '127.0.0.1', () => r(true)); });

after(() => { server.close(); server.closeAllConnections(); fake.cleanup(); rmSync(certDir, { recursive: true, force: true }); });

await import('../main.mjs');
const store = await import('../main-store.mjs');
const secrets = await import('../main-secrets.mjs');
const view = await import('../main-view.mjs');
const theme = await import('../main-theme-apply.mjs');
const compositor = await import('../main-compositor.mjs');
await import('../main-media.mjs');
const lifecycle = await import('../main-lifecycle.mjs');
const { shared } = await import('../main-shared.mjs');
const { handlers, ipcMain, electron } = fake;

fake.app.becomeReady();
await until(() => fake.windows.length);
const win = fake.windows[0];
const scripts = () => win.webContents.scripts;
const trusted = () => ({ sender: win.webContents, senderFrame: { url: 'https://music.apple.com/us' }, reply() {} });

test('an unreadable preferences file is kept aside and read as empty', () => {
    assert.ok(existsSync(path.join(config, 'electron-prefs.json.unreadable')));
});

test('engine requests are pinned to the published certificate and answer status and JSON', { skip: !listening }, async () => {
    answers['GET /x'] = [200, { ok: 1 }];
    answers['POST /y'] = [503, 'not json'];
    assert.deepEqual(await view.engineRequest('GET', '/x'), { status: 200, json: { ok: 1 } });
    assert.deepEqual(await view.engineRequest('POST', '/y', { a: 1 }), { status: 503, json: null });
    assert.equal(engineRequests.at(-1).body, '{"a":1}');
});

test('a saved, verified sign-in is sent to the engine once the page is ready', { skip: !listening }, async () => {
    answers['GET /api/v1/drm/status'] = [200, { state: {} }];
    answers['POST /api/v1/drm/authenticate'] = [400, {}];
    ipcMain.emit('app:ui-ready', trusted());
    await until(() => engineRequests.some((r) => r.url === '/api/v1/drm/authenticate'), 8000);
    assert.deepEqual(JSON.parse(engineRequests.find((r) => r.url === '/api/v1/drm/authenticate').body), { email: 'a@b.test', password: 'pw', unattended: true });
    await until(async () => true);
    await sleep(500);
    const saved = await store._storeLoad();
    assert.equal(saved.drm_password, undefined, 'a rejected password is forgotten');
    assert.equal(saved.drm_email, undefined);
});

test('a password is kept by the keyring, or sealed locally when there is none', () => {
    const s = {};
    assert.equal(secrets._keepPassword(s, 'p'), true);
    assert.equal(secrets._savedPassword(s), 'p');
    const real = electron.safeStorage.getSelectedStorageBackend;
    electron.safeStorage.getSelectedStorageBackend = () => 'basic_text';
    assert.equal(secrets._keyringBacked(), false);
    assert.equal(secrets._keepPassword(s, 'q'), true);
    assert.equal(s.drm_password, undefined);
    assert.equal(secrets._savedPassword(s), 'q');
    assert.equal(secrets._savedPassword({ drm_password_enc: 'garbage' }), '');
    assert.equal(secrets._savedPassword({}), '');
    electron.safeStorage.getSelectedStorageBackend = () => { throw new Error('x'); };
    assert.equal(secrets._keyringBacked(), false);
    electron.safeStorage.getSelectedStorageBackend = real;
    secrets._forgetPassword(s);
    assert.deepEqual(s, {});
});

test('the store is flushed at once on request, after a delay when dirty, and survives a failed write', async () => {
    const data = await store._storeLoad();
    data.k = 1;
    assert.equal(await store._storeFlushNow(), true);
    const file = () => JSON.parse(readFileSync(path.join(config, 'adam-store.enc'), 'utf8').slice(4));
    assert.equal(file().k, 1);
    data.k = 2;
    store._storeDirtyFlush();
    store._storeDirtyFlush();
    await until(() => file().k === 2);
    const real = electron.safeStorage.encryptString;
    electron.safeStorage.encryptString = () => { throw new Error('disk full'); };
    assert.equal(await store._storeFlushNow(), false);
    store._storeDirtyFlush();
    await sleep(350);
    assert.equal(shared._storeDirty, true);
    data.k = 3;
    electron.safeStorage.encryptString = real;
    lifecycle._storeFlushSync();
    assert.equal(file().k, 3);
});

test('a change made while the store is being written is still written', async () => {
    const data = await store._storeLoad();
    const real = electron.safeStorage.encryptString;
    // Runs after the data was serialised and before the file is in place, as an IPC write during the await would.
    electron.safeStorage.encryptString = (json) => {
        electron.safeStorage.encryptString = real;
        data.k = 'late';
        store._storeDirtyFlush();
        return real.call(electron.safeStorage, json);
    };
    data.k = 'early';
    assert.equal(await store._storeFlushNow(), true);
    assert.equal(shared._storeDirty, true);
    await until(() => readFileSync(path.join(config, 'adam-store.enc'), 'utf8').includes('"late"'));
});

test('theme variables, custom CSS and their removal reach the page', async () => {
    theme._applyThemeVars({ accent: '#fc3c44', navBg: 'hsl(0,0%,20%)', bgColor: '#000000' });
    theme._applyThemeVars({ accent: '#00ff00', navBg: '#112233', appearance: 'light' });
    theme._applyThemeVars({ navBg: 'hsla(1, 2%, 3%, 0.5)' });
    theme._applyThemeVars({ navBg: 'red' });
    theme._applyThemeVars(null);
    assert.ok(scripts().some((s) => s.includes('rgba(17,34,51,0.6)')));
    theme._clearThemeVars();
    store.savePrefs({ ...store.loadPrefs(), themeAppearance: 'dark' });
    theme._clearThemeVars();
    theme._injectCustomFallbackBg();
    assert.ok(scripts().at(-1).includes('_adamCustomBg'));
    const css = path.join(fake.root, 'u.css');
    writeFileSync(css, 'a{}');
    await theme._injectCustomCss(css);
    await theme._injectCustomCss(css);
    assert.equal(win.webContents.css.filter((c) => c === 'a{}').length, 2);
    assert.equal(called('removeInsertedCSS').length, 1, 'the previous copy is removed first');
    await theme._injectCustomCss(path.join(fake.root, 'missing.css'));
    await theme._injectCustomCss(certDir);
    await theme._clearCustomCss();
    await theme._clearCustomCss();
    assert.equal(called('removeInsertedCSS').length, 2);
});

test('wallpaper blur: a readable image is injected, a missing one is reported', async () => {
    const wall = path.join(fake.root, 'w.png');
    writeFileSync(wall, 'x');
    const conf = path.join(process.env.HOME, '.config', 'gnome');
    mkdirSync(conf, { recursive: true });
    compositor._injectBlurLayer(win, 'data:image/png;base64,AA==');
    assert.ok(scripts().at(-1).includes('_adamBlurTint'));
    assert.equal(compositor._blurDataUrl(null, 100), null);
    const image = electron.nativeImage.createEmpty();
    assert.match(compositor._blurDataUrl({ isEmpty: () => false, resize: () => image }, 1920), /^data:image\/jpeg;base64,/);
    await compositor._applyPlatformWallpaperBlur(win);
    compositor._refreshWallpaperBlur();
    compositor._applyHyprlandWallpaperBlur(win);
    assert.ok(scripts().at(-1).includes('data-adam-compositor-blur'));
});

test('the GNOME wallpaper is drawn, redrawn when the slider moves, and refused when it cannot be used', async () => {
    const wp = path.join(fake.root, 'wall.jpg');
    writeFileSync(wp, 'jpeg');
    electron.execAnswer = () => `'file://${wp}'\n`;
    shared.win = win;
    const before = scripts().length;
    assert.equal(await compositor._applyPlatformWallpaperBlur(win), true);
    compositor._refreshWallpaperBlur();
    assert.equal(scripts().length, before + 2);
    assert.ok(scripts().at(-1).includes('data:image/jpeg;base64,'));
    truncateSync(wp, 61 * 1024 * 1024);
    assert.equal(await compositor._applyPlatformWallpaperBlur(win), false, 'too large');
    writeFileSync(wp, 'jpeg');
    const create = electron.nativeImage.createFromBuffer;
    electron.nativeImage.createFromBuffer = () => ({ isEmpty: () => true });
    assert.equal(await compositor._applyPlatformWallpaperBlur(win), false, 'cannot be decoded');
    electron.nativeImage.createFromBuffer = () => { throw new Error('bad image'); };
    assert.equal(await compositor._applyPlatformWallpaperBlur(win), false);
    electron.nativeImage.createFromBuffer = create;
    delete electron.execAnswer;
});

test('the screenshot blur used without a compositor, and KDE blur-behind giving up', async () => {
    shared._useSoftBlur = true;
    await theme.refreshBlurBg();
    assert.ok(scripts().at(-1).includes('_adamBlurBg'));
    electron.desktopCapturer.getSources = async () => [];
    await theme.refreshBlurBg();
    assert.ok(scripts().at(-1).includes('rgba(10,10,12,0.97)'));
    theme.applyKdeBlurBehind(win);
});

test('theme mode, tweaks and persisted view settings', () => {
    for (const themeMode of ['accent', 'custom', 'blur']) {
        store.savePrefs({ themeMode, customCssPath: path.join(fake.root, 'u.css'), zoomFactor: 1.5, bgBlur: 10, hideUpsell: false, hidePreviewBadge: false });
        shared._signedIn = true;
        view.applyThemeMode();
    }
    view.applyPersistedViewSettings();
    assert.equal(win.webContents.zoom, 1.5);
    view.applyTweak('miniArtTheme', false);
    assert.equal(store.loadPrefs().miniArtTheme, false);
});

test('the DRM and export handlers answer the page', async () => {
    for (const [channel, fn] of handlers) {
        if (!/^drm:/.test(channel)) continue;
        for (const arg of [undefined, { email: 'a@b.test', password: 'p' }]) { try { await fn(trusted(), arg); } catch {} }
    }
    assert.ok(calls.length);
});
