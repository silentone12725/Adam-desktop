// The main window, sign-in popups and navigation policy.
import { execFile } from 'child_process';
import { createMemoryMaintenance, readConfigFromEnv, toMb } from './memory-maintenance.mjs';
import { default as path } from 'path';
import { readFileSync, existsSync } from 'fs';
import { IS_WIN, IS_LINUX } from './platform.mjs';
import { shouldShowOffline, offlineHash } from './load-failure.mjs';
import { setNativeCaptionDrag, removeCompositionBackdrop } from './composition-backdrop.mjs';
import { cleanBgBlur } from './src/engine/view-limits.js';
import { cleanBlur, cleanGlassOpacity } from './src/engine/sidebar-glass.js';
import { app, BrowserWindow, shell, __dirname } from './main-env.mjs';
import { loadPrefs, _storeLoad, _storeFlushNow } from './main-store.mjs';
import { _hasSandbox, trayInfo, _acrylicBackend, _devWindowIcon } from './main-flags.mjs';
import { ENGINE_PORT, DEBUG_OUTPUT } from './main-engine.mjs';
import {
    _isWayland, _desktop, _isKde, _isHyprland, _applyPlatformWallpaperBlur, _applyHyprlandWallpaperBlur,
} from './main-compositor.mjs';
import { applyKdeBlurBehind, refreshBlurBg } from './main-theme-apply.mjs';
import { setupDebugLogging } from './main-logging.mjs';
import { applyPersistedViewSettings } from './main-view.mjs';
import { _onceUiReady, _navigationAllowed, _applyAcrylic } from './main-ipc.mjs';
import { _lastMprisStatus, _playStoppedAt } from './main-mpris.mjs';
import { _storeFlushSync, releaseResources } from './main-lifecycle.mjs';
import { shared } from './main-shared.mjs';

