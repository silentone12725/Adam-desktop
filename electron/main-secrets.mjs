// Discord, saved passwords and the scrobbling / DRM IPC.
import { default as path } from 'path';
import { ensurePrivateDir } from './private-fs.mjs';
import { sealLocal, openLocal } from './local-secret.mjs';
import { registerDrmIpc } from './ipc-drm.mjs';
import { registerDiscordIpc } from './ipc-discord.mjs';
import { registerAppOpenExternalIpc } from './ipc-app.mjs';
import { registerLastfmIpc } from './ipc-lastfm.mjs';
import { registerListenBrainzIpc } from './ipc-listenbrainz.mjs';
import { safeStorage, CONFIG_DIR } from './main-env.mjs';
import { _storeLoad, _storeFlushNow, _storeDirtyFlush } from './main-store.mjs';
import { _hasSandbox } from './main-flags.mjs';
import { drmFilesDirPath, engineLifecycle } from './main-engine.mjs';
import { configureAuthPopups, _httpsHost } from './main-window.mjs';
import { shared } from './main-shared.mjs';

let LOCAL_KEY_FILE;

export function _keyringBacked() {
    try {
        if (!safeStorage.isEncryptionAvailable()) return false;
        if (process.platform === 'linux') {
            const backend = safeStorage.getSelectedStorageBackend?.();
            if (backend === 'basic_text' || backend === 'unknown') return false;
        }
        return true;
    } catch { return false; }
}

export function _forgetPassword(store) { delete store.drm_password; delete store.drm_password_enc; }

export function _keepPassword(store, password) {
    _forgetPassword(store);
    if (_keyringBacked()) { store.drm_password = password; return true; }
    try {
        ensurePrivateDir(CONFIG_DIR);
        store.drm_password_enc = sealLocal(password, { keyFile: LOCAL_KEY_FILE });
        return true;
    } catch (e) {
        console.warn('[Adam] Could not seal the password, not keeping it:', e.message);
        return false;
    }
}

export function _savedPassword(store) {
    if (typeof store.drm_password === 'string' && store.drm_password) return store.drm_password;
    if (store.drm_password_enc) {
        try { return openLocal(store.drm_password_enc, { keyFile: LOCAL_KEY_FILE }) || ''; } catch { return ''; }
    }
    return '';
}

// Load-time statements, run by engine-playback.js in their original order.
export function initSecrets() {
    // ── Discord Rich Presence ─────────────────────────────────────────────────────
    // Native Discord IPC and state live in ipc-discord.mjs; this process also clears the
    // presence from releaseResources()/before-quit via discordShutdown()/discordClearActivity().
    registerDiscordIpc({ httpsHost: _httpsHost });

    // The saved Apple password. With a real keyring behind safeStorage the whole store is encrypted by the OS
    // and the password sits in it. Without one (Electron then writes the store as plaintext, or on Linux under
    // a key that ships in the app) the password is sealed on its own (local-secret.mjs) so it is never readable
    // in the file. A password that cannot be sealed is not kept.
    LOCAL_KEY_FILE = path.join(CONFIG_DIR, '.local-secret');

    // ── Last.fm / ListenBrainz scrobbling, DRM credentials ───────────────────────
    registerLastfmIpc({
        storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush, getWin: () => shared.win,
        getHasSandbox: () => _hasSandbox, httpsHost: _httpsHost, configureAuthPopups,
    });

    registerDrmIpc({
        storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush, storeFlushNow: _storeFlushNow,
        keepPassword: _keepPassword, forgetPassword: _forgetPassword, drmFilesDirPath,
        reloadEngine: () => engineLifecycle.reload(),
    });

    registerListenBrainzIpc({ storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush });

    registerAppOpenExternalIpc();
}
