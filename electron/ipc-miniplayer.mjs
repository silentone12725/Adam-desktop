// Mini player transport IPC — the compact always-on-top now-playing window. Window creation
// (createMiniPlayer) and state mirroring (sendMiniState) stay in main.mjs, shared with mpris:update
// and the main window's ready-to-show handler.
import { ipcMain } from 'electron/main';

export function registerMiniplayerIpc(deps) {
    const { getWin, getMiniWin, setMiniWinNull, toggleMiniPlayer, restoreMainFromMini } = deps;

    ipcMain.on('miniplayer:toggle', () => toggleMiniPlayer());
    ipcMain.on('miniplayer:expand', () => {          // back to the full window
        restoreMainFromMini();
        const miniWin = getMiniWin();
        if (miniWin && !miniWin.isDestroyed()) { miniWin.close(); setMiniWinNull(); }
    });
    ipcMain.on('miniplayer:cmd', (_, payload) => {
        // Forward transport commands (string or {type,...}) to the main window's
        // MPRIS command channel, which the injected renderer already handles.
        getWin()?.webContents.send('mpris:cmd', payload);
    });
}