export function createWindow() {
    shared.win = new BrowserWindow({
        width: 1200,
        height: 800,
        // Fully transparent so the compositor (Hyprland/KWin) can render
        // the desktop behind the window with its own blur effect, giving
        // us the visionOS "glass over room" look for free.
        backgroundColor: '#00000000',
        // The compositor backdrop shows through a transparent page, so the window itself must NOT be transparent:
        // Electron strips WS_THICKFRAME and WS_CAPTION from a transparent window, and without them Windows will
        // not snap it by dragging to an edge or animate maximize and restore. Elsewhere the glass is CSS and the
        // window stays transparent.
        transparent: !_acrylicBackend,
        ...(_acrylicBackend ? { frame: false, hasShadow: true, maximizable: true } : {}),
        show: false,
        ..._devWindowIcon,
        title: 'Adam',
        webPreferences: {
            preload: path.join(__dirname, 'preload.cjs'),
            contextIsolation: true,
            nodeIntegration: false,
            sandbox: _hasSandbox,
            partition: 'persist:apple-music',
            devTools: !app.isPackaged,
            additionalArguments: DEBUG_OUTPUT ? ['--adam-debug=1'] : [],
        },
    });

    // The backdrop DLL or koffi can fail to load on some Windows builds: the window must still open, just without it.
    if (_acrylicBackend && IS_WIN) { try { setNativeCaptionDrag(shared.win); } catch (e) { console.warn('[Adam] native caption drag unavailable:', e?.message || e); } }
    if (_acrylicBackend) _applyAcrylic();

    shared.win.on('page-title-updated', (e) => e.preventDefault());
    let initialLoadRetried = false;
    const loadAppleMusic = () => shared.win.loadURL('https://music.apple.com').catch(async (e) => {
        if (!initialLoadRetried && e?.message?.includes('ERR_FAILED')) {
            initialLoadRetried = true;
            console.warn('[Adam] Apple Music load hit a Chromium cache failure; clearing the session cache and retrying');
            try {
                await shared.win.webContents.session.clearCache();
                await shared.win.loadURL('https://music.apple.com');
                return;
            } catch (retryError) {
                console.error('[Adam] Apple Music retry failed:', retryError.message);
                return;
            }
        }
        console.error('[Adam] Apple Music load failed:', e.message);
    });
    loadAppleMusic();

    // KDE X11: set the blur atom before the window is mapped.
    // ready-to-show fires after Chromium's first paint but before win.show(),
    // so KWin sees the atom the instant it processes our map request.
    if (_isKde && !_isWayland) {
        // Warn if KWin blur desktop effect appears disabled.
        execFile('kreadconfig5', ['--group', 'Plugins', '--key', 'blurEnabled', '--file', 'kwinrc'], {},
            (_, stdout) => {
                if (stdout.trim() === 'false')
                    console.warn('[Adam] KDE blur: kwinrc shows blurEnabled=false — enable KWin Blur desktop effect in System Settings → Desktop Effects');
                else
                    console.log('[Adam] KDE blur: kwinrc blurEnabled =', stdout.trim() || '(default=true)');
            });
        shared.win.once('ready-to-show', () => applyKdeBlurBehind(shared.win));
    }

    // ── Show-when-ready ───────────────────────────────────────────────────────
    // ready-to-show fires on first paint — far too early for Apple Music's SPA
    // (the user would see a grey shell for another 5-10 s). Instead:
    //   1. Show the window immediately but at opacity 0 (invisible).
    //   2. Inject a small observer that fires when nav.navigation is populated.
    //   3. Fade the window in once the actual UI is rendered.
    // Fallback: force-show after 12 s so a slow network never hangs forever.
    let shown = false;
    const showWindow = (reason) => {
        if (shown) return;
        shown = true;
        console.log(`[Adam] Window shown (${reason}) ${Math.round(performance.now())} ms after start`);
        if (shared._startHidden) {
            // Launched at login: stay in the tray until asked. With no tray icon a hidden window cannot be found
            // again, so it is minimised to the taskbar instead.
            if (IS_LINUX && !trayInfo().likely) { shared._startHidden = false; shared.win.showInactive(); shared.win.minimize(); }
            return;
        }
        shared.win.setOpacity(0);
        shared.win.show();
        // Ramp opacity 0→1 over ~300 ms so it fades in smoothly.
        let op = 0;
        const step = setInterval(() => {
            op = Math.min(1, op + 0.08);
            shared.win.setOpacity(op);
            if (op >= 1) clearInterval(step);
        }, 16);
        // Blur layer (needs executeJavaScript, so it runs after the page is loaded; showWindow fires
        // on app:ui-ready). Hyprland reads its own wallpaper config; Windows and GNOME use the
        // wallpaper file; anything else falls back to a software screenshot blur (X11 / Sway).
        if (_isHyprland) _applyHyprlandWallpaperBlur(shared.win);
        else if (_acrylicBackend) { /* the acrylic window is the blur; the page overlays are applied on load */ }
        else if (_desktop.includes('gnome')) {
            _applyPlatformWallpaperBlur(shared.win).then(ok => { if (!ok && shared._useSoftBlur) refreshBlurBg(); });
        } else if (shared._useSoftBlur) refreshBlurBg();
    };
    shared.win.on('move', () => {
        // Position tracking is handled by requestAnimationFrame in the renderer.
        // Only refresh the screenshot-based bg (X11 non-KDE) after drag settles.
        clearTimeout(shared._bgTimer);
        shared._bgTimer = setTimeout(refreshBlurBg, 500);
    });
    const showFallback = setTimeout(() => showWindow('fallback'), 7000);

    // True while the offline page replaces Apple Music. Chromium's error page still reports the failed
    // Apple URL, so the URL alone cannot tell the injection code to stand down.
    let offlineShown = false;

    // Offline, DNS failure, proxy down: show a page that explains it and retries by itself, instead of
    // the blank window the failed load leaves behind. The page's own load never reports back here.
    shared.win.webContents.on('did-fail-load', (_e, errorCode, errorDescription, validatedURL, isMainFrame) => {
        if (!shouldShowOffline({ errorCode, isMainFrame, validatedURL })) return;
        console.warn(`[Adam] Apple Music failed to load: ${errorDescription} (${errorCode})`);
        offlineShown = true;
        shared.win.loadFile(path.join(__dirname, 'offline.html'), { hash: offlineHash(errorCode, errorDescription) })
            .catch(e => console.error('[Adam] offline page failed:', e.message));
        clearTimeout(showFallback);
        showWindow('offline');
    });

    _onceUiReady(() => {
        clearTimeout(showFallback);
        showWindow('ui-ready');
    });
    // The page's warnings and errors always reach the log; the rest, and a terminal copy, only with debug
    // output (see DEBUG_OUTPUT). DevTools only with ADAM_DEVTOOLS.
    setupDebugLogging(shared.win);

    // Prefer bundles from resourcesPath (outside ASAR) so they can be updated
    // without repacking. Falls back to __dirname (inside ASAR) if not present.
    const _resBundle = (name) => {
        const outside = path.join(process.resourcesPath, name);
        const inside  = path.join(__dirname, name);
        return existsSync(outside) ? outside : inside;
    };
    const visionPath  = _resBundle('vision-bundle.js');
    const visionCode  = existsSync(visionPath) ? readFileSync(visionPath, 'utf8') : '';
    // engine-sse-bundle must load first — it creates window._adamEngine which
    // smart-cache and engine-playback subscribe to in their own constructors.
    const ssePath     = _resBundle('engine-sse-bundle.js');
    const sseCode     = existsSync(ssePath)    ? readFileSync(ssePath,    'utf8') : '';
    const cachePath   = _resBundle('smart-cache-bundle.js');
    const cacheCode   = existsSync(cachePath)  ? readFileSync(cachePath,  'utf8') : '';
    const enginePath  = _resBundle('engine-bundle.js');
    const engineCode  = existsSync(enginePath) ? readFileSync(enginePath, 'utf8') : '';

    // ── Early CSS via insertCSS — fires before first paint, no preload risk ──
    // webContents.insertCSS() is Electron's dedicated API for injecting CSS
    // before the page renders, unlike executeJavaScript which needs dom-ready.
    // Cleaned, not trusted: the prefs file is plain JSON on disk and these land inside a stylesheet.
    const _earlyPrefs = loadPrefs();
    const glassBlur = cleanBlur(_earlyPrefs.glassBlur);
    const glassOpacity = cleanGlassOpacity(_earlyPrefs.glassOpacity);
    const bgBlur = cleanBgBlur(_earlyPrefs.bgBlur) ?? 18;
    const earlyCss = `
        :root { --adam-glass-blur: ${glassBlur}px; --adam-glass-opacity: ${glassOpacity}; --adam-art-tint: rgba(255,255,255,0); --adam-fallback-bg: none; --adam-bg-blur: ${bgBlur}px; }
        html, body { background: transparent !important; overscroll-behavior: none !important; }
        /* Strip grey tint from alternating content sections — let album art / wallpaper show through */
        .section--alternate { background: transparent !important; }
        /* "Also available in the iTunes Store" CTA — hidden everywhere. On album and playlist pages it sits in
           a wrapper with a stable class, which holds nothing else, so that is the hook there. Elsewhere the
           button is found by the product name in its aria-label (Apple keeps "iTunes" in it in every
           language, it is not translated), and its wrapper goes too so no empty gap is left behind. */
        .tracklist-footer__native-cta-wrapper,
        button[aria-label*="iTunes"],
        [data-testid="button-base-wrapper"]:has(> button[aria-label*="iTunes"]) { display: none !important; }
        nav.navigation {
            background: rgba(255,255,255,var(--adam-glass-opacity)) !important;
            backdrop-filter: blur(var(--adam-glass-blur)) !important;
            -webkit-backdrop-filter: blur(var(--adam-glass-blur)) !important;
            border-right: 1px solid rgba(255,255,255,0.12) !important;
        }
        /* Software blur layer: two real DOM divs injected by _injectBlurLayer().
           #_adamBlurBg  — the (already blurred, see _blurredWallpaperUrl) wallpaper image,
                          prepended to body so it renders behind all app content.
           #_adamBlurTint — dark overlay on top of the blur.
           position:fixed + inset:-80px overflows the viewport to hide blur edge fringing. */
        #_adamBlurBg {
            position: fixed !important;
            inset: -80px !important;
            pointer-events: none !important;
            background-repeat: no-repeat !important;
            z-index: -1 !important;
        }
        #_adamBlurTint {
            position: fixed !important;
            inset: 0 !important;
            pointer-events: none !important;
            background: rgba(10, 10, 12, 0.25) !important;
            z-index: -1 !important;
        }
    `;

    // macOS Sonoma-style context menus.
    // Selectors discovered via DOM spy — BEM names are stable across app updates.
    // Structure: body > div.contextual-menu__overlay > amp-contextual-menu >
    //   div.contextual-menu > ul.contextual-menu__list > li.contextual-menu-item
    const contextMenuCss = `
        /* ── Context menus ──────────────────────────────────────────────── */

        /* Scrim: transparent (matches macOS — no background dim) */
        amp-contextual-menu-scrim { background: transparent !important; }
        .contextual-menu-scrim { background: transparent !important; border: none !important; }

        /* Let containers grow naturally — no clipping or scroll */
        div.contextual-menu__overlay,
        amp-contextual-menu {
            overflow: visible !important;
            max-height: none !important;
        }

        /* Menu panel — no backdrop-filter (causes 1s render stall on Linux) */
        div.contextual-menu {
            background: rgba(14, 14, 16, 0.98) !important;
            border-radius: 10px !important;
            border: 0.5px solid rgba(255, 255, 255, 0.12) !important;
            box-shadow: 0 8px 36px rgba(0,0,0,0.65), 0 2px 6px rgba(0,0,0,0.4) !important;
            padding: 5px 0 !important;
            min-width: 200px !important;
            height: auto !important;
            max-height: none !important;
            overflow: visible !important;
            scrollbar-width: none !important;
            font-family: -apple-system, "SF Pro Text", system-ui, sans-serif !important;
        }
        div.contextual-menu::-webkit-scrollbar { display: none !important; }

        /* List reset */
        ul.contextual-menu__list {
            margin: 0 !important;
            padding: 0 !important;
            list-style: none !important;
            max-height: none !important;
            overflow: visible !important;
        }
        ul.contextual-menu__list::-webkit-scrollbar { display: none !important; }

        /* Item row */
        li.contextual-menu-item {
            padding: 0 5px !important;
            margin: 0 !important;
            list-style: none !important;
            cursor: default !important;
        }

        /* Visible row content */
        span.contextual-menu-item__option-wrapper {
            display: flex !important;
            align-items: center !important;
            min-height: 26px !important;
            padding: 3px 8px 3px 10px !important;
            border-radius: 5px !important;
            font-size: 13px !important;
            color: rgba(255, 255, 255, 0.9) !important;
            cursor: default !important;
            user-select: none !important;
        }

        /* Hover highlight */
        li.contextual-menu-item:hover > span.contextual-menu-item__option-wrapper,
        li.contextual-menu-item:focus-within > span.contextual-menu-item__option-wrapper {
            background: #fc3c44 !important;
            color: #fff !important;
        }

        /* Item icon */
        span.contextual-menu-item__icon-container {
            width: 16px !important;
            min-width: 16px !important;
            height: 16px !important;
            margin-right: 9px !important;
            display: flex !important;
            align-items: center !important;
            justify-content: center !important;
            opacity: 0.75 !important;
            flex-shrink: 0 !important;
        }
        li.contextual-menu-item:hover span.contextual-menu-item__icon-container { opacity: 1 !important; }

        /* Primary text */
        span.contextual-menu-item__option-text {
            flex: 1 !important;
            white-space: nowrap !important;
            overflow: hidden !important;
            text-overflow: ellipsis !important;
        }

        /* Trailing text (shortcut / arrow / checkmark) */
        span.contextual-menu-item__option-text--after {
            margin-left: auto !important;
            padding-left: 20px !important;
            font-size: 12px !important;
            color: rgba(255, 255, 255, 0.4) !important;
            flex-shrink: 0 !important;
        }
        li.contextual-menu-item:hover span.contextual-menu-item__option-text--after {
            color: rgba(255, 255, 255, 0.65) !important;
        }

        /* Subhead item (section label, non-interactive) */
        li.contextual-menu-item.contextual-menu__subhead { pointer-events: none !important; }
        li.contextual-menu-item.contextual-menu__subhead span.contextual-menu-item__option-wrapper {
            color: rgba(235, 235, 245, 0.38) !important;
            font-size: 11px !important;
            font-weight: 600 !important;
            text-transform: uppercase !important;
            letter-spacing: 0.03em !important;
            min-height: 20px !important;
            padding-top: 6px !important;
            padding-bottom: 2px !important;
        }

        /* Group — thin separator line above each group block */
        div.contextual-menu__group {
            margin-top: 5px !important;
            padding-top: 5px !important;
            border-top: 0.5px solid rgba(255, 255, 255, 0.10) !important;
        }

        /* Group title label */
        span.contextual-menu__group-title {
            display: block !important;
            padding: 2px 14px 4px !important;
            font-size: 11px !important;
            font-weight: 600 !important;
            color: rgba(235, 235, 245, 0.38) !important;
            text-transform: uppercase !important;
            letter-spacing: 0.03em !important;
            user-select: none !important;
            pointer-events: none !important;
        }

        /* Disabled items */
        li.contextual-menu-item[aria-disabled="true"],
        li.contextual-menu-item.is-disabled {
            pointer-events: none !important;
            opacity: 0.35 !important;
        }

        /* Submenu container: keep overflow visible so border-radius/shadow stay intact.
           JS sets max-height on the inner list, not this element. */
        div.contextual-menu.contextual-menu--nested,
        div.contextual-menu.contextual-menu--in-submenu {
            overflow: visible !important;
        }

        /* Submenu list: this is what actually scrolls. JS sets max-height at runtime. */
        div.contextual-menu.contextual-menu--nested ul.contextual-menu__list,
        div.contextual-menu.contextual-menu--in-submenu ul.contextual-menu__list {
            overflow-y: auto !important;
            overflow-x: hidden !important;
            scrollbar-width: thin;
            scrollbar-color: rgba(255,255,255,0.28) transparent;
        }
        div.contextual-menu.contextual-menu--nested ul.contextual-menu__list::-webkit-scrollbar,
        div.contextual-menu.contextual-menu--in-submenu ul.contextual-menu__list::-webkit-scrollbar {
            width: 5px;
        }
        div.contextual-menu.contextual-menu--nested ul.contextual-menu__list::-webkit-scrollbar-track,
        div.contextual-menu.contextual-menu--in-submenu ul.contextual-menu__list::-webkit-scrollbar-track {
            background: transparent;
        }
        div.contextual-menu.contextual-menu--nested ul.contextual-menu__list::-webkit-scrollbar-thumb,
        div.contextual-menu.contextual-menu--in-submenu ul.contextual-menu__list::-webkit-scrollbar-thumb {
            background: rgba(255,255,255,0.28);
            border-radius: 3px;
        }
        div.contextual-menu.contextual-menu--nested ul.contextual-menu__list::-webkit-scrollbar-thumb:hover,
        div.contextual-menu.contextual-menu--in-submenu ul.contextual-menu__list::-webkit-scrollbar-thumb:hover {
            background: rgba(255,255,255,0.5);
        }

        /* ── Account/user button in nav sidebar ──────────────────────────── */
        /* Strip app's pill from the outer wrapper — button handles its own look */
        div.account-menu:not(.account-menu--expanded) {
            background: transparent !important;
            border: none !important;
            box-shadow: none !important;
            padding: 0 !important;
        }
        /* Style the actual trigger button like a proper macOS sidebar item */
        div.account-menu .contextual-menu__trigger {
            display: flex !important;
            align-items: center !important;
            width: 100% !important;
            padding: 7px 10px !important;
            border-radius: 8px !important;
            border: none !important;
            cursor: pointer !important;
            font-family: -apple-system, "SF Pro Text", system-ui, sans-serif !important;
            font-size: 13px !important;
            color: rgba(255, 255, 255, 0.88) !important;
            background: rgba(255, 255, 255, 0.07) !important;
            text-align: left !important;
        }
        div.account-menu:not(.account-menu--expanded) .contextual-menu__trigger:hover {
            background: rgba(255, 255, 255, 0.13) !important;
        }
        div.account-menu.account-menu--expanded .contextual-menu__trigger {
            background: transparent !important;
        }
        /* User avatar + name layout inside the button */
        span.user.svelte-y8jpsp {
            display: flex !important;
            align-items: center !important;
            gap: 8px !important;
            width: 100% !important;
        }
        span.user__name.svelte-y8jpsp {
            font-size: 13px !important;
            font-weight: 500 !important;
            color: rgba(255, 255, 255, 0.88) !important;
        }
        /* Expanded dropdown — same solid dark treatment as context menus */
        div.account-menu.account-menu--expanded {
            background: rgba(14, 14, 16, 0.98) !important;
            border-radius: 10px !important;
            border: 0.5px solid rgba(255, 255, 255, 0.12) !important;
            box-shadow: 0 8px 36px rgba(0,0,0,0.65), 0 2px 6px rgba(0,0,0,0.4) !important;
        }

        /* ── Search / media page vignettes ──────────────────────────────── */
        /* Nuke every gradient/ambient overlay the app may render */
        .media-page__gradient, .media-page__gradient-overlay,
        amp-ambient-video-gradient,
        [class*="ambient-gradient"], [class*="AmbientGradient"],
        [class*="gradient-overlay"], [class*="GradientOverlay"],
        [class*="page-gradient"], [class*="PageGradient"],
        [class*="hero-gradient"], [class*="HeroGradient"],
        [class*="scope-bar"]::before, [class*="scope-bar"]::after,
        [class*="search"] > [class*="gradient"] { display: none !important; background: none !important; }
        /* Search input — transparent + blur */
        [data-testid="search-input"], .search-input-wrapper {
            background: rgba(255,255,255,0.08) !important;
            backdrop-filter: blur(12px) !important;
            -webkit-backdrop-filter: blur(12px) !important;
            border: 0.5px solid rgba(255,255,255,0.15) !important;
            border-radius: 10px !important;
            box-shadow: none !important;
        }
        [data-testid="search-input"]:focus-within, .search-input-wrapper:focus-within {
            border-color: rgba(255,255,255,0.3) !important;
        }
        /* Remove auto-pink focus rings and selection highlight globally */
        :focus { outline: none !important; box-shadow: none !important; }
        ::selection { background: rgba(255,255,255,0.18) !important; color: inherit !important; }

        /* ── Bubble-tip cards (incl. "Find Concerts Nearby" card) ───────── */
        /* Static page elements: backdrop-filter is safe here (no popup jank) */
        div.bubble-tip {
            background: rgb(var(--adam-surface,0 0 0) / 0.45) !important;
            backdrop-filter: blur(32px) !important;
            -webkit-backdrop-filter: blur(32px) !important;
            border-radius: 14px !important;
            border: 0.5px solid rgb(var(--adam-ink,255 255 255) / 0.15) !important;
            box-shadow: 0 4px 24px rgba(0,0,0,0.18), 0 1px 4px rgba(0,0,0,0.12) !important;
            color: rgb(var(--adam-ink,255 255 255) / 0.9) !important;
            font-family: -apple-system, "SF Pro Text", system-ui, sans-serif !important;
            overflow: hidden !important;
        }
        div.bubble-tip__content,
        div.bubble-tip_content { background: transparent !important; padding: 12px !important; }
        h2.bubble-tip-lockup__title {
            font-size: 13px !important;
            font-weight: 600 !important;
            color: rgb(var(--adam-ink,255 255 255) / 0.95) !important;
            margin: 0 0 2px !important;
        }
        p.bubble-tip-lockup__subtitle {
            font-size: 11px !important;
            color: rgb(var(--adam-ink,255 255 255) / 0.55) !important;
            margin: 0 !important;
        }
        button.bubble-tip__close {
            background: rgb(var(--adam-ink,255 255 255) / 0.14) !important;
            border: none !important;
            border-radius: 50% !important;
            width: 20px !important; height: 20px !important;
            color: rgb(var(--adam-ink,255 255 255) / 0.7) !important;
            cursor: pointer !important;
        }
        button.bubble-tip__close:hover {
            background: rgb(var(--adam-ink,255 255 255) / 0.25) !important;
            color: rgb(var(--adam-ink,255 255 255) / 0.95) !important;
        }
        /* Action area (e.g. "Set Location" button row) */
        div.bubble-tip_action { background: transparent !important; }

        /* ── Page footer ─────────────────────────────────────────────────── */
        footer,
        .web-footer,
        .page-footer,
        [class*="web-footer"] {
            background: rgb(var(--adam-ink,255 255 255) / 0.05) !important;
            backdrop-filter: blur(20px) !important;
            -webkit-backdrop-filter: blur(20px) !important;
            border-top: 0.5px solid rgb(var(--adam-ink,255 255 255) / 0.08) !important;
        }
    `;

    // ── Centralized page lifecycle ────────────────────────────────────────────
    // Injection sequence (in order):
    //   did-start-loading → insertCSS (pre-paint glass, no flash)
    //   did-frame-finish-load → wait for body → inject vision + renderer bundles
    //   app:ui-ready IPC → fade window in
    //
    // did-frame-finish-load fires when the main frame finishes loading
    // (after did-finish-load but before sub-frames), giving us a stable
    // document to inject into without the race of dom-ready.

    // did-start-loading also fires without a new document: the earlier sheets are removed so they do not pile up.
    let earlySheets = [];
    shared.win.webContents.on('did-start-loading', () => {
        const contents = shared.win.webContents, old = earlySheets;
        earlySheets = [earlyCss, contextMenuCss].map(css => contents.insertCSS(css).catch(() => null));
        for (const sheet of old) sheet.then(key => key && contents.removeInsertedCSS(key)).catch(() => {});
    });

    let bundleInjected = false;

    async function injectBundles() {
        if (!shared.win || shared.win.isDestroyed() || offlineShown || _httpsHost(shared.win.webContents.getURL()) !== 'music.apple.com' || bundleInjected) return;
        bundleInjected = true;
        console.log('[Adam] Injecting bundles into world 0');

        // SSE must run first (creates window._adamEngine); cache+engine subscribe to it.
        // Vision is independent. Combine into one executeJavaScript call to avoid
        // 4 separate round-trips adding ~2-3s of sequential injection delay.
        const combined = [
            `window._adamEngineURL='https://127.0.0.1:${ENGINE_PORT}';`,
            sseCode    ? `try{${sseCode}}catch(e){console.error('[Adam sse]',e.message)}`    : '',
            visionCode ? `try{${visionCode}}catch(e){console.error('[Adam vision]',e.message)}` : '',
            cacheCode  ? `try{${cacheCode}}catch(e){console.error('[Adam cache]',e.name,e.message,e.stack)}`  : '',
            engineCode ? `try{${engineCode}}catch(e){console.error('[Adam engine]',e.name,e.message,e.stack)}` : '',
        ].filter(Boolean).join(';');

        await shared.win.webContents.executeJavaScript(combined)
            .catch(e => console.error('[Adam] bundle injection error:', e));

        applyPersistedViewSettings();
    }

    shared.win.webContents.on('did-frame-finish-load', injectBundles);

    // The offline page is ours, not Apple's: leave offline mode when the user (or its own retry) heads
    // back to Apple Music, and keep the glass styling above from making that page transparent.
    shared.win.webContents.on('did-start-navigation', (details) => {
        if (details?.isMainFrame && !details.isSameDocument && _httpsHost(details.url) === 'music.apple.com') offlineShown = false;
    });
    shared.win.webContents.on('did-finish-load', () => {
        if (offlineShown && shared.win.webContents.getURL().startsWith('file:')) {
            shared.win.webContents.insertCSS('html, body { background: #000 !important; }').catch(() => {});
        }
    });

    shared.win.webContents.on('did-navigate', () => {
        if (_httpsHost(shared.win.webContents.getURL()) === 'music.apple.com') bundleInjected = false;
    });

    // A link or script must not take the privileged window to a site that isn't Apple's:
    // it keeps its session and (on the Apple origin) the bridge. Apple hosts, including the
    // sign-in and authorisation subdomains, navigate freely; anything else opens in the browser.
    shared.win.webContents.on('will-navigate', (event, url) => {
        if (_navigationAllowed(url)) return;
        event.preventDefault();
        if (_httpsHost(url)) shell.openExternal(url).catch(() => {});
    });
    // will-navigate does not fire for a server redirect: an open redirect on an Apple URL would otherwise take this
    // window, with its session, to another site.
    shared.win.webContents.on('will-redirect', (event, url) => {
        if (_navigationAllowed(url)) return;
        event.preventDefault();
    });

    // While something plays, Apple's page asks before it is left (beforeunload). Electron has no dialog for that,
    // so without this handler it silently refuses every load Adam starts itself: an opened link, a reload, a retry.
    shared.win.webContents.on('will-prevent-unload', (event) => event.preventDefault());

    // Apple's sign-in and authorize pages open as real popups: MusicKit talks back to the page that
    // opened them through window.opener, which navigating the player itself would lose. Ordinary
    // music.apple.com links still load in this window.
    configureAuthPopups(shared.win.webContents, _navigationAllowed, (url) => _httpsHost(url) === 'music.apple.com');

    shared.win.webContents.on('did-navigate', () => {
        // Only show if the initial ready-signal already fired; don't interrupt the
        // first-load sequence where the window stays hidden until content is loaded.
        // A memory-maintenance reload happens while the window is hidden on purpose.
        if (shown && !shared._startHidden && !shared.win.isVisible() && !memoryMaintenance.isReloading) shared.win.show();
    });

    // ── Idle memory maintenance (see memory-maintenance.mjs) ─────────────────
    // Apple's page never releases the pages you leave, so reload it while nobody is looking.
    shared.win.webContents.on('did-finish-load', () => memoryMaintenance.pageLoaded());
    for (const ev of ['focus', 'show', 'restore']) shared.win.on(ev, () => memoryMaintenance.setActive(true));
    shared.win.on('show', () => { shared._startHidden = false; });
    for (const ev of ['blur', 'hide', 'minimize']) shared.win.on(ev, () => memoryMaintenance.setActive(false));
    memoryMaintenance.start();

    // Hide on close instead of destroying — keeps the page alive in memory so
    shared.win.on('close', (e) => {
        if (!shared.isQuitting) {
            e.preventDefault();
            shared.win.hide();
        } else removeCompositionBackdrop(shared.win);
    });

    shared.win.on('closed', () => { memoryMaintenance.stop(); shared.win = null; });

    // Windows logoff or shutdown closes the window, and the hide-on-close handler above would refuse
    // and hold the session up. Treat it as a quit, then release everything before the OS ends us.
    shared.win.on('query-end-session', () => { shared.isQuitting = true; console.log('[Adam] Windows session ending: not holding it up'); });
    shared.win.on('session-end', () => {
        shared.isQuitting = true;
        try { _storeFlushSync(); releaseResources(); console.log('[Adam] Windows session ended: state saved, resources released'); } catch (_) {}
        // The engine's stdin closes with this process, so it stops itself too.
    });
}

