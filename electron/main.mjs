import * as electronMain from 'electron/main';
const { app, BrowserWindow, ipcMain, session, shell, Menu, Tray, nativeImage, desktopCapturer, dialog, globalShortcut, screen, nativeTheme, safeStorage, protocol, net: electronNet } = electronMain;
import { spawn, spawnSync, execFileSync, execFile } from 'child_process';
import { createEngineLifecycle, recoverOrphanEngine, isPortFree } from './engine-lifecycle.mjs';
import { createMemoryMaintenance, readConfigFromEnv, toMb } from './memory-maintenance.mjs';
import { createLogger, installConsoleTee, createLineAssembler, createCrashLoopGuard, CRASH_REASONS } from './logfile.mjs';
import { readBuildInfo } from './diagnostics.mjs';

// Suppress EPIPE so a closed terminal pipe doesn't crash the main process.
// A terminal that goes away (closed window, SSH drop) surfaces as EPIPE or EIO.
process.stdout.on('error', (e) => { if (!['EPIPE', 'EIO'].includes(e.code)) throw e; });
process.stderr.on('error', (e) => { if (!['EPIPE', 'EIO'].includes(e.code)) throw e; });


import { createRequire } from 'module';
import { fileURLToPath } from 'url';
import path from 'path';
import { readFileSync, existsSync, statSync, readFileSync as readFile, unlinkSync, createReadStream, readdirSync, cpSync, copyFileSync } from 'fs';
import { readFile as readFileAsync } from 'fs/promises';
import os from 'os';
import { isatty } from 'tty';
import { hasSessionBus, mprisRetryDelay, IS_WIN, IS_LINUX, configRoot, resolveEngineBin, engineBinCandidates, engineLibEnv, yamlStr, migrateLegacyConfig, migrateStoreKeys } from './platform.mjs';
import { createWinIntegration, APP_USER_MODEL_ID } from './win-integration.mjs';
import { listOutputs, watchOutput } from './audio-outputs.mjs';
import { buildBackup, parseBackup } from './settings-backup.mjs';
import { parseLink, isLinkArg, playsOnOpen, intentPageUrl, storefrontOf, withStorefront } from './deeplink.mjs';
import { createLinkSchemeManager } from './link-schemes.mjs';
import { createStartupManager } from './startup.mjs';
import { detectTrayHost, trayAdvice, parseOsRelease } from './tray.mjs';
import { purgeTargets, purgeUserData } from './purge.mjs';
import { resolveThemeMode } from './theme-mode.mjs';
import { defaultPalette, migrateThemePrefs, sanitizePalette, isSafeColor, resolveAppearance, paletteForAppearance, APPEARANCE_BASE } from './theme-presets.mjs';
import { writeFileAtomicSync, writeFileAtomic } from './atomic-write.mjs';
import { ensurePrivateDir, isWithin } from './private-fs.mjs';
import { parseByteRange } from './range.mjs';
import { shouldShowOffline, offlineHash } from './load-failure.mjs';
import { runCleanupThrottled, cleanupCache } from './config-cleanup.mjs';
import { gnomeWallpaperPath } from './wallpaper.mjs';
import { acrylicBackend, normalizeAcrylic, acrylicOverlayScript } from './acrylic.mjs';
import https from 'https';
import { autoAuthenticate } from './drm-autoauth.mjs';
import { sealLocal, openLocal } from './local-secret.mjs';
import { fetchFairPlayLibs, fairPlayLibsComplete } from './fairplay-fetch.mjs';
import { resolveEngineLibs, describeMissing } from './runtime-deps.mjs';
import { setCompositionBackdrop, setNativeCaptionDrag, removeCompositionBackdrop } from './composition-backdrop.mjs';
import { cleanZoom, cleanBgBlur } from './src/engine/view-limits.js';
import { cleanBlur, cleanGlassOpacity, artNavAlpha } from './src/engine/sidebar-glass.js';
import { registerThemeIpc } from './ipc-theme.mjs';
import { registerEqIpc } from './ipc-eq.mjs';
import { registerViewIpc } from './ipc-view.mjs';
import { registerStoreIpc } from './ipc-store.mjs';
import { registerMiniplayerIpc } from './ipc-miniplayer.mjs';
import { registerDrmIpc } from './ipc-drm.mjs';
import { registerDiscordIpc, discordClearActivity, discordShutdown } from './ipc-discord.mjs';
import { registerAppRestartIpc, registerAppAuthStateIpc, registerAppOpenExternalIpc } from './ipc-app.mjs';
import { registerLastfmIpc } from './ipc-lastfm.mjs';
import { registerListenBrainzIpc } from './ipc-listenbrainz.mjs';
import { registerMprisIpc } from './ipc-mpris.mjs';
import { registerMiscIpc } from './ipc-misc.mjs';
import { registerTelemetryIpc } from './ipc-telemetry.mjs';
import { registerWipeIpc } from './ipc-wipe.mjs';
import { registerIdentityIpc } from './ipc-identity.mjs';
import { createLoopbackPin, readFingerprintFile, readPemFile, FINGERPRINT_FILE, PEM_FILE } from './loopback-pin.mjs';
import { onceFromSender } from './once-from-sender.mjs';

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));

// ── Persistence ──────────────────────────────────────────────────────────────
// %APPDATA% on Windows; ~/.config elsewhere (or the Flatpak's own XDG_CONFIG_HOME). See platform.mjs.
const CONFIG_DIR = migrateLegacyConfig(configRoot(), 'adam');
const PREF_FILE  = path.join(CONFIG_DIR, 'electron-prefs.json');

// The rolling diagnostic log starts before anything else (engine preparation, window, DRM), so a failure
// in any of them is diagnosable. It is always on, started from a launcher or a terminal: records are
// sanitized as they are written. Everything printed with console.* reaches it through the shared tee.
const BUILD_INFO = readBuildInfo(__dirname, { packaged: app.isPackaged, version: app.getVersion() });
const logger = createLogger({
    dir: path.join(CONFIG_DIR, 'logs'),
    meta: { version: BUILD_INFO.version, channel: BUILD_INFO.channel },
});
installConsoleTee(logger);

// Chromium's profile lives in its own subfolder so it doesn't mix with our prefs/drm data. This must
// run before the app is ready (and before the single-instance lock): set later, part of the profile
// had already been created at the config root, leaving two half-used copies.
app.setPath('userData', path.join(CONFIG_DIR, 'electron-session'));
// Cap the HTTP cache at 256 MB. Chromium reads this once, while it sets up the cache, so it has to be
// on the command line before the session exists; appended after ready it did nothing and the cache
// grew without bound (hundreds of MB past the cap).
app.commandLine.appendSwitch('disk-cache-size', String(256 * 1024 * 1024));

function loadPrefs() {
    try { return JSON.parse(readFile(PREF_FILE, 'utf8')); } catch (e) {
        // A missing file is a fresh install. Anything else (a locked or corrupt file) is kept once beside the original,
        // because the next save writes a file holding only what that save changed.
        if (e?.code !== 'ENOENT') { try { if (!existsSync(`${PREF_FILE}.unreadable`)) copyFileSync(PREF_FILE, `${PREF_FILE}.unreadable`); } catch { /* nothing to keep */ } }
        return {};
    }
}
function savePrefs(p) {
    ensurePrivateDir(CONFIG_DIR);
    writeFileAtomicSync(PREF_FILE, JSON.stringify(p, null, 2));
}

// ── Encrypted store ───────────────────────────────────────────────────────────
// Per-key AES-256-GCM encryption via Electron safeStorage (OS keyring / DPAPI).
// Falls back to plaintext in the same file if safeStorage is unavailable.
const STORE_FILE = path.join(CONFIG_DIR, 'adam-store.enc');
let _storeCache = null;    // in-memory cache to avoid race on rapid writes
let _storeDirty = false;
let _storeFlushTimer = null;

// One load in flight at a time: the page fires many store reads at start-up, and two overlapping loads would each
// install their own object, so a write made to the first one was lost when the second replaced it.
let _storeLoading = null;
function _storeLoad() {
    if (_storeCache) return Promise.resolve(_storeCache);
    _storeLoading ??= (async () => {
        try {
            const raw = await readFileAsync(STORE_FILE);
            const enc = safeStorage.isEncryptionAvailable();
            _storeCache = enc
                ? JSON.parse(safeStorage.decryptString(raw))
                : JSON.parse(raw.toString('utf8'));
            if (migrateStoreKeys(_storeCache)) { _storeDirty = true; _storeFlush(); }
        } catch (e) {
            _storeCache = {};
            // A file that exists but cannot be read (the keyring not unlocked yet, a torn write) would be replaced by the
            // empty store on the next flush. Keep the first copy aside so the history is recoverable.
            if (e?.code !== 'ENOENT') {
                try { if (!existsSync(`${STORE_FILE}.unreadable`)) copyFileSync(STORE_FILE, `${STORE_FILE}.unreadable`); } catch { /* nothing to keep */ }
            }
        }
        return _storeCache;
    })().finally(() => { _storeLoading = null; });
    return _storeLoading;
}

let _storeWrite = Promise.resolve(); // serialises flushes: two overlapping writes must not interleave
let _storeWritesPending = 0;         // flushes queued or running: their data is not on disk yet even though _storeDirty is false
// _storeFlushNow writes the store now and resolves to whether that write succeeded.
function _storeFlushNow() {
    if (_storeFlushTimer) { clearTimeout(_storeFlushTimer); _storeFlushTimer = null; }
    let ok = false;
    _storeWritesPending++;
    _storeWrite = _storeWrite.then(async () => {
        try {
            if (!_storeCache) { ok = true; return; }
            ensurePrivateDir(CONFIG_DIR);
            const enc = safeStorage.isEncryptionAvailable();
            const json = JSON.stringify(_storeCache);
            await writeFileAtomic(STORE_FILE, enc ? safeStorage.encryptString(json) : json);
            _storeDirty = false;
            ok = true;
        } catch (e) {
            _storeDirty = true;
            console.warn('[Adam] store flush failed:', e.message);
        } finally { _storeWritesPending--; }
    });
    return _storeWrite.then(() => ok);
}
function _storeFlush() {
    if (_storeFlushTimer) return;
    _storeFlushTimer = setTimeout(() => {
        _storeFlushTimer = null;
        if (!_storeDirty || !_storeCache) return;
        _storeDirty = false;
        _storeWritesPending++;
        _storeWrite = _storeWrite.then(async () => {
            try {
                ensurePrivateDir(CONFIG_DIR);
                const enc = safeStorage.isEncryptionAvailable();
                const json = JSON.stringify(_storeCache); // latest state when this step runs
                await writeFileAtomic(STORE_FILE, enc ? safeStorage.encryptString(json) : json);
            } catch (e) {
                _storeDirty = true; // keep the change; the next flush retries
                console.warn('[Adam] store flush failed:', e.message);
            } finally { _storeWritesPending--; }
        });
    }, 200);
}
// Convenience for IPC handlers (store:write, lastfm/lb/drm credential writes): the usual
// "mark dirty, flush debounced" pair in one call.
function _storeDirtyFlush() { _storeDirty = true; _storeFlush(); }

