// Theme variables, custom CSS and the blurred background.
import { readFileSync, existsSync, statSync } from 'fs';
import {
    defaultPalette, sanitizePalette, resolveAppearance, paletteForAppearance, APPEARANCE_BASE,
} from './theme-presets.mjs';
import { desktopCapturer, nativeTheme, require } from './main-env.mjs';
import { loadPrefs } from './main-store.mjs';
import { _acrylicBackend, _acrylicSettings } from './main-flags.mjs';
import { _isWayland, _isKde, _injectBlurLayer, _blurDataUrl } from './main-compositor.mjs';
import { shared } from './main-shared.mjs';

function _withAlpha(color, alpha) {
    if (!color || typeof color !== 'string') return '';
    const m = color.match(/^hsla?\((.+)\)$/);
    if (m) {
        const parts = m[1].split(',').map(s => s.trim());
        if (parts.length < 3) return color;
        return `hsla(${parts[0]}, ${parts[1]}, ${parts[2]}, ${alpha})`;
    }
    if (/^#[0-9a-fA-F]{6}$/.test(color)) {
        const r = parseInt(color.slice(1,3),16), g = parseInt(color.slice(3,5),16), b = parseInt(color.slice(5,7),16);
        return `rgba(${r},${g},${b},${alpha})`;
    }
    return color;
}

// Apple's web player tints its sidebar icons and controls from these tokens (--keyAccentColor is the
// current cyan-blue #5ac8f5, --systemBlue the older #0a84ff). Apple also sets --keyAccentColor on .app-container.is-dark-theme,
// which beats a :root rule for everything inside it, so the tint covers those elements as well.
const SYSTEM_BLUE_VARS = ['--keyAccentColor', '--systemCyan', '--systemBlue', '--systemBlue-vibrant', '--systemBlue-default_IC', '--systemBlue-vibrant_IC',
    '--systemBlue-rollover', '--systemBlue-pressed', '--systemBlue-deepPressed', '--keyColor-focus-color'];

// Script text that (re)writes the stylesheet recolouring Apple's blue tokens. A stylesheet rather than inline
// custom properties: Apple's router rewrites <html>'s style on some pages (playlists), which dropped the inline ones.
const _tintScript = (tint) => `(function(){
        let st = document.getElementById('_adamTint');
        if (!st) { st = document.createElement('style'); st.id = '_adamTint'; (document.head || document.documentElement).appendChild(st); }
        st.textContent = ':root,.app-container,.app-container.is-dark-theme,.app-container.is-light-theme{' + ${JSON.stringify(SYSTEM_BLUE_VARS)}.map(n => n + ':${tint} !important').join(';') + '}';
    })();`;

// Light appearance: the colours Adam's own panels, badges and controls draw with. Dark is the fallback written into each
// style (var(--adam-ink, 255 255 255)), so these are only defined while the appearance is light.
// Album and playlist pages keep Apple's dark, art-coloured look, so Adam's own parts on them stay dark too.
const _LIGHT_VARS_CSS = ':root[data-adam-appearance="light"]:not(:has(.app-container.has-theme-override)){--adam-ink:28 28 30;--adam-surface:246 246 248;--adam-blur-veil:0.5;color-scheme:light}' +
    // ...and so does the sidebar: a light sidebar beside a dark page looked wrong, so the shell goes dark with the page.
    ':root[data-adam-appearance="light"]:has(.app-container.has-theme-override){--adam-nav-bg:var(--adam-nav-bg-dark,rgba(48,48,48,0.72)) !important;--adam-nav-border:#3b3b3b !important;' +
    '--adam-nav-text:initial !important;--adam-nav-text-sec:initial !important;--adam-accent-active:hsla(358,87%,60%,0.28) !important}' +
    ':root[data-adam-appearance="light"]:has(.app-container.has-theme-override) .navigation a:has(> svg){color:rgba(255,255,255,0.92) !important}';

// The appearance in use for a palette (the saved choice, the system, or the palette), with the native theme set to match.
// The choice 'system' leaves the native theme on the system so Apple's own page follows it too.
function _resolveAppearance(palette) {
    const saved = loadPrefs().themeAppearance;
    const pref = saved === 'light' || saved === 'dark' || saved === 'system' ? saved : (palette?.appearance ? undefined : 'system');
    if (pref === 'system') nativeTheme.themeSource = 'system';
    const appearance = resolveAppearance(pref, nativeTheme.shouldUseDarkColors, palette);
    if (pref !== 'system') nativeTheme.themeSource = appearance;
    return appearance;
}

