// "Delete all Adam data": signs out of the engine, stops it, then hands the removal to a detached helper that
// runs after this process has exited (nothing may hold the folders open, and Windows will not delete files in
// use). The folders come from data-wipe-plan.mjs, never from the page. The page's own confirmation is only a
// sanity check: a script on the page could send it too, so the main process asks again in a native dialog.
import { ipcMain, dialog } from 'electron/main';
import os from 'os';
import path from 'path';
import { spawn } from 'child_process';
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from 'fs';
import { planWipe } from './data-wipe-plan.mjs';

export const CONFIRM_TOKEN = 'DELETE';
const HELPER_SOURCE = new URL('./wipe-helper.cjs', import.meta.url);
const bounded = (promise, ms) => Promise.race([promise, new Promise((r) => setTimeout(r, ms))]);

/**
 * Copies the helper into a private temp folder (it cannot run from inside app.asar) with its job file, and starts
 * it detached. Returns the folder so a failure can clean up.
 */
export function startHelper({ targets, pid, execPath = process.execPath, tmpdir = os.tmpdir(), spawnFn = spawn, readSource = () => readFileSync(HELPER_SOURCE, 'utf8') }) {
    const dir = mkdtempSync(path.join(tmpdir, 'adam-wipe-'));
    try {
        const helper = path.join(dir, 'wipe-helper.cjs');
        const job = path.join(dir, 'job.json');
        writeFileSync(helper, readSource(), { mode: 0o600 });
        writeFileSync(job, JSON.stringify({ pid, targets }), { mode: 0o600 });
        const child = spawnFn(execPath, [helper, job], {
            detached: true, stdio: 'ignore', windowsHide: true,
            env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' },
        });
        child.on?.('error', () => {});
        child.unref?.();
        return dir;
    } catch (e) {
        try { rmSync(dir, { recursive: true, force: true }); } catch { /* best effort */ }
        throw e;
    }
}

/** The native confirmation. Anything but the explicit "Delete and quit" button counts as no. */
export async function confirmNative({ targets, getWin = () => null, showMessageBox = (w, o) => (w ? dialog.showMessageBox(w, o) : dialog.showMessageBox(o)) }) {
    const win = getWin();
    const { response } = await showMessageBox(win && !win.isDestroyed?.() ? win : null, {
        type: 'warning',
        buttons: ['Cancel', 'Delete and quit'],
        defaultId: 0,
        cancelId: 0,
        noLink: true,
        title: 'Delete all Adam data',
        message: 'Delete all Adam data and quit?',
        detail: 'This permanently deletes your settings, Apple Music sign-in, caches and logs from:\n\n' +
            targets.join('\n') + '\n\nMusic you exported is not touched.',
    });
    return response === 1;
}

export function registerWipeIpc({ configDir, engineRequest, stopEngine, releaseResources, exitApp, markQuitting, getWin, forgetTelemetry, pid = process.pid, plan = planWipe, start = startHelper, confirm = confirmNative }) {
    let running = false;
    ipcMain.handle('app:delete-all-data', async (_e, token) => {
        if (token !== CONFIRM_TOKEN) return { ok: false, error: 'not confirmed' };
        if (running) return { ok: false, error: 'already running' };
        running = true; // also covers the time the native dialog is open: a second click must not open a second one
        const { targets, refused } = plan({ configDir });
        if (targets.length === 0) {
            running = false;
            return { ok: false, error: refused.length ? 'nothing could be safely deleted' : 'no data found' };
        }
        let confirmed = false;
        try { confirmed = await confirm({ targets, getWin }); } catch { confirmed = false; }
        if (!confirmed) { running = false; return { ok: false, error: 'cancelled' }; }
        try {
            // The helper goes first: if it cannot start, nothing has been stopped or signed out yet. It waits for this
            // process to exit before it removes anything.
            start({ targets, pid });
        } catch (e) {
            running = false;
            console.warn('[Adam] delete-all-data failed to start:', e?.code || e?.message);
            return { ok: false, error: 'could not start the removal' };
        }
        try {
            // Best effort: the statistics server keeps no row for this device, and the Apple Music session ends on the
            // engine's side, before the files go.
            await bounded(Promise.resolve(forgetTelemetry?.()).catch(() => {}), 5000);
            await bounded(Promise.resolve(engineRequest('POST', '/api/v1/drm/logout')).catch(() => null), 5000);
            await bounded(Promise.resolve(stopEngine()).catch(() => {}), 8000);
            markQuitting?.();
            releaseResources();
        } catch (e) {
            console.warn('[Adam] delete-all-data: shutdown step failed, quitting anyway:', e?.code || e?.message);
        }
        // The page gets its answer first; the app then exits and the helper takes over.
        setTimeout(exitApp, 300);
        return { ok: true, count: targets.length };
    });
}
