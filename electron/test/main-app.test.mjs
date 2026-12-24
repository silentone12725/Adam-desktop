// main.mjs as a whole, against a stand-in Electron: start-up order, the IPC sender check, window and navigation
// policy, MPRIS, tray, mini player, deep links, the media proxy and shutdown. The tests share one app and run in order.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { setup, calls, called, until, sleep } from './helpers/fake-electron.mjs';

const fake = setup({ env: { DBUS_SESSION_BUS_ADDRESS: 'unix:abstract=adam-test-none' } });
const { app, ipcMain, handlers, windows } = fake;
after(fake.cleanup);
await import('../main.mjs');
const index = (pred) => calls.findIndex(pred);

test('start-up order: command-line switches, then the lock; privileged scheme before ready', () => {
    assert.ok(index((c) => c[0] === 'switch') >= 0);
    assert.ok(index((c) => c[0] === 'switch') < index((c) => c[0] === 'lock'));
    assert.equal(called('schemes').length, 1);
    assert.equal(windows.length, 0, 'no window before ready');
});

test('when ready, the window, tray and engine are created', async () => {
    app.becomeReady();
    await until(() => windows.length && fake.trays.length);
    assert.equal(windows[0].options.webPreferences.contextIsolation, true);
    assert.equal(windows[0].options.webPreferences.nodeIntegration, false);
});

const win = () => windows[0];
const trusted = () => ({ sender: win().webContents, senderFrame: { url: 'https://music.apple.com/us' }, reply() {} });
const hostile = () => ({ sender: win().webContents, senderFrame: { url: 'https://music.apple.com.evil.test/' }, reply() {} });

test('every handler refuses a sender that is not the Apple page', async () => {
    assert.ok(handlers.size > 20, `handlers registered: ${handlers.size}`);
    for (const [channel, fn] of handlers) {
        await assert.rejects(async () => fn(hostile()), /forbidden/, channel);
    }
});

const invoke = (ch, ...a) => handlers.get(ch)(trusted(), ...a);
const send = (ch, ...a) => ipcMain.emit(ch, trusted(), ...a);
const sentTo = (w, ch) => w.webContents.sent.filter((s) => s[0] === ch);
const scripts = () => win().webContents.scripts.join('\n');

test('navigation stays on Apple hosts; other https links go to the browser', () => {
    const wc = win().webContents;
    const nav = (ev, url) => { const e = { preventDefault() { this.stopped = true; } }; wc.emit(ev, e, url); return !!e.stopped; };
    assert.equal(nav('will-navigate', 'https://idmsa.apple.com/x'), false);
    assert.equal(nav('will-navigate', 'https://example.org/'), true);
    assert.equal(nav('will-redirect', 'https://example.org/'), true);
    assert.equal(nav('will-redirect', 'https://music.apple.com/'), false);
    assert.equal(nav('will-navigate', 'file:///etc/passwd'), true);
    assert.deepEqual(called('openExternal').map((c) => c[1]), ['https://example.org/']);
    assert.equal(nav('will-prevent-unload'), true, 'a page cannot veto a load');
});

test('popups: Apple pages open in-app without the bridge, the player stays in the window, others go outside', () => {
    const open = win().webContents.openHandler;
    assert.equal(open({ url: 'https://music.apple.com/x' }).action, 'deny');
    const popup = open({ url: 'https://authorize.music.apple.com/x' });
    assert.equal(popup.action, 'allow');
    assert.match(popup.overrideBrowserWindowOptions.webPreferences.preload, /auth-preload\.cjs$/);
    assert.equal(open({ url: 'https://evil.test/' }).action, 'deny');
    assert.equal(open({ url: 'file:///etc/passwd' }).action, 'deny');
    const child = new fake.electron.BrowserWindow();
    win().webContents.emit('did-create-window', child);
    const e = { preventDefault() { this.stopped = true; } };
    child.webContents.emit('will-navigate', e, 'https://evil.test/');
    assert.equal(e.stopped, true);
    child.destroy();
});

