// Discord Rich Presence — native Discord IPC: framed JSON over the discord-ipc-N Unix socket (a named
// pipe on Windows), no external dependency. Shows the current track as your Discord status.
// REQUIRES a Discord application client ID: register an app at
// https://discord.com/developers/applications and paste its Application ID below.
// Presence stays inert until a real ID is set.
import { ipcMain } from 'electron/main';
import net from 'net';
import { discordIpcPaths } from './platform.mjs';

const DISCORD_CLIENT_ID = '1545304879441121320'; // Discord application (client) ID for adam

let _discordSocket = null;
let _discordReady = false;
let _discordConnecting = false;
let _discordEnabled = false;
let _discordPendingActivity = null;
let _discordReconnectTimer = null;
let _discordBuf = Buffer.alloc(0);

function _discordSocketPaths() { return discordIpcPaths(); }

function _discordEncode(op, payload) {
    const json = Buffer.from(JSON.stringify(payload), 'utf8');
    const header = Buffer.alloc(8);
    header.writeInt32LE(op, 0);
    header.writeInt32LE(json.length, 4);
    return Buffer.concat([header, json]);
}

function _discordConnect() {
    if (!DISCORD_CLIENT_ID || _discordConnecting || _discordReady) return;
    const paths = _discordSocketPaths();
    let idx = 0;
    _discordConnecting = true;
    const tryNext = () => {
        if (idx >= paths.length) { _discordConnecting = false; return; }
        const sock = net.createConnection(paths[idx++]);
        const onConnectError = () => { try { sock.destroy(); } catch (_) {} tryNext(); };
        sock.once('error', onConnectError);
        sock.once('connect', () => {
            // Only a failed connect moves on to the next path: a later error is a lost connection (below), and
            // leaving this listener on would also open a second connection while handling it.
            sock.removeListener('error', onConnectError);
            // Presence may have been switched off while this was connecting.
            if (!_discordEnabled) { _discordConnecting = false; sock.destroy(); return; }
            _discordSocket = sock;
            _discordConnecting = false;
            _discordBuf = Buffer.alloc(0);
            sock.on('data', _discordOnData);
            sock.on('close', _discordOnClose);
            sock.on('error', _discordOnClose);
            sock.write(_discordEncode(0, { v: 1, client_id: DISCORD_CLIENT_ID }));
        });
    };
    tryNext();
}

function _discordOnData(chunk) {
    _discordBuf = Buffer.concat([_discordBuf, chunk]);
    while (_discordBuf.length >= 8) {
        const len = _discordBuf.readInt32LE(4);
        // Guard against a malformed/negative length desyncing the parser.
        if (len < 0 || len > (1 << 24)) { _discordBuf = Buffer.alloc(0); break; }
        if (_discordBuf.length < 8 + len) break;
        const payload = _discordBuf.slice(8, 8 + len).toString('utf8');
        _discordBuf = _discordBuf.slice(8 + len);
        try {
            const msg = JSON.parse(payload);
            if (msg.evt === 'READY') {
                _discordReady = true;
                if (_discordPendingActivity) _discordSendActivity(_discordPendingActivity);
            }
        } catch (_) {}
    }
}

function _discordOnClose() {
    _discordReady = false;
    _discordConnecting = false;
    if (_discordSocket) { try { _discordSocket.destroy(); } catch (_) {} _discordSocket = null; }
    if (_discordEnabled && DISCORD_CLIENT_ID && !_discordReconnectTimer) {
        _discordReconnectTimer = setTimeout(() => { _discordReconnectTimer = null; _discordConnect(); }, 5000);
    }
}

function _discordSendActivity(activity) {
    if (!_discordSocket || !_discordReady) return;
    const nonce = `${Date.now()}-${Math.random().toString(36).slice(2)}`;
    try { _discordSocket.write(_discordEncode(1, { cmd: 'SET_ACTIVITY', args: { pid: process.pid, activity }, nonce })); } catch (_) {}
}

// Exported: presence outlives a killed process on Discord's side until it is cleared, so
// before-quit and the shutdown path both need to clear it without touching internal state.
export function discordClearActivity() {
    if (!_discordSocket || !_discordReady) return;
    try { _discordSocket.write(_discordEncode(1, { cmd: 'SET_ACTIVITY', args: { pid: process.pid, activity: null }, nonce: `${Date.now()}-clear` })); } catch (_) {}
}

// Exported: releaseResources() calls this on every way out (tray Exit, window close, signals, crash).
export function discordShutdown() {
    _discordEnabled = false;
    _discordPendingActivity = null;
    discordClearActivity();
    if (_discordReconnectTimer) { clearTimeout(_discordReconnectTimer); _discordReconnectTimer = null; }
    if (_discordSocket) { try { _discordSocket.destroy(); } catch (_) {} _discordSocket = null; }
    _discordReady = false;
    _discordConnecting = false;
}

export function registerDiscordIpc(deps) {
    const { httpsHost } = deps;

    ipcMain.on('discord:update', (_, data) => {
        if (!data || typeof data !== 'object') return;
        _discordEnabled = true;
        if (!DISCORD_CLIENT_ID) return; // inert until a client ID is configured
        const activity = {
            type: 2, // "Listening to …"
            // String() first: a non-string from the page would throw here and take the whole app down.
            details: String(data.name ?? '').slice(0, 128) || undefined,
            state:   String(data.artist ?? '').slice(0, 128) || undefined,
        };
        // Artwork + play/pause badge.
        // small_image keys ("play" / "pause") must be uploaded as assets in the
        // Discord Developer Portal under this application (client ID 1545304879441121320).
        if (data.artworkUrl) {
            activity.assets = {
                large_image: data.artworkUrl,
                large_text:  String(data.album ?? '').slice(0, 128) || undefined,
                small_image: data.playing ? 'play' : 'pause',
                small_text:  data.playing ? 'Playing' : 'Paused',
            };
        }
        if (data.playing && data.startedAtMs) {
            activity.timestamps = { start: Math.round(data.startedAtMs / 1000) };
            if (data.endsAtMs) activity.timestamps.end = Math.round(data.endsAtMs / 1000);
        } else {
            // Explicitly null timestamps so Discord clears the running timer.
            // Omitting the key leaves the previous timestamps cached in the client.
            activity.timestamps = null;
        }
        // "Open in Apple Music" button — opens the song/MV page in the user's browser.
        // Buttons are visible to everyone viewing the user's profile except the user themselves.
        if (typeof data.appleUrl === 'string' && httpsHost(data.appleUrl) === 'music.apple.com') {
            activity.buttons = [{ label: data.isVideo ? 'Open Music Video' : 'Open in Apple Music', url: data.appleUrl }];
        }
        _discordPendingActivity = activity;
        if (!_discordSocket && !_discordConnecting) _discordConnect();
        else if (_discordReady) _discordSendActivity(activity);
    });

    ipcMain.on('discord:clear', () => {
        _discordPendingActivity = null;
        discordClearActivity();
    });

    ipcMain.on('discord:disable', () => {
        _discordEnabled = false;
        _discordPendingActivity = null;
        discordClearActivity();
        if (_discordReconnectTimer) { clearTimeout(_discordReconnectTimer); _discordReconnectTimer = null; }
        if (_discordSocket) { try { _discordSocket.destroy(); } catch (_) {} _discordSocket = null; }
        _discordReady = false;
    });
}
