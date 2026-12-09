// Encrypted per-key store IPC (history, play-counts, etc.). Keys are restricted to a safe
// character set to prevent injection or path traversal by XSS code running in the Apple Music webview.
import { ipcMain } from 'electron/main';
import { createSizeTracker } from './store-limits.mjs';

const _storeKeyRe = /^[a-zA-Z][a-zA-Z0-9_:.-]{0,127}$/;
// Keys the main process keeps in the same store for itself (Apple sign-in, Last.fm and ListenBrainz credentials): the
// page never uses them, so it can neither read nor overwrite them.
const _mainOwnedRe = /^(drm_|lastfm_|lb_)/i;
const _okKey = key => typeof key === 'string' && _storeKeyRe.test(key) && !_mainOwnedRe.test(key);
const _sizes = createSizeTracker();

export function registerStoreIpc(deps) {
    const { storeLoad, storeDirtyFlush } = deps;

    ipcMain.handle('store:read',  async (_, key) => {
        if (!_okKey(key)) return null;
        const store = await storeLoad();
        return Object.hasOwn(store, key) ? (store[key] ?? null) : null;
    });
    ipcMain.handle('store:write', async (_, key, value) => {
        if (!_okKey(key)) return;
        const store = await storeLoad();
        if (_sizes.check(store, key, value) !== 'ok') return;
        _sizes.set(store, key, value);
        storeDirtyFlush();
    });
    ipcMain.handle('store:delete', async (_, key) => {
        if (!_okKey(key)) return;
        const store = await storeLoad();
        _sizes.remove(store, key);
        storeDirtyFlush();
    });
}