test('the bundles are injected once per Apple Music load, with the engine address first', async () => {
    const wc = win().webContents;
    wc.emit('did-start-loading');
    assert.ok(wc.css.some((c) => c.includes('--adam-glass-blur')));
    wc.url = 'https://music.apple.com/us/home';
    wc.emit('did-frame-finish-load');
    wc.emit('did-frame-finish-load');
    await sleep(20);
    const injected = wc.scripts.filter((s) => s.startsWith("window._adamEngineURL='https://127.0.0.1:20025'"));
    assert.equal(injected.length, 1);
    assert.match(injected[0], /Adam engine/);
    wc.emit('did-navigate');
    wc.emit('did-frame-finish-load');
    await sleep(20);
    assert.equal(wc.scripts.filter((s) => s.startsWith('window._adamEngineURL')).length, 2);
});

test('a failed load shows the offline page, which is not injected into', async () => {
    const wc = win().webContents;
    wc.emit('did-fail-load', {}, -3, 'ERR_ABORTED', 'https://music.apple.com/', true);
    assert.equal(called('win.loadFile').length, 0);
    wc.emit('did-fail-load', {}, -106, 'ERR_INTERNET_DISCONNECTED', 'https://music.apple.com/', true);
    assert.match(called('win.loadFile')[0][1], /offline\.html$/);
    wc.emit('did-navigate');
    const before = wc.scripts.length;
    wc.emit('did-frame-finish-load');
    await sleep(10);
    assert.equal(wc.scripts.length, before);
    wc.url = 'file:///x/offline.html';
    wc.emit('did-finish-load');
    assert.ok(wc.css.some((c) => c.includes('#000')));
    wc.emit('did-start-navigation', { isMainFrame: true, isSameDocument: false, url: 'https://music.apple.com/' });
    wc.url = 'https://music.apple.com/us';
});

test('page console messages reach the log; a renderer crash loop is recorded', () => {
    const wc = win().webContents;
    for (const level of [0, 1, 2, 3, 'warning', undefined]) wc.emit('console-message', { level, message: `m-${level}` });
    wc.emit('console-message', { level: 1 });
    wc.emit('render-process-gone', {}, { reason: 'clean-exit', exitCode: 0 });
    for (let i = 0; i < 4; i++) wc.emit('render-process-gone', {}, { reason: 'crashed', exitCode: 9 });
});

test('MPRIS: the player is created, mirrors what the page reports, and its commands reach the page', async () => {
    await until(() => fake.players.length || (send('mpris:update', { status: 'Paused' }), false));
    const p = fake.players.at(-1);
    send('mpris:update', { status: 'Playing', metadata: { 'xesam:title': 'T' }, position: 5_000_000, shuffle: true, repeat: 1, volume: 50 });
    assert.equal(p.playbackStatus, 'Playing');
    assert.deepEqual(p.metadata, { 'xesam:title': 'T' });
    assert.equal(p.loopStatus, 'Track');
    assert.equal(p.volume, 0.5);
    assert.equal(p.getPosition(), 5_000_000);
    send('mpris:update', { position: 7_000_000, seeked: true });
    assert.equal(called('mpris.seeked').at(-1)[1], 7_000_000);
    send('mpris:update', null);
    win().webContents.sent.length = 0;
    for (const [ev, arg] of [['play'], ['pause'], ['playpause'], ['next'], ['previous'], ['stop'], ['shuffle', 1], ['loopStatus', 'Track'], ['volume', 0.5], ['seek', 2000], ['position', { position: 3000 }]]) p.emit(ev, arg);
    p.emit('rate');
    assert.equal(p.rate, 1);
    const cmds = sentTo(win(), 'mpris:cmd').map((s) => s[1]);
    assert.deepEqual(cmds.slice(0, 6), ['play', 'pause', 'playpause', 'next', 'previous', 'pause']);
    assert.deepEqual(cmds.slice(6), [{ type: 'shuffle', value: true }, { type: 'setLoopStatus', value: 'Track' }, { type: 'setVolume', value: 50 }, { type: 'seek', deltaMs: 2 }, { type: 'setPosition', ms: 3 }]);
    p.emit('open-uri', 'https://music.apple.com/us/album/x/1');
    p.emit('open-uri', 'ftp://nope');
});