// Marks the page (and the mini player) with the appearance and installs the light variables.
function _appearanceScript(appearance) {
    return `(function(){
        document.documentElement.setAttribute('data-adam-appearance', ${JSON.stringify(appearance)});
        let st = document.getElementById('_adamAppearance');
        if (!st) { st = document.createElement('style'); st.id = '_adamAppearance'; (document.head || document.documentElement).appendChild(st); }
        st.textContent = ${JSON.stringify(_LIGHT_VARS_CSS)};
    })();`;
}

function _applyAppearance(appearance) {
    shared.win?.webContents.executeJavaScript(_appearanceScript(appearance)).catch(() => {});
}

export function _applyThemeVars(palette) {
    if (!shared.win || !palette) return;
    const clean = sanitizePalette(palette) ?? defaultPalette(); // a poisoned saved palette must not break startup
    const appearance = _resolveAppearance(clean);
    const p = paletteForAppearance(clean, appearance);
    const isLight = appearance === 'light';
    _applyAppearance(appearance);
    const bg = JSON.stringify(p.bgColor || (isLight ? 'hsl(0,0%,96%)' : 'hsl(0,0%,10%)'));
    const navText = JSON.stringify(isLight ? 'rgba(0,0,0,0.85)' : '');
    const navTextSec = JSON.stringify(isLight ? 'rgba(0,0,0,0.5)' : '');
    // A palette saved before presets had a tint (or hand-edited to the Apple Music accent) gets that preset's tint.
    const dflt = defaultPalette();
    const tint = p.tint || (p.accent === dflt.accent ? dflt.tint : p.accent) || '';
    const prefs = loadPrefs();
    const navAlpha = prefs.themeNavBgAlpha ?? 0.6;
    const navBg = JSON.stringify(_withAlpha(p.navBg || '', navAlpha) || p.navBg || '');
    shared.win.webContents.executeJavaScript(`(function(){
        const r = document.documentElement;
        // Setting a custom property to "" does NOT remove it — the property still
        // exists with an empty value, so var(--x, fallback) skips the fallback and
        // yields an invalid declaration at computed-value time (the whole property
        // becomes unset). Remove the property instead so fallbacks actually apply.
        const setVar = (name, val) => {
            if (val === null || val === undefined || String(val).trim() === '') r.style.removeProperty(name);
            else r.style.setProperty(name, val);
        };
        setVar('--adam-nav-bg', ${navBg});
        setVar('--adam-nav-bg-dark', ${JSON.stringify(_withAlpha(APPEARANCE_BASE.dark.navBg, navAlpha))}); // the sidebar on dark pages in light mode keeps the opacity setting
        setVar('--adam-nav-border', ${JSON.stringify(p.navBorder || '')});
        setVar('--adam-accent', ${JSON.stringify(p.accent || '')});
        setVar('--adam-accent-active', ${JSON.stringify(p.accentActive || '')});
        setVar('--adam-nav-text', ${navText});
        setVar('--adam-nav-text-sec', ${navTextSec});
        setVar('--adam-bg-color', ${bg});
        ${_tintScript(tint)}
        let bd = document.getElementById('_adamAccentBg');
        if (!bd) {
            bd = document.createElement('div');
            bd.id = '_adamAccentBg';
            bd.style.cssText = 'position:fixed;inset:0;z-index:0;pointer-events:none;transition:background 0.6s ease;';
            document.body.prepend(bd);
        }
        bd.style.background = ${bg};
    })()`).catch(() => {});
}

export function _clearThemeVars() {
    if (!shared.win) return;
    // Without a palette (the blur theme) a saved appearance choice still applies; with none, the system decides.
    const pref = loadPrefs().themeAppearance;
    if (pref === 'light' || pref === 'dark' || pref === 'system') _applyAppearance(_resolveAppearance(null));
    else { nativeTheme.themeSource = _acrylicBackend ? _acrylicSettings().theme : 'system'; _applyAppearance(nativeTheme.shouldUseDarkColors ? 'dark' : 'light'); }
    shared.win.webContents.executeJavaScript(`(function(){
        const r = document.documentElement;
        ['--adam-nav-bg','--adam-nav-border','--adam-accent','--adam-accent-active','--adam-nav-text','--adam-nav-text-sec','--adam-bg-color']
            .forEach(v => r.style.removeProperty(v));
        document.getElementById('_adamAccentBg')?.remove();
        document.getElementById('_adamCustomBg')?.remove();
        ${_tintScript(defaultPalette().tint)}
    })()`).catch(() => {});
}

export function _injectCustomFallbackBg() {
    if (!shared.win) return;
    shared.win.webContents.executeJavaScript(`(function(){
        if (document.getElementById('_adamCustomBg')) return;
        const d = document.createElement('div');
        d.id = '_adamCustomBg';
        d.style.cssText = 'position:fixed;inset:0;z-index:0;pointer-events:none;background:#1c1c1e;';
        document.body.prepend(d);
    })()`).catch(() => {});
}

