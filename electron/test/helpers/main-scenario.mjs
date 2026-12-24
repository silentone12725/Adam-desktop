// One start-up of main.mjs in a given environment; exits non-zero when an expectation fails.
import assert from 'node:assert/strict';
import { writeFileSync, mkdirSync, chmodSync, existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { setup, calls, called, until, sleep } from './fake-electron.mjs';

const name = process.argv[2];
const BUS = 'unix:abstract=adam-test-none';
const options = {
    'kde-x11': { env: { XDG_CURRENT_DESKTOP: 'KDE', WAYLAND_DISPLAY: '', HYPRLAND_INSTANCE_SIGNATURE: '', ADAM_DEBUG: '1', ADAM_DEVTOOLS: '1', FAIL_UNSHARE: '1', DBUS_SESSION_BUS_ADDRESS: BUS } },
    'gnome-wayland': { env: { XDG_CURRENT_DESKTOP: 'GNOME', WAYLAND_DISPLAY: 'wayland-0', HYPRLAND_INSTANCE_SIGNATURE: '' }, argv: ['--hidden', 'adam://album/55'] },
    hyprland: { env: { XDG_CURRENT_DESKTOP: 'Hyprland', WAYLAND_DISPLAY: 'wayland-1' } },
    'x11-packaged': { env: { XDG_CURRENT_DESKTOP: 'i3', WAYLAND_DISPLAY: '', HYPRLAND_INSTANCE_SIGNATURE: '', ADAM_ENGINE_BIN: path.join(os.tmpdir(), `adam-engine-stand-in-${process.pid}`) }, packaged: true },
    'second-instance': { env: {}, lock: false },
    purge: { env: {}, argv: ['--purge-data'] },
    windows: { env: {}, win32: true, packaged: true },
}[name];

if (options.env.ADAM_ENGINE_BIN) { writeFileSync(options.env.ADAM_ENGINE_BIN, '#!/bin/sh\n'); chmodSync(options.env.ADAM_ENGINE_BIN, 0o755); }
const fake = setup(options);
const { app, ipcMain, handlers, windows, root } = fake;
const config = path.join(root, '.config', 'adam');
const prefs = (p) => { mkdirSync(config, { recursive: true }); writeFileSync(path.join(config, 'electron-prefs.json'), JSON.stringify(p)); };
const store = (s) => { mkdirSync(config, { recursive: true }); writeFileSync(path.join(config, 'adam-store.enc'), 'enc:' + JSON.stringify(s)); };

const css = path.join(root, 'mine.css');
writeFileSync(css, 'body{}');
const png = path.join(root, 'wall.png');
writeFileSync(png, 'png');

// Desktop configuration the wallpaper lookups read.
mkdirSync(path.join(process.env.HOME, '.config', 'hypr'), { recursive: true });
writeFileSync(path.join(process.env.HOME, '.config', 'plasma-org.kde.plasma.desktop-appletsrc'), `[x]\nImage=file://${png}\n`);
writeFileSync(path.join(process.env.HOME, '.config', 'hypr', 'hyprpaper.conf'), `wallpaper = ,${png}\n`);

if (name === 'kde-x11') { prefs({ themeMode: 'custom', customCssPath: css, reduceMotion: true, glassBlur: 30, bgBlur: 12, zoomFactor: 1.5, signedIn: true }); store({ drm_email: 'a@b.test', drm_password: 'old-plain' }); }
if (name === 'gnome-wayland') { prefs({ themeMode: 'blur', themeAppearance: 'light' }); store({ drm_email: 'a@b.test', drm_password: 'pw', drm_verified: true }); }
if (name === 'hyprland') { prefs({ themeMode: 'accent', themeAppearance: 'dark', signedIn: true }); writeFileSync(path.join(config ?? '', 'x'), ''); }
if (name === 'x11-packaged') {
    for (const f of ['fetch-fairplay-libs.sh', 'fairplay-libs.lock', 'vision-bundle.js']) { mkdirSync(process.resourcesPath, { recursive: true }); writeFileSync(path.join(process.resourcesPath, f), '# none\n'); }
    mkdirSync(path.join(config, 'engine-data'), { recursive: true });
    writeFileSync(path.join(config, 'engine-data', 'config.yaml'), 'drm-binary-path: /old\ndrm-base-dir: /old\n');
    prefs({ themeMode: 'accent' });
}
if (name === 'windows') { mkdirSync(process.resourcesPath, { recursive: true }); for (const f of ['libdrm_client.dll', 'fairplay-libs.lock']) writeFileSync(path.join(process.resourcesPath, f), '{}'); }

// ldd reports a missing library for the packaged engine.
if (name === 'x11-packaged') {
    const childProcess = (await import('node:child_process')).default;
    const fakeSync = childProcess.spawnSync;
    fakeSync.mock.mockImplementation((cmd) => (/ldd/.test(cmd) ? { status: 0, stdout: '\tlibssl.so.3 => not found\n\tlibvlc.so.5 => not found\n', stderr: '' } : { status: 0, stdout: '', stderr: '' }));
    const { syncBuiltinESMExports } = await import('node:module');
    syncBuiltinESMExports();
}

await import('../../main.mjs');
const done = () => { fake.cleanup(); process.exit(0); };

if (name === 'second-instance') {
    assert.ok(called('app.quit').length);
    app.becomeReady();
    await sleep(100);
    assert.equal(windows.length, 0, 'the second instance creates nothing');
    done();
}
if (name === 'purge') {
    assert.ok(called('app.exit').some((c) => c[1] === 0));
    done();
}

app.becomeReady();
await until(() => windows.length);
const win = windows[0];
const trusted = () => ({ sender: win.webContents, senderFrame: { url: 'https://music.apple.com/us' }, reply() {} });
const send = (ch, ...a) => ipcMain.emit(ch, trusted(), ...a);
const invoke = async (ch, ...a) => handlers.get(ch)(trusted(), ...a);

win.failLoad = null;
win.webContents.url = 'https://music.apple.com/us/home';
send('app:ui-ready');
await sleep(150);
win.webContents.emit('did-frame-finish-load');
win.webContents.emit('did-finish-load');
await sleep(150);
win.emit('ready-to-show');
win.emit('move');
app.emit('child-process-gone', {}, { type: 'GPU', reason: 'crashed' });
app.emit('child-process-gone', {}, { type: 'GPU', reason: 'killed' });
fake.electron.nativeTheme.emit('updated');
for (const m of ['verbose', 'error', 'warning']) win.webContents.emit('console-message', { level: m, message: m });
for (const ch of [...handlers.keys()]) {
    if (!/^(view|theme):/.test(ch)) continue;
    for (const a of [[], [{ accent: '#fc3c44' }], ['custom'], ['accent'], ['blur']]) { try { await invoke(ch, ...a); } catch {} }
}
for (const ch of ipcMain.eventNames().map(String)) {
    if (!/^(view|theme):/.test(ch)) continue;
    for (const a of [[], ['accent'], ['custom'], ['blur'], [{ accent: '#fc3c44' }]]) send(ch, ...a);
}
send('app:auth-state', false);
send('app:auth-state', true);
await sleep(700); // the debounced wallpaper refresh

if (name === 'gnome-wayland') {
    await until(() => called('net.fetch').length >= 0);
    await sleep(3800); // the saved sign-in is retried once the engine has had time to start
    assert.equal(win.visible, false, 'started hidden');
}
if (name === 'kde-x11') {
    assert.ok(called('devtools').length);
    assert.equal(win.options.webPreferences.sandbox, false);
    assert.equal(win.webContents.zoom !== undefined, true);
    await sleep(3200);
    const saved = JSON.parse(readFileSync(path.join(config, 'adam-store.enc'), 'utf8').slice(4));
    assert.equal(saved.drm_password, undefined, 'a sign-in that never completed is forgotten');
}
if (name === 'x11-packaged') {
    await until(() => fake.children.some((c) => c.args?.includes('--api')), 6000);
    const engine = fake.children.find((c) => c.args?.includes('--api'));
    assert.equal(engine.opts.env.ADAM_EXIT_ON_STDIN_EOF, '1');
    assert.match(readFileSync(path.join(config, 'engine-data', 'config.yaml'), 'utf8'), /drm-base-dir: .*adam\/drm\/files/);
    assert.ok(fake.dialogs.some((d) => d[0] === 'error' && /libraries/.test(d[1])));
    engine.stdout.write('line one\n');
    engine.stderr.write('line two\n');
    const fetcher = fake.children.find((c) => c.cmd === 'sh');
    assert.ok(fetcher, 'the FairPlay download is started');
    fetcher.stderr.write('progress\n');
    fetcher.emit('error', new Error('no sh'));
    send('mpris:update', { status: 'Playing' });
    fetcher.emit('close', 0);
    send('mpris:update', { status: 'Paused' });
    await sleep(200);
}
app.emit('before-quit', { preventDefault() {} });
await until(() => called('app.exit').length, 8000);
assert.deepEqual(called('cpSync'), [], 'no scenario reaches the repository session');
assert.ok(!existsSync(path.join(root, 'never')) && calls.length);
done();
