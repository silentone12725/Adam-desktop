// Zoom, view tweaks, glass effect and theme mode.
import { resolveThemeMode } from './theme-mode.mjs';
import { defaultPalette, migrateThemePrefs } from './theme-presets.mjs';
import { default as https } from 'https';
import { autoAuthenticate } from './drm-autoauth.mjs';
import { cleanZoom, cleanBgBlur } from './src/engine/view-limits.js';
import { cleanBlur, cleanGlassOpacity, artNavAlpha } from './src/engine/sidebar-glass.js';
import { loadPrefs, savePrefs, _storeLoad, _storeFlush } from './main-store.mjs';
import { loopbackPin, ENGINE_PORT } from './main-engine.mjs';
import { _isHyprland } from './main-compositor.mjs';
import {
    _applyThemeVars, _clearThemeVars, _injectCustomFallbackBg, _injectCustomCss, _clearCustomCss,
} from './main-theme-apply.mjs';
import { _onceUiReady, _applyAcrylicPage } from './main-ipc.mjs';
import { _keyringBacked, _forgetPassword, _keepPassword, _savedPassword } from './main-secrets.mjs';
import { sendMiniState } from './main-mini.mjs';
import { shared } from './main-shared.mjs';
import { engineAuthHeaders } from './engine-token.mjs';

// ── Dynamic view settings ─────────────────────────────────────────────────────

export function setZoom(factor) {
    if (!shared.win) return;
    shared.win.webContents.setZoomFactor(factor);
    const p = loadPrefs(); p.zoomFactor = factor; savePrefs(p);
}

export function applyTweak(key, value) {
    const p = loadPrefs(); p[key] = value; savePrefs(p);
    if (key === 'miniArtTheme') sendMiniState({ artTheme: value !== false });
    applyTweakCSS();
}

function applyTweakCSS() {
    const css = buildTweakCSS(loadPrefs());
    shared.win?.webContents.executeJavaScript(`
        (function() {
            let s = document.getElementById('adam-tweaks');
            if (!s) { s = document.createElement('style'); s.id = 'adam-tweaks'; document.head.appendChild(s); }
            s.textContent = ${JSON.stringify(css)};
        })();
    `).catch(() => {});
}

function buildTweakCSS(p) {
    return [
        p.hideUpsell !== false
            ? '.native-cta__button,.web-navigation__auth,cwc-upsell-banner,.locale-switcher-banner{display:none!important}'
            : '',
        p.hidePreviewBadge !== false
            ? 'cwc-badge[kind="preview"],.preview-badge,.web-chrome-playback-lcd__preview-badge{display:none!important}'
            : '',
        p.hideRadio
            ? '.navigation-item__radio{display:none!important}'
            : '',
    ].join('\n');
}

// ── Glass effect controls (visionOS panels) ───────────────────────────────────
// Writes CSS variables that vision-glass.js reads via var().
// No direct style conflicts — the glass CSS owns its rules, we just tune vars.
export function applyGlassEffect(blur, opacity) {
    if (!shared.win) return;
    // Clamp to numbers before JS interpolation — raw prefs strings must not reach executeJavaScript as
    // template-literal values (injection risk). 0 is a real value, so no `x || default`.
    blur    = cleanBlur(blur);
    opacity = cleanGlassOpacity(opacity);
    const p = loadPrefs();
    p.glassBlur    = blur;
    p.glassOpacity = opacity;
    savePrefs(p);
    shared.win.webContents.executeJavaScript(`
        document.documentElement.style.setProperty('--adam-glass-blur', '${blur}px');
        document.documentElement.style.setProperty('--adam-glass-opacity', '${opacity}');
    `).catch(() => {});
}

// Album-art theming colours the sidebar itself (with --adam-nav-bg on <body>), so the Sidebar opacity slider
// reaches it through this variable on <html>: the accent opacity, or the blur veil scaled to the same range.
export function _applyNavAlpha() {
    if (!shared.win || shared.win.isDestroyed()) return;
    const p = loadPrefs();
    const alpha = artNavAlpha(_resolveThemeMode(p), p);
    shared.win.webContents.executeJavaScript(`document.documentElement.style.setProperty('--adam-nav-alpha','${alpha}')`).catch(() => {});
}

export const _resolveThemeMode = (p) => resolveThemeMode({ signedIn: shared._signedIn, themeMode: p.themeMode, isHyprland: _isHyprland });

export function applyThemeMode() {
    const p = loadPrefs();
    const mode = _resolveThemeMode(p);
    if (mode === 'accent') {
        if (!p.themePalette) {
            p.themePalette = defaultPalette();
            savePrefs(p);
        }
        _applyThemeVars(p.themePalette);
    } else if (mode === 'custom') {
        _injectCustomFallbackBg();
        if (p.customCssPath) _injectCustomCss(p.customCssPath);
    } else {
        _clearThemeVars();
        _clearCustomCss();
    }
    _applyNavAlpha();
}

