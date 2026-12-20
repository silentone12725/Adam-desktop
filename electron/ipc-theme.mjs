// Theme IPC: palette, presets, custom CSS and blur/accent mode — the Settings panel's Theme tab.
// registerThemeIpc(deps) wires every theme:* channel; the palette/CSS application logic itself
// stays in main.mjs (shared with startup and the acrylic/blur code paths).
import { ipcMain, dialog } from 'electron/main';
import { resolveThemeMode } from './theme-mode.mjs';
import { BUILTIN_PRESETS, defaultPalette, sanitizePreset } from './theme-presets.mjs';
import { ACRYLIC_DEFAULTS } from './acrylic.mjs';
import { readFileSync, writeFileSync } from 'fs';

// Same defensive intent as _STORE_KEYS_MAX in ipc-store.mjs: an XSS on the Apple Music page could
// otherwise call theme:save-preset / theme:import-preset in a loop with unique names and grow the
// prefs file without bound.
const _THEME_PRESETS_MAX = 100;

export function registerThemeIpc(deps) {
    const {
        loadPrefs, savePrefs, getWin, getDesktop, getIsHyprland,
        getAcrylicBackend, acrylicSettings,
        applyThemeVars, clearThemeVars, applyThemeMode, injectCustomCss, clearCustomCss, injectCustomFallbackBg, applyNavAlpha,
        str, safeName, paletteEntryOk,
    } = deps;

    ipcMain.handle('theme:get-info', async () => {
        const p = loadPrefs();
        const acrylicBackend = getAcrylicBackend();
        return {
            desktop:        getDesktop() || 'unknown',
            blurAvailable:  true,
            compositorBlur: !!getIsHyprland(),
            themeMode:      resolveThemeMode({ signedIn: true, themeMode: p.themeMode, isHyprland: getIsHyprland() }),
            themePalette:   p.themePalette || null,
            themeAppearance: ['system', 'light', 'dark'].includes(p.themeAppearance) ? p.themeAppearance : 'system',
            defaultPalette: defaultPalette(),
            themePresets:   [
                ...Object.entries(BUILTIN_PRESETS).map(([name, fn]) => ({ name, palette: fn(), builtin: true })),
                ...(p.themePresets || []),
            ],
            customCssPath:  p.customCssPath || null,
            acrylic:        acrylicBackend ? { ...acrylicSettings(), materials: acrylicBackend.materials, defaults: ACRYLIC_DEFAULTS } : null,
        };
    });

    // Mode changes run one after another: each awaits the custom stylesheet, so two quick clicks would interleave
    // and the earlier mode's palette could be applied after the later mode had cleared it.
    let _themeModeChain = Promise.resolve();
    // Light, dark or the system's setting. The page may only choose one of these three.
    ipcMain.on('theme:set-appearance', (_, value) => {
        if (value !== 'system' && value !== 'light' && value !== 'dark') return;
        const p = loadPrefs();
        p.themeAppearance = value;
        savePrefs(p);
        applyThemeMode();
    });
    ipcMain.on('theme:set-mode', (_, mode) => {
        if (mode !== 'blur' && mode !== 'accent' && mode !== 'custom') return; // the page picks from three buttons
        _themeModeChain = _themeModeChain.then(() => _setThemeMode(mode)).catch((e) => console.warn('[Adam] theme mode change failed:', e.message));
    });
    async function _setThemeMode(mode) {
        const p = loadPrefs();
        p.themeMode = mode;
        if (mode === 'accent') {
            if (!p.themePalette) p.themePalette = defaultPalette();
            savePrefs(p);
            await clearCustomCss();
            applyThemeVars(p.themePalette);
        } else if (mode === 'blur') {
            savePrefs(p);
            await clearCustomCss();
            clearThemeVars();
        } else if (mode === 'custom') {
            savePrefs(p);
            clearThemeVars();
            injectCustomFallbackBg();
            if (p.customCssPath) await injectCustomCss(p.customCssPath);
        }
        applyNavAlpha();
    }

    ipcMain.on('theme:set-palette', (_, key, value) => {
        if (!paletteEntryOk(key, value)) return;
        const p = loadPrefs();
        if (!p.themePalette) p.themePalette = {};
        p.themePalette[key] = value;
        savePrefs(p);
        applyThemeVars(p.themePalette);
    });

    ipcMain.handle('theme:reset-palette', async () => {
        const p = loadPrefs();
        p.themePalette = defaultPalette();
        savePrefs(p);
        applyThemeVars(p.themePalette);
        return p.themePalette;
    });

    ipcMain.handle('theme:import-css', async () => {
        const { canceled, filePaths } = await dialog.showOpenDialog(getWin(), {
            title: 'Import Custom CSS',
            filters: [{ name: 'CSS files', extensions: ['css'] }],
            properties: ['openFile'],
        });
        if (canceled || !filePaths.length) return null;
        const p = loadPrefs();
        p.customCssPath = filePaths[0];
        savePrefs(p);
        await injectCustomCss(filePaths[0]);
        return filePaths[0];
    });

    ipcMain.handle('theme:save-preset', (_, name) => {
        if (!str(name, 64)) return loadPrefs().themePresets || [];
        const p = loadPrefs();
        const existing = (p.themePresets || []).filter(x => x.name !== name);
        if (existing.length >= _THEME_PRESETS_MAX) return p.themePresets || [];
        p.themePresets = existing;
        p.themePresets.push({ name, palette: p.themePalette });
        savePrefs(p);
        return p.themePresets;
    });

    ipcMain.on('theme:delete-preset', (_, name) => {
        if (!str(name, 64)) return;
        const p = loadPrefs();
        p.themePresets = (p.themePresets || []).filter(x => x.name !== name);
        savePrefs(p);
    });

    ipcMain.on('theme:apply-preset', (_, name) => {
        if (!str(name, 64)) return;
        const p = loadPrefs();
        const palette = Object.hasOwn(BUILTIN_PRESETS, name)
            ? BUILTIN_PRESETS[name]()
            : (p.themePresets || []).find(x => x.name === name)?.palette;
        if (!palette) return;
        p.themePalette = palette;
        savePrefs(p);
        applyThemeVars(palette);
    });

    ipcMain.handle('theme:export-preset', async (_, name) => {
        if (!str(name, 64)) return false;
        const p = loadPrefs();
        const preset = (p.themePresets || []).find(x => x.name === name) || { name: 'current', palette: p.themePalette };
        const { canceled, filePath } = await dialog.showSaveDialog(getWin(), {
            defaultPath: `adam-theme-${safeName(preset.name)}.json`,
            filters: [{ name: 'JSON', extensions: ['json'] }],
        });
        if (canceled || !filePath) return false;
        writeFileSync(filePath, JSON.stringify(preset, null, 2));
        return true;
    });

    ipcMain.handle('theme:import-preset', async () => {
        const { canceled, filePaths } = await dialog.showOpenDialog(getWin(), {
            title: 'Import Theme Preset',
            filters: [{ name: 'JSON', extensions: ['json'] }],
            properties: ['openFile'],
        });
        if (canceled || !filePaths.length) return null;
        try {
            const preset = sanitizePreset(JSON.parse(readFileSync(filePaths[0], 'utf8')));
            if (!preset) return null;
            const p = loadPrefs();
            const existing = (p.themePresets || []).filter(x => x.name !== preset.name);
            if (existing.length >= _THEME_PRESETS_MAX) return null;
            p.themePresets = existing;
            p.themePresets.push(preset);
            savePrefs(p);
            return preset;
        } catch { return null; }
    });
}
