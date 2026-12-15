// Last.fm scrobbling IPC. The API key + shared secret are configured from Adam Settings (create an
// API account at https://www.last.fm/api/account/create). Both, and the user's session key, live
// ONLY in the main process (encrypted store) — the secret is never returned to the renderer.
import { app, BrowserWindow, ipcMain } from 'electron/main';
import crypto from 'crypto';
import { cleanTrackReport } from './src/engine/view-limits.js';

const LASTFM_ROOT = 'https://ws.audioscrobbler.com/2.0/';

export function registerLastfmIpc(deps) {
    const { storeLoad, storeDirtyFlush, getWin, getHasSandbox, httpsHost, configureAuthPopups } = deps;

    async function _lastfmCreds() {
        const store = await storeLoad();
        return { key: store.lastfm_api_key || '', secret: store.lastfm_secret || '' };
    }

    function _lastfmSign(params, secret) {
        // api_sig = md5( concat(sorted key+value, excluding format/callback) + secret )
        const keys = Object.keys(params).filter(k => k !== 'format' && k !== 'callback').sort();
        let s = '';
        for (const k of keys) s += k + params[k];
        s += secret;
        return crypto.createHash('md5').update(s, 'utf8').digest('hex');
    }

    async function _lastfmCall(params, httpMethod = 'GET') {
        const { key, secret } = await _lastfmCreds();
        const full = { ...params, api_key: key };
        full.api_sig = _lastfmSign(full, secret);
        full.format  = 'json';
        const body = new URLSearchParams(full).toString();
        const resp = httpMethod === 'POST'
            ? await fetch(LASTFM_ROOT, { method: 'POST', headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, body, signal: AbortSignal.timeout(15000) })
            : await fetch(`${LASTFM_ROOT}?${body}`, { signal: AbortSignal.timeout(15000) });
        return resp.json();
    }

    let _lastfmPendingToken = null;

    ipcMain.handle('lastfm:set-credentials', async (_, c) => {
        const store = await storeLoad();
        if (typeof c?.apiKey === 'string' && c.apiKey.length <= 128) store.lastfm_api_key = c.apiKey.trim();
        // Only overwrite the secret when a non-empty one is provided — a blank field
        // means "keep the saved secret".
        if (typeof c?.secret === 'string' && c.secret.trim() && c.secret.length <= 128) store.lastfm_secret = c.secret.trim();
        storeDirtyFlush();
        return { ok: true };
    });

    ipcMain.handle('lastfm:status', async () => {
        const store = await storeLoad();
        const configured = !!(store.lastfm_api_key && store.lastfm_secret);
        // apiKey is public → returned for prefill; the secret is never returned.
        return { configured, apiKey: store.lastfm_api_key || '', secretSet: !!store.lastfm_secret,
                 connected: !!store.lastfm_sk, username: store.lastfm_user || null };
    });

    // Open Last.fm's authorize page IN-APP so we control the theme and avoid the
    // external browser's white flash. Dark window background + show-on-ready kills
    // the "flashbang"; a non-destructive color-scheme hint lets the page render dark
    // where it supports it (we never restyle Last.fm's form — that would wreck
    // contrast if their page is light).
    let _lastfmAuthWin = null;
    function openLastfmAuthWindow(url) {
        if (_lastfmAuthWin && !_lastfmAuthWin.isDestroyed()) { _lastfmAuthWin.focus(); _lastfmAuthWin.loadURL(url); return; }
        _lastfmAuthWin = new BrowserWindow({
            width: 480, height: 760, show: false,
            backgroundColor: '#1c1c1e',           // dark ground painted before first frame
            title: 'Last.fm — Authorize Adam',
            parent: getWin(), autoHideMenuBar: true,
            webPreferences: {
                contextIsolation: true, nodeIntegration: false, sandbox: getHasSandbox(),
                partition: 'persist:lastfm-auth',  // isolated from the Apple Music session
                devTools: !app.isPackaged,
            },
        });
        // This session has no permission handler of its own, and Electron then grants everything: deny all, and keep the
        // window on the sites the authorisation flow uses.
        const _sess = _lastfmAuthWin.webContents.session;
        _sess.setPermissionRequestHandler((_wc, _perm, cb) => cb(false));
        _sess.setPermissionCheckHandler(() => false);
        const _lastfmHost = (u) => {
            const host = httpsHost(u);
            return host === 'last.fm' || host?.endsWith('.last.fm') ||
                host === 'accounts.google.com' || host === 'www.facebook.com';
        };
        const _stay = (event, u) => { if (!_lastfmHost(u)) event.preventDefault(); };
        _lastfmAuthWin.webContents.on('will-navigate', _stay);
        _lastfmAuthWin.webContents.on('will-redirect', _stay);
        _lastfmAuthWin.once('ready-to-show', () => _lastfmAuthWin.show());
        _lastfmAuthWin.webContents.on('dom-ready', () => {
            // Prefer dark UA rendering (scrollbars, form controls, default canvas) and
            // hint the page toward dark — without overriding its own colors.
            _lastfmAuthWin.webContents.insertCSS('html{color-scheme:dark light;background:#1c1c1e;}').catch(() => {});
            _lastfmAuthWin.webContents.executeJavaScript(
                "try{document.documentElement.style.colorScheme='dark';}catch(e){}").catch(() => {});
        });
        _lastfmAuthWin.on('closed', () => { _lastfmAuthWin = null; });
        configureAuthPopups(_lastfmAuthWin.webContents, _lastfmHost);
        _lastfmAuthWin.loadURL(url).catch(e => console.error('[Adam] Last.fm login load failed:', e.message));
    }

    ipcMain.handle('lastfm:auth', async () => {
        const { key, secret } = await _lastfmCreds();
        if (!key || !secret) return { error: 'not-configured' };
        try {
            const r = await _lastfmCall({ method: 'auth.getToken' });
            if (!r.token) return { error: r.message || 'token request failed' };
            _lastfmPendingToken = r.token;
            openLastfmAuthWindow(`https://www.last.fm/api/auth/?api_key=${encodeURIComponent(key)}&token=${encodeURIComponent(r.token)}`);
            return { token: r.token };
        } catch (e) { return { error: e.message }; }
    });

    ipcMain.handle('lastfm:session', async (_, token) => {
        const { key, secret } = await _lastfmCreds();
        if (!key || !secret) return { error: 'not-configured' };
        const t = token || _lastfmPendingToken;
        if (!t) return { error: 'no-token' };
        try {
            const r = await _lastfmCall({ method: 'auth.getSession', token: t });
            if (!r.session?.key) return { error: r.message || 'not authorized yet — approve in the browser first' };
            const store = await storeLoad();
            store.lastfm_sk = r.session.key;
            store.lastfm_user = r.session.name;
            storeDirtyFlush();
            _lastfmPendingToken = null;
            return { username: r.session.name };
        } catch (e) { return { error: e.message }; }
    });

    ipcMain.handle('lastfm:disconnect', async () => {
        const store = await storeLoad();
        delete store.lastfm_sk; delete store.lastfm_user;
        storeDirtyFlush();
        return { ok: true };
    });

    ipcMain.on('lastfm:nowplaying', async (_, raw) => {
        const t = cleanTrackReport(raw);
        if (!t) return;
        const store = await storeLoad();
        if (!store.lastfm_sk || !store.lastfm_api_key) return;
        const p = { method: 'track.updateNowPlaying', artist: t.artist, track: t.track, sk: store.lastfm_sk };
        if (t.album)       p.album       = t.album;
        if (t.albumArtist) p.albumArtist = t.albumArtist;
        if (t.duration)    p.duration    = String(Math.round(t.duration));
        try { await _lastfmCall(p, 'POST'); } catch (_) {}
    });

    ipcMain.on('lastfm:scrobble', async (_, raw) => {
        const t = cleanTrackReport(raw, { needTimestamp: true });
        if (!t) return;
        const store = await storeLoad();
        if (!store.lastfm_sk || !store.lastfm_api_key) return;
        const p = { method: 'track.scrobble', artist: t.artist, track: t.track, timestamp: String(t.timestamp), sk: store.lastfm_sk };
        if (t.album)       p.album       = t.album;
        if (t.albumArtist) p.albumArtist = t.albumArtist;
        if (t.duration)    p.duration    = String(Math.round(t.duration));
        try { await _lastfmCall(p, 'POST'); } catch (_) {}
    });
}
