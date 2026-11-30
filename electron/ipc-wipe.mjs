// "Delete all Adam data": signs out of the engine, stops it, then hands the removal to a detached helper that
// runs after this process has exited (nothing may hold the folders open, and Windows will not delete files in
// use). The folders come from data-wipe-plan.mjs, never from the page; the page only confirms with a fixed word.
import { ipcMain } from 'electron/main';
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

export function registerWipeIpc({ configDir, engineRequest, stopEngine, releaseResources, exitApp, markQuitting, pid = process.pid, plan = planWipe, start = startHelper }) {
    let running = false;
    ipcMain.handle('app:delete-all-data', async (_e, token) => {
        if (token !== CONFIRM_TOKEN) return { ok: false, error: 'not confirmed' };
        if (running) return { ok: false, error: 'already running' };
        const { targets, refused } = plan({ configDir });
        if (targets.length === 0) return { ok: false, error: refused.length ? 'nothing could be safely deleted' : 'no data found' };
        running = true;
        try {
            // Best effort: end the Apple Music session on the engine's side before its files go.
            await bounded(Promise.resolve(engineRequest('POST', '/api/v1/drm/logout')).catch(() => null), 5000);
            await bounded(Promise.resolve(stopEngine()).catch(() => {}), 8000);
            markQuitting?.();
            releaseResources();
            start({ targets, pid });
        } catch (e) {
            running = false;
            console.warn('[Adam] delete-all-data failed to start:', e?.code || e?.message);
            return { ok: false, error: 'could not start the removal' };
        }
        // The page gets its answer first; the app then exits and the helper takes over.
        setTimeout(exitApp, 300);
        return { ok: true, count: targets.length };
    });
}