// ── Chromium flags ──────────────────────────────────────────────────────────
if (IS_WIN) app.setAppUserModelId(APP_USER_MODEL_ID); // taskbar grouping, toasts and SMTC identity
if (IS_LINUX) {
// Opt-in (Settings → Display → Reduce animations): Chromium's reduced-motion preference makes the
// web player show still artwork instead of animated backgrounds.
if (loadPrefs().reduceMotion === true) app.commandLine.appendSwitch('force-prefers-reduced-motion');
app.commandLine.appendSwitch('ozone-platform-hint', 'auto');
app.commandLine.appendSwitch('enable-features',
    'UseOzonePlatform,WaylandWindowDecorations,' +
    // Hardware H.264 decode for MV video. MV runs on the native <video src> path
    // (and optionally WebCodecs), never MSE video — so the Chrome 138 VA-API→
    // FFmpeg mid-stream fallback that surfaced as CHUNK_DEMUXER_ERROR on MSE
    // cannot occur here (no ChunkDemuxer). MSE carries only AAC audio, which a
    // video decoder never touches. Cuts RAM+CPU vs software decode.
    'VaapiVideoDecoder,VaapiVideoDecodeLinuxGL,AcceleratedVideoDecodeLinuxGL');
// Linux blocklists VA-API decode on many driver/compositor combos; without this
// the enable-features above is silently ignored.
app.commandLine.appendSwitch('ignore-gpu-blocklist');
// MediaSessionService: Chromium's built-in MPRIS implementation runs on the
// same D-Bus session bus. When it tears down (e.g. on navigation), it disrupts
// the dbus-next socket that mpris-service owns → EPIPE on every property write.
// AudioServiceOutOfProcess: keep audio in-process so PulseAudio stream identity
// matches the desktop name we set.
app.commandLine.appendSwitch('disable-features',
    'ExplicitSync,MediaSessionService,AudioServiceOutOfProcess');
app.setDesktopName('adam.desktop');
}
app.commandLine.appendSwitch('enable-gpu-rasterization');
// Music player: allow audio.play() without a live user gesture. Without this,
// _nativePlay() called from the async canplay handler is blocked by Chromium's
// autoplay policy when the engine takes >5 s to start streaming.
app.commandLine.appendSwitch('autoplay-policy', 'no-user-gesture-required');
// Smooth pixel-level scroll animation for mouse wheel (matches trackpad feel).
app.commandLine.appendSwitch('enable-smooth-scrolling');
// Chromium flag required for transparent windows on Linux.
// Hyprland/KWin handle the compositor-level blur-behind on the desktop
// side; Chromium just needs to render RGBA frames correctly.
if (IS_LINUX) app.commandLine.appendSwitch('enable-transparent-visuals');
// Sandbox detection: requires both unprivileged user namespaces AND a non-FUSE
// root. AppImages use FUSE mounts that break the zygote sandbox startup even
// when namespaces work, so we disable it whenever APPIMAGE is set.
let _hasSandbox = IS_LINUX ? !process.env.APPIMAGE : true;
if (IS_LINUX) {
    try { execFileSync('unshare', ['--user', '--pid', 'true'], { stdio: 'ignore' }); }
    catch { _hasSandbox = false; app.commandLine.appendSwitch('no-sandbox'); }
}

let win    = null;
let tray   = null;
const linkSchemes = createLinkSchemeManager({ app, loadPrefs, savePrefs });
const startup = createStartupManager({ app, shell, loadPrefs, savePrefs });

// Is a tray icon going to show? (Linux: a StatusNotifier host on the session bus; see tray.mjs.) Cached for a few
// seconds: Settings asks when it opens, and the start-hidden check asks once.
let _trayCache = null, _trayAt = 0;
function trayInfo() {
    if (!IS_LINUX) return { likely: true, host: 'present', message: '', packageName: '', command: '', enable: '', relogin: false };
    if (_trayCache && Date.now() - _trayAt < 5000) return _trayCache;
    const run = (cmd, args) => {
        const r = spawnSync(cmd, args, { encoding: 'utf8', timeout: 3000 });
        return { status: r.status, stdout: r.stdout || '', stderr: r.stderr || '', error: r.error || null };
    };
    let osRelease = { id: '', like: [] };
    try { osRelease = parseOsRelease(readFileSync('/etc/os-release', 'utf8')); } catch { /* not a distribution with one */ }
    _trayCache = trayAdvice({ env: process.env, hasWatcher: detectTrayHost(run), osRelease });
    _trayAt = Date.now();
    return _trayCache;
}
// Windows blur theme uses the local Composition Gaussian backend on both supported Windows versions.
const _acrylicBackend = !IS_WIN ? null
    : acrylicBackend(os.release());
const _acrylicSettings = () => normalizeAcrylic(loadPrefs().winAcrylic, _acrylicBackend?.materials);
// Windows window/taskbar icon when running from source: a packaged build's icon is stamped into adam.exe by the installer.
const _devWindowIcon = IS_WIN && !app.isPackaged ? { icon: path.join(__dirname, 'icon.ico') } : {};
if (_acrylicBackend) nativeTheme.on('updated', () => {
    if (_acrylicSettings().theme === 'system') _applyAcrylic();
});
nativeTheme.on('updated', () => { const a = loadPrefs().themeAppearance; if (a === 'system' || (a !== 'light' && a !== 'dark')) applyThemeMode(); });
let winIntegration = null; // Windows only: SMTC, taskbar buttons, jump list, login item
let _startHidden = process.argv.includes('--hidden'); // cleared once the window is shown on purpose (tray, second launch, link)
let isQuitting = false;

// ── Deep link handling ────────────────────────────────────────────────────────
// Links arrive as adam://…, music://… and the other Apple Music schemes the user opted into
// (Settings → Links), or as music.apple.com URLs passed on the command line. deeplink.mjs
// turns them into either a play/open intent for the page or a music.apple.com page to load.
const _UNSUPPORTED_LINK_TEXT = {
    podcast: ['Podcast subscriptions are not supported', 'Adam is an Apple Music client and cannot subscribe to podcast feeds (itpc:// links).'],
    daap:    ['Shared iTunes libraries are not supported', 'Adam cannot connect to iTunes library shares (daap:// links).'],
};

function _dispatchDeepLink(raw) {
    const link = parseLink(raw);
    if (!link) return;
    console.log('[Adam] deep link:', link);
    if (win) {
        if (win.isMinimized()) win.restore();
        win.show();
        win.focus();
    }
    if (link.kind === 'intent') {
        // Playing needs a signed-in account and only adam://play and adam://<type>/<id> ask for it; any other link
        // opens the item's page.
        if (_signedIn && playsOnOpen(raw)) win?.webContents.send('adam:open', link.intent);
        else if (win) {
            const page = intentPageUrl(link.intent, storefrontOf(win.webContents.getURL()));
            if (_navigationAllowed(page)) win.loadURL(page);
        }
    } else if (link.kind === 'navigate') {
        // A link that named no country keeps the one the window is on, so Apple does not offer to switch country.
        const url = link.storefrontDefaulted && win ? withStorefront(link.url, storefrontOf(win.webContents.getURL())) : link.url;
        if (win && _navigationAllowed(url)) win.loadURL(url);
    } else if (link.kind === 'unsupported') {
        const [title, detail] = _UNSUPPORTED_LINK_TEXT[link.reason] || ['This link is not supported', `Adam cannot open ${link.scheme}:// links.`];
        dialog.showMessageBox(win && !win.isDestroyed() ? win : undefined, { type: 'info', title: 'Adam', message: title, detail });
    }
}

// Register the custom adam:// URI scheme so `xdg-open adam://song/123` opens Adam. The optional Apple
// Music schemes are registered separately, per the user's choices (linkSchemes below).
if (process.defaultApp && process.argv[1]) app.setAsDefaultProtocolClient('adam', process.execPath, [path.resolve(process.argv[1])]);
else app.setAsDefaultProtocolClient('adam');

// `adam --purge-data`: switch off launch at login and the claimed link types, then delete every folder Adam keeps for
// this user (purge.mjs). Refused while Adam is running, since its files are in use.
if (process.argv.includes('--purge-data')) {
    if (!app.requestSingleInstanceLock()) {
        console.error('Adam is running. Close it, then run this again.');
        app.exit(1);
    } else {
        try { startup.set('launchAtLogin', false); } catch (e) { console.warn('[Adam] launch at login not switched off:', e.message); }
        try { for (const s of linkSchemes.selection()) linkSchemes.set(s, false); } catch (e) { console.warn('[Adam] link types not released:', e.message); }
        const removed = purgeUserData(purgeTargets());
        console.log(removed.length ? `Removed:\n${removed.map((d) => '  ' + d).join('\n')}` : 'Nothing to remove.');
        app.exit(0);
    }
}

// Single-instance lock: if a second instance opens (e.g. user clicked a link
// while Adam is already running), forward the URL to the existing instance.
const _gotLock = app.requestSingleInstanceLock();
if (!_gotLock) {
    // This is the second instance — it will exit immediately. The first instance
    // handles the URL via the second-instance event below.
    app.quit();
}
if (_gotLock) {
    // Housekeeping before Chromium opens its caches: remove what earlier versions left behind and keep
    // regenerable data inside its budget. Throttled to once a day; never fatal.
    try {
        const r = runCleanupThrottled(CONFIG_DIR, { log: (m) => console.log('[Adam cleanup]', m) });
        if (r) cleanupCache(path.join(app.getPath('cache'), 'adam'), { log: (m) => console.log('[Adam cleanup]', m) });
        if (r && r.removed) console.log(`[Adam cleanup] freed ${(r.bytes / 1048576).toFixed(1)} MB (${r.removed} items)`);
    } catch (e) { console.warn('[Adam cleanup] skipped:', e.message); }
}
app.on('second-instance', (_e, argv) => {
    if (winIntegration?.handleArgv(argv)) return; // jump-list transport command
    // Another autostart launch (--hidden) is not a request to show the window, only a duplicate to ignore.
    if (argv.includes('--hidden') && !argv.some(isLinkArg)) return;
    // The clicked link is one of the arguments (xdg-open and the OS pass it on the command line).
    const url = argv.find(isLinkArg);
    if (url) _dispatchDeepLink(url);
    else if (win) { if (win.isMinimized()) win.restore(); if (!win.isVisible()) win.show(); win.focus(); } // show: it may have been started hidden
});

// ── Engine API server ─────────────────────────────────────────────────────────
// The engine binary decrypts Apple Music streams and exposes them as plain
// AAC/H.264 fMP4 over HTTP so the renderer can pipe them into a MediaSource.
//
// Binary resolution order:
//  1. ADAM_ENGINE_BIN environment variable (manual override / CI)
//  2. <resources>/engine  (packaged Electron — app.isPackaged)
//  3. dist/resources/engine  (dev: electron . from electron/ dir)
//  ADAM_ENGINE_IMPL=rust picks engine-rs[.exe] in the same two places (below ADAM_ENGINE_BIN in precedence).
const _engineBinArgs = { packaged: app.isPackaged, resourcesPath: process.resourcesPath, devDir: path.join(__dirname, 'dist', 'resources'), exists: existsSync };
const ENGINE_BIN  = resolveEngineBin(_engineBinArgs);

// Bundled VLC libs shipped alongside the engine binary so a system VLC
// upgrade/removal can't break audio playback.
const _vlcPkgDir  = path.join(process.resourcesPath, 'vlc');
const _vlcDevDir  = path.join(__dirname, 'dist', 'resources', 'vlc');
const _vlcDir     = app.isPackaged ? _vlcPkgDir : (existsSync(_vlcDevDir) ? _vlcDevDir : _vlcPkgDir);

// Prebuilt minimal FFmpeg (third_party/ffmpeg on Linux, third_party/ffmpeg-win on Windows): its binary does
// the engine's music-video remux and export work (the engine finds "ffmpeg" on PATH), and on Linux its
// libraries are the ones VLC's libavcodec plugin loads. Bundled so no package depends on the host's FFmpeg.
const _ffDir = app.isPackaged ? path.join(process.resourcesPath, 'ffmpeg')
                              : path.join(__dirname, '..', 'third_party', IS_WIN ? 'ffmpeg-win' : 'ffmpeg');

const ENGINE_DATA_DIR = path.join(CONFIG_DIR, 'engine-data');
const loopbackPin = createLoopbackPin({
    readFingerprint: () => readFingerprintFile(ENGINE_DATA_DIR),
    readPem: () => readPemFile(ENGINE_DATA_DIR),
});
const EXPORT_PICKED_FILE = path.join(CONFIG_DIR, 'export-folders.txt');
const ENGINE_PORT = 20025;

// Debug output (verbose renderer logging in the terminal and in the log) is on whenever the app was
// started from a terminal, where someone can read it, or with ADAM_DEBUG=1. The log file itself is
// always on (see logger above); this only decides how chatty the page is. There is no setting for it.
const DEBUG_OUTPUT = process.env.ADAM_DEBUG === '1' || [0, 1, 2].some((fd) => { try { return isatty(fd); } catch { return false; } });

// ── User DRM dir setup ────────────────────────────────────────────────────────
// DRM runs in-process (AdamplayBackend + libdrm_client.so).
// libdrm_client.so has no Android/hybris dependencies — only OpenSSL + libcurl.
// The only writable state it needs is drm/files/ (MUSIC_TOKEN, STOREFRONT_ID,
// mpl_db/) which lives in the user config dir for packaged builds.
function ensureUserDRM() {
    const userDir = path.join(CONFIG_DIR, 'drm');
    ensurePrivateDir(userDir);

    // Clean up stale artefacts from the old hybris-based DRM path.
    for (const stale of ['drm-rootless', 'drm-native', 'hybris-linker']) {
        try { unlinkSync(path.join(userDir, stale)); } catch {}
    }

    return path.join(userDir, 'files');
}

