// ListenBrainz scrobbling IPC. Simpler than Last.fm: a single user token (from
// https://listenbrainz.org/settings/) authenticates via an Authorization header — no app key/secret,
// no signing. The token lives only in the main process (encrypted store).
import { ipcMain } from 'electron/main';
import { cleanTrackReport } from './src/engine/view-limits.js';

const LB_ROOT = 'https://api.listenbrainz.org';

export function registerListenBrainzIpc(deps) {
    const { storeLoad, storeDirtyFlush } = deps;

    async function _lbToken() { return (await storeLoad()).lb_token || ''; }

    function _lbTrackMeta(t) {
        const md = { artist_name: t.artist, track_name: t.track };
        if (t.album) md.release_name = t.album;
        return md;
    }

    async function _lbSubmit(body) {
        const token = await _lbToken();
        if (!token) return;
        try {
            await fetch(`${LB_ROOT}/1/submit-listens`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json', Authorization: `Token ${token}` },
                body: JSON.stringify(body),
                signal: AbortSignal.timeout(15000),
            });
        } catch (_) {}
    }

    ipcMain.handle('lb:set-token', async (_, token) => {
        if (token != null && !(typeof token === 'string' && token.length <= 256)) return { ok: false };
        const store = await storeLoad();
        store.lb_token = (token || '').trim();
        storeDirtyFlush();
        return { ok: true };
    });

    ipcMain.handle('lb:status', async () => {
        const token = await _lbToken();
        if (!token) return { connected: false };
        // Validate the token to surface the linked username.
        try {
            const r = await fetch(`${LB_ROOT}/1/validate-token`, { headers: { Authorization: `Token ${token}` }, signal: AbortSignal.timeout(15000) });
            const j = await r.json();
            return { connected: !!j.valid, username: j.user_name || null };
        } catch (_) { return { connected: true, username: null }; }
    });

    ipcMain.handle('lb:disconnect', async () => {
        const store = await storeLoad();
        delete store.lb_token;
        storeDirtyFlush();
        return { ok: true };
    });

    ipcMain.on('lb:nowplaying', async (_, raw) => {
        const t = cleanTrackReport(raw);
        if (!t) return;
        await _lbSubmit({ listen_type: 'playing_now', payload: [{ track_metadata: _lbTrackMeta(t) }] });
    });

    ipcMain.on('lb:scrobble', async (_, raw) => {
        const t = cleanTrackReport(raw, { needTimestamp: true });
        if (!t) return;
        await _lbSubmit({ listen_type: 'single', payload: [{ listened_at: t.timestamp, track_metadata: _lbTrackMeta(t) }] });
    });
}
