// DRM credentials IPC: save/clear the signed-in account, report the saved email. The sign-out flow
// itself lives in drm-signout.mjs; this just wires its callbacks to the encrypted store and engine.
import { ipcMain } from 'electron/main';
import { validBackstop, writeBackstop, clearCredentialsFlow } from './drm-signout.mjs';

export function registerDrmIpc(deps) {
    const { storeLoad, storeDirtyFlush, storeFlushNow, keepPassword, forgetPassword, drmFilesDirPath, reloadEngine } = deps;

    // Called once Apple has accepted a sign-in. The email is kept to pre-fill the form and to show
    // which account is signed in; the password only when the user ticked "Remember password".
    ipcMain.handle('drm:save-credentials', async (_, c) => {
        if (typeof c?.email !== 'string' || c.email.length > 256) return { ok: false };
        const remember = c.remember === true && typeof c.password === 'string' && c.password.length > 0 && c.password.length <= 256;
        const store = await storeLoad();
        store.drm_email    = c.email.trim();
        store.drm_verified = true; // only called once Apple has accepted the sign-in
        if (!remember || !keepPassword(store, c.password)) forgetPassword(store);
        storeDirtyFlush();
        return { ok: true };
    });

    // The account signed in on this computer, for the sign-in form and the Settings row ('' if none).
    ipcMain.handle('drm:saved-email', async () => {
        const store = await storeLoad();
        return store.drm_verified && typeof store.drm_email === 'string' ? store.drm_email : '';
    });

    // Sign-out ({ reload: true }, the default) or an abandoned sign-in ({ reload: false }).
    // backstop ('account' | 'device') is passed only when the engine route failed; it is
    // recorded first, and if that fails nothing else happens (drm-signout.mjs).
    ipcMain.handle('drm:clear-credentials', async (_, opts) => {
        const backstop = opts?.backstop ?? null;
        if (backstop !== null && !validBackstop(backstop)) console.warn('[Adam] Ignoring invalid sign-out scope:', backstop);
        const res = await clearCredentialsFlow({
            reload: opts?.reload !== false,
            backstop,
            record: (scope) => {
                const r = writeBackstop(drmFilesDirPath(), scope);
                if (!r.committed || !r.durable) console.warn('[Adam] Sign-out backstop:', r);
                return r;
            },
            deleteCredentials: async () => {
                const store = await storeLoad();
                delete store.drm_email;
                forgetPassword(store);
                delete store.drm_verified;
                return storeFlushNow();
            },
            // A fresh engine process: Apple's libraries keep the signed-out account in
            // memory otherwise, and a recorded backstop is completed on start.
            reloadEngine,
        });
        if (!res.ok) console.warn('[Adam] Sign-out did not complete:', res.error);
        return res;
    });
}