// The renderer's memory as the OS sees it (working set, MB), or null when it cannot be read.
function _rendererMemoryMb() {
    try {
        const pid = shared.win?.webContents?.getOSProcessId?.();
        const m = app.getAppMetrics().find(x => x.pid === pid);
        return m ? toMb(m.memory.workingSetSize) : null;
    } catch { return null; }
}

let memoryMaintenance;

// Popups opened for authentication keep their opener and session. No adamBridge is exposed to
// them (see auth-preload.cjs). A blank popup is allowed because sites open first and navigate
// second; every later navigation of a popup is gated by `allowed`. `inWindow` URLs are loaded in
// the opener's own window instead of a popup.
export function configureAuthPopups(contents, allowed, inWindow = () => false) {
    contents.setWindowOpenHandler(({ url }) => {
        if (inWindow(url)) {
            contents.loadURL(url).catch(() => {});
            return { action: 'deny' };
        }
        if (url === 'about:blank' || allowed(url)) {
            return { action: 'allow', overrideBrowserWindowOptions: {
                width: 520, height: 760, show: true, autoHideMenuBar: true,
                backgroundColor: '#1c1c1e',
                webPreferences: { preload: path.join(__dirname, 'auth-preload.cjs'), contextIsolation: true,
                    nodeIntegration: false, sandbox: _hasSandbox },
            } };
        }
        // Only open safe https:// URLs externally; drop file://, app://, etc.
        if (_httpsHost(url)) shell.openExternal(url).catch(() => {});
        return { action: 'deny' };
    });
    contents.on('did-create-window', (child) => {
        const gate = (event, url) => {
            if (url === 'about:blank' || allowed(url)) return;
            event.preventDefault();
            if (_httpsHost(url)) shell.openExternal(url).catch(() => {});
        };
        child.webContents.on('will-navigate', gate);
        child.webContents.on('will-redirect', gate);
        configureAuthPopups(child.webContents, allowed);
    });
}

