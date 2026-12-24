// App ready, shutdown and resource release.
import { default as path } from 'path';
import { unlinkSync, readdirSync } from 'fs';
import { IS_WIN } from './platform.mjs';
import { createWinIntegration } from './win-integration.mjs';
import { isLinkArg } from './deeplink.mjs';
import { writeFileAtomicSync } from './atomic-write.mjs';
import { ensurePrivateDir, isWithin } from './private-fs.mjs';
import { discordClearActivity, discordShutdown } from './ipc-discord.mjs';
import {
    app, session, Menu, nativeImage, globalShortcut, safeStorage, electronNet, CONFIG_DIR, logger,
} from './main-env.mjs';
import { STORE_FILE, _storeCache, _storeWritesPending } from './main-store.mjs';
import { linkSchemes, startup } from './main-flags.mjs';
import { _dispatchDeepLink, _gotLock } from './main-links.mjs';
import {
    loopbackPin, ENGINE_PORT, startEngine, stopEngine, FAIRPLAY_LIB64, _fairplayFetch, ensureFairPlayLibs,
} from './main-engine.mjs';
import { createWindow } from './main-window.mjs';
import { _onceUiReady, _navigationAllowed } from './main-ipc.mjs';
import { _destroyMprisPlayer, createMprisPlayer } from './main-mpris.mjs';
import { miniWin, createTray } from './main-mini.mjs';
import { _mvPathCache, serveLocalMediaRange, _stopOutputWatch, startOutputWatch } from './main-media.mjs';
import { shared } from './main-shared.mjs';

// Sync-write the encrypted store to disk, cancelling any pending timer.
// Called from before-quit so in-flight IPC writes (resume state, play counts,
// etc.) are not lost when the process exits before the deferred writeFile fires.
export function _storeFlushSync() {
    if (shared._storeFlushTimer) { clearTimeout(shared._storeFlushTimer); shared._storeFlushTimer = null; }
    // A flush still queued or running has cleared the dirty flag but not yet written: the process is about to
    // exit, so that data must be written here too.
    if ((!shared._storeDirty && _storeWritesPending === 0) || !_storeCache) return;
    try {
        ensurePrivateDir(CONFIG_DIR);
        const enc = safeStorage.isEncryptionAvailable();
        const json = JSON.stringify(_storeCache);
        writeFileAtomicSync(STORE_FILE, enc ? safeStorage.encryptString(json) : json);
        shared._storeDirty = false;
    } catch (_) {}
}

// Everything this process holds outside its own memory, released in one place so that every way out
// (tray Exit, window close, SIGINT/SIGTERM/SIGHUP, Windows logoff or shutdown, a crash) leaves nothing
// for the next start to clean up. Synchronous and idempotent: it runs from signal and crash paths too.
export let _released = false;

export function releaseResources() {
    if (_released) return;
    _released = true;
    try { globalShortcut.unregisterAll(); } catch (_) {}
    try { _stopOutputWatch?.(); } catch (_) {}
    // Presence outlives a killed process on Discord's side until it is cleared.
    try { discordShutdown(); } catch (_) {}
    if (shared._mprisRetryTimer) { clearTimeout(shared._mprisRetryTimer); shared._mprisRetryTimer = null; }
    try { _destroyMprisPlayer(); } catch (_) {} // gives the D-Bus name back
    try { shared.win?.setProgressBar?.(-1); } catch (_) {}
    try { if (miniWin && !miniWin.isDestroyed()) miniWin.destroy(); } catch (_) {}
    try { if (shared.tray) { shared.tray.destroy(); shared.tray = null; } } catch (_) {}
    // An unfinished library download must not outlive us or leave its partial file behind.
    try { _fairplayFetch?.kill('SIGTERM'); } catch (_) {}
    try {
        for (const name of readdirSync(FAIRPLAY_LIB64)) {
            if (/^\..+\.part$/.test(name)) { try { unlinkSync(path.join(FAIRPLAY_LIB64, name)); } catch (_) {} }
        }
    } catch (_) { /* no library directory yet */ }
}

// Quit through before-quit (which flushes state and stops the engine) on a signal; if that stalls,
// leave anyway. The engine notices the closed pipe and stops itself.
let _signalQuitTimer = null;

function quitOnSignal(name) {
    console.log(`[Adam] ${name}: quitting`);
    if (!_signalQuitTimer) {
        _signalQuitTimer = setTimeout(() => { _storeFlushSync(); releaseResources(); app.exit(0); }, 10_000);
        _signalQuitTimer.unref?.();
    }
    app.quit();
}

// Stop engine and mark quitting before any window closes so the close handler
// allows the window to actually be destroyed.
let quitStarted = false;