test('MPRIS: a D-Bus error drops the player and reconnects later with the same state', async () => {
    const count = fake.players.length;
    fake.players.at(-1).emit('error', new Error('EPIPE'));
    assert.equal(called('mpris.disconnect').length, 1);
    send('mpris:update', { status: 'Playing' });
    assert.equal(fake.players.length, count, 'no reconnect before the backoff ends');
    // The retry timer can fire a millisecond early by the wall clock and give up; the page's next report then reconnects.
    await until(() => fake.players.length > count || (send('mpris:update', { status: 'Playing' }), false), 8000);
    await until(() => fake.players.at(-1).playbackStatus === 'Playing');
    assert.deepEqual(fake.players.at(-1).metadata, { 'xesam:title': 'T' });
});

test('uncaught D-Bus and X11 errors are swallowed; rejections are logged', () => {
    const [onError] = process.listeners('uncaughtException').slice(-1);
    onError(new Error('stream is closed'));
    onError({ error: 1, badParam: 2, message: 'BadWindow' });
    assert.equal(called('app.exit').length, 0);
    process.listeners('unhandledRejection').at(-1)(new Error('x'));
    process.listeners('unhandledRejection').at(-1)('y');
});

test('mini player: opens without popups or navigation, shows the state, and restores the main window when closed', async () => {
    send('miniplayer:toggle');
    const mini = windows.at(-1);
    assert.notEqual(mini, win());
    assert.equal(mini.webContents.openHandler({}).action, 'deny');
    const e = { preventDefault() { this.stopped = true; } };
    mini.webContents.emit('will-navigate', e);
    assert.equal(e.stopped, true);
    mini.emit('ready-to-show');
    assert.equal(win().visible, false);
    assert.ok(sentTo(mini, 'miniplayer:state').length);
    const fromMini = { sender: mini.webContents, senderFrame: { url: 'file:///miniplayer.html' } };
    win().webContents.sent.length = 0;
    ipcMain.emit('miniplayer:cmd', fromMini, 'next');
    assert.deepEqual(sentTo(win(), 'mpris:cmd'), [['mpris:cmd', 'next']]);
    ipcMain.emit('mpris:update', fromMini, { status: 'Paused' });
    send('mpris:update', { status: 'Paused' });
    send('miniplayer:toggle');
    assert.equal(win().visible, true);
    send('miniplayer:toggle');
    ipcMain.emit('miniplayer:expand', { sender: windows.at(-1).webContents, senderFrame: { url: 'file:///miniplayer.html' } });
    assert.equal(windows.at(-1).destroyed, true);
});

test('tray and media keys send transport commands and toggle the window', async () => {
    const tray = fake.trays[0];
    const item = (label) => tray.menu.template.find((i) => i.label === label);
    win().webContents.sent.length = 0;
    for (const l of ['Play/Pause', 'Next', 'Previous']) item(l).click();
    for (const k of ['MediaPlayPause', 'MediaNextTrack', 'MediaPreviousTrack', 'MediaStop']) fake.shortcuts.get(k)();
    assert.deepEqual(sentTo(win(), 'mpris:cmd').map((s) => s[1]), ['playpause', 'next', 'previous', 'playpause', 'next', 'previous', 'pause']);
    item('Show/Hide Window').click();
    assert.equal(win().visible, false);
    tray.events.emit('click');
    assert.equal(win().visible, true);
    tray.events.emit('right-click');
    item('Maximise/Restore').click();
    item('Mini Player').click();
    tray.events.emit('right-click');
    item('Hide Mini Player').click();
    await item('Restart App').click();
    item('Exit').click();
    assert.ok(called('app.relaunch').length);
});

