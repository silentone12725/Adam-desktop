// Electron imports, config paths and the diagnostic log.
import * as electronMain from 'electron/main';
import { createLogger, installConsoleTee } from './logfile.mjs';
import { readBuildInfo } from './diagnostics.mjs';
import { createRequire } from 'module';
import { fileURLToPath } from 'url';
import { default as path } from 'path';
import { configRoot, migrateLegacyConfig } from './platform.mjs';

export const { app, BrowserWindow, ipcMain, session, shell, Menu, Tray, nativeImage, desktopCapturer, dialog, globalShortcut, screen, nativeTheme, safeStorage, protocol, net: electronNet } = electronMain;

export let require;

export let __dirname;

export let CONFIG_DIR;

export let PREF_FILE;

export let BUILD_INFO;

export let logger;

// Load-time statements, run by engine-playback.js in their original order.
export function initEnv() {
    // Suppress EPIPE so a closed terminal pipe doesn't crash the main process.
    // A terminal that goes away (closed window, SSH drop) surfaces as EPIPE or EIO.
    process.stdout.on('error', (e) => { if (!['EPIPE', 'EIO'].includes(e.code)) throw e; });

    process.stderr.on('error', (e) => { if (!['EPIPE', 'EIO'].includes(e.code)) throw e; });

    require = createRequire(import.meta.url);

    __dirname = path.dirname(fileURLToPath(import.meta.url));

    // ── Persistence ──────────────────────────────────────────────────────────────
    // %APPDATA% on Windows; ~/.config elsewhere (or the Flatpak's own XDG_CONFIG_HOME). See platform.mjs.
    CONFIG_DIR = migrateLegacyConfig(configRoot(), 'adam');

    PREF_FILE = path.join(CONFIG_DIR, 'electron-prefs.json');

    // The rolling diagnostic log starts before anything else (engine preparation, window, DRM), so a failure
    // in any of them is diagnosable. It is always on, started from a launcher or a terminal: records are
    // sanitized as they are written. Everything printed with console.* reaches it through the shared tee.
    BUILD_INFO = readBuildInfo(__dirname, { packaged: app.isPackaged, version: app.getVersion() });

    logger = createLogger({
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
}
