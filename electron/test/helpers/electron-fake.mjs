// A recording stand-in for `electron/main`, loaded in its place by electron-stub.mjs. ipcMain keeps every
// registered handler so a test can call a channel directly; the other exports are plain, replaceable fakes.
const handlers = new Map();

export const ipcMain = {
    handle(channel, fn) { handlers.set(channel, { kind: 'handle', fn }); },
    on(channel, fn) { handlers.set(channel, { kind: 'on', fn }); },
    once(channel, fn) { handlers.set(channel, { kind: 'once', fn }); },
};

export const ipc = {
    channels: () => [...handlers.keys()].sort(),
    has: (channel) => handlers.has(channel),
    kind: (channel) => handlers.get(channel)?.kind,
    reset: () => handlers.clear(),
    // Calls a handler the way Electron does: (event, ...args). A `handle` channel returns a promise.
    call(channel, ...args) {
        const h = handlers.get(channel);
        if (!h) throw new Error(`no handler registered for ${channel}`);
        return h.fn({ sender: {}, senderFrame: { url: 'https://music.apple.com/' } }, ...args);
    },
};

export const dialog = {
    showOpenDialog: async () => ({ canceled: true, filePaths: [] }),
    showSaveDialog: async () => ({ canceled: true, filePath: undefined }),
};

export const app = {
    isPackaged: false,
    relaunches: 0, quits: 0,
    relaunch() { this.relaunches++; },
    quit() { this.quits++; },
    getLocale: () => 'en-US',
    getGPUInfo: async () => ({ gpuDevice: [{ active: true, vendorId: 0x10de }] }),
};

export const shell = { opened: [], openExternal(url) { this.opened.push(url); } };

export const screen = {
    getAllDisplays: () => [{}],
    getPrimaryDisplay: () => ({ size: { width: 1920, height: 1080 }, scaleFactor: 1 }),
};

export class BrowserWindow {
    static instances = [];
    constructor(options) {
        this.options = options;
        this.loaded = [];
        this.listeners = {};
        this.destroyed = false;
        this.focused = 0;
        this.webContents = {
            on() {}, insertCSS: async () => {}, executeJavaScript: async () => {},
            setWindowOpenHandler() {},
            session: { permissionHandlers: [], setPermissionRequestHandler(f) { this.permissionHandlers.push(f); }, setPermissionCheckHandler() {} },
        };
        BrowserWindow.instances.push(this);
    }
    once(ev, fn) { this.listeners[ev] = fn; }
    on(ev, fn) { this.listeners[ev] = fn; }
    loadURL(url) { this.loaded.push(url); return Promise.resolve(); }
    isDestroyed() { return this.destroyed; }
    focus() { this.focused++; }
    show() {}
}