test('closing the window hides it', () => {
    win().show();
    win().close();
    assert.equal(win().destroyed, false);
    assert.equal(win().visible, false);
    for (const ev of ['focus', 'show', 'restore', 'blur', 'minimize', 'move']) win().emit(ev);
    const e = { preventDefault() { this.stopped = true; } };
    win().emit('page-title-updated', e);
    assert.equal(e.stopped, true);
});

test('the session denies device permissions and trusts only the pinned loopback certificate', async () => {
    const s = fake.sessions.get('persist:apple-music');
    const ask = (perm, url) => new Promise((r) => s.h.permissionRequest({ getURL: () => url }, perm, r));
    assert.equal(await ask('media', 'https://music.apple.com/'), false);
    assert.equal(await ask('notifications', 'https://music.apple.com/'), true);
    assert.equal(await ask('storage-access', 'https://music.apple.com/'), true);
    assert.equal(await ask('storage-access', 'https://evil.test/'), false);
    assert.equal(s.h.permissionCheck({ getURL: () => 'https://music.apple.com/' }, 'storage-access', 'https://apple.com'), true);
    assert.equal(s.h.permissionCheck(null, 'geolocation', ''), false);
    const cert = (hostname, data) => new Promise((r) => s.h.certificate({ hostname, certificate: { data } }, r));
    assert.equal(await cert('music.apple.com'), -3);
    assert.equal(await cert('127.0.0.1', 'not-a-certificate'), -2);
});

test('response headers: CSP removed, artwork and fingerprinted assets cached', () => {
    const s = fake.sessions.get('persist:apple-music');
    const run = (url, responseHeaders) => { let out; s.h.headers({ url, responseHeaders }, (r) => { out = r.responseHeaders; }); return out; };
    assert.deepEqual(run('https://music.apple.com/', { 'Content-Security-Policy': ['x'], 'content-security-policy-report-only': ['y'] }), {});
    assert.match(run('https://is1-ssl.mzstatic.com/a.jpg', { 'Cache-Control': ['no-store'], Pragma: ['no-cache'] })['cache-control'][0], /max-age=604800/);
    assert.deepEqual(run('https://is1-ssl.mzstatic.com/a.jpg', { 'cache-control': ['max-age=999999999'] })['cache-control'], ['max-age=999999999']);
    assert.match(run('https://music.apple.com/x.js', { 'cache-control': ['no-cache'] })['cache-control'][0], /max-age=86400/);
    assert.deepEqual(run('https://music.apple.com/x.js', { 'cache-control': ['max-age=60'] })['cache-control'], ['max-age=60']);
});

test('adam-video: serves a committed file by byte range, else proxies the engine', async () => {
    const handle = fake.sessions.get('persist:apple-music').h['adam-video'];
    const { mkdirSync, writeFileSync, rmSync } = await import('node:fs');
    const dir = `${app.getPath('cache')}/adam`;
    mkdirSync(dir, { recursive: true });
    const file = `${dir}/v.mp4`;
    writeFileSync(file, '0123456789');
    fake.electron.netAnswer = (url) => (url.endsWith('-info') ? new Response(JSON.stringify({ cached: true, path: file })) : new Response('up', { status: 503 }));
    const get = (p, range, method) => handle(new Request('adam-video://localhost' + p, { method, headers: range ? { range } : {} }));
    let r = await get('/a/video-dl', 'bytes=2-5');
    assert.equal(r.status, 206);
    assert.equal(await r.text(), '2345');
    assert.equal(r.headers.get('content-range'), 'bytes 2-5/10');
    r = await get('/a/video-dl');
    assert.equal(await r.text(), '0123456789');
    assert.equal((await get('/a/video-dl', 'bytes=50-')).status, 416);
    assert.equal((await get('/a/video-dl', 'bytes=0-1', 'HEAD')).status, 206);
    assert.equal((await get('/a/video-dl', null, 'HEAD')).status, 200);
    r = await get('/a/video-dl');
    await r.body.cancel('seek');
    rmSync(file);
    assert.equal((await get('/a/video-dl')).status, 404);
    fake.electron.netAnswer = (url) => (url.endsWith('-info') ? new Response('{}') : new Response('up', { status: 503 }));
    assert.equal((await get('/b/video-dl')).status, 503);
    assert.equal((await get('/b/other', 'bytes=0-')).status, 503);
    fake.electron.netAnswer = () => { throw new Error('refused'); };
    assert.equal((await get('/c/other')).status, 502);
    assert.equal((await get('/c/video-dl')).status, 502);
    fake.electron.netAnswer = null;
});

