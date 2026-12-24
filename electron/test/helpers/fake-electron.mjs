// A recording stand-in for Electron, child processes and signals, so that main.mjs can be imported and driven.
// Nothing is spawned and no process is signalled.
import { EventEmitter } from 'node:events';
import childProcess from 'node:child_process';
import fs from 'node:fs';
import { mock } from 'node:test';
import { registerHooks, syncBuiltinESMExports } from 'node:module';
import { PassThrough } from 'node:stream';
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

export const calls = [];
const rec = (...a) => { calls.push(a); };
export const called = (name) => calls.filter((c) => c[0] === name);
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export async function until(cond, ms = 4000) {
    const end = Date.now() + ms;
    for (;;) { const v = cond(); if (v) return v; if (Date.now() > end) throw new Error('timed out: ' + cond); await sleep(5); }
}

// Any method not defined is accepted and recorded.
const loose = (obj, label) => new Proxy(obj, {
    get(t, k, r) {
        if (k in t || typeof k !== 'string' || k === 'then') return Reflect.get(t, k, r);
        return (...a) => { rec(`${label}.${k}`, ...a); };
    },
});

export function setup({ env = {}, argv = [], packaged = false, lock = true, win32 = false } = {}) {
    const root = mkdtempSync(path.join(tmpdir(), 'adam-main-'));
    Object.assign(process.env, { HOME: root, XDG_CONFIG_HOME: path.join(root, '.config'), XDG_CACHE_HOME: path.join(root, 'cache'),
        XDG_DATA_HOME: path.join(root, 'data'), XDG_RUNTIME_DIR: path.join(root, 'run'), APPDATA: path.join(root, 'appdata'), ...env });
    process.argv.push(...argv);
    // The repository's own drm/files holds a personal Apple session: nothing here may read or copy it. An engine that
    // does not exist stops the start-up before it looks there, and the per-user session directory already exists, so
    // a packaged run never migrates the repository's one.
    process.env.ADAM_ENGINE_BIN = env.ADAM_ENGINE_BIN ?? path.join(root, 'no-engine');
    mkdirSync(path.join(root, '.config', 'adam', 'drm', 'files'), { recursive: true });
    if (env.APPDATA === undefined) mkdirSync(path.join(process.env.APPDATA, 'adam', 'drm', 'files'), { recursive: true });
    if (env.ADAM_ENGINE_BIN && !packaged) throw new Error('an engine stand-in needs packaged: true (a development run reads drm/files)');
    process.resourcesPath = path.join(root, 'resources');
    if (win32) Object.defineProperty(process, 'platform', { value: 'win32' });

    process.on('exit', () => rmSync(root, { recursive: true, force: true }));
    // Timers are tracked so that the test process can end.
    const timers = new Set();
    for (const [make, clear] of [['setTimeout', 'clearTimeout'], ['setInterval', 'clearInterval']]) {
        const real = globalThis[make];
        globalThis[make] = (...a) => { const t = real(...a); timers.add([clear, t]); return t; };
    }

    const children = [];
    const fakeChild = (cmd, args, opts) => {
        const c = new EventEmitter();
        Object.assign(c, { cmd, args, opts, pid: 4000000 + children.length, stdout: new PassThrough(), stderr: new PassThrough(), stdin: new PassThrough(),
            exitCode: null, signalCode: null, killed: false });
        c.exit = (code = 0, signal = null) => { c.exitCode = code; c.signalCode = signal; c.emit('exit', code, signal); c.emit('close', code, signal); };
        c.kill = (signal = 'SIGTERM') => { rec('child.kill', signal); c.killed = true; setImmediate(() => c.exit(null, signal)); return true; };
        c.stdin.on('finish', () => setImmediate(() => c.exitCode === null && !c.signalCode && c.exit(0)));
        children.push(c);
        setImmediate(() => c.emit('spawn'));
        return c;
    };
    mock.method(childProcess, 'spawn', (cmd, args, opts) => { rec('spawn', cmd, args); return fakeChild(cmd, args, opts); });
    mock.method(childProcess, 'spawnSync', (cmd, args) => { rec('spawnSync', cmd, args); return { status: 0, stdout: '', stderr: '' }; });
    mock.method(childProcess, 'execFileSync', (cmd, args) => { rec('execFileSync', cmd, args); if (env.FAIL_UNSHARE && cmd === 'unshare') throw new Error('no userns'); return Buffer.from(''); });
    mock.method(childProcess, 'execFile', (cmd, args, opts, cb) => { rec('execFile', cmd, args); const done = typeof opts === 'function' ? opts : cb; setImmediate(() => done?.(null, globalThis.__electron?.execAnswer?.(cmd, args) ?? 'false\n', '')); return fakeChild(cmd, args); });
    // Second guard: main.mjs copies a development session into a packaged profile; no test may copy anything.
    mock.method(fs, 'cpSync', (from, to) => { rec('cpSync', from, to); });
    mock.method(process, 'kill', (pid, sig) => { rec('process.kill', pid, sig); return true; });
    syncBuiltinESMExports();

    // app
    const paths = { userData: path.join(root, '.config', 'adam', 'electron-session'), cache: path.join(root, 'cache'), home: root, temp: tmpdir() };
    const app = loose(Object.assign(new EventEmitter(), {
        isPackaged: packaged, getVersion: () => '1.2.3', getPath: (n) => paths[n] ?? path.join(root, n), setPath: (n, v) => { paths[n] = v; },
        getName: () => 'Adam', getAppPath: () => root, getAppMetrics: () => [{ pid: 7, memory: { workingSetSize: 900 * 1024 } }],
        commandLine: { appendSwitch: (...a) => rec('switch', ...a), hasSwitch: () => false, getSwitchValue: () => '' },
        requestSingleInstanceLock: () => { rec('lock'); return lock; },
        whenReady: () => app.ready, isReady: () => true,
        quit: () => { rec('app.quit'); }, exit: (c) => { rec('app.exit', c); },
        setAsDefaultProtocolClient: (...a) => { rec('protocolClient', ...a); return true; },
        isDefaultProtocolClient: () => false, removeAsDefaultProtocolClient: () => true,
        getLoginItemSettings: () => ({ openAtLogin: false }), setLoginItemSettings: (...a) => rec('loginItem', ...a),
    }), 'app');
    app.ready = new Promise((r) => { app.becomeReady = r; });

    const windows = [];
    class WebContents extends EventEmitter {
        constructor() {
            super();
            this.url = 'https://music.apple.com/us/home';
            this.sent = []; this.scripts = []; this.css = [];
            this.session = loose({ clearCache: async () => {} }, 'wc.session');
        }
        send(...a) { this.sent.push(a); }
        executeJavaScript(code) { this.scripts.push(code); return Promise.resolve(this.answer?.(code)); }
        insertCSS(css) { this.css.push(css); return Promise.resolve(`css${this.css.length}`); }
        removeInsertedCSS(k) { rec('removeInsertedCSS', k); return Promise.resolve(); }
        getURL() { return this.url; }
        loadURL(u) { rec('wc.loadURL', u); this.url = u; return Promise.resolve(); }
        setWindowOpenHandler(fn) { this.openHandler = fn; }
        getOSProcessId() { return 7; }
        setZoomFactor(z) { this.zoom = z; }
        openDevTools(o) { rec('devtools', o); }
        isDestroyed() { return false; }
        capturePage() { return Promise.resolve(image()); }
        isDevToolsOpened() { return false; }
    }
    const image = () => loose({ toDataURL: () => 'data:image/png;base64,AA==', toJPEG: () => Buffer.from('j'), toPNG: () => Buffer.from('p'),
        resize: () => image(), getSize: () => ({ width: 100, height: 100 }), isEmpty: () => false, crop: () => image() }, 'image');
    class BrowserWindow extends EventEmitter {
        constructor(options = {}) {
            super();
            this.options = options; this.webContents = new WebContents(); this.failLoad = null; this.visible = false; this.destroyed = false; this.minimized = false;
            windows.push(this);
            return loose(this, 'win');
        }
        loadURL(u) { rec('win.loadURL', u); return this.failLoad ? Promise.reject(new Error(this.failLoad)) : Promise.resolve(); }
        loadFile(f, o) { rec('win.loadFile', f, o); return Promise.resolve(); }
        show() { this.visible = true; this.emit('show'); }
        showInactive() { this.visible = true; }
        hide() { this.visible = false; this.emit('hide'); }
        focus() {} restore() { this.minimized = false; } minimize() { this.minimized = true; }
        isVisible() { return this.visible; } isMinimized() { return this.minimized; } isDestroyed() { return this.destroyed; }
        isFocused() { return false; } isMaximized() { return false; } isFullScreen() { return false; }
        getBounds() { return { x: 0, y: 0, width: 1200, height: 800 }; }
        getPosition() { return [0, 0]; } getSize() { return [1200, 800]; } getContentSize() { return [1200, 800]; }
        getNativeWindowHandle() { return Buffer.alloc(8); }
        destroy() { this.destroyed = true; this.emit('closed'); }
        close() { const e = { preventDefault() { this.defaultPrevented = true; } }; this.emit('close', e); if (!e.defaultPrevented) this.destroy(); }
        static getAllWindows() { return windows.filter((w) => !w.destroyed); }
        static fromWebContents(wc) { return windows.find((w) => w.webContents === wc) ?? null; }
    }

    const handlers = new Map();
    const ipcMain = Object.assign(new EventEmitter(), {
        handle: (ch, fn) => { handlers.set(ch, fn); },
        removeHandler: (ch) => handlers.delete(ch),
    });

    const sessions = new Map();
    const makeSession = () => {
        const s = loose({
            h: {},
            setPermissionRequestHandler: (f) => { s.h.permissionRequest = f; }, setPermissionCheckHandler: (f) => { s.h.permissionCheck = f; },
            setCertificateVerifyProc: (f) => { s.h.certificate = f; },
            protocol: { handle: (scheme, f) => { s.h[scheme] = f; } },
            webRequest: { onHeadersReceived: (f) => { s.h.headers = f; }, onBeforeRequest: () => {}, onBeforeSendHeaders: () => {} },
            getCacheSize: async () => 3 * 1048576, clearCache: async () => rec('clearCache'), clearStorageData: async () => rec('clearStorageData'),
            flushStorageData: () => rec('flushStorageData'), cookies: { flushStore: async () => rec('flushStore'), get: async () => [] },
        }, 'session');
        return s;
    };
    const session = { fromPartition: (p) => sessions.get(p) ?? sessions.set(p, makeSession()).get(p) };
    session.defaultSession = makeSession();

    const menus = [], trays = [], dialogs = [], shortcuts = new Map(), protocols = {};
    const electron = {
        app, BrowserWindow, ipcMain, session,
        shell: loose({ openExternal: async (u) => rec('openExternal', u), showItemInFolder: (p) => rec('showItemInFolder', p), writeShortcutLink: () => true, readShortcutLink: () => ({}) }, 'shell'),
        Menu: { setApplicationMenu: (m) => rec('appMenu', m), buildFromTemplate: (t) => { menus.push(t); return { template: t, popup() {} }; } },
        Tray: class { constructor(icon) { this.icon = icon; this.events = new EventEmitter(); trays.push(this); return loose(this, 'tray'); }
            on(...a) { this.events.on(...a); } setContextMenu(m) { this.menu = m; } setToolTip(t) { this.tip = t; } destroy() { rec('tray.destroy'); } },
        nativeImage: { createFromPath: () => image(), createFromDataURL: () => image(), createFromBuffer: () => image(), createEmpty: () => image(), createThumbnailFromPath: async () => image() },
        desktopCapturer: { getSources: async () => [{ id: 's', thumbnail: image(), display_id: '1' }] },
        dialog: {
            answer: { response: 0 },
            showMessageBox: async (...a) => { dialogs.push(['message', ...a]); return electron.dialog.answer; },
            showErrorBox: (...a) => dialogs.push(['error', ...a]),
            showOpenDialog: async (...a) => { dialogs.push(['open', ...a]); return electron.dialog.answer; },
            showSaveDialog: async (...a) => { dialogs.push(['save', ...a]); return electron.dialog.answer; },
        },
        globalShortcut: { register: (k, f) => { shortcuts.set(k, f); return k !== 'MediaStop'; }, unregisterAll: () => { rec('unregisterAll'); shortcuts.clear(); } },
        screen: { getPrimaryDisplay: () => ({ id: 1, size: { width: 1920, height: 1080 }, workArea: { x: 0, y: 0, width: 1920, height: 1080 }, workAreaSize: { width: 1920, height: 1080 }, bounds: { x: 0, y: 0, width: 1920, height: 1080 }, scaleFactor: 1 }),
            getDisplayMatching: () => electron.screen.getPrimaryDisplay(), getAllDisplays: () => [electron.screen.getPrimaryDisplay()], on() {} },
        nativeTheme: Object.assign(new EventEmitter(), { themeSource: 'system', shouldUseDarkColors: true }),
        safeStorage: { isEncryptionAvailable: () => true, encryptString: (s) => Buffer.from('enc:' + s), decryptString: (b) => { const s = b.toString(); if (!s.startsWith('enc:')) throw new Error('not sealed'); return s.slice(4); }, getSelectedStorageBackend: () => 'gnome_libsecret' },
        protocol: { registerSchemesAsPrivileged: (l) => rec('schemes', l), handle: (s, f) => { protocols[s] = f; } },
        net: { fetch: async (url, init) => { rec('net.fetch', url, init); return electron.netAnswer?.(url, init) ?? new Response('{}', { status: 200 }); } },
        systemPreferences: { getAccentColor: () => 'fc3c44ff', on() {} },
        clipboard: { writeText: (t) => rec('clipboard', t), readText: () => '' },
        Notification: class { static isSupported() { return false; } show() {} },
        powerMonitor: new EventEmitter(),
    };
    globalThis.__electron = electron;

    // mpris-service is loaded with require() on Linux.
    const players = [];
    globalThis.__mpris = (options) => {
        const p = Object.assign(new EventEmitter(), { options, metadata: {}, playbackStatus: 'Stopped', objectPath: (s) => '/org/adam/' + s,
            seeked: (v) => rec('mpris.seeked', v), _bus: Object.assign(new EventEmitter(), { disconnect: () => rec('mpris.disconnect') }) });
        players.push(p);
        return p;
    };

    registerHooks({
        resolve(spec, context, next) {
            if (spec === 'electron' || spec === 'electron/main') return { url: 'fake:electron', format: 'commonjs', shortCircuit: true };
            if (spec === 'mpris-service') return { url: 'fake:mpris', format: 'commonjs', shortCircuit: true };
            return next(spec, context);
        },
        load(url, context, next) {
            if (url === 'fake:electron') return { format: 'module', shortCircuit: true, source: Object.keys(electron).map((k) => `export const ${k} = globalThis.__electron.${k};`).join('\n') + '\nexport default globalThis.__electron;' };
            if (url === 'fake:mpris') return { format: 'commonjs', shortCircuit: true, source: 'module.exports = globalThis.__mpris;' };
            return next(url, context);
        },
    });

    const cleanup = () => {
        for (const [clear, t] of timers) globalThis[clear](t);
        process.removeAllListeners('uncaughtException');
        process.removeAllListeners('unhandledRejection');
        rmSync(root, { recursive: true, force: true });
    };
    return { root, electron, app, windows, handlers, ipcMain, sessions, menus, trays, dialogs, shortcuts, protocols, players, children, cleanup };
}
