// Encrypted per-key store IPC (history, play-counts, etc.). Keys are restricted to a safe
// character set to prevent injection or path traversal by XSS code running in the Apple Music webview.
import { ipcMain } from 'electron/main';

const _storeKeyRe = /^[a-zA-Z][a-zA-Z0-9_:.-]{0,127}$/;
const _STORE_VALUE_MAX = 256 * 1024;   // bytes of JSON per stored value
const _STORE_KEYS_MAX = 2000;
function _storeValueOk(value) {
    let json;
    try { json = JSON.stringify(value); } catch { return false; }   // not serialisable
    // Buffer.byteLength, not .length: the cap is documented in bytes, and .length counts UTF-16
    // code units, which undercounts multi-byte UTF-8 text (e.g. emoji, non-Latin scripts) by up
    // to ~3x — letting a value well past the intended cap through.
    return json !== undefined && Buffer.byteLength(json, 'utf8') <= _STORE_VALUE_MAX;
}

export function registerStoreIpc(deps) {
    const { storeLoad, storeDirtyFlush } = deps;

    ipcMain.handle('store:read',  async (_, key) => {
        if (typeof key !== 'string' || !_storeKeyRe.test(key)) return null;
        const store = await storeLoad();
        return store[key] ?? null;
    });
    ipcMain.handle('store:write', async (_, key, value) => {
        if (typeof key !== 'string' || !_storeKeyRe.test(key)) return;
        if (!_storeValueOk(value)) return;
        const store = await storeLoad();
        if (!(key in store) && Object.keys(store).length >= _STORE_KEYS_MAX) return;
        store[key] = value;
        storeDirtyFlush();
    });
    ipcMain.handle('store:delete', async (_, key) => {
        if (typeof key !== 'string' || !_storeKeyRe.test(key)) return;
        const store = await storeLoad();
        delete store[key];
        storeDirtyFlush();
    });
}