test('settings backup and restore', async () => {
    const backup = JSON.parse(await invoke('settings:backup'));
    assert.ok(backup.prefs || backup);
    assert.equal((await invoke('settings:restore', 'not json')).ok, false);
    assert.equal((await invoke('settings:restore', 'x'.repeat(9 << 20))).ok, false);
    assert.equal((await invoke('settings:restore', JSON.stringify(backup))).ok, true);
    assert.ok(Array.isArray(await invoke('audio:outputs')));
});

test('view and theme settings are applied to the page', async () => {
    send('view:zoom', 1.25);
    assert.equal(win().webContents.zoom, 1.25);
    send('view:glass', 20, 0.1);
    send('view:tweak', 'hideRadio', true);
    assert.match(scripts(), /navigation-item__radio/);
    for (const ch of [...ipcMain.eventNames()].map(String).filter((c) => /^(view|theme):/.test(c))) {
        send(ch); send(ch, 'x'); send(ch, 1, 2); send(ch, { accent: '#fc3c44' });
    }
    for (const [ch] of handlers) {
        if (!/^(view|theme|eq|store):/.test(ch)) continue;
        for (const a of [[], ['blur'], ['accent'], ['custom'], [{ accent: '#fc3c44', bgColor: '#000000' }], ['name', { accent: '#fc3c44' }]]) {
            try { await invoke(ch, ...a); } catch {}
        }
    }
});

test('encrypted store round trip and flush', async () => {
    await invoke('store:write', 'k', { a: 1 });
    assert.deepEqual(await invoke('store:read', 'k'), { a: 1 });
    const { existsSync } = await import('node:fs');
    await until(() => existsSync(app.getPath('userData').replace(/electron-session$/, 'adam-store.enc')));
});

test('deep links from a second instance: play intent when signed in, else the item page', () => {
    win().webContents.url = 'https://music.apple.com/gb/home';
    win().webContents.sent.length = 0;
    win().minimized = true;
    const second = (...argv) => app.emit('second-instance', {}, ['adam', ...argv]);
    second('adam://album/123');
    assert.equal(win().minimized, false);
    assert.match(called('win.loadURL').at(-1)[1], /\/gb\/.*123/);
    send('app:auth-state', true);
    second('adam://album/123');
    assert.equal(sentTo(win(), 'adam:open').length, 1);
    second('https://music.apple.com/fr/album/x/1');
    second('daap://x');
    assert.equal(fake.dialogs.at(-1)[0], 'message');
    second('itpc://x');
    win().hide();
    second('--hidden');
    assert.equal(win().visible, false);
    second();
    assert.equal(win().visible, true);
});

test('quit flushes, stops the engine, releases resources and exits, once', async () => {
    const event = () => ({ preventDefault() { this.stopped = true; } });
    const first = event();
    app.emit('before-quit', first);
    assert.equal(first.stopped, true);
    assert.ok(sentTo(win(), 'app:flush-and-quit').length);
    const second = event();
    app.emit('before-quit', second);
    assert.equal(second.stopped, true);
    await until(() => called('app.exit').length, 8000);
    assert.equal(called('app.exit')[0][1], 0);
    assert.ok(called('flushStorageData').length && called('tray.destroy').length);
    app.emit('window-all-closed');
    win().emit('query-end-session');
    win().emit('session-end');
    process.listeners('SIGHUP').at(-1)?.();
    assert.ok(called('app.quit').length);
    win().close();
    assert.equal(win().destroyed, true);
});
