// View IPC: zoom, glass/background blur and the Settings panel's generic pref writer (view:tweak).
import { ipcMain } from 'electron/main';
import { cleanZoom, cleanBgBlur } from './src/engine/view-limits.js';
import { sidebarOpacityControl } from './src/engine/sidebar-glass.js';

// view:tweak is the settings panel's generic pref writer, reachable from the Apple Music page.
// Keys the main process owns (read from disk, drive theme or window state) are set only through
// their dedicated handlers, never here.
const _MAIN_OWNED_PREFS = new Set([
    'customCssPath', 'themePalette', 'themePresets', 'themeMode', 'themeAppearance',
    'themeNavBgAlpha', 'winAcrylic', 'zoomFactor', 'glassBlur', 'glassOpacity', 'bgBlur', 'linkSchemes', 'linkSchemesApplied', 'signedIn', 'themeVersion', 'launchAtLogin', 'startMinimized', 'telemetry',
]);
const MAX_PREF_KEYS = 200;
const _tweakKeyRe = /^[a-zA-Z][a-zA-Z0-9_-]{0,63}$/;
function _validTweak(k, v) {
    if (typeof k !== 'string' || !_tweakKeyRe.test(k) || _MAIN_OWNED_PREFS.has(k)) return false;
    // A network share here would run a program from another machine.
    if (k === 'ffmpeg-path' && typeof v === 'string' && /^\s*[\\/]{2}/.test(v)) return false;
    return v === null || typeof v === 'boolean' || (typeof v === 'number' && Number.isFinite(v)) ||
        (typeof v === 'string' && v.length <= 1024);
}

export function registerViewIpc(deps) {
    const {
        getWin, loadPrefs, savePrefs, setZoom, applyGlassEffect, refreshWallpaperBlur,
        applyTweak, resolveThemeModeLocal, applyThemeVars, applyNavAlpha,
    } = deps;

    ipcMain.on('view:zoom',       (_, f) => { const z = cleanZoom(f); if (z !== null) setZoom(z); });
    ipcMain.on('view:glass-blur', (_, b) => { applyGlassEffect(b, loadPrefs().glassOpacity); });
    ipcMain.on('view:bg-blur',   (_, raw) => {
        const b = cleanBgBlur(raw);
        if (b === null) return;
        const p = loadPrefs(); p.bgBlur = b; savePrefs(p);
        getWin()?.webContents.executeJavaScript(
            `document.documentElement.style.setProperty('--adam-bg-blur','${b}px')`
        ).catch(() => {});
        refreshWallpaperBlur();
    });
    ipcMain.on('view:tweak',      (_, k, v) => {
        if (!_validTweak(k, v)) return;
        // The panel has a few dozen settings: a page inventing keys must not grow the prefs file without end.
        const p = loadPrefs();
        if (!Object.hasOwn(p, k) && Object.keys(p).length >= MAX_PREF_KEYS) return;
        applyTweak(k, v);
    });
    // "Sidebar opacity" edits what the CURRENT theme's sidebar uses (see sidebar-glass.js): the accent colour's
    // opacity, or the blur veil. The theme comes from the same rule as everything else (resolveThemeModeLocal); this
    // handler used to treat a saved Blur as Accent off Hyprland, which re-applied the palette and so switched the
    // theme, and wrote one pref while driving the other's CSS variable, so the change was never saved.
    ipcMain.on('view:nav-opacity', (_, v) => {
        const p = loadPrefs();
        const control = sidebarOpacityControl(resolveThemeModeLocal(p));
        if (control.pref === 'themeNavBgAlpha') {
            p.themeNavBgAlpha = control.clean(v);
            savePrefs(p);
            if (p.themePalette) applyThemeVars(p.themePalette);
        } else {
            applyGlassEffect(p.glassBlur, v);
        }
        applyNavAlpha();
    });
}