let _customCssKey = null;

let _customCssChain;

function _serialCustomCss(fn) {
    const run = _customCssChain.then(fn, fn);
    _customCssChain = run.catch(() => {});
    return run;
}

export function _injectCustomCss(filePath) {
    return _serialCustomCss(async () => {
        if (!shared.win || !filePath || !existsSync(filePath)) return;
        // The page can only be styled by a plain .css file of sensible size, whatever the pref says.
        try {
            const st = statSync(filePath);
            if (!st.isFile() || !/\.css$/i.test(filePath) || st.size > 4 * 1024 * 1024) { console.warn('[Adam] Custom CSS ignored: not a .css file under 4 MB'); return; }
        } catch { return; }
        if (_customCssKey) { await shared.win.webContents.removeInsertedCSS(_customCssKey).catch(() => {}); _customCssKey = null; }
        try {
            const css = readFileSync(filePath, 'utf8');
            _customCssKey = await shared.win.webContents.insertCSS(css);
        } catch (e) { console.warn('[Adam] Custom CSS inject failed:', e.message); }
    });
}

export function _clearCustomCss() {
    return _serialCustomCss(async () => {
        if (!_customCssKey || !shared.win) return;
        await shared.win.webContents.removeInsertedCSS(_customCssKey).catch(() => {});
        _customCssKey = null;
    });
}

// ── KDE compositor blur-behind (X11 atom) ────────────────────────────────────
// Sets _KDE_NET_WM_BLUR_BEHIND_REGION with an empty region = blur entire window.
// KWin reads this atom when the window is mapped, so we MUST set it before
// win.show() — called from ready-to-show for that reason.
// Retries up to 10×300ms in case the native handle isn't assigned yet;
// falls back to software blur if the atom can never be set.
export function applyKdeBlurBehind(bwin) {
    if (!_isKde || _isWayland) return;
    const _trySet = (attempt) => {
        const xid = bwin.getNativeWindowHandle().readUInt32LE(0);
        if (xid <= 1) {
            if (attempt < 10) { setTimeout(() => _trySet(attempt + 1), 300); return; }
            console.warn('[Adam] KDE blur: no valid XID after 10 attempts — falling back to software blur');
            shared._useSoftBlur = true;
            refreshBlurBg();
            return;
        }
        try {
            const _x11 = require('x11');
            _x11.createClient((err, display) => {
                if (err) {
                    console.warn('[Adam] KDE blur: X11 connect failed:', err.message, '— using software blur');
                    shared._useSoftBlur = true; refreshBlurBg();
                    return;
                }
                const X = display.client;
                X.on('error', (e) => console.warn('[Adam] KDE blur X11 error:', e.message ?? e));
                X.InternAtom(false, '_KDE_NET_WM_BLUR_BEHIND_REGION', (atomErr, atom) => {
                    if (atomErr) { console.warn('[Adam] KDE blur: InternAtom failed:', atomErr); return; }
                    // Empty data = blur entire window shape.
                    X.ChangeProperty(0 /* PropModeReplace */, xid, atom, 6 /* XA_CARDINAL */, 32, []);
                    console.log('[Adam] KDE blur-behind atom set (xid=0x%s)', xid.toString(16));
                });
            });
        } catch (e) {
            console.warn('[Adam] KDE blur-behind failed:', e.message);
        }
    };
    _trySet(0);
}

export async function refreshBlurBg() {
    if (!shared.win || !shared._useSoftBlur) return;
    // Skip desktopCapturer on Wayland — triggers the screen-share portal dialog.
    if (_isWayland) return;
    const { width, height } = shared.win.getBounds();
    const sources = await desktopCapturer.getSources({
        types: ['screen'], thumbnailSize: { width, height }
    }).catch(() => []);
    if (!sources.length) {
        // Screen capture unavailable (GPU disabled/power-saver) — inject a solid
        // dark background so the transparent window isn't an invisible black void.
        shared.win.webContents.executeJavaScript(`(function(){
            if (document.getElementById('_adamBlurBg')) return;
            const bg = document.createElement('div');
            bg.id = '_adamBlurBg';
            bg.style.cssText = 'position:fixed;inset:0;background:rgba(10,10,12,0.97);z-index:0;pointer-events:none';
            document.body.prepend(bg);
        })()`).catch(() => {});
        return;
    }
    const shot = sources[0].thumbnail;
    const url = _blurDataUrl(shot, shot.getSize().width);
    if (url) _injectBlurLayer(shared.win, url);
}

// Load-time statements, run by engine-playback.js in their original order.
export function initThemeApply() {
    // One change at a time: two overlapping calls (a theme change while another is applying) would each insert
    // a stylesheet and keep only the last key, leaving the first in the page for good.
    _customCssChain = Promise.resolve();
}
