// Compositor detection and the wallpaper blur.
import { readFileSync, existsSync, statSync } from 'fs';
import { IS_LINUX } from './platform.mjs';
import { gnomeWallpaperPath } from './wallpaper.mjs';
import { app, nativeImage, screen } from './main-env.mjs';
import { loadPrefs } from './main-store.mjs';
import { refreshBlurBg } from './main-theme-apply.mjs';
import { shared } from './main-shared.mjs';

export let _isWayland;

export let _desktop;

export let _isKde;

export let _isHyprland;

// Inject two fixed divs into body: a blurred wallpaper layer + dark tint.
// position:fixed + prepend means they're behind all app content in DOM order.
// Works on transparent Electron windows — the divs have visible pixels so they paint.
export function _injectBlurLayer(bwin, dataUrl) {
    // Position tracking runs inside the renderer via requestAnimationFrame —
    // window.screenX/screenY are standard browser APIs Chromium exposes, updated
    // every frame. This avoids IPC overhead and works on both X11 and Wayland.
    // Math: #_adamBlurBg has inset:-80px, so its origin is (winX-80, winY-80) on
    // screen. background-position = (80-winX, 80-y) + 'px ' + (80 - y) + 'px' keeps wallpaper aligned.
    // The URL has to be spliced into the page script as a literal: the page has no access to this
    // function's variables, and a bare reference threw a ReferenceError that was swallowed, which left
    // an empty layer (and no blur) on every desktop.
    bwin.webContents.executeJavaScript(`(function(){
        const safe = ${JSON.stringify(String(dataUrl))};
        let bg = document.getElementById('_adamBlurBg');
        if (!bg) {
            bg = document.createElement('div');
            bg.id = '_adamBlurBg';
            const tint = document.createElement('div');
            tint.id = '_adamBlurTint';
            // Set styles for the blur layer and the tint
            // 80px of overscan on every side (the position math below assumes it). Do not set width or
            // height here: they override inset's right/bottom and leave an 80px strip uncovered.
            bg.style.position = 'fixed';
            bg.style.inset = '-80px';
            bg.style.zIndex = '-1';
            tint.style.position = 'fixed';
            tint.style.top = '0';
            tint.style.left = '0';
            tint.style.width = '100%';
            tint.style.height = '100%';
            tint.style.background = 'rgba(0,0,0,0.4)';
            tint.style.zIndex = '-1';
            document.body.prepend(tint);
            document.body.prepend(bg);

            let _px = null, _py = null, _lastWPCheck = 0;
            (function tick(ts) {
                // Throttle window-position reads to ~10fps — pure position reads
                // don't need compositor-frame precision and this saves main-thread
                // budget on throttled/battery CPUs.
                if (ts - _lastWPCheck > 100) {
                    _lastWPCheck = ts;
                    const x = window.screenX, y = window.screenY;
                    if (x !== _px || y !== _py) {
                        _px = x; _py = y;
                        bg.style.backgroundSize     = window.screen.width  + 'px ' + window.screen.height + 'px';
                        bg.style.backgroundPosition = (80 - x) + 'px ' + (80 - y) + 'px';
                    }
                }
                requestAnimationFrame(tick);
            })(0);
        }
        bg.style.backgroundImage = 'url("' + safe + '")';
    })()`).catch(() => {});}

// The wallpaper currently drawn behind the interface in blur mode.
let _blurWallpaper = '';

// A small copy of the wallpaper as a data: URL. The blur is done here, once: a wallpaper reduced to
// a few dozen pixels and scaled back up is already soft, and it costs nothing per frame, whereas a
// full-window CSS blur() filter made the page crawl on machines without a GPU. The Background blur
// slider sets how far the image is reduced.
export function _blurDataUrl(img, refWidth) {
    if (!img || img.isEmpty()) return null;
    // Hyprland's own blur is not adjustable from here (the Background blur slider is hidden there), so the
    // image stays sharp and the sidebar's Glass blur does the softening. 0 is a real slider value, not "unset".
    const saved = parseFloat(loadPrefs().bgBlur);
    const blurPx = _isHyprland ? 1 : Math.max(1, Number.isFinite(saved) ? saved : 18);
    const width = Math.max(48, Math.min(960, Math.round(refWidth / (blurPx * 1.2))));
    return 'data:image/jpeg;base64,' + img.resize({ width, quality: 'good' }).toJPEG(80).toString('base64');
}