// Load-time statements, run by engine-playback.js in their original order.
export function initLifecycle() {
    app.whenReady().then(() => {
        // A second instance can reach whenReady before app.quit() finishes. Do not
        // create windows or start services after failing to acquire the lock.
        if (!_gotLock) return;
        startOutputWatch();

        // Defer MPRIS init by 1.5 s — Electron's D-Bus socket access isn't
        // reliable the instant app is ready; a short delay avoids the EPIPE
        // that fires when the auth handshake races the first property write.
        setTimeout(() => { if (!shared.mprisPlayer) shared.mprisPlayer = createMprisPlayer(); }, 1500);

        console.log('[Adam] Electron ready, process.type:', process.type);
        const s = session.fromPartition('persist:apple-music');
        // This session loads remote pages, so the default of "yes to everything" would hand a
        // compromised page the camera, microphone, location, USB and the clipboard. Deny the
        // capabilities Apple Music has no use for; everything else it asks for is still granted.
        const DENIED_PERMISSIONS = new Set([
            'media', 'geolocation', 'midi', 'midiSysex', 'hid', 'serial', 'usb', 'bluetooth',
            'display-capture', 'clipboard-read', 'idle-detection', 'fileSystem', 'window-management',
            'openExternal', 'speaker-selection',
        ]);
        // Sign-in embeds third-party storage from Apple pages, so storage access is granted to Apple
        // origins only and denied everywhere else.
        const isStorage = (perm) => perm === 'storage-access' || perm === 'top-level-storage-access';
        s.setPermissionRequestHandler((wc, perm, cb) => {
            const deny = DENIED_PERMISSIONS.has(perm) || (isStorage(perm) && !_navigationAllowed(wc?.getURL()));
            if (deny) console.warn(`[Adam] denied permission request: ${perm}`);
            cb(!deny);
        });
        s.setPermissionCheckHandler((wc, perm, origin) => {
            if (isStorage(perm)) return _navigationAllowed(origin) && _navigationAllowed(wc?.getURL());
            return !DENIED_PERMISSIONS.has(perm);
        });

        // Trust the engine's self-signed loopback cert so <video src="https://127.0.0.1:PORT/…">
        // loads. This lets MV video use a real HTTPS origin → Chrome's native, reliable
        // byte-range seeking (the custom adam-video:// protocol has a Chromium seek bug on
        // Linux, electron#38749). Scoped strictly to 127.0.0.1: every other host falls
        // through to Chromium's default verification (return -3).
        s.setCertificateVerifyProc((request, callback) => {
            if (request.hostname !== '127.0.0.1') { callback(-3); return; } // Chromium's default verification for everything else
            // Only the engine's own certificate (pinned by fingerprint, see loopback-pin.mjs), not any certificate on the loopback interface.
            loopbackPin.accepts(request.certificate?.data).then((ok) => {
                if (!ok) console.warn('[Adam] refused a loopback certificate that is not the engine\'s');
                callback(ok ? 0 : -2);
            }, () => callback(-2));
        });

        // Proxy adam-video://localhost/<path> → http://127.0.0.1:ENGINE_PORT/<path>.
        // Must be registered on the Apple Music session (not defaultSession) since the
        // BrowserWindow uses persist:apple-music. Range headers pass through so the
        // browser's native byte-range seeking works on cached video replays.
        s.protocol.handle('adam-video', async (request) => {
            try {
                const u = new URL(request.url);
                const engineUrl = `https://127.0.0.1:${ENGINE_PORT}${u.pathname}${u.search}`;

                // For a committed cache file, serve it DIRECTLY from disk with proper
                // Range → 206 handling. Proxying byte ranges through electronNet.fetch
                // mangles Range semantics for <video> (Chrome reports
                // MEDIA_ERR_SRC_NOT_SUPPORTED, code=4) — the engine's 206 does not
                // survive the fetch round-trip. Reading the local file ourselves is the
                // known-good pattern for seekable media over a custom protocol.
                const reqRange = request.headers.get('range');
                if (u.pathname.endsWith('/video-dl')) {
                    // Once we know the on-disk faststart path for this session, cache it
                    // and serve every subsequent range request straight from disk — no
                    // per-request info round-trip to the engine (that latency starves
                    // Chrome's buffer during seeking → stalls → PIPELINE_ERROR_READ).
                    let cachedPath = _mvPathCache.get(u.pathname);
                    if (!cachedPath) {
                        const info = await electronNet.fetch(engineUrl + '-info')
                            .then(r => r.ok ? r.json() : null).catch(e => { console.error(`[adam-video] info fetch err=${e.message}`); return null; });
                        if (info && info.cached && info.path && isWithin(path.join(app.getPath('cache'), 'adam'), info.path)) {
                            cachedPath = info.path;
                            _mvPathCache.set(u.pathname, cachedPath);
                            // One entry per video watched; keep the newest 200 (a Map iterates oldest first).
                            if (_mvPathCache.size > 200) _mvPathCache.delete(_mvPathCache.keys().next().value);
                            console.log(`[adam-video] resolved path for ${u.pathname} → ${cachedPath}`);
                        } else {
                            console.log(`[adam-video] not cached yet (preparing) → 503`);
                        }
                    }
                    if (cachedPath) {
                        const local = serveLocalMediaRange(cachedPath, reqRange, request.method);
                        // The file is gone (evicted, cleared): forget the path so the next request asks the engine again.
                        if (local.status === 404) _mvPathCache.delete(u.pathname);
                        return local;
                    }
                    // Not cached yet → fall through to the streaming proxy (returns 503).
                }

                const headers = {};
                for (const [k, v] of request.headers) headers[k] = v;
                const upstream = await electronNet.fetch(engineUrl, { method: request.method, headers });
                console.log(`[adam-video] proxy upstream status=${upstream.status} ct=${upstream.headers.get('content-type')} cl=${upstream.headers.get('content-length')} cr=${upstream.headers.get('content-range')}`);
                return upstream;
            } catch (e) {
                return new Response(`engine proxy error: ${e.message}`, { status: 502 });
            }
        });

        // The 256 MB cache cap is set at the top of this file, before the session is created.
        s.getCacheSize().then(size =>
            console.log('[Adam] Cache size:', Math.round(size / 1024 / 1024) + ' MB'));

        // ── Response header overrides ─────────────────────────────────────────────
        // Two jobs in one hook (single hook per session):
        //   1. Strip CSP so our injected bundles run without restrictions.
        //   2. Override cache headers so Chromium stores assets across restarts.
        //
        // Why aggressive image caching is safe:
        //   mzstatic.com URLs are content-addressed — the image hash is part of
        //   the path, so a given URL always returns the same bytes. Apple often
        //   sends Cache-Control: no-store on these (probably for analytics), which
        //   forces a full re-download every session. We flip that to 7 days.
        //
        // Why JS/CSS caching is safe:
        //   music.apple.com static bundles are fingerprinted (e.g. main.abc123.js).
        //   Extending their cache lifetime from Apple's conservative value to 24 h
        //   avoids re-validating ~80 MB of bundles on every launch.
        s.webRequest.onHeadersReceived((details, callback) => {
            const h = details.responseHeaders ?? {};

            // 1. Strip CSP
            for (const name of Object.keys(h)) {
                if (/^content-security-policy(-report-only)?$/i.test(name)) delete h[name];
            }

            // 2. Cache override
            const url = details.url || '';

            if (/mzstatic\.com/i.test(url)) {
                // Album art, artist photos — all URLs are content-addressed (hash in path).
                // Only extend the cache if Apple's own max-age is shorter than our target.
                // Never shorten a good value (album art already ships with ~187-day max-age).
                const MIN_GOOD = 7 * 24 * 3600; // 7 days in seconds
                const rawCC = (h['cache-control'] || h['Cache-Control'] || [''])[0];
                const m = rawCC.match(/max-age=(\d+)/i);
                const currentMaxAge = m ? parseInt(m[1], 10) : 0;

                if (currentMaxAge < MIN_GOOD) {
                    // Extend: replace the short/missing directive.
                    // `immutable` is safe because URLs are content-addressed.
                    h['cache-control'] = [`public, max-age=${MIN_GOOD}, immutable`];
                    delete h['Cache-Control'];
                    delete h['pragma'];
                    delete h['Pragma'];
                    delete h['expires'];
                    delete h['Expires'];
                }
                // If currentMaxAge >= MIN_GOOD, leave Apple's headers untouched.
            } else if (/music\.apple\.com/i.test(url) &&
                       /\.(js|mjs|css|woff2?|ttf|otf|eot|svg|png|jpg|jpeg|webp|avif|gif)(\?|$)/i.test(url)) {
                // Fingerprinted static assets — safe to cache for 24 h.
                // Only override if Apple is preventing caching (no-store / no-cache / max-age=0).
                const cc = (h['cache-control'] || h['Cache-Control'] || [''])[0];
                if (!cc || /no-store|no-cache|max-age=0/i.test(cc)) {
                    h['cache-control'] = ['public, max-age=86400'];
                    delete h['Cache-Control'];
                    delete h['pragma'];
                    delete h['Pragma'];
                }
            }

            callback({ cancel: false, responseHeaders: h });
        });

        Menu.setApplicationMenu(null);
        linkSchemes.apply(); // claim the Apple Music schemes the user turned on (none by default)
        try { startup.apply(); } catch (e) { console.warn('[Adam] startup entry check failed:', e.message); }
        if (IS_WIN) {
            shared.winIntegration = createWinIntegration({
                app, getWin: () => shared.win, nativeImage,
                sendCmd: (c) => shared.win?.webContents.send('mpris:cmd', c),
            });
        }
        // Start the engine before building the window so its startup overlaps the window's
        // instead of following it. engine-playback.js checks reachability and falls back to
        // the Apple CDN if the engine isn't running, so a missing binary is not fatal.
        startEngine();
        createWindow();
        if (shared.winIntegration) {
            shared.winIntegration.init();
            shared.win.on('show', () => shared.winIntegration.refresh());
        }
        createTray();

        // Global media key shortcuts — catches Bluetooth AVRCP play/pause/next/prev
        // which arrive as kernel input events (KEY_PLAYPAUSE etc.) regardless of focus.
        const sendMediaCmd = (cmd) => shared.win?.webContents.send('mpris:cmd', cmd);
        const _mkShortcuts = [
            ['MediaPlayPause',    () => sendMediaCmd('playpause')],
            ['MediaNextTrack',    () => sendMediaCmd('next')],
            ['MediaPreviousTrack',() => sendMediaCmd('previous')],
            ['MediaStop',         () => sendMediaCmd('pause')],
        ];
        // Windows routes hardware media keys through the SMTC session (win-integration.mjs); a global
        // shortcut on top would deliver every key press twice and cancel itself out.
        if (!IS_WIN) for (const [key, fn] of _mkShortcuts) {
            if (!globalShortcut.register(key, fn))
                console.warn('[Adam] media key shortcut already taken by another app:', key);
        }

        ensureFairPlayLibs();

        // Cold-start deep link: if Adam was launched with a URL argument (e.g. from
        // xdg-open or a browser "Open in Adam" prompt), dispatch it after the window
        // is ready. The renderer registers its adam:open listener inside waitForMusicKit,
        // so we defer until ui-ready has fired (listener installed in main.mjs).
        const coldUrl = process.argv.find(isLinkArg);
        if (coldUrl) {
            _onceUiReady(() => {
                // Give MusicKit ~2 s to fully initialise after ui-ready before
                // dispatching the navigation so mk.setQueue() has a valid instance.
                setTimeout(() => _dispatchDeepLink(coldUrl), 2000);
            });
        }
    });

    for (const sig of IS_WIN ? ['SIGINT', 'SIGTERM', 'SIGHUP', 'SIGBREAK'] : ['SIGINT', 'SIGTERM', 'SIGHUP']) {
        process.on(sig, () => quitOnSignal(sig));
    }

    app.on('before-quit', (e) => {
        // A second request (Ctrl-C twice, tray Exit twice) must wait for the cleanup already running.
        if (quitStarted) { e.preventDefault(); return; }
        if (shared.isQuitting) return; // the OS is ending the session: do not hold it up
        e.preventDefault();
        quitStarted = true;
        shared.isQuitting = true;
        void logger.flush();
        // Ask the renderer to flush its in-memory resume state to IPC immediately.
        // We then wait 300ms for the IPC round-trip + store update to land before
        // sync-writing to disk and really quitting.
        try { shared.win?.webContents?.send('app:flush-and-quit'); } catch (_) {}
        globalShortcut.unregisterAll();
        try { discordClearActivity(); } catch (_) {} // written now, flushed during the delay below
        setTimeout(async () => {
            _storeFlushSync();
            // Bound the cookie flush: a stalled promise must not hold the quit open.
            const part = session.fromPartition('persist:apple-music');
            part.flushStorageData();
            await Promise.race([part.cookies.flushStore().catch(() => {}), new Promise(r => setTimeout(r, 3000))]);
            await stopEngine();
            releaseResources();
            await Promise.race([logger.close(), new Promise(r => setTimeout(r, 1000))]);
            // Cleanup is complete: the web player's unload handlers must not be able to veto the quit
            // and leave a window open with a stopped engine.
            app.exit(0);
        }, 300);
    });

    // window-all-closed fires only when all windows are destroyed (not hidden).
    // On Linux Electron would quit automatically here, but we override it so the
    // hidden-window tray pattern works. The actual quit is already in progress
    // (triggered by app.quit() from the tray or SIGINT), so do nothing.
    app.on('window-all-closed', () => {});
}
