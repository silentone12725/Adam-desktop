// Chromium flags and process-wide state.
import { spawnSync, execFileSync } from 'child_process';
import { default as path } from 'path';
import { readFileSync } from 'fs';
import { default as os } from 'os';
import { IS_WIN, IS_LINUX } from './platform.mjs';
import { APP_USER_MODEL_ID } from './win-integration.mjs';
import { createLinkSchemeManager } from './link-schemes.mjs';
import { createStartupManager } from './startup.mjs';
import { detectTrayHost, trayAdvice, parseOsRelease } from './tray.mjs';
import { acrylicBackend, normalizeAcrylic } from './acrylic.mjs';
import { app, shell, nativeTheme, __dirname } from './main-env.mjs';
import { loadPrefs, savePrefs } from './main-store.mjs';
import { applyThemeMode } from './main-view.mjs';
import { _applyAcrylic } from './main-ipc.mjs';
import { shared } from './main-shared.mjs';

export let _hasSandbox;

export let linkSchemes;

export let startup;

// Is a tray icon going to show? (Linux: a StatusNotifier host on the session bus; see tray.mjs.) Cached for a few
// seconds: Settings asks when it opens, and the start-hidden check asks once.
let _trayCache = null, _trayAt = 0;

export function trayInfo() {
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

export let _acrylicBackend;

export const _acrylicSettings = () => normalizeAcrylic(loadPrefs().winAcrylic, _acrylicBackend?.materials);

export let _devWindowIcon;

// Load-time statements, run by engine-playback.js in their original order.
export function initFlags() {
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
    _hasSandbox = IS_LINUX ? !process.env.APPIMAGE : true;

    if (IS_LINUX) {
        try { execFileSync('unshare', ['--user', '--pid', 'true'], { stdio: 'ignore' }); }
        catch { _hasSandbox = false; app.commandLine.appendSwitch('no-sandbox'); }
    }

    linkSchemes = createLinkSchemeManager({ app, loadPrefs, savePrefs });

    startup = createStartupManager({ app, shell, loadPrefs, savePrefs });

    // Windows blur theme uses the local Composition Gaussian backend on both supported Windows versions.
    _acrylicBackend = !IS_WIN ? null
        : acrylicBackend(os.release());

    // Windows window/taskbar icon when running from source: a packaged build's icon is stamped into adam.exe by the installer.
    _devWindowIcon = IS_WIN && !app.isPackaged ? { icon: path.join(__dirname, 'icon.ico') } : {};

    if (_acrylicBackend) nativeTheme.on('updated', () => {
        if (_acrylicSettings().theme === 'system') _applyAcrylic();
    });

    nativeTheme.on('updated', () => { const a = loadPrefs().themeAppearance; if (a === 'system' || (a !== 'light' && a !== 'dark')) applyThemeMode(); });

    shared._startHidden = process.argv.includes('--hidden');
}