function _blurredWallpaperUrl(wp) {
    return _blurDataUrl(nativeImage.createFromBuffer(readFileSync(wp)), screen.getPrimaryDisplay().size.width || 1920);
}

// Draw a wallpaper file (blurred as above) behind the interface. Used wherever the compositor cannot
// blur what is behind the window: GNOME, Hyprland and KDE Wayland.
function _injectWallpaperFile(bwin, wp, label) {
    try {
        if (!wp || !existsSync(wp)) { console.warn(`[Adam] ${label} wallpaper blur: no wallpaper file`); return false; }
        if (statSync(wp).size > 60 * 1024 * 1024) { console.warn(`[Adam] ${label} wallpaper blur: ${wp} is too large`); return false; }
        const url = _blurredWallpaperUrl(wp);
        if (!url) { console.warn(`[Adam] ${label} wallpaper blur: could not decode ${wp}`); return false; }
        _blurWallpaper = wp;
        _injectBlurLayer(bwin, url);
        console.log(`[Adam] ${label} wallpaper blur applied:`, wp);
        return true;
    } catch (e) { console.warn(`[Adam] ${label} wallpaper blur failed:`, e.message); return false; }
}

// Re-render the blur layer after the Background blur slider moves.
export function _refreshWallpaperBlur() {
    if (shared.win && _blurWallpaper) _injectWallpaperFile(shared.win, _blurWallpaper, 'Refreshed');
}

export async function _applyPlatformWallpaperBlur(bwin) {
    return _injectWallpaperFile(bwin, await gnomeWallpaperPath(), 'GNOME');
}

// Hyprland blurs what is behind the window itself, so no wallpaper is drawn; the page only needs to know,
// so the sidebar can be see-through (see :root[data-adam-compositor-blur] in engine-playback.js).
export function _applyHyprlandWallpaperBlur(bwin) {
    bwin.webContents.executeJavaScript(`document.documentElement.setAttribute('data-adam-compositor-blur','')`).catch(() => {});
}

// Load-time statements, run by engine-playback.js in their original order.
export function initCompositor() {
    // ── Compositor / blur detection ───────────────────────────────────────────────
    _isWayland = !!process.env.WAYLAND_DISPLAY;

    _desktop = (process.env.XDG_CURRENT_DESKTOP || '').toLowerCase();

    _isKde = ['kde', 'plasma'].some(d => _desktop.includes(d));

    _isHyprland = _desktop.includes('hyprland') || !!process.env.HYPRLAND_INSTANCE_SIGNATURE;

    console.log(`[Adam] Compositor: desktop=${_desktop || '(unset)'} wayland=${_isWayland} kde=${_isKde} hyprland=${_isHyprland}`);

    // KDE X11 gets native compositor blur via _KDE_NET_WM_BLUR_BEHIND_REGION atom.
    // KDE Wayland: forcing ozone-platform=x11 crashes the GPU process (Mesa Wayland
    // drivers don't support GLX over XWayland). Use CSS dark-tint fallback instead.

    // ── Software compositing blur fallback ───────────────────────────────────────
    // Used on X11 or Wayland compositors that don't support blur-behind (GNOME/Sway).
    // Captures a desktop screenshot, sends it to the renderer as a blurred CSS background.
    // KDE is excluded: we use the native _KDE_NET_WM_BLUR_BEHIND_REGION atom instead.
    shared._useSoftBlur = IS_LINUX && !_isKde && (!_isWayland ||
        ['gnome', 'sway', 'unity', 'cosmic', 'budgie'].some(d => _desktop.includes(d)));

    // GPU crash → activate software blur regardless of compositor so the window
    // doesn't show a black void.
    app.on('child-process-gone', (_event, { type, reason }) => {
        if (type !== 'GPU' || reason === 'clean-exit' || reason === 'killed' || !IS_LINUX) return;
        console.warn('[Adam] GPU process crashed — activating software blur fallback');
        shared._useSoftBlur = true;
        refreshBlurBg();
    });
}