// Hostname of an https:// URL, or null. Origin decisions must compare parsed
// hostnames: substring/prefix tests also accept music.apple.com.attacker.example.
export function _httpsHost(url) {
    try {
        const u = new URL(url);
        return u.protocol === 'https:' ? u.hostname : null;
    } catch { return null; }
}

// Load-time statements, run by engine-playback.js in their original order.
export function initWindow() {
    memoryMaintenance = createMemoryMaintenance({
        getWin: () => shared.win,
        rendererMb: _rendererMemoryMb,
        isPlaying: () => _lastMprisStatus === 'Playing',
        msSincePlaying: () => _lastMprisStatus === 'Playing' ? 0 : (_playStoppedAt == null ? Infinity : Date.now() - _playStoppedAt),
        onApplePage: () => !!shared.win && _httpsHost(shared.win.webContents.getURL()) === 'music.apple.com',
        // Settings, the sign-in sheet and Apple's own dialogs are all <dialog> elements.
        dialogOpen: () => (shared.win && !shared.win.isDestroyed() ? shared.win.webContents.executeJavaScript("!!document.querySelector('dialog[open]')").catch(() => true) : Promise.resolve(true)),
        // On by default; `memoryReload` = false in the store (or ADAM_MEM_RELOAD=0) turns it off.
        isEnabled: async () => process.env.ADAM_MEM_RELOAD !== '0' && (await _storeLoad()).memoryReload !== false,
        // The page reads this on load: a reload of ours keeps the Resume chip until it is used.
        markReload: async () => { const store = await _storeLoad(); store.adam_mem_reload = Date.now(); shared._storeDirty = true; await _storeFlushNow(); },
        // Make the page write its queue and position now, then give that IPC time to land.
        flushRenderer: async () => { shared.win?.webContents.send('app:flush-and-quit'); await new Promise(r => setTimeout(r, 600)); },
        reload: () => shared.win?.webContents.reload(),
        log: (m) => console.log('[Adam]', m),
    }, readConfigFromEnv());
}
