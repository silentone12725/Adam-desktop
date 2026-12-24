// IPC sender check (installed before any handler) and handler registration.
import { readFileSync, existsSync } from 'fs';
import { isSafeColor } from './theme-presets.mjs';
import { writeFileAtomicSync } from './atomic-write.mjs';
import { normalizeAcrylic, acrylicOverlayScript } from './acrylic.mjs';
import { setCompositionBackdrop } from './composition-backdrop.mjs';
import { registerThemeIpc } from './ipc-theme.mjs';
import { registerEqIpc } from './ipc-eq.mjs';
import { registerViewIpc } from './ipc-view.mjs';
import { registerStoreIpc } from './ipc-store.mjs';
import { registerAppRestartIpc, registerAppAuthStateIpc } from './ipc-app.mjs';
import { registerMiscIpc } from './ipc-misc.mjs';
import { registerTelemetryIpc } from './ipc-telemetry.mjs';
import { registerWipeIpc } from './ipc-wipe.mjs';
import { registerIdentityIpc } from './ipc-identity.mjs';
import { onceFromSender } from './once-from-sender.mjs';
import { app, ipcMain, nativeTheme, CONFIG_DIR, BUILD_INFO } from './main-env.mjs';
import { loadPrefs, savePrefs, _storeLoad, _storeDirtyFlush } from './main-store.mjs';
import { linkSchemes, startup, trayInfo, _acrylicBackend, _acrylicSettings } from './main-flags.mjs';
import { EXPORT_PICKED_FILE, stopEngine } from './main-engine.mjs';
import { _isWayland, _desktop, _isKde, _isHyprland, _refreshWallpaperBlur } from './main-compositor.mjs';
import {
    _applyThemeVars, _clearThemeVars, _injectCustomFallbackBg, _injectCustomCss, _clearCustomCss,
} from './main-theme-apply.mjs';
import { _httpsHost } from './main-window.mjs';
import {
    setZoom, applyTweak, applyGlassEffect, _applyNavAlpha, _resolveThemeMode, applyThemeMode, engineRequest,
} from './main-view.mjs';
import { miniWin } from './main-mini.mjs';
import { releaseResources } from './main-lifecycle.mjs';
import { shared } from './main-shared.mjs';

// ── IPC sender check ─────────────────────────────────────────────────────────
// Every channel below is meant for the main Apple Music window — and only for the page
// itself on the Apple origin (the preload exposes adamBridge nowhere else). The mini player
// sends just the three transport channels. Registering through these wrappers makes that a
// rule instead of a convention: a stray frame, a window opened later, or any other renderer
// that obtained an ipcRenderer cannot reach the privileged handlers.
const _MINI_CHANNELS = new Set(['miniplayer:toggle', 'miniplayer:expand', 'miniplayer:cmd']);

function _senderAllowed(event, channel) {
    const wc = event.sender;
    if (shared.win && !shared.win.isDestroyed() && wc === shared.win.webContents) {
        return _httpsHost(event.senderFrame?.url) === 'music.apple.com';
    }
    return _MINI_CHANNELS.has(channel) && miniWin && !miniWin.isDestroyed() && wc === miniWin.webContents;
}

// app:ui-ready arrives once from the Apple Music page; the same sender rule as every other channel applies.
export function _onceUiReady(fn) {
    return onceFromSender(ipcMain, 'app:ui-ready', _senderAllowed, fn,
        (event) => console.warn(`[Adam] ignored app:ui-ready from ${event.senderFrame?.url || 'unknown'}`));
}

let _ipcHandle;

let _ipcOn;

// Argument checks for the handlers a page can reach: a compromised page must not be able to
// fill the disk, smuggle path separators into a dialog's default name, or poison prefs.
function _str(v, max = 256) { return typeof v === 'string' && v.length > 0 && v.length <= max; }

function _safeName(v) { return String(v).replace(/[^\w .()-]/g, '_').slice(0, 64) || 'preset'; }

const _PALETTE_KEYS = new Set(['accent', 'tint', 'bgColor', 'navBg', 'navBorder', 'accentActive', 'appearance']);

function _paletteEntryOk(key, value) {
    if (!_PALETTE_KEYS.has(key) || typeof value !== 'string') return false;
    return key === 'appearance' ? /^[a-z]{1,16}$/.test(value) : isSafeColor(value);
}

const _STORE_VALUE_MAX = 256 * 1024;   // bytes of JSON per stored value

const _STORE_KEYS_MAX = 2000;

function _storeValueOk(value) {
    let size;
    try { size = JSON.stringify(value)?.length; } catch { return false; }   // not serialisable
    return size !== undefined && size <= _STORE_VALUE_MAX;
}

// May the privileged window navigate to this URL itself? Apple's own hosts only.
export function _navigationAllowed(url) {
    const host = _httpsHost(url);
    return !!host && (host === 'apple.com' || host.endsWith('.apple.com'));
}

let telemetryControl;