function ensureEngineConfig() {
    ensurePrivateDir(ENGINE_DATA_DIR);
    const cfgPath = path.join(ENGINE_DATA_DIR, 'config.yaml');

    let drmBase;
    if (app.isPackaged) {
        // Session tokens (MUSIC_TOKEN, STOREFRONT_ID, mpl_db/) must survive app updates
        // and live in the user config dir (the AppImage/bundle root may be read-only).
        drmBase = ensureUserDRM();
        const legacyBase = path.join(__dirname, '..', 'drm', 'files');
        if (!existsSync(drmBase) && existsSync(legacyBase)) {
            try { cpSync(legacyBase, drmBase, { recursive: true }); }
            catch (e) { console.error('[Adam] could not migrate the DRM session:', e.message); }
        }
        ensurePrivateDir(drmBase);
    } else {
        // Dev: use the repo's own drm/files/ directly.
        drmBase = path.join(__dirname, '..', 'drm', 'files');
    }

    if (!existsSync(cfgPath)) {
        const stub = [
            'storefront: us',
            'media-user-token: ""',
            'authorization-token: ""',
            'get-m3u8-from-device: true',
            'get-m3u8-mode: hires',
            'aac-type: aac-lc',
            'alac-max: 192000',
            `drm-base-dir: ${yamlStr(drmBase)}`,
        ].join('\n') + '\n';
        writeFileAtomicSync(cfgPath, stub);
        return;
    }

    // Patch existing config: add missing drm-base-dir or update a stale one.
    // Remove stale drm-binary-path lines left by older builds (no longer used).
    let content = readFile(cfgPath, 'utf8');
    content = content.replace(/^drm-binary-path:.*\n?/m, '');
    let changed = content !== readFile(cfgPath, 'utf8');
    for (const [key, val] of [['drm-base-dir', drmBase]]) {
        const line = `${key}: ${yamlStr(val)}`;
        if (!content.includes(`${key}:`)) {
            content += `${line}\n`;
            changed = true;
        } else if (!content.includes(line)) {
            content = content.replace(new RegExp(`${key}:.*`), () => line);
            changed = true;
        }
    }
    if (changed) writeFileAtomicSync(cfgPath, content);
}

// The engine's Apple session directory (session files, device trust, session lock).
function drmFilesDirPath() {
    return app.isPackaged
        ? path.join(CONFIG_DIR, 'drm', 'files')
        : path.join(__dirname, '..', 'drm', 'files');
}

const engineOut = createLineAssembler((line) => console.log('[engine]', line));
const engineErr = createLineAssembler((line) => console.error('[engine]', line));
const engineLifecycle = createEngineLifecycle({
    isQuitting: () => isQuitting,
    prepare: async () => {
        if (!existsSync(ENGINE_BIN)) {
            throw new Error(`Engine binary not found at ${ENGINE_BIN}`);
        }
        const drmFilesDir = drmFilesDirPath();
        // Only an orphan of this exact engine (binary, data directory, port) is recovered, and
        // the session lock file is never deleted: a replacement inode would let two engines
        // own the session at once.
        // Either implementation may have left an orphan, so switching ADAM_ENGINE_IMPL never ends in "port in use".
        for (const binary of new Set([ENGINE_BIN, ...engineBinCandidates(_engineBinArgs)])) {
            await recoverOrphanEngine({
                lockPath: path.join(drmFilesDir, 'engine-session.lock'),
                binary, dataDir: ENGINE_DATA_DIR, port: ENGINE_PORT,
            });
        }
        let portFree = false;
        for (let i = 0; i < 20 && !isQuitting; i++) {
            if (await isPortFree(ENGINE_PORT)) { portFree = true; break; }
            await new Promise(resolve => setTimeout(resolve, 100));
        }
        if (isQuitting) return;
        if (!portFree) {
            throw new Error(`Engine port ${ENGINE_PORT} is already in use. Close the other player or service and restart Adam.`);
        }
        for (const f of [FINGERPRINT_FILE, PEM_FILE]) { try { unlinkSync(path.join(ENGINE_DATA_DIR, f)); } catch {} }
        ensureEngineConfig();
        checkEngineLibs();
    },
    spawn: () => {
        const libEnv = engineLibEnv({
            vlcDir: _vlcDir, ffDir: _ffDir, resDir: path.dirname(ENGINE_BIN),
            hasVlc: existsSync(_vlcDir),
            hasFfmpeg: existsSync(path.join(_ffDir, 'bin', IS_WIN ? 'ffmpeg.exe' : 'ffmpeg')),
            sslFallbackDir: _sslFallbackDir,
        });
        // Windows env names are case-insensitive: spreading process.env keeps "Path", so drop it
        // before adding our PATH or the child would see two competing entries.
        const baseEnv = { ...process.env };
        if (IS_WIN && libEnv.PATH) delete baseEnv.Path;
        const child = spawn(ENGINE_BIN, ['--api', String(ENGINE_PORT)], {
            cwd: ENGINE_DATA_DIR,
            // stdin stays open for as long as this process lives: the engine stops itself, cleanly, when it
            // closes, however Adam went away (quit, signal, crash or kill). See ADAM_EXIT_ON_STDIN_EOF.
            stdio: ['pipe', 'pipe', 'pipe'],
            windowsHide: true,
            // Force Go's pure-Go DNS resolver to avoid CGO getaddrinfo SIGSEGV
            // when the engine makes HTTP requests to Apple's API servers.
            env: { ...baseEnv, GODEBUG: 'netdns=go', ADAM_EXPORT_PICKED: EXPORT_PICKED_FILE, ADAM_EXIT_ON_STDIN_EOF: '1', ADAM_LOOPBACK_CERT_DIR: ENGINE_DATA_DIR, ...libEnv },
        });
        child.stdin.on('error', () => {}); // a closed pipe (EPIPE) is the engine having already gone
        return child;
    },
    killDelay: 3000, // allow normal VLC teardown before forced termination
    // Output arrives in arbitrary chunks; a line is logged only once complete, so a credential is never
    // split across two records. Partial lines are flushed through the same path when the process closes.
    onOutput: data => engineOut.push(data),
    onStderr: data => engineErr.push(data),
    onExit: () => { engineOut.flush(); engineErr.flush(); },
    onError: error => {
        console.error('[Adam] Engine startup failed:', error.message);
        // A missing binary is not fatal: the renderer falls back to the Apple CDN without the engine.
        if (!isQuitting && existsSync(ENGINE_BIN)) dialog.showErrorBox('Playback engine could not start', error.message);
    },
});

// A system library the engine links against (OpenSSL 3, libcurl, libvlc) that is not installed ends the engine at once and
// silently; the page then only says "Failed to fetch". OpenSSL 3 alone is covered by the copy shipped in
// resources/openssl-fallback, used only when the system has none; anything else is named, once per run, with the package
// that provides it.
const _sslFallbackShipped = path.join(path.dirname(ENGINE_BIN), 'openssl-fallback');
let _sslFallbackDir = '';
let _missingLibsShown = false;
const _linuxEngineEnv = (sslFallbackDir) => ({ ...process.env, ...engineLibEnv({
    vlcDir: _vlcDir, ffDir: _ffDir, resDir: path.dirname(ENGINE_BIN),
    hasVlc: existsSync(_vlcDir), hasFfmpeg: existsSync(path.join(_ffDir, 'bin', 'ffmpeg')), sslFallbackDir,
}) });
function checkEngineLibs() {
    if (!IS_LINUX || !existsSync(ENGINE_BIN)) return;
    const fallback = existsSync(path.join(_sslFallbackShipped, 'libssl.so.3')) && existsSync(path.join(_sslFallbackShipped, 'libcrypto.so.3'))
        ? _sslFallbackShipped : '';
    const { missing, useFallback } = resolveEngineLibs(ENGINE_BIN, _linuxEngineEnv, fallback);
    _sslFallbackDir = useFallback ? fallback : '';
    if (useFallback) console.warn('[Adam] this system has no OpenSSL 3; using the copy shipped with Adam');
    if (!missing.length || _missingLibsShown) return;
    _missingLibsShown = true;
    let osRelease = '';
    try { osRelease = readFileSync('/etc/os-release', 'utf8'); } catch { /* unknown distribution */ }
    const text = describeMissing(missing, osRelease);
    console.error(`[Adam] ${text}`);
    if (!isQuitting) dialog.showErrorBox('Adam is missing system libraries', text);
}

function startEngine() { return engineLifecycle.start(); }
function stopEngine() { return engineLifecycle.stop(); }

// Apple's FairPlay libraries cannot ship with Adam. The .run installer fetches them; this
// covers the AppImage and system-wide installs (pinned + checksummed, fairplay-libs.lock).
// The engine only loads them at startup, so it is reloaded once they arrive — right away
// when nothing is playing, otherwise at the next pause so playback is never cut.
const FAIRPLAY_LIB64 = path.join(CONFIG_DIR, 'drm', 'rootfs', 'system', 'lib64');
let _reloadEngineOnPause = false;
let _fairplayFetch = null; // the library download child (Linux), so a quit can stop it
function ensureFairPlayLibs() {
    if (!app.isPackaged) return;
    if (IS_WIN) return ensureFairPlayLibsWindows();
    if (!IS_LINUX) return;
    if (fairPlayLibsComplete(path.join(process.resourcesPath, 'fairplay-libs.lock'), FAIRPLAY_LIB64)) return;
    const script = path.join(process.resourcesPath, 'fetch-fairplay-libs.sh');
    if (!existsSync(script)) return;
    console.log('[Adam] Downloading the FairPlay libraries for lossless playback...');
    const proc = _fairplayFetch = spawn('sh', [script, '--dest', FAIRPLAY_LIB64, '--quiet'], { stdio: ['ignore', 'ignore', 'pipe'] });
    proc.stderr.on('data', d => console.error('[Adam] fairplay:', String(d).trim()));
    proc.on('error', e => console.error('[Adam] FairPlay download could not start:', e.message));
    proc.on('close', code => {
        if (_fairplayFetch === proc) _fairplayFetch = null;
        if (_released) return; // quitting: nothing to reload
        if (code !== 0) return console.error('[Adam] FairPlay libraries unavailable; lossless stays off');
        console.log('[Adam] FairPlay libraries ready; enabling lossless');
        if (_lastMprisStatus === 'Playing') _reloadEngineOnPause = true;
        else engineLifecycle.reload();
    });
}

// Windows: the same download, done in-process (no shell). Only builds that ship the DRM runtime
// (libdrm_client.dll) fetch anything; the AAC-only build has no use for the libraries.
function ensureFairPlayLibsWindows() {
    const res = process.resourcesPath;
    if (!existsSync(path.join(res, 'libdrm_client.dll'))) return;
    if (fairPlayLibsComplete(path.join(res, 'fairplay-libs.lock'), FAIRPLAY_LIB64)) return;
    console.log('[Adam] Downloading the FairPlay libraries for lossless playback...');
    fetchFairPlayLibs({
        lockPath: path.join(res, 'fairplay-libs.lock'), stubsDir: path.join(res, 'android-stubs'),
        dest: FAIRPLAY_LIB64, log: m => console.error('[Adam] fairplay:', m),
    }).then(r => {
        if (!r.ok) return console.error('[Adam] FairPlay libraries unavailable; lossless stays off:', r.failed.join(', '));
        console.log('[Adam] FairPlay libraries ready; enabling lossless');
        if (_lastMprisStatus === 'Playing') _reloadEngineOnPause = true;
        else engineLifecycle.reload();
    }).catch(e => console.error('[Adam] FairPlay download failed:', e.message));
}

// ── Compositor / blur detection ───────────────────────────────────────────────
const _isWayland = !!process.env.WAYLAND_DISPLAY;
const _desktop   = (process.env.XDG_CURRENT_DESKTOP || '').toLowerCase();
const _isKde      = ['kde', 'plasma'].some(d => _desktop.includes(d));
const _isHyprland = _desktop.includes('hyprland') || !!process.env.HYPRLAND_INSTANCE_SIGNATURE;
console.log(`[Adam] Compositor: desktop=${_desktop || '(unset)'} wayland=${_isWayland} kde=${_isKde} hyprland=${_isHyprland}`);
// KDE X11 gets native compositor blur via _KDE_NET_WM_BLUR_BEHIND_REGION atom.
// KDE Wayland: forcing ozone-platform=x11 crashes the GPU process (Mesa Wayland
// drivers don't support GLX over XWayland). Use CSS dark-tint fallback instead.

