// Grab-bag IPC: a handful of single-channel handlers too small to earn their own file —
// power profile, prefs, startup/login-item, link schemes, SMTC transport and the acrylic
// window setting.
import { ipcMain, dialog } from 'electron/main';
import { readFile as readFileAsync } from 'fs/promises';

const _VALID_PREF_KEYS = new Set(['persistLimitMB', 'persistTTLDays', 'prewarmLimitMB']);
const _MEDIA_CMDS = new Set(['play', 'pause', 'playpause', 'next', 'previous']);

export function registerMiscIpc(deps) {
    const {
        loadPrefs, savePrefs, getWin,
        startup, linkSchemes, trayInfo,
        getAcrylicBackend, acrylicSettings, applyAcrylic, normalizeAcrylic,
        exportPickedFile, existsSync, readFileSync, writeFileAtomicSync,
    } = deps;

    ipcMain.handle('prefs:get', () => loadPrefs());

    // Returns the user-configured system power profile (performance/balanced/cool/quiet/…)
    // from the ACPI platform_profile sysfs node, or null if unavailable.
    ipcMain.handle('system:powerProfile', async () => {
        try {
            const raw = await readFileAsync('/sys/firmware/acpi/platform_profile', 'utf8');
            return raw.trim() || null;
        } catch { return null; }
    });

    ipcMain.handle('dialog:choose-download-dir', async () => {
        const { canceled, filePaths } = await dialog.showOpenDialog(getWin(), {
            title: 'Choose Download Folder',
            properties: ['openDirectory', 'createDirectory'],
        });
        if (!canceled && filePaths[0]) {
            // The engine confines exports to the home folder; a folder picked here is the
            // user's own choice, so record it where only this process can write.
            try {
                const cur = existsSync(exportPickedFile) ? readFileSync(exportPickedFile, 'utf8').split('\n').filter(Boolean) : [];
                if (!cur.includes(filePaths[0])) writeFileAtomicSync(exportPickedFile, [...cur, filePaths[0]].slice(-8).join('\n') + '\n');
            } catch (e) { console.warn('[Adam] could not record download folder:', e.message); }
        }
        return { canceled, filePaths };
    });

    ipcMain.on('pref:set', (_, k, v) => {
        if (!_VALID_PREF_KEYS.has(k)) return; // allowlist: ignore unknown keys
        if (!(Number.isFinite(v) && v >= 0 && v <= 1e7)) return;
        const p = loadPrefs(); p[k] = v; savePrefs(p);
    });

    ipcMain.handle('acrylic:set', (_e, patch) => {
        const acrylicBackend = getAcrylicBackend();
        if (!acrylicBackend) return null;
        const p = loadPrefs();
        p.winAcrylic = normalizeAcrylic({ ...acrylicSettings(), ...(patch && typeof patch === 'object' ? patch : {}) }, acrylicBackend.materials);
        savePrefs(p);
        applyAcrylic();
        return p.winAcrylic;
    });

    // Settings → Links: which URL schemes Adam claims. The scheme list and the choices live in
    // link-schemes.mjs; the page can only toggle schemes that module offers.
    ipcMain.handle('startup:get', () => ({ ...startup.get(), tray: trayInfo() }));
    ipcMain.handle('startup:set', (_e, key, value) => {
        if ((key !== 'launchAtLogin' && key !== 'startMinimized') || typeof value !== 'boolean') throw new Error('invalid startup setting');
        return { ...startup.set(key, value), tray: trayInfo() };
    });
    ipcMain.handle('links:get', () => linkSchemes.list());
    ipcMain.handle('links:set', (_e, scheme, enabled) => {
        if (typeof scheme !== 'string' || typeof enabled !== 'boolean') throw new Error('bad arguments');
        return linkSchemes.set(scheme, enabled);
    });

    // Transport commands from the page's navigator.mediaSession handlers (Windows SMTC).
    // Only a fixed set of commands is forwarded; the renderer already handles them for MPRIS.
    ipcMain.on('media:cmd', (_e, c) => {
        const ok = typeof c === 'string' ? _MEDIA_CMDS.has(c)
            : !!c && c.type === 'setPosition' && Number.isFinite(c.ms) && c.ms >= 0;
        if (ok) getWin()?.webContents.send('mpris:cmd', c);
    });
}
