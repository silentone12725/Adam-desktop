// Backup IPC and audio output watch.
import { listOutputs, watchOutput } from './audio-outputs.mjs';
import { buildBackup, parseBackup } from './settings-backup.mjs';
import { app, dialog, ipcMain } from './main-env.mjs';
import { loadPrefs, savePrefs } from './main-store.mjs';
import { engineRequest } from './main-view.mjs';

// Device presets: the engine learns the system's default output at start and on every change, and again when it restarted and
// forgot it (it only re-derives when the key really changed, so the repeat is cheap).
export let _stopOutputWatch = null, _lastOutput = null;

async function reportOutput(o) {
    if (!o) return false;
    const r = await engineRequest('PUT', '/api/v1/eq/output', { key: o.key, name: o.name });
    return !!r && r.status === 200;
}

// Settings backup: preferences + the manual EQ + the output presets. Machine-specific keys (link registration, launch at login,
// the telemetry choice, a CSS file path) are neither saved nor restored.
const BACKUP_SKIP = new Set(['customCssPath', 'linkSchemes', 'linkSchemesApplied', 'signedIn', 'launchAtLogin', 'startMinimized', 'telemetry',
    'ffmpeg-path', // names a program to run: a backup file from someone else must not choose it
]);

function registerBackupIpc() {
    ipcMain.handle('settings:backup', async () => {
        const r = await engineRequest('GET', '/api/v1/eq/backup');
        return JSON.stringify(buildBackup({ prefs: loadPrefs(), eq: r?.status === 200 ? r.json : null, skip: BACKUP_SKIP }), null, 2);
    });
    ipcMain.handle('settings:restore', async (_e, text) => {
        if (typeof text !== 'string' || text.length > 8 << 20) return { ok: false, error: 'The file is too large.' };
        let b;
        try { b = parseBackup(text, BACKUP_SKIP); } catch (e) { return { ok: false, error: e.message }; }
        // The page can ask for this, so the person confirms it in a window the page cannot press.
        const answer = await dialog.showMessageBox({
            type: 'question', buttons: ['Cancel', 'Restore and restart'], defaultId: 0, cancelId: 0,
            message: 'Restore settings from this backup?',
            detail: 'Your current settings and equalizer presets are replaced, and Adam restarts.',
        });
        if (answer.response !== 1) return { ok: false, error: 'Restore cancelled.' };
        if (b.eq) {
            const r = await engineRequest('PUT', '/api/v1/eq/backup', b.eq);
            if (!r || r.status !== 200) return { ok: false, error: 'The engine refused the equalizer settings in this backup.' };
        }
        const p = loadPrefs();
        savePrefs({ ...p, ...b.prefs });
        setTimeout(() => { app.relaunch(); app.quit(); }, 600);
        return { ok: true, restart: true };
    });
}

export function startOutputWatch() {
    ipcMain.handle('audio:outputs', () => listOutputs());
    registerBackupIpc();
    _stopOutputWatch = watchOutput(o => { _lastOutput = o; reportOutput(o); });
    setInterval(() => { if (_lastOutput) reportOutput(_lastOutput); }, 20000).unref();
}

// Load-time statements, run by engine-playback.js in their original order.
export function initMedia() {
}