// ── Software compositing blur fallback ───────────────────────────────────────
// Used on X11 or Wayland compositors that don't support blur-behind (GNOME/Sway).
// Captures a desktop screenshot, sends it to the renderer as a blurred CSS background.
// KDE is excluded: we use the native _KDE_NET_WM_BLUR_BEHIND_REGION atom instead.
let _useSoftBlur = IS_LINUX && !_isKde && (!_isWayland ||
    ['gnome', 'sway', 'unity', 'cosmic', 'budgie'].some(d => _desktop.includes(d)));

// GPU crash → activate software blur regardless of compositor so the window
// doesn't show a black void.
app.on('gpu-process-crashed', (_event, killed) => {
    if (killed || !IS_LINUX) return;
    console.warn('[Adam] GPU process crashed — activating software blur fallback');
    _useSoftBlur = true;
    refreshBlurBg();
});

// ── KDE Wayland: wallpaper-based software blur ───────────────────────────────
// Reads the current wallpaper path from ~/.config/plasma-org.kde.plasma.desktop-appletsrc
// and injects it as --adam-fallback-bg so the CSS blur ::before renders it blurred.
// No desktopCapturer / xdg-portal dialog needed.
function _kdeWallpaperPath() {
    const cfgPath = path.join(os.homedir(), '.config', 'plasma-org.kde.plasma.desktop-appletsrc');
    try {
        const lines = readFileSync(cfgPath, 'utf8').split('\n');
        for (const line of lines) {
            const m = line.match(/^Image\s*=\s*(.+)/);
            if (m) return m[1].trim().replace(/^file:\/\//, '');
        }
    } catch (_) {}
    return null;
}

// Inject two fixed divs into body: a blurred wallpaper layer + dark tint.
// position:fixed + prepend means they're behind all app content in DOM order.
// Works on transparent Electron windows — the divs have visible pixels so they paint.
function _injectBlurLayer(bwin, dataUrl) {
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

function _applyKdeWallpaperBlur(bwin) {
    const wp = _kdeWallpaperPath();
    if (!wp) { console.warn('[Adam] KDE wallpaper blur: no Image= found in plasma config'); return; }
    _injectWallpaperFile(bwin, wp, 'KDE');
}

// The wallpaper currently drawn behind the interface in blur mode.
let _blurWallpaper = '';

// A small copy of the wallpaper as a data: URL. The blur is done here, once: a wallpaper reduced to
// a few dozen pixels and scaled back up is already soft, and it costs nothing per frame, whereas a
// full-window CSS blur() filter made the page crawl on machines without a GPU. The Background blur
// slider sets how far the image is reduced.
function _blurDataUrl(img, refWidth) {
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
function _refreshWallpaperBlur() {
    if (win && _blurWallpaper) _injectWallpaperFile(win, _blurWallpaper, 'Refreshed');
}

async function _applyPlatformWallpaperBlur(bwin) {
    return _injectWallpaperFile(bwin, await gnomeWallpaperPath(), 'GNOME');
}

function _hyprlandWallpaperPath() {
    // Caelestia keeps the current wallpaper's path in its state directory.
    try {
        const p = readFileSync(path.join(os.homedir(), '.local', 'state', 'caelestia', 'wallpaper', 'path.txt'), 'utf8').trim();
        if (p && existsSync(p)) return p;
    } catch {}
    try {
        const conf = path.join(os.homedir(), '.config', 'hypr', 'hyprpaper.conf');
        for (const line of readFileSync(conf, 'utf8').split('\n')) {
            const m = line.match(/^wallpaper\s*=\s*[^,]*,\s*(.+)/);
            if (m) return m[1].trim();
        }
    } catch {}
    try {
        for (const name of ['awww', 'swww']) {
            const root = path.join(os.homedir(), '.cache', name);
            if (!existsSync(root)) continue;
            const dirs = [root, ...readdirSync(root).map(d => path.join(root, d))].filter(d => statSync(d).isDirectory());
            for (const dir of dirs) for (const f of readdirSync(dir)) {
                const fp = path.join(dir, f);
                if (!statSync(fp).isFile()) continue;
                // The file holds the resize/filter words and the image path, NUL- or newline-separated.
                const hit = readFileSync(fp, 'utf8').split(/[\0\n]/).map(x => x.trim()).find(x => x.startsWith('/') && existsSync(x));
                if (hit) return hit;
            }
        }
    } catch {}
    return null;
}

// Hyprland blurs what is behind the window itself, so no wallpaper is drawn; the page only needs to know,
// so the sidebar can be see-through (see :root[data-adam-compositor-blur] in engine-playback.js).
function _applyHyprlandWallpaperBlur(bwin) {
    bwin.webContents.executeJavaScript(`document.documentElement.setAttribute('data-adam-compositor-blur','')`).catch(() => {});
}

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
    win?.webContents.executeJavaScript(_appearanceScript(appearance)).catch(() => {});
}

function _applyThemeVars(palette) {
    if (!win || !palette) return;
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
    win.webContents.executeJavaScript(`(function(){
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

function _clearThemeVars() {
    if (!win) return;
    // Without a palette (the blur theme) a saved appearance choice still applies; with none, the system decides.
    const pref = loadPrefs().themeAppearance;
    if (pref === 'light' || pref === 'dark' || pref === 'system') _applyAppearance(_resolveAppearance(null));
    else { nativeTheme.themeSource = _acrylicBackend ? _acrylicSettings().theme : 'system'; _applyAppearance(nativeTheme.shouldUseDarkColors ? 'dark' : 'light'); }
    win.webContents.executeJavaScript(`(function(){
        const r = document.documentElement;
        ['--adam-nav-bg','--adam-nav-border','--adam-accent','--adam-accent-active','--adam-nav-text','--adam-nav-text-sec','--adam-bg-color']
            .forEach(v => r.style.removeProperty(v));
        document.getElementById('_adamAccentBg')?.remove();
        document.getElementById('_adamCustomBg')?.remove();
        ${_tintScript(defaultPalette().tint)}
    })()`).catch(() => {});
}

function _injectCustomFallbackBg() {
    if (!win) return;
    win.webContents.executeJavaScript(`(function(){
        if (document.getElementById('_adamCustomBg')) return;
        const d = document.createElement('div');
        d.id = '_adamCustomBg';
        d.style.cssText = 'position:fixed;inset:0;z-index:0;pointer-events:none;background:#1c1c1e;';
        document.body.prepend(d);
    })()`).catch(() => {});
}

let _customCssKey = null;
// One change at a time: two overlapping calls (a theme change while another is applying) would each insert
// a stylesheet and keep only the last key, leaving the first in the page for good.
let _customCssChain = Promise.resolve();
function _serialCustomCss(fn) {
    const run = _customCssChain.then(fn, fn);
    _customCssChain = run.catch(() => {});
    return run;
}
function _injectCustomCss(filePath) {
    return _serialCustomCss(async () => {
        if (!win || !filePath || !existsSync(filePath)) return;
        // The page can only be styled by a plain .css file of sensible size, whatever the pref says.
        try {
            const st = statSync(filePath);
            if (!st.isFile() || !/\.css$/i.test(filePath) || st.size > 4 * 1024 * 1024) { console.warn('[Adam] Custom CSS ignored: not a .css file under 4 MB'); return; }
        } catch { return; }
        if (_customCssKey) { await win.webContents.removeInsertedCSS(_customCssKey).catch(() => {}); _customCssKey = null; }
        try {
            const css = readFileSync(filePath, 'utf8');
            _customCssKey = await win.webContents.insertCSS(css);
        } catch (e) { console.warn('[Adam] Custom CSS inject failed:', e.message); }
    });
}
function _clearCustomCss() {
    return _serialCustomCss(async () => {
        if (!_customCssKey || !win) return;
        await win.webContents.removeInsertedCSS(_customCssKey).catch(() => {});
        _customCssKey = null;
    });
}

// ── KDE compositor blur-behind (X11 atom) ────────────────────────────────────
// Sets _KDE_NET_WM_BLUR_BEHIND_REGION with an empty region = blur entire window.
// KWin reads this atom when the window is mapped, so we MUST set it before
// win.show() — called from ready-to-show for that reason.
// Retries up to 10×300ms in case the native handle isn't assigned yet;
// falls back to software blur if the atom can never be set.
function applyKdeBlurBehind(bwin) {
    if (!_isKde || _isWayland) return;
    const _trySet = (attempt) => {
        const xid = bwin.getNativeWindowHandle().readUInt32LE(0);
        if (xid <= 1) {
            if (attempt < 10) { setTimeout(() => _trySet(attempt + 1), 300); return; }
            console.warn('[Adam] KDE blur: no valid XID after 10 attempts — falling back to software blur');
            _useSoftBlur = true;
            refreshBlurBg();
            return;
        }
        try {
            const _x11 = require('x11');
            _x11.createClient((err, display) => {
                if (err) {
                    console.warn('[Adam] KDE blur: X11 connect failed:', err.message, '— using software blur');
                    _useSoftBlur = true; refreshBlurBg();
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

let _bgTimer = null;
async function refreshBlurBg() {
    if (!win || !_useSoftBlur) return;
    // Skip desktopCapturer on Wayland — triggers the screen-share portal dialog.
    if (_isWayland) return;
    const { width, height } = win.getBounds();
    const sources = await desktopCapturer.getSources({
        types: ['screen'], thumbnailSize: { width, height }
    }).catch(() => []);
    if (!sources.length) {
        // Screen capture unavailable (GPU disabled/power-saver) — inject a solid
        // dark background so the transparent window isn't an invisible black void.
        win.webContents.executeJavaScript(`(function(){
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
    if (url) _injectBlurLayer(win, url);
}

// The per-launch debug-*.log files this replaced held unsanitized text; remove what is left of them.
function removeLegacyDebugLogs(logsDir) {
    try {
        for (const f of readdirSync(logsDir)) if (/^debug-.*\.log$/.test(f)) { try { unlinkSync(path.join(logsDir, f)); } catch {} }
    } catch {}
}

// The page logs a lot (playback positions, MusicKit state). Warnings and errors always reach the log; the
// rest only when debug output is on, where it also reaches the terminal (with ADAM_DEBUG=1 for all of it).
const PAGE_LEVELS = ['verbose', 'info', 'warning', 'error'];
function pageLogLevel(event) {
    const l = event.level;
    return typeof l === 'number' ? PAGE_LEVELS[l] ?? 'info' : l || 'info';
}

const renderCrashLoop = createCrashLoopGuard({ limit: 3, windowMs: 60_000 });

function setupDebugLogging(win) {
    removeLegacyDebugLogs(path.join(CONFIG_DIR, 'logs'));
    // A DevTools window is only opened on request (ADAM_DEVTOOLS); debug output alone must not
    // pop up a window every time the app is started from a terminal.
    if (process.env.ADAM_DEVTOOLS) win.webContents.openDevTools({ mode: 'detach' });
    const verbosePage = process.env.ADAM_DEBUG === '1';
    win.webContents.on('console-message', (event) => {
        const msg = event.message ?? event;
        if (typeof msg !== 'string') return;
        const level = pageLogLevel(event);
        if (level === 'error') logger.log('error', 'page', msg);
        else if (level === 'warning') logger.log('warn', 'page', msg);
        else if (DEBUG_OUTPUT) logger.log(level === 'verbose' ? 'debug' : 'info', 'page', msg);
        // The terminal copy is separate from the log record: the tee only sees console.* calls.
        if (!DEBUG_OUTPUT && !process.env.ADAM_DEVTOOLS) return;
        if (verbosePage) process.stdout.write(`[renderer] ${msg}\n`);
        else if (level === 'error') process.stderr.write(`[renderer] ${msg}\n`);
        else if (level === 'warning') process.stderr.write(`[renderer] ${msg}\n`);
    });
    win.webContents.on('render-process-gone', (_e, details) => {
        const reason = details?.reason;
        if (!CRASH_REASONS.has(reason)) {
            logger.log('info', 'electron', `render process gone (${reason}, exit ${details?.exitCode})`);
            return;
        }
        logger.log('error', 'electron', `render process gone (${reason}, exit ${details?.exitCode})`);
        if (renderCrashLoop.record()) logger.log('error', 'electron', 'render process crash loop: 3 crashes within 60 s');
    });
}

registerAppRestartIpc();

function createWindow() {
    win = new BrowserWindow({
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
    if (_acrylicBackend && IS_WIN) { try { setNativeCaptionDrag(win); } catch (e) { console.warn('[Adam] native caption drag unavailable:', e?.message || e); } }
    if (_acrylicBackend) _applyAcrylic();

    win.on('page-title-updated', (e) => e.preventDefault());
    let initialLoadRetried = false;
    const loadAppleMusic = () => win.loadURL('https://music.apple.com').catch(async (e) => {
        if (!initialLoadRetried && e?.message?.includes('ERR_FAILED')) {
            initialLoadRetried = true;
            console.warn('[Adam] Apple Music load hit a Chromium cache failure; clearing the session cache and retrying');
            try {
                await win.webContents.session.clearCache();
                await win.loadURL('https://music.apple.com');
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
        win.once('ready-to-show', () => applyKdeBlurBehind(win));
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
        if (_startHidden) {
            // Launched at login: stay in the tray until asked. With no tray icon a hidden window cannot be found
            // again, so it is minimised to the taskbar instead.
            if (IS_LINUX && !trayInfo().likely) { _startHidden = false; win.showInactive(); win.minimize(); }
            return;
        }
        win.setOpacity(0);
        win.show();
        // Ramp opacity 0→1 over ~300 ms so it fades in smoothly.
        let op = 0;
        const step = setInterval(() => {
            op = Math.min(1, op + 0.08);
            win.setOpacity(op);
            if (op >= 1) clearInterval(step);
        }, 16);
        // Blur layer (needs executeJavaScript, so it runs after the page is loaded; showWindow fires
        // on app:ui-ready). Hyprland reads its own wallpaper config; Windows and GNOME use the
        // wallpaper file; anything else falls back to a software screenshot blur (X11 / Sway).
        if (_isHyprland) _applyHyprlandWallpaperBlur(win);
        else if (_acrylicBackend) { /* the acrylic window is the blur; the page overlays are applied on load */ }
        else if (_desktop.includes('gnome')) {
            _applyPlatformWallpaperBlur(win).then(ok => { if (!ok && _useSoftBlur) refreshBlurBg(); });
        } else if (_useSoftBlur) refreshBlurBg();
    };
    win.on('move', () => {
        // Position tracking is handled by requestAnimationFrame in the renderer.
        // Only refresh the screenshot-based bg (X11 non-KDE) after drag settles.
        clearTimeout(_bgTimer);
        _bgTimer = setTimeout(refreshBlurBg, 500);
    });
    const showFallback = setTimeout(() => showWindow('fallback'), 7000);

    // True while the offline page replaces Apple Music. Chromium's error page still reports the failed
    // Apple URL, so the URL alone cannot tell the injection code to stand down.
    let offlineShown = false;

    // Offline, DNS failure, proxy down: show a page that explains it and retries by itself, instead of
    // the blank window the failed load leaves behind. The page's own load never reports back here.
    win.webContents.on('did-fail-load', (_e, errorCode, errorDescription, validatedURL, isMainFrame) => {
        if (!shouldShowOffline({ errorCode, isMainFrame, validatedURL })) return;
        console.warn(`[Adam] Apple Music failed to load: ${errorDescription} (${errorCode})`);
        offlineShown = true;
        win.loadFile(path.join(__dirname, 'offline.html'), { hash: offlineHash(errorCode, errorDescription) })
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
    setupDebugLogging(win);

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

    win.webContents.on('did-start-loading', () => {
        win.webContents.insertCSS(earlyCss).catch(() => {});
        win.webContents.insertCSS(contextMenuCss).catch(() => {});
    });

    let bundleInjected = false;

    async function injectBundles() {
        if (!win || win.isDestroyed() || offlineShown || _httpsHost(win.webContents.getURL()) !== 'music.apple.com' || bundleInjected) return;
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

        await win.webContents.executeJavaScript(combined)
            .catch(e => console.error('[Adam] bundle injection error:', e));

        applyPersistedViewSettings();
    }

    win.webContents.on('did-frame-finish-load', injectBundles);

    // The offline page is ours, not Apple's: leave offline mode when the user (or its own retry) heads
    // back to Apple Music, and keep the glass styling above from making that page transparent.
    win.webContents.on('did-start-navigation', (details) => {
        if (details?.isMainFrame && !details.isSameDocument && _httpsHost(details.url) === 'music.apple.com') offlineShown = false;
    });
    win.webContents.on('did-finish-load', () => {
        if (offlineShown && win.webContents.getURL().startsWith('file:')) {
            win.webContents.insertCSS('html, body { background: #000 !important; }').catch(() => {});
        }
    });

    win.webContents.on('did-navigate', () => {
        if (_httpsHost(win.webContents.getURL()) === 'music.apple.com') bundleInjected = false;
    });

    // A link or script must not take the privileged window to a site that isn't Apple's:
    // it keeps its session and (on the Apple origin) the bridge. Apple hosts, including the
    // sign-in and authorisation subdomains, navigate freely; anything else opens in the browser.
    win.webContents.on('will-navigate', (event, url) => {
        if (_navigationAllowed(url)) return;
        event.preventDefault();
        if (_httpsHost(url)) shell.openExternal(url).catch(() => {});
    });
    // will-navigate does not fire for a server redirect: an open redirect on an Apple URL would otherwise take this
    // window, with its session, to another site.
    win.webContents.on('will-redirect', (event, url) => {
        if (_navigationAllowed(url)) return;
        event.preventDefault();
    });

    // While something plays, Apple's page asks before it is left (beforeunload). Electron has no dialog for that,
    // so without this handler it silently refuses every load Adam starts itself: an opened link, a reload, a retry.
    win.webContents.on('will-prevent-unload', (event) => event.preventDefault());

    // Apple's sign-in and authorize pages open as real popups: MusicKit talks back to the page that
    // opened them through window.opener, which navigating the player itself would lose. Ordinary
    // music.apple.com links still load in this window.
    configureAuthPopups(win.webContents, _navigationAllowed, (url) => _httpsHost(url) === 'music.apple.com');

    win.webContents.on('did-navigate', () => {
        // Only show if the initial ready-signal already fired; don't interrupt the
        // first-load sequence where the window stays hidden until content is loaded.
        // A memory-maintenance reload happens while the window is hidden on purpose.
        if (shown && !_startHidden && !win.isVisible() && !memoryMaintenance.isReloading) win.show();
    });

    // ── Idle memory maintenance (see memory-maintenance.mjs) ─────────────────
    // Apple's page never releases the pages you leave, so reload it while nobody is looking.
    win.webContents.on('did-finish-load', () => memoryMaintenance.pageLoaded());
    for (const ev of ['focus', 'show', 'restore']) win.on(ev, () => memoryMaintenance.setActive(true));
    win.on('show', () => { _startHidden = false; });
    for (const ev of ['blur', 'hide', 'minimize']) win.on(ev, () => memoryMaintenance.setActive(false));
    memoryMaintenance.start();

    // Hide on close instead of destroying — keeps the page alive in memory so
    win.on('close', (e) => {
        if (!isQuitting) {
            e.preventDefault();
            win.hide();
        } else removeCompositionBackdrop(win);
    });

    win.on('closed', () => { memoryMaintenance.stop(); win = null; });

    // Windows logoff or shutdown closes the window, and the hide-on-close handler above would refuse
    // and hold the session up. Treat it as a quit, then release everything before the OS ends us.
    win.on('query-end-session', () => { isQuitting = true; console.log('[Adam] Windows session ending: not holding it up'); });
    win.on('session-end', () => {
        isQuitting = true;
        try { _storeFlushSync(); releaseResources(); console.log('[Adam] Windows session ended: state saved, resources released'); } catch (_) {}
        // The engine's stdin closes with this process, so it stops itself too.
    });
}

// The renderer's memory as the OS sees it (working set, MB), or null when it cannot be read.
function _rendererMemoryMb() {
    try {
        const pid = win?.webContents?.getOSProcessId?.();
        const m = app.getAppMetrics().find(x => x.pid === pid);
        return m ? toMb(m.memory.workingSetSize) : null;
    } catch { return null; }
}

const memoryMaintenance = createMemoryMaintenance({
    getWin: () => win,
    rendererMb: _rendererMemoryMb,
    isPlaying: () => _lastMprisStatus === 'Playing',
    msSincePlaying: () => _lastMprisStatus === 'Playing' ? 0 : (_playStoppedAt == null ? Infinity : Date.now() - _playStoppedAt),
    onApplePage: () => !!win && _httpsHost(win.webContents.getURL()) === 'music.apple.com',
    // Settings, the sign-in sheet and Apple's own dialogs are all <dialog> elements.
    dialogOpen: () => (win && !win.isDestroyed() ? win.webContents.executeJavaScript("!!document.querySelector('dialog[open]')").catch(() => true) : Promise.resolve(true)),
    // On by default; `memoryReload` = false in the store (or ADAM_MEM_RELOAD=0) turns it off.
    isEnabled: async () => process.env.ADAM_MEM_RELOAD !== '0' && (await _storeLoad()).memoryReload !== false,
    // The page reads this on load: a reload of ours keeps the Resume chip until it is used.
    markReload: async () => { const store = await _storeLoad(); store.adam_mem_reload = Date.now(); _storeDirty = true; await _storeFlushNow(); },
    // Make the page write its queue and position now, then give that IPC time to land.
    flushRenderer: async () => { win?.webContents.send('app:flush-and-quit'); await new Promise(r => setTimeout(r, 600)); },
    reload: () => win?.webContents.reload(),
    log: (m) => console.log('[Adam]', m),
}, readConfigFromEnv());

// Popups opened for authentication keep their opener and session. No adamBridge is exposed to
// them (see auth-preload.cjs). A blank popup is allowed because sites open first and navigate
// second; every later navigation of a popup is gated by `allowed`. `inWindow` URLs are loaded in
// the opener's own window instead of a popup.
function configureAuthPopups(contents, allowed, inWindow = () => false) {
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
function _httpsHost(url) {
    try {
        const u = new URL(url);
        return u.protocol === 'https:' ? u.hostname : null;
    } catch { return null; }
}

// ── Dynamic view settings ─────────────────────────────────────────────────────

function setZoom(factor) {
    if (!win) return;
    win.webContents.setZoomFactor(factor);
    const p = loadPrefs(); p.zoomFactor = factor; savePrefs(p);
}

function applyTweak(key, value) {
    const p = loadPrefs(); p[key] = value; savePrefs(p);
    if (key === 'miniArtTheme') sendMiniState({ artTheme: value !== false });
    const css = buildTweakCSS(loadPrefs());
    win?.webContents.executeJavaScript(`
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
function applyGlassEffect(blur, opacity) {
    if (!win) return;
    // Clamp to numbers before JS interpolation — raw prefs strings must not reach executeJavaScript as
    // template-literal values (injection risk). 0 is a real value, so no `x || default`.
    blur    = cleanBlur(blur);
    opacity = cleanGlassOpacity(opacity);
    const p = loadPrefs();
    p.glassBlur    = blur;
    p.glassOpacity = opacity;
    savePrefs(p);
    win.webContents.executeJavaScript(`
        document.documentElement.style.setProperty('--adam-glass-blur', '${blur}px');
        document.documentElement.style.setProperty('--adam-glass-opacity', '${opacity}');
    `).catch(() => {});
}

// Album-art theming colours the sidebar itself (with --adam-nav-bg on <body>), so the Sidebar opacity slider
// reaches it through this variable on <html>: the accent opacity, or the blur veil scaled to the same range.
function _applyNavAlpha() {
    if (!win || win.isDestroyed()) return;
    const p = loadPrefs();
    const alpha = artNavAlpha(_resolveThemeMode(p), p);
    win.webContents.executeJavaScript(`document.documentElement.style.setProperty('--adam-nav-alpha','${alpha}')`).catch(() => {});
}

// ── Theme mode ───────────────────────────────────────────────────────────────
// Whether the page reports a signed-in Apple Music account (see theme-mode.mjs). The last reported
// state is remembered so a signed-in user gets no flash of the signed-out look.
{
    // Earlier versions saved a palette generated from an accent colour; reset it once.
    const prefs = loadPrefs();
    if (migrateThemePrefs(prefs)) savePrefs(prefs);
}
let _signedIn = !!loadPrefs().signedIn;

const _resolveThemeMode = (p) => resolveThemeMode({ signedIn: _signedIn, themeMode: p.themeMode, isHyprland: _isHyprland });

function applyThemeMode() {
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
            _storeDirty = true; _storeFlush();
        }
        if (!store.drm_email && !_savedPassword(store)) return;
        // Details are kept only from a sign-in Apple accepted (drm:save-credentials marks them).
        // Anything else is an incomplete or abandoned attempt: left alone it would start a sign-in
        // on every launch and raise Apple's verification-code prompt unasked.
        if (!store.drm_verified || !store.drm_email) {
            delete store.drm_email; _forgetPassword(store); delete store.drm_verified;
            _storeDirty = true; _storeFlush();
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
                _storeDirty = true; _storeFlush();
            },
            dropPassword: async () => {
                const s = await _storeLoad();
                _forgetPassword(s); // keep the email (and the verified mark): it pre-fills the sign-in form
                _storeDirty = true; _storeFlush();
            },
            log: m => console.log('[Adam]', m),
        });
        if (outcome === 'rejected') console.warn('[Adam] Saved DRM credentials rejected — cleared');
        else if (outcome !== 'no-engine' && outcome !== 'has-session') console.log('[Adam] DRM auto sign-in:', outcome);
    } catch (e) {
        console.warn('[Adam] DRM auto-auth error:', e.message);
    }
});

// JSON request to the local engine (loopback TLS with its own self-signed certificate, which is pinned
// through `ca`). null: engine unreachable or its certificate is not the published one.
async function engineRequest(method, urlPath, body) {
    // The engine's published certificate is the only trust anchor: a different certificate on the port fails the handshake.
    const ca = await loopbackPin.pem();
    if (!ca) return null;
    return new Promise(resolve => {
        const payload = body === undefined ? null : JSON.stringify(body);
        const req = https.request({
            host: '127.0.0.1', port: ENGINE_PORT, path: urlPath, method, ca, timeout: 15000,
            headers: payload ? { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(payload) } : {},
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

registerAppAuthStateIpc({
    loadPrefs, savePrefs, applyThemeMode,
    getSignedIn: () => _signedIn,
    setSignedIn: (v) => { _signedIn = v; },
});

function applyPersistedViewSettings() {
    const p = loadPrefs();
    const zoom = cleanZoom(p.zoomFactor); // an earlier version saved whatever the page sent
    if (zoom !== null && zoom !== 1.0)
        win?.webContents.setZoomFactor(zoom);
    applyGlassEffect(p.glassBlur ?? 16, p.glassOpacity ?? 0.07);
    if (p.bgBlur != null)
        win?.webContents.executeJavaScript(
            `document.documentElement.style.setProperty('--adam-bg-blur','${cleanBgBlur(p.bgBlur) ?? 18}px')`
        ).catch(() => {});
    applyTweak('__noop', null);
    applyThemeMode();
    _applyAcrylicPage();
}

// ── IPC sender check ─────────────────────────────────────────────────────────
// Every channel below is meant for the main Apple Music window — and only for the page
// itself on the Apple origin (the preload exposes adamBridge nowhere else). The mini player
// sends just the three transport channels. Registering through these wrappers makes that a
// rule instead of a convention: a stray frame, a window opened later, or any other renderer
// that obtained an ipcRenderer cannot reach the privileged handlers.
const _MINI_CHANNELS = new Set(['miniplayer:toggle', 'miniplayer:expand', 'miniplayer:cmd']);
function _senderAllowed(event, channel) {
    const wc = event.sender;
    if (win && !win.isDestroyed() && wc === win.webContents) {
        return _httpsHost(event.senderFrame?.url) === 'music.apple.com';
    }
    return _MINI_CHANNELS.has(channel) && miniWin && !miniWin.isDestroyed() && wc === miniWin.webContents;
}
// app:ui-ready arrives once from the Apple Music page; the same sender rule as every other channel applies.
function _onceUiReady(fn) {
    return onceFromSender(ipcMain, 'app:ui-ready', _senderAllowed, fn,
        (event) => console.warn(`[Adam] ignored app:ui-ready from ${event.senderFrame?.url || 'unknown'}`));
}
const _ipcHandle = ipcMain.handle.bind(ipcMain);
const _ipcOn = ipcMain.on.bind(ipcMain);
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
function _navigationAllowed(url) {
    const host = _httpsHost(url);
    return !!host && (host === 'apple.com' || host.endsWith('.apple.com'));
}

// ── IPC: prefs + view controls (used by settings panel) ─────────────────────
registerStoreIpc({ storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush });
registerMiscIpc({
    loadPrefs, savePrefs, getWin: () => win,
    startup, linkSchemes, trayInfo,
    getAcrylicBackend: () => _acrylicBackend, acrylicSettings: _acrylicSettings, applyAcrylic: _applyAcrylic, normalizeAcrylic,
    exportPickedFile: EXPORT_PICKED_FILE, existsSync, readFileSync, writeFileAtomicSync,
});
registerViewIpc({
    getWin: () => win, loadPrefs, savePrefs, setZoom, applyGlassEffect,
    refreshWallpaperBlur: _refreshWallpaperBlur,
    applyTweak, resolveThemeModeLocal: _resolveThemeMode,
    applyThemeVars: _applyThemeVars, applyNavAlpha: _applyNavAlpha,
});
const telemetryControl = registerTelemetryIpc({
    loadPrefs, savePrefs, buildInfo: BUILD_INFO, engineRequest, storeLoad: _storeLoad,
    blurInputs: () => ({ desktop: _desktop, wayland: _isWayland, hyprland: _isHyprland, kde: _isKde, softBlur: _useSoftBlur, acrylicKind: _acrylicBackend?.kind }),
});
registerWipeIpc({
    configDir: CONFIG_DIR, engineRequest, stopEngine, releaseResources,
    markQuitting: () => { isQuitting = true; }, exitApp: () => app.exit(0), getWin: () => win, forgetTelemetry: telemetryControl.forget,
});
registerIdentityIpc({ getWin: () => win });
// ── Acrylic window (Windows) ─────────────────────────────────────────────────
// The windows that carry the acrylic: the main window and the mini player share the one setting.
const _acrylicWindows = () => [win, miniWin].filter(w => w && !w.isDestroyed());

function _applyAcrylicPage() {
    if (!_acrylicBackend) return;
    const s = _acrylicSettings();
    for (const w of _acrylicWindows())
        w.webContents.executeJavaScript(acrylicOverlayScript(s, { drag: w === win })).catch(() => {});
}

function _applyAcrylicMaterial(w, s) {
    try {
        setCompositionBackdrop(w, s);
    } catch (e) { console.warn('[Adam] Windows Composition backdrop:', e.message); }
}

// Pushes the saved settings to the windows: the material, and the native theme while the blur theme is on.
function _applyAcrylic() {
    if (!_acrylicBackend) return;
    const s = _acrylicSettings();
    if (_resolveThemeMode(loadPrefs()) === 'blur') nativeTheme.themeSource = s.theme;
    for (const w of _acrylicWindows()) _applyAcrylicMaterial(w, s);
    _applyAcrylicPage();
}

// ── Theme IPC ────────────────────────────────────────────────────────────────
registerThemeIpc({
    loadPrefs, savePrefs, getWin: () => win,
    getDesktop: () => _desktop, getIsHyprland: () => _isHyprland,
    getAcrylicBackend: () => _acrylicBackend, acrylicSettings: _acrylicSettings,
    applyThemeVars: _applyThemeVars, clearThemeVars: _clearThemeVars, applyThemeMode,
    injectCustomCss: _injectCustomCss, clearCustomCss: _clearCustomCss, injectCustomFallbackBg: _injectCustomFallbackBg,
    applyNavAlpha: _applyNavAlpha, str: _str, safeName: _safeName, paletteEntryOk: _paletteEntryOk,
});

// ── EQ file I/O ──────────────────────────────────────────────────────────────
registerEqIpc({ getWin: () => win, str: _str, safeName: _safeName });

// ── MPRIS2 media integration ─────────────────────────────────────────────────
// Exposes Now Playing info to the system (taskbars, media keys, GNOME shell,
// KDE Connect, etc.) via the org.mpris.MediaPlayer2 D-Bus interface.
let mprisPlayer = null;
let _MprisService = null;
if (IS_LINUX) {
    try {
        const _require = createRequire(import.meta.url);
        _MprisService = _require('mpris-service');
    } catch (e) {
        console.warn('[Adam] mpris-service not available:', e.message);
    }
}

// dbus-next throws "Cannot send message, stream is closed" asynchronously from
// inside its socket data handler — outside any try/catch. Intercept it here
// so it doesn't crash the app, and null mprisPlayer so the next update reconnects.
process.on('uncaughtException', (err) => {
    if (err?.message?.includes('stream is closed') || err?.code === 'EPIPE') {
        console.warn('[Adam] MPRIS D-Bus uncaught (suppressed):', err.message);
        _destroyMprisPlayer();
        return;
    }
    // x11 package throws X11 protocol errors (BadWindow etc.) from socket
    // data handlers — outside any try/catch. Suppress them so they don't exit.
    if (err?.error != null && err?.badParam != null) {
        console.warn('[Adam] X11 protocol error (suppressed):', err.message ?? err);
        return;
    }
    // Re-throw anything unrelated to D-Bus / X11.
    console.error('Uncaught exception:', err);
    // Fatal records go to crash.log synchronously, never through the async file.
    logger.fatal(`Uncaught exception: ${err?.stack ?? err}`);
    try { _storeFlushSync(); releaseResources(); } catch (_) {}
    app.exit(1); // the engine's stdin closes with this process and it stops itself
});

process.on('unhandledRejection', (reason) => {
    console.error('Unhandled rejection:', reason instanceof Error ? (reason.stack ?? reason.message) : reason);
});

// Properly release the D-Bus service name before nulling the player.
// Without this, the old player holds the name and retries are rejected (EPIPE).
function _destroyMprisPlayer() {
    const old = mprisPlayer;
    mprisPlayer = null;
    if (!old) return;
    try { old._bus?.disconnect(); } catch (_) {}
}

function _mprisReady() {
    // A D-Bus session bus must actually exist (Linux only); the env vars alone do not prove it.
    return IS_LINUX && hasSessionBus();
}

let _mprisRetryTimer = null;
let _mprisFailures = 0; // consecutive D-Bus errors, for the retry backoff
let _mprisNotBefore = 0; // no reconnect attempt (timer or mpris:update) before this time
function createMprisPlayer() {
    if (!_MprisService || !_mprisReady() || Date.now() < _mprisNotBefore) return null;
    try {
        const player = _MprisService({
            name: 'adam',
            identity: 'Adam',
            supportedUriSchemes: [],
            supportedMimeTypes: ['audio/mpeg', 'audio/flac'],
            supportedInterfaces: ['player'],
            desktopEntry: 'adam',
        });
        // Don't set any properties here. Every setter emits PropertiesChanged
        // over D-Bus. sessionBus() connects synchronously but the D-Bus auth
        // handshake completes asynchronously — writing before it finishes
        // causes EPIPE / "stream is closed". Defaults are already correct
        // (Stopped, can*=true, empty metadata).

        // Override getPosition() so D-Bus GetPosition returns the live position.
        // _lastMprisPosition is updated by mpris:update IPC every ~1s.
        player.getPosition = () => _lastMprisPosition;

        const sendCmd = (cmd) => win?.webContents.send('mpris:cmd', cmd);
        player.on('play',      () => sendCmd('play'));
        player.on('pause',     () => sendCmd('pause'));
        player.on('playpause', () => sendCmd('playpause'));
        player.on('next',      () => sendCmd('next'));
        player.on('previous',  () => sendCmd('previous'));
        player.on('stop',      () => sendCmd('pause'));
        player.on('shuffle',   (val) => sendCmd({ type: 'shuffle', value: Boolean(val) }));

        // MPRIS2 § LoopStatus: client (e.g. KDE media widget) sets loop mode.
        player.on('loopStatus', (status) => sendCmd({ type: 'setLoopStatus', value: status }));

        // MPRIS2 § Volume: client changes volume (0.0–1.0 → 0–100 for renderer).
        player.on('volume', (val) => sendCmd({ type: 'setVolume', value: Math.round(Number(val) * 100) }));

        // MPRIS2 § Rate: we only support 1.0x; reject attempts to change it.
        player.on('rate', () => { try { player.rate = 1.0; } catch (_) {} });

        // MPRIS2 § OpenUri: forward to the deep-link dispatcher (https:// only).
        player.on('open-uri', (uri) => {
            const s = String(uri ?? '');
            if (isLinkArg(s)) _dispatchDeepLink(s);
        });

        // MPRIS → app: Seek (delta µs) and SetPosition (absolute µs).
        // dbus-next returns int64 as BigInt; convert to Number before dividing.
        // The renderer emits Seeked back after the seek settles.
        player.on('seek', (offset) => {
            win?.webContents.send('mpris:cmd', { type: 'seek', deltaMs: Number(offset) / 1000 });
        });
        player.on('position', (event) => {
            win?.webContents.send('mpris:cmd', { type: 'setPosition', ms: Number(event.position) / 1000 });
        });

        // When D-Bus signals an error, null the player and schedule a reconnect
        // so the next mpris:update (or the retry timer) re-registers the service.
        player.on('error', (err) => {
            console.warn('[Adam] MPRIS D-Bus error:', err?.message ?? err);
            // Disconnect the old bus before nulling so D-Bus releases the name.
            // Without this, retries are rejected (EPIPE) because the zombie
            // player still holds org.mpris.MediaPlayer2.adam.
            if (mprisPlayer === player) _destroyMprisPlayer();
            if (!_mprisRetryTimer) {
                const delay = mprisRetryDelay(++_mprisFailures);
                _mprisNotBefore = Date.now() + delay;
                _mprisRetryTimer = setTimeout(() => {
                    _mprisRetryTimer = null;
                    if (!mprisPlayer) {
                        mprisPlayer = createMprisPlayer();
                        if (mprisPlayer) replayMprisState();
                    }
                }, delay);
            }
        });

        console.log('[Adam] MPRIS2 service registered');
        // A player that is still up after 10 s is healthy: forget earlier failures.
        setTimeout(() => { if (mprisPlayer === player) _mprisFailures = 0; }, 10_000).unref?.();
        return player;
    } catch (e) {
        console.warn('[Adam] MPRIS2 init failed:', e.message);
        return null;
    }
}

let _lastMprisStatus   = null;
let _playStoppedAt     = null; // when playback last left 'Playing'; memory maintenance waits a minute after it
let _lastMprisMetadata = null;
let _lastMprisPosition = 0; // µs
let _lastMprisShuffle  = false;
let _lastMprisRepeat   = null; // 0=none, 1=all, 2=one

function applyMprisData(data) {
    // Snapshot player — the error event handler may null mprisPlayer
    // synchronously during a property set, causing null-dereference below.
    const p = mprisPlayer;
    if (!p) return;
    if (data.status) {
        p.playbackStatus = data.status;
        p.canSeek = true;
    }
    if (data.metadata) {
        const meta = { ...data.metadata };
        // mprisTrackId() already returns a valid D-Bus object path
        // (/com/apple/music/track/…). Do NOT pass through p.objectPath() —
        // that prepends /org/node/mediaplayer/adam/ whose
        // "adam" segment contains hyphens, which are illegal
        // in D-Bus object path elements ([A-Za-z0-9_] only). The daemon
        // rejects the malformed message and closes the socket, causing every
        // subsequent write to EPIPE.
        p.metadata = meta;
        p.canSeek = true;
    }
    // Do NOT set p.position here — that would emit PropertiesChanged for
    // Position every 1s tick, causing applet jitter. getPosition() is already
    // overridden to return _lastMprisPosition on every D-Bus GetPosition call.
    if (data.shuffle != null) {
        try { p.shuffle = data.shuffle; } catch (_) {}
    }
    if (data.repeat != null) {
        // MusicKit repeatMode: 0=none, 1=one, 2=all → MPRIS LoopStatus.
        // (Was ['None','Playlist','Track'], which swapped one↔all.)
        const loopMap = ['None', 'Track', 'Playlist'];
        try { p.loopStatus = loopMap[data.repeat] ?? 'None'; } catch (_) {}
    }
    // Propagate volume from renderer (0–100) to MPRIS (0.0–1.0).
    if (data.volume != null) try { p.volume = Math.max(0, Math.min(1, data.volume / 100)); } catch (_) {}
}

function replayMprisState() {
    if (!mprisPlayer) return;
    // Give the D-Bus auth handshake a moment to complete before the first write.
    setTimeout(() => {
        const p = mprisPlayer;
        if (!p) return;
        try {
            // MPRIS2 § Rate constraints — we do not support playback rate changes.
            p.minimumRate = 1.0;
            p.maximumRate = 1.0;
            p.rate = 1.0;
            // MPRIS2 § Control capabilities (static — we always allow control).
            p.canControl  = true;
            p.canGoNext   = true;
            p.canGoPrevious = true;
            p.canPlay  = true;
            p.canPause = true;
        } catch (_) {}
        try {
            if (_lastMprisStatus)        applyMprisData({ status: _lastMprisStatus });
            if (_lastMprisMetadata)      applyMprisData({ metadata: _lastMprisMetadata });
            if (_lastMprisPosition)      applyMprisData({ position: _lastMprisPosition });
            applyMprisData({ shuffle: _lastMprisShuffle });
            if (_lastMprisRepeat != null) applyMprisData({ repeat: _lastMprisRepeat });
        } catch (_) {}
    }, 400);
}

registerMprisIpc({
    getMprisPlayer: () => mprisPlayer,
    setMprisPlayer: (v) => { mprisPlayer = v; },
    createMprisPlayer, applyMprisData, replayMprisState, destroyMprisPlayer: _destroyMprisPlayer,
    getLastMprisStatus: () => _lastMprisStatus,
    setLastMprisStatus: (v) => { _lastMprisStatus = v; },
    setPlayStoppedAt: (v) => { _playStoppedAt = v; },
    getReloadEngineOnPause: () => _reloadEngineOnPause,
    setReloadEngineOnPause: (v) => { _reloadEngineOnPause = v; },
    reloadEngine: () => engineLifecycle.reload(),
    setLastMprisMetadata: (v) => { _lastMprisMetadata = v; },
    setLastMprisPosition: (v) => { _lastMprisPosition = v; },
    getLastMprisPosition: () => _lastMprisPosition,
    setLastMprisShuffle: (v) => { _lastMprisShuffle = v; },
    setLastMprisRepeat: (v) => { _lastMprisRepeat = v; },
    sendMiniState, getWinIntegration: () => winIntegration,
});

// ── Discord Rich Presence ─────────────────────────────────────────────────────
// Native Discord IPC and state live in ipc-discord.mjs; this process also clears the
// presence from releaseResources()/before-quit via discordShutdown()/discordClearActivity().
registerDiscordIpc({ httpsHost: _httpsHost });

// The saved Apple password. With a real keyring behind safeStorage the whole store is encrypted by the OS
// and the password sits in it. Without one (Electron then writes the store as plaintext, or on Linux under
// a key that ships in the app) the password is sealed on its own (local-secret.mjs) so it is never readable
// in the file. A password that cannot be sealed is not kept.
const LOCAL_KEY_FILE = path.join(CONFIG_DIR, '.local-secret');
function _keyringBacked() {
    try {
        if (!safeStorage.isEncryptionAvailable()) return false;
        if (process.platform === 'linux') {
            const backend = safeStorage.getSelectedStorageBackend?.();
            if (backend === 'basic_text' || backend === 'unknown') return false;
        }
        return true;
    } catch { return false; }
}
function _forgetPassword(store) { delete store.drm_password; delete store.drm_password_enc; }
function _keepPassword(store, password) {
    _forgetPassword(store);
    if (_keyringBacked()) { store.drm_password = password; return true; }
    try {
        ensurePrivateDir(CONFIG_DIR);
        store.drm_password_enc = sealLocal(password, { keyFile: LOCAL_KEY_FILE });
        return true;
    } catch (e) {
        console.warn('[Adam] Could not seal the password, not keeping it:', e.message);
        return false;
    }
}
function _savedPassword(store) {
    if (typeof store.drm_password === 'string' && store.drm_password) return store.drm_password;
    if (store.drm_password_enc) {
        try { return openLocal(store.drm_password_enc, { keyFile: LOCAL_KEY_FILE }) || ''; } catch { return ''; }
    }
    return '';
}

// ── Last.fm / ListenBrainz scrobbling, DRM credentials ───────────────────────
registerLastfmIpc({
    storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush, getWin: () => win,
    getHasSandbox: () => _hasSandbox, httpsHost: _httpsHost, configureAuthPopups,
});
registerDrmIpc({
    storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush, storeFlushNow: _storeFlushNow,
    keepPassword: _keepPassword, forgetPassword: _forgetPassword, drmFilesDirPath,
    reloadEngine: () => engineLifecycle.reload(),
});
registerListenBrainzIpc({ storeLoad: _storeLoad, storeDirtyFlush: _storeDirtyFlush });
registerAppOpenExternalIpc();

// ── Mini player (compact always-on-top now-playing window) ────────────────────
let miniWin = null;

function createMiniPlayer() {
    if (miniWin && !miniWin.isDestroyed()) { miniWin.show(); miniWin.focus(); return; }
    miniWin = new BrowserWindow({
        width: 360,
        height: 150,
        useContentSize: true,
        frame: false,
        // Both windows expose the same per-window Composition host backdrop.
        transparent: true,
        backgroundColor: '#00000000',
        hasShadow: true,
        resizable: false,
        maximizable: false,
        minimizable: false,
        fullscreenable: false,
        skipTaskbar: true,
        alwaysOnTop: true,
        ..._devWindowIcon,
        title: 'Adam — Mini Player',
        webPreferences: {
            preload: path.join(__dirname, 'miniplayer-preload.cjs'),
            contextIsolation: true,
            nodeIntegration: false,
            // sandbox: false keeps the sandbox off to avoid the preload
            // bootstrap crash ("binding.startupData is null") seen on some
            // Linux FUSE/AppImage setups — contextIsolation provides the
            // security boundary instead.
            sandbox: false,
            devTools: !app.isPackaged,
        },
    });
    miniWin.setAlwaysOnTop(true, 'floating');
    // The mini player only ever shows its own page; it must never be taken elsewhere with its preload attached.
    miniWin.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    miniWin.webContents.on('will-navigate', (e) => e.preventDefault());
    if (_acrylicBackend) {
        _applyAcrylicMaterial(miniWin, _acrylicSettings());
        miniWin.webContents.on('did-finish-load', _applyAcrylicPage);
    }
    miniWin.loadFile(path.join(__dirname, 'miniplayer.html'));
    miniWin.once('ready-to-show', () => {
        miniWin.show();
        // Hide the main window (Apple's MiniPlayer replaces it) and ask the
        // renderer to push a full now-playing snapshot to the mini.
        if (win && !win.isDestroyed()) win.hide();
        sendMiniState({ metadata: _lastMprisMetadata, status: _lastMprisStatus, position: _lastMprisPosition, artTheme: loadPrefs().miniArtTheme !== false });
        try { win?.webContents.send('miniplayer:sync'); } catch (_) {}
    });
    const thisMini = miniWin;
    thisMini.on('close', () => removeCompositionBackdrop(thisMini));
    // 'closed' arrives after the close that triggered it: by then a new mini player may exist, and it must keep its reference.
    thisMini.on('closed', () => { if (miniWin === thisMini) miniWin = null; restoreMainFromMini(); });
}

function restoreMainFromMini() {
    if (win && !win.isDestroyed()) { win.show(); win.focus(); }
}

function toggleMiniPlayer() {
    if (miniWin && !miniWin.isDestroyed()) { miniWin.close(); miniWin = null; } // 'closed' restores main
    else createMiniPlayer();
}

function sendMiniState(data) {
    if (miniWin && !miniWin.isDestroyed()) {
        try { miniWin.webContents.send('miniplayer:state', data); } catch (_) {}
    }
}

registerMiniplayerIpc({
    getWin: () => win, getMiniWin: () => miniWin, setMiniWinNull: () => { miniWin = null; },
    toggleMiniPlayer, restoreMainFromMini,
});


function createTray() {
    const iconPath = app.isPackaged
        ? path.join(process.resourcesPath, 'tray-icon.png')
        : path.join(__dirname, '..', 'assets', 'tray-icon.png');
    let icon = nativeImage.createFromPath(iconPath);
    if (IS_WIN) icon = icon.resize({ width: 16, height: 16 });

    tray = new Tray(icon);
    tray.setToolTip('Adam');

    const sendPlayback = (cmd) => win?.webContents.send('mpris:cmd', cmd);

    // Toggle on visibility alone. Clicking the tray moves focus off the window
    // first (and isFocused() is unreliable on Wayland/KDE), so gating hide on
    // isFocused() made the hide branch unreachable — it always raised instead.
    const toggleWindow = () => {
        if (!win) return;
        if (win.isVisible()) { win.hide(); } else { win.show(); win.focus(); }
    };

    const buildTrayMenu = () => Menu.buildFromTemplate([
        { label: 'Show/Hide Window', click: toggleWindow },
        {
            label: 'Maximise/Restore',
            click: () => {
                if (!win || win.isDestroyed()) return;
                if (win.isMaximized()) win.unmaximize(); else win.maximize();
            },
        },
        { type: 'separator' },
        { label: 'Play/Pause', click: () => sendPlayback('playpause') },
        { label: 'Next', click: () => sendPlayback('next') },
        { label: 'Previous', click: () => sendPlayback('previous') },
        { type: 'separator' },
        { label: (miniWin && !miniWin.isDestroyed()) ? 'Hide Mini Player' : 'Mini Player', click: toggleMiniPlayer },
        { type: 'separator' },
        {
            label: 'Restart App',
            click: async () => {
                // Clear the resume state so a deliberate restart starts fresh,
                // not with a "resume from X" chip confusingly appearing on boot.
                try {
                    const store = await _storeLoad();
                    delete store['adam_resume_state'];
                    _storeDirty = true;
                    _storeFlushSync();
                } catch (_) {}
                app.relaunch(); app.quit();
            },
        },
        { label: 'Exit', click: () => app.quit() },
    ]);

    tray.setContextMenu(buildTrayMenu());
    tray.on('right-click', () => tray.setContextMenu(buildTrayMenu()));

    // Left-click toggles the window. (Note: many Linux tray hosts —
    // StatusNotifierItem on KDE/GNOME — do not deliver 'click' at all and only
    // open the context menu; the "Show/Hide Window" menu item is the reliable
    // path there. double-click is delivered by some DEs, so wire it too.)
    tray.on('click', toggleWindow);
    tray.on('double-click', toggleWindow);
}

// Register before app.ready — required by Electron's privileged scheme API.
// adam-video:// proxies to the local engine over https://127.0.0.1:ENGINE_PORT,
// bypassing Chrome's mixed-content auto-upgrade which blocks <video src="http://...">
// on HTTPS pages even for loopback addresses.
protocol.registerSchemesAsPrivileged([{
    scheme: 'adam-video',
    privileges: { secure: true, supportFetchAPI: true, stream: true, bypassCSP: true, corsEnabled: true },
}]);

// Resolved faststart cache path per video-dl pathname, so range requests skip the
// engine info round-trip. Capped where entries are added.
const _mvPathCache = new Map();

// Serve a local media file with proper Range → 206 handling for <video>.
// Parses `bytes=a-b` / `bytes=a-` / `bytes=-n`, slices with createReadStream, and
// returns 206 + Content-Range + Accept-Ranges (200 for no Range, 416 unsatisfiable).
// This is the seekable-media contract Chrome's <video> requires; proxying ranges
// through electronNet.fetch does not satisfy it (→ MEDIA_ERR_SRC_NOT_SUPPORTED).
function serveLocalMediaRange(filePath, rangeHeader, method = 'GET') {
    let size;
    try {
        size = statSync(filePath).size;
    } catch (e) {
        console.error(`[adam-video] serveLocal 404 path=${filePath} err=${e.message}`);
        return new Response('media not found', { status: 404 });
    }
    const base = { 'Accept-Ranges': 'bytes', 'Content-Type': 'video/mp4', 'Cache-Control': 'no-store' };
    const isHead = (method || 'GET').toUpperCase() === 'HEAD';

    // Single byte range only; multi-range and malformed headers fall back to a full 200 (RFC 7233).
    const parsed = parseByteRange(rangeHeader, size);
    if (parsed.kind === 'unsatisfiable') {
        console.warn(`[adam-video] serveLocal 416 unsatisfiable range=${rangeHeader} size=${size}`);
        return new Response(null, { status: 416, headers: { ...base, 'Content-Range': `bytes */${size}` } });
    }
    const start = parsed.kind === 'range' ? parsed.start : undefined;
    const end = parsed.kind === 'range' ? parsed.end : undefined;

    // Build a web ReadableStream from a bounded file read with explicit cancel
    // handling. Chrome aborts range requests constantly while seeking; if that
    // abort surfaces as an unhandled stream error the demuxer reports
    // PIPELINE_ERROR_READ (code=2). cancel() quietly destroys the fs stream, and
    // 'error' is logged rather than thrown.
    // Pull-based bridge: read the next chunk only when Chrome asks for more (paused
    // mode). Flowing-mode pause()/resume() wedges — the forward buffer stops
    // refilling past ~30s, the video underflows, audio races ahead, and the sync
    // logic forces a seek into unbuffered bytes → PIPELINE_ERROR_READ. Pull-based
    // backpressure tracks Chrome's demand exactly, so the buffer keeps refilling.
    const fileWebStream = (opts, tag) => {
        const ns = createReadStream(filePath, { highWaterMark: 1 << 20, ...opts });
        let ended = false, errored = null;
        ns.on('end', () => { ended = true; });
        ns.on('error', (err) => { errored = err; console.warn(`[adam-video] ${tag} read error: ${err.message}`); });
        return new ReadableStream({
            async pull(controller) {
                for (;;) {
                    if (errored) { controller.error(errored); return; }
                    const chunk = ns.read();
                    if (chunk) { controller.enqueue(new Uint8Array(chunk)); return; }
                    if (ended) { controller.close(); return; }
                    await new Promise((res) => {
                        const done = () => { ns.off('readable', done); ns.off('end', done); ns.off('error', done); res(); };
                        ns.once('readable', done);
                        ns.once('end', done);
                        ns.once('error', done);
                    });
                }
            },
            cancel(reason) {
                console.log(`[adam-video] ${tag} cancelled (client abort/seek): ${reason ?? ''}`);
                ns.destroy();
            },
        });
    };

    if (start === undefined) {
        // No usable Range → full file (200).
        const headers = { ...base, 'Content-Length': String(size) };
        console.log(`[adam-video] serveLocal 200 full method=${method} size=${size} rangeHdr=${rangeHeader || '(none)'}`);
        if (isHead || size === 0) return new Response(null, { status: 200, headers });
        return new Response(fileWebStream({}, '200'), { status: 200, headers });
    }

    const length = end - start + 1;
    const headers = { ...base, 'Content-Length': String(length), 'Content-Range': `bytes ${start}-${end}/${size}` };
    console.log(`[adam-video] serveLocal 206 method=${method} bytes ${start}-${end}/${size} len=${length}`);
    if (isHead) return new Response(null, { status: 206, headers });
    return new Response(fileWebStream({ start, end }, `206 ${start}-${end}`), { status: 206, headers });
}

// Device presets: the engine learns the system's default output at start and on every change, and again when it restarted and
// forgot it (it only re-derives when the key really changed, so the repeat is cheap).
let _stopOutputWatch = null, _lastOutput = null;
async function reportOutput(o) {
    if (!o) return false;
    const r = await engineRequest('PUT', '/api/v1/eq/output', { key: o.key, name: o.name });
    return !!r && r.status === 200;
}
// Settings backup: preferences + the manual EQ + the output presets. Machine-specific keys (link registration, launch at login,
// the telemetry choice, a CSS file path) are neither saved nor restored.
const BACKUP_SKIP = new Set(['customCssPath', 'linkSchemes', 'linkSchemesApplied', 'signedIn', 'launchAtLogin', 'startMinimized', 'telemetry']);
function registerBackupIpc() {
    ipcMain.handle('settings:backup', async () => {
        const r = await engineRequest('GET', '/api/v1/eq/backup');
        return JSON.stringify(buildBackup({ prefs: loadPrefs(), eq: r?.status === 200 ? r.json : null, skip: BACKUP_SKIP }), null, 2);
    });
    ipcMain.handle('settings:restore', async (_e, text) => {
        if (typeof text !== 'string' || text.length > 8 << 20) return { ok: false, error: 'The file is too large.' };
        let b;
        try { b = parseBackup(text, BACKUP_SKIP); } catch (e) { return { ok: false, error: e.message }; }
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
function startOutputWatch() {
    ipcMain.handle('audio:outputs', () => listOutputs());
    registerBackupIpc();
    _stopOutputWatch = watchOutput(o => { _lastOutput = o; reportOutput(o); });
    setInterval(() => { if (_lastOutput) reportOutput(_lastOutput); }, 20000).unref();
}

app.whenReady().then(() => {
    // A second instance can reach whenReady before app.quit() finishes. Do not
    // create windows or start services after failing to acquire the lock.
    if (!_gotLock) return;
    startOutputWatch();

    // Defer MPRIS init by 1.5 s — Electron's D-Bus socket access isn't
    // reliable the instant app is ready; a short delay avoids the EPIPE
    // that fires when the auth handshake races the first property write.
    setTimeout(() => { if (!mprisPlayer) mprisPlayer = createMprisPlayer(); }, 1500);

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
        delete h['content-security-policy'];
        delete h['Content-Security-Policy'];
        delete h['content-security-policy-report-only'];
        delete h['Content-Security-Policy-Report-Only'];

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
        winIntegration = createWinIntegration({
            app, getWin: () => win, nativeImage,
            sendCmd: (c) => win?.webContents.send('mpris:cmd', c),
        });
    }
    // Start the engine before building the window so its startup overlaps the window's
    // instead of following it. engine-playback.js checks reachability and falls back to
    // the Apple CDN if the engine isn't running, so a missing binary is not fatal.
    startEngine();
    createWindow();
    if (winIntegration) {
        winIntegration.init();
        win.on('show', () => winIntegration.refresh());
    }
    createTray();

    // Global media key shortcuts — catches Bluetooth AVRCP play/pause/next/prev
    // which arrive as kernel input events (KEY_PLAYPAUSE etc.) regardless of focus.
    const sendMediaCmd = (cmd) => win?.webContents.send('mpris:cmd', cmd);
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

// Sync-write the encrypted store to disk, cancelling any pending timer.
// Called from before-quit so in-flight IPC writes (resume state, play counts,
// etc.) are not lost when the process exits before the deferred writeFile fires.
function _storeFlushSync() {
    if (_storeFlushTimer) { clearTimeout(_storeFlushTimer); _storeFlushTimer = null; }
    // A flush still queued or running has cleared the dirty flag but not yet written: the process is about to
    // exit, so that data must be written here too.
    if ((!_storeDirty && _storeWritesPending === 0) || !_storeCache) return;
    try {
        ensurePrivateDir(CONFIG_DIR);
        const enc = safeStorage.isEncryptionAvailable();
        const json = JSON.stringify(_storeCache);
        writeFileAtomicSync(STORE_FILE, enc ? safeStorage.encryptString(json) : json);
        _storeDirty = false;
    } catch (_) {}
}

// Everything this process holds outside its own memory, released in one place so that every way out
// (tray Exit, window close, SIGINT/SIGTERM/SIGHUP, Windows logoff or shutdown, a crash) leaves nothing
// for the next start to clean up. Synchronous and idempotent: it runs from signal and crash paths too.
let _released = false;
function releaseResources() {
    if (_released) return;
    _released = true;
    try { globalShortcut.unregisterAll(); } catch (_) {}
    try { _stopOutputWatch?.(); } catch (_) {}
    // Presence outlives a killed process on Discord's side until it is cleared.
    try { discordShutdown(); } catch (_) {}
    if (_mprisRetryTimer) { clearTimeout(_mprisRetryTimer); _mprisRetryTimer = null; }
    try { _destroyMprisPlayer(); } catch (_) {} // gives the D-Bus name back
    try { win?.setProgressBar?.(-1); } catch (_) {}
    try { if (miniWin && !miniWin.isDestroyed()) miniWin.destroy(); } catch (_) {}
    try { if (tray) { tray.destroy(); tray = null; } } catch (_) {}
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
for (const sig of IS_WIN ? ['SIGINT', 'SIGTERM', 'SIGHUP', 'SIGBREAK'] : ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    process.on(sig, () => quitOnSignal(sig));
}

// Stop engine and mark quitting before any window closes so the close handler
// allows the window to actually be destroyed.
app.on('before-quit', (e) => {
    if (isQuitting) return; // prevent re-entry from the app.quit() we call below
    e.preventDefault();
    isQuitting = true;
    void logger.flush();
    // Ask the renderer to flush its in-memory resume state to IPC immediately.
    // We then wait 300ms for the IPC round-trip + store update to land before
    // sync-writing to disk and really quitting.
    try { win?.webContents?.send('app:flush-and-quit'); } catch (_) {}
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

// Adam. Because they never would.
const _CODENAME = 'Bad Apple';