// ── Acrylic window (Windows) ─────────────────────────────────────────────────
// The windows that carry the acrylic: the main window and the mini player share the one setting.
const _acrylicWindows = () => [shared.win, miniWin].filter(w => w && !w.isDestroyed());

export function _applyAcrylicPage() {
    if (!_acrylicBackend) return;
    const s = _acrylicSettings();
    for (const w of _acrylicWindows())
        w.webContents.executeJavaScript(acrylicOverlayScript(s, { drag: w === shared.win })).catch(() => {});
}

export function _applyAcrylicMaterial(w, s) {
    try {
        setCompositionBackdrop(w, s);
    } catch (e) { console.warn('[Adam] Windows Composition backdrop:', e.message); }
}

// Pushes the saved settings to the windows: the material, and the native theme while the blur theme is on.
export function _applyAcrylic() {
    if (!_acrylicBackend) return;
    const s = _acrylicSettings();
    if (_resolveThemeMode(loadPrefs()) === 'blur') nativeTheme.themeSource = s.theme;
    for (const w of _acrylicWindows()) _applyAcrylicMaterial(w, s);
    _applyAcrylicPage();
}

// Load-time statements, run by engine-playback.js in their original order.
export function initIpc() {
    _ipcHandle = ipcMain.handle.bind(ipcMain);

    _ipcOn = ipcMain.on.bind(ipcMain);

    ipcMain.handle = (channel, fn) => _ipcHandle(channel, (event, ...args) => {
        if (!_senderAllowed(event, channel)) {
            console.warn(`[Adam] refused IPC invoke ${channel} from ${event.senderFrame?.url || 'unknown'}`);
            throw new Error('forbidden');
        }
        return fn(event, ...args);
    });

    ipcMain.on = (channel, fn) => _ipcOn(channel, (event, ...args) => {
        if (!_senderAllowed(event, channel)) {
            console.warn(`[Adam] refused IPC message ${channel} from ${event.senderFrame?.url || 'unknown'}`);
            return;
        }
        // A throw here (a prefs write failing on a full disk, say) would reach uncaughtException and end the app.
        try { fn(event, ...args); } catch (e) { console.error(`[Adam] IPC message ${channel} failed:`, e?.message || e); }
    });

    registerAppRestartIpc();

    registerAppAuthStateIpc({
        loadPrefs, savePrefs, applyThemeMode,
        getSignedIn: () => shared._signedIn,
        setSignedIn: (v) => { shared._signedIn = v; },
    });

    // ── IPC: prefs + view controls (used by settings panel) ─────────────────────
    registerStoreIpc({ storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush });

    registerMiscIpc({
        loadPrefs, savePrefs, getWin: () => shared.win,
        startup, linkSchemes, trayInfo,
        getAcrylicBackend: () => _acrylicBackend, acrylicSettings: _acrylicSettings, applyAcrylic: _applyAcrylic, normalizeAcrylic,
        exportPickedFile: EXPORT_PICKED_FILE, existsSync, readFileSync, writeFileAtomicSync,
    });

    registerViewIpc({
        getWin: () => shared.win, loadPrefs, savePrefs, setZoom, applyGlassEffect,
        refreshWallpaperBlur: _refreshWallpaperBlur,
        applyTweak, resolveThemeModeLocal: _resolveThemeMode,
        applyThemeVars: _applyThemeVars, applyNavAlpha: _applyNavAlpha,
    });

    telemetryControl = registerTelemetryIpc({
        loadPrefs, savePrefs, buildInfo: BUILD_INFO, engineRequest, storeLoad: _storeLoad,
        blurInputs: () => ({ desktop: _desktop, wayland: _isWayland, hyprland: _isHyprland, kde: _isKde, softBlur: shared._useSoftBlur, acrylicKind: _acrylicBackend?.kind }),
    });

    registerWipeIpc({
        configDir: CONFIG_DIR, engineRequest, stopEngine, releaseResources,
        markQuitting: () => { shared.isQuitting = true; }, exitApp: () => app.exit(0), getWin: () => shared.win, forgetTelemetry: telemetryControl.forget,
    });

    registerIdentityIpc({ getWin: () => shared.win });

    // ── Theme IPC ────────────────────────────────────────────────────────────────
    registerThemeIpc({
        loadPrefs, savePrefs, getWin: () => shared.win,
        getDesktop: () => _desktop, getIsHyprland: () => _isHyprland,
        getAcrylicBackend: () => _acrylicBackend, acrylicSettings: _acrylicSettings,
        applyThemeVars: _applyThemeVars, clearThemeVars: _clearThemeVars, applyThemeMode,
        injectCustomCss: _injectCustomCss, clearCustomCss: _clearCustomCss, injectCustomFallbackBg: _injectCustomFallbackBg,
        applyNavAlpha: _applyNavAlpha, str: _str, safeName: _safeName, paletteEntryOk: _paletteEntryOk,
    });

    // ── EQ file I/O ──────────────────────────────────────────────────────────────
    registerEqIpc({ getWin: () => shared.win, str: _str, safeName: _safeName });
}
