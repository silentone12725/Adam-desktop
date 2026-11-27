// mpris:update IPC — the renderer's ~1 Hz now-playing tick. The MPRIS2 D-Bus service lifecycle
// (createMprisPlayer, applyMprisData, replayMprisState) stays in main.mjs: it is also driven from
// the mini player, memory maintenance and the shutdown path, not just this channel.
import { ipcMain } from 'electron/main';

export function registerMprisIpc(deps) {
    const {
        getMprisPlayer, setMprisPlayer, createMprisPlayer, applyMprisData, replayMprisState, destroyMprisPlayer,
        getLastMprisStatus, setLastMprisStatus, setPlayStoppedAt,
        getReloadEngineOnPause, setReloadEngineOnPause, reloadEngine,
        setLastMprisMetadata, setLastMprisPosition, getLastMprisPosition, setLastMprisShuffle, setLastMprisRepeat,
        sendMiniState, getWinIntegration,
    } = deps;

    ipcMain.on('mpris:update', (_, data) => {
        if (!data || typeof data !== 'object') return; // a throw here would reach the uncaught-exception handler and exit
        // Track each field independently so all survive across reconnects.
        if (data.status) {
            if (getLastMprisStatus() === 'Playing' && data.status !== 'Playing') setPlayStoppedAt(Date.now());
            setLastMprisStatus(data.status);
        }
        if (getReloadEngineOnPause() && data.status && data.status !== 'Playing') {
            setReloadEngineOnPause(false);
            reloadEngine();
        }
        if (data.metadata)         setLastMprisMetadata(data.metadata);
        if (data.position != null) setLastMprisPosition(data.position);
        if (data.shuffle != null)  setLastMprisShuffle(data.shuffle);
        if (data.repeat  != null)  setLastMprisRepeat(data.repeat);

        // Mirror now-playing to the mini player if it's open.
        sendMiniState(data);
        getWinIntegration()?.update(data);

        const wasNull = !getMprisPlayer();
        if (!getMprisPlayer()) setMprisPlayer(createMprisPlayer());
        if (!getMprisPlayer()) return;

        if (wasNull) {
            // Fresh player — D-Bus handshake is async; defer all property writes.
            replayMprisState();
            return;
        }
        try {
            applyMprisData(data);
            // Emit the Seeked signal whenever the renderer requests it (after an
            // actual seek or on resume so clients re-anchor their position display).
            if (data.seeked && getLastMprisPosition()) {
                try { getMprisPlayer().seeked(getLastMprisPosition()); } catch (_) {}
            }
        } catch (e) {
            console.warn('[Adam] MPRIS update failed, will reconnect:', e.message);
            destroyMprisPlayer();
        }
    });
}
