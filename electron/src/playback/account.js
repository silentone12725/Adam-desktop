// Apple Account sheet and the renderer's MPRIS status memory.
import { createAccountSheet } from '../engine/account-sheet.js';
import { fetchDeviceLabel } from '../engine/identity-settings.js';
import { ENGINE } from './boot.js';
import { shared } from './shared.js';

// Apple Account sheet (FairPlay sign-in + verification code), shared by the SSE
// handler and Settings. The engine runs Apple's sign-in and asks for the code
// through a "two_factor" challenge, which this sheet answers.
let _accountSheetInstance = null;

let _pendingCredentials = null; // kept until Apple accepts the sign-in, then saved

export function _accountSheet() {
    return _accountSheetInstance ??= createAccountSheet({
        deviceLabel: () => fetchDeviceLabel({ engine: ENGINE }),
        onChangeDevice: () => {
            // The sheet sits over Settings: close it and bring the device model dropdown into view.
            _accountSheetInstance?.close();
            const select = document.getElementById('adam-identity-select');
            select?.scrollIntoView?.({ block: 'center' });
            select?.focus?.();
        },
        savedEmail: () => window.adamBridge?.drmSavedEmail?.() ?? '',
        openUrl: (url) => window.adamBridge?.openExternal?.(url),
        signIn: async (email, password, remember) => {
            // Held before the request goes out: when the engine reuses a session the "signed in" state can
            // reach onDone before this request's response does, and onDone saves what is held here.
            _pendingCredentials = { email, password, remember: remember === true };
            try {
                const r = await fetch(`${ENGINE}/api/v1/drm/authenticate`, {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ email, password }),
                });
                if (!r.ok) {
                    _pendingCredentials = null;
                    return { ok: false, error: (await r.text().catch(() => '')).trim() || `HTTP ${r.status}` };
                }
            } catch (e) {
                _pendingCredentials = null; // a rejected or unreachable sign-in must not leave the password in memory
                throw e;
            }
            return { ok: true };
        },
        fetchSnapshot: async () => {
            const r = await fetch(`${ENGINE}/api/v1/drm/status`);
            return r.ok ? r.json() : null;
        },
        submitCode: async (code) => {
            const r = await fetch(`${ENGINE}/api/v1/drm/challenge`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ reply: code }),
            });
            return r.ok;
        },
        onDone: () => {
            // Saved via safeStorage only once Apple accepted them, so the engine can sign in
            // again on its own after a restart; an abandoned sign-in leaves nothing behind.
            if (_pendingCredentials) window.adamBridge?.drmSaveCredentials(_pendingCredentials).catch(() => {});
            _pendingCredentials = null;
            shared._onAccountSignedIn?.();
        },
        onCancel: () => {
            // Stop the sign-in the engine is running (it would otherwise wait for the code).
            // Only the attempt ends: an account that was already signed in stays signed in, and what was saved
            // for it stays saved (nothing is saved for an attempt until Apple has accepted it).
            _pendingCredentials = null;
            fetch(`${ENGINE}/api/v1/drm/authenticate/cancel`, { method: 'POST' }).catch(() => {});
            shared._onAccountSignedIn?.();
        },
    });
}