// JSON request to the local engine (loopback TLS with its own self-signed certificate, which is pinned
// through `ca`). null: engine unreachable or its certificate is not the published one.
export async function engineRequest(method, urlPath, body) {
    // The engine's published certificate is the only trust anchor: a different certificate on the port fails the handshake.
    const ca = await loopbackPin.pem();
    if (!ca) return null;
    return new Promise(resolve => {
        const payload = body === undefined ? null : JSON.stringify(body);
        const req = https.request({
            host: '127.0.0.1', port: ENGINE_PORT, path: urlPath, method, ca, timeout: 15000,
            headers: { ...engineAuthHeaders(), ...(payload ? { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(payload) } : {}) },
        }, res => {
            let data = '';
            res.setEncoding('utf8');
            res.on('data', c => { data += c; });
            res.on('end', () => { let json = null; try { json = JSON.parse(data); } catch {} resolve({ status: res.statusCode, json }); });
        });
        req.on('error', () => resolve(null));
        req.on('timeout', () => { req.destroy(); resolve(null); });
        if (payload) req.write(payload);
        req.end();
    });
}

export function applyPersistedViewSettings() {
    const p = loadPrefs();
    const zoom = cleanZoom(p.zoomFactor); // an earlier version saved whatever the page sent
    if (zoom !== null && zoom !== 1.0)
        shared.win?.webContents.setZoomFactor(zoom);
    applyGlassEffect(p.glassBlur ?? 16, p.glassOpacity ?? 0.07);
    if (p.bgBlur != null)
        shared.win?.webContents.executeJavaScript(
            `document.documentElement.style.setProperty('--adam-bg-blur','${cleanBgBlur(p.bgBlur) ?? 18}px')`
        ).catch(() => {});
    applyTweakCSS();
    applyThemeMode();
    _applyAcrylicPage();
}

// Load-time statements, run by engine-playback.js in their original order.
export function initView() {
    // ── Theme mode ───────────────────────────────────────────────────────────────
    // Whether the page reports a signed-in Apple Music account (see theme-mode.mjs). The last reported
    // state is remembered so a signed-in user gets no flash of the signed-out look.
    {
        // Earlier versions saved a palette generated from an accent colour; reset it once.
        const prefs = loadPrefs();
        if (migrateThemePrefs(prefs)) savePrefs(prefs);
    }

    shared._signedIn = !!loadPrefs().signedIn;

    // Auto-authenticate on startup when saved credentials exist but no engine session.
    // Fires once per process after the UI is ready and the engine has had time to emit
    // its initial DRM state. Clears stored credentials if they are rejected.
    _onceUiReady(async () => {
        try {
            const store = await _storeLoad();
            if (store.drm_password && !_keyringBacked()) {
                // Written as plain text by an earlier version, with no keyring to protect it: seal it now.
                const plain = store.drm_password;
                if (!_keepPassword(store, plain)) _forgetPassword(store);
                shared._storeDirty = true; _storeFlush();
            }
            if (!store.drm_email && !_savedPassword(store)) return;
            // Details are kept only from a sign-in Apple accepted (drm:save-credentials marks them).
            // Anything else is an incomplete or abandoned attempt: left alone it would start a sign-in
            // on every launch and raise Apple's verification-code prompt unasked.
            if (!store.drm_verified || !store.drm_email) {
                delete store.drm_email; _forgetPassword(store); delete store.drm_verified;
                shared._storeDirty = true; _storeFlush();
                console.log('[Adam] Removed saved sign-in details that never completed a sign-in');
                return;
            }
            // Only the email was kept (the password is remembered when the user asks for it): it just
            // pre-fills the sign-in form, there is nothing to sign in with.
            if (!_savedPassword(store)) return;
            // Give the engine a moment to load hybris and emit its initial DRM state.
            await new Promise(r => setTimeout(r, 3500));
            // Read the saved details again: the user may have signed out (or changed account) while this waited,
            // and signing back in with what was read before would undo that.
            const fresh = await _storeLoad();
            const freshPassword = _savedPassword(fresh);
            if (!fresh.drm_verified || !fresh.drm_email || !freshPassword) return;
            const outcome = await autoAuthenticate({
                request: engineRequest,
                creds: { email: fresh.drm_email, password: freshPassword },
                forget: async () => {
                    const s = await _storeLoad();
                    delete s.drm_email; _forgetPassword(s); delete s.drm_verified;
                    shared._storeDirty = true; _storeFlush();
                },
                dropPassword: async () => {
                    const s = await _storeLoad();
                    _forgetPassword(s); // keep the email (and the verified mark): it pre-fills the sign-in form
                    shared._storeDirty = true; _storeFlush();
                },
                log: m => console.log('[Adam]', m),
            });
            if (outcome === 'rejected') console.warn('[Adam] Saved DRM credentials rejected — cleared');
            else if (outcome !== 'no-engine' && outcome !== 'has-session') console.log('[Adam] DRM auto sign-in:', outcome);
        } catch (e) {
            console.warn('[Adam] DRM auto-auth error:', e.message);
        }
    });
}
