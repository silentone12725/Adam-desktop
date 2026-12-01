// Encrypted per-key store IPC (history, play-counts, etc.). Keys are restricted to a safe
// character set to prevent injection or path traversal by XSS code running in the Apple Music webview.
import { ipcMain } from 'electron/main';
import { createSizeTracker } from './store-limits.mjs';

const _storeKeyRe = /^[a-zA-Z][a-zA-Z0-9_:.-]{0,127}$/;
const _sizes = createSizeTracker();

export function registerStoreIpc(deps) {
    const { storeLoad, storeDirtyFlush } = deps;

    ipcMain.handle('store:read',  async (_, key) => {
        if (typeof key !== 'string' || !_storeKeyRe.test(key)) return null;
        const store = await storeLoad();
        return Object.hasOwn(store, key) ? (store[key] ?? null) : null;
    });
    ipcMain.handle('store:write', async (_, key, value) => {
        if (typeof key !== 'string' || !_storeKeyRe.test(key)) return;
        const store = await storeLoad();
        if (_sizes.check(store, key, value) !== 'ok') return;
        _sizes.set(store, key, value);
        storeDirtyFlush();
    });
    ipcMain.handle('store:delete', async (_, key) => {
        if (typeof key !== 'string' || !_storeKeyRe.test(key)) return;
        const store = await storeLoad();
        _sizes.remove(store, key);
        storeDirtyFlush();
    });
}
