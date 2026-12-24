// Mini player and tray.
import { default as path } from 'path';
import { IS_WIN } from './platform.mjs';
import { removeCompositionBackdrop } from './composition-backdrop.mjs';
import { registerMiniplayerIpc } from './ipc-miniplayer.mjs';
import { app, BrowserWindow, Menu, Tray, nativeImage, __dirname } from './main-env.mjs';
import { loadPrefs, _storeLoad } from './main-store.mjs';
import { _acrylicBackend, _acrylicSettings, _devWindowIcon } from './main-flags.mjs';
import { _applyAcrylicPage, _applyAcrylicMaterial } from './main-ipc.mjs';
import { _lastMprisStatus, _lastMprisMetadata, _lastMprisPosition } from './main-mpris.mjs';
import { _storeFlushSync } from './main-lifecycle.mjs';
import { shared } from './main-shared.mjs';

// ── Mini player (compact always-on-top now-playing window) ────────────────────
export let miniWin = null;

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
        if (shared.win && !shared.win.isDestroyed()) shared.win.hide();
        sendMiniState({ metadata: _lastMprisMetadata, status: _lastMprisStatus, position: _lastMprisPosition, artTheme: loadPrefs().miniArtTheme !== false });
        try { shared.win?.webContents.send('miniplayer:sync'); } catch (_) {}
    });
    const thisMini = miniWin;
    thisMini.on('close', () => removeCompositionBackdrop(thisMini));
    // 'closed' arrives after the close that triggered it: by then a new mini player may exist, and it must keep its reference.
    thisMini.on('closed', () => { if (miniWin === thisMini) miniWin = null; restoreMainFromMini(); });
}

function restoreMainFromMini() {
    if (shared.win && !shared.win.isDestroyed()) { shared.win.show(); shared.win.focus(); }
}

function toggleMiniPlayer() {
    if (miniWin && !miniWin.isDestroyed()) { miniWin.close(); miniWin = null; } // 'closed' restores main
    else createMiniPlayer();
}

export function sendMiniState(data) {
    if (miniWin && !miniWin.isDestroyed()) {
        try { miniWin.webContents.send('miniplayer:state', data); } catch (_) {}
    }
}

export function createTray() {
    const iconPath = app.isPackaged
        ? path.join(process.resourcesPath, 'tray-icon.png')
        : path.join(__dirname, '..', 'assets', 'tray-icon.png');
    let icon = nativeImage.createFromPath(iconPath);
    if (IS_WIN) icon = icon.resize({ width: 16, height: 16 });

    shared.tray = new Tray(icon);
    shared.tray.setToolTip('Adam');

    const sendPlayback = (cmd) => shared.win?.webContents.send('mpris:cmd', cmd);

    // Toggle on visibility alone. Clicking the tray moves focus off the window
    // first (and isFocused() is unreliable on Wayland/KDE), so gating hide on
    // isFocused() made the hide branch unreachable — it always raised instead.
    const toggleWindow = () => {
        if (!shared.win) return;
        if (shared.win.isVisible()) { shared.win.hide(); } else { shared.win.show(); shared.win.focus(); }
    };

    const buildTrayMenu = () => Menu.buildFromTemplate([
        { label: 'Show/Hide Window', click: toggleWindow },
        {
            label: 'Maximise/Restore',
            click: () => {
                if (!shared.win || shared.win.isDestroyed()) return;
                if (shared.win.isMaximized()) shared.win.unmaximize(); else shared.win.maximize();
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
                    shared._storeDirty = true;
                    _storeFlushSync();
                } catch (_) {}
                app.relaunch(); app.quit();
            },
        },
        { label: 'Exit', click: () => app.quit() },
    ]);

    shared.tray.setContextMenu(buildTrayMenu());
    shared.tray.on('right-click', () => shared.tray.setContextMenu(buildTrayMenu()));

    // Left-click toggles the window. (Note: many Linux tray hosts —
    // StatusNotifierItem on KDE/GNOME — do not deliver 'click' at all and only
    // open the context menu; the "Show/Hide Window" menu item is the reliable
    // path there. double-click is delivered by some DEs, so wire it too.)
    shared.tray.on('click', toggleWindow);
    shared.tray.on('double-click', toggleWindow);
}

// Load-time statements, run by engine-playback.js in their original order.
export function initMini() {
    registerMiniplayerIpc({
        getWin: () => shared.win, getMiniWin: () => miniWin, setMiniWinNull: () => { miniWin = null; },
        toggleMiniPlayer, restoreMainFromMini,
    });
}
