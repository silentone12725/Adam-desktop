// MPRIS media integration.
import { createRequire } from 'module';
import { hasSessionBus, mprisRetryDelay, IS_LINUX } from './platform.mjs';
import { isLinkArg } from './deeplink.mjs';
import { registerMprisIpc } from './ipc-mpris.mjs';
import { app, logger } from './main-env.mjs';
import { _dispatchDeepLink } from './main-links.mjs';
import { engineLifecycle } from './main-engine.mjs';
import { sendMiniState } from './main-mini.mjs';
import { _storeFlushSync, releaseResources } from './main-lifecycle.mjs';
import { shared } from './main-shared.mjs';

let _MprisService = null;

// Properly release the D-Bus service name before nulling the player.
// Without this, the old player holds the name and retries are rejected (EPIPE).
export function _destroyMprisPlayer() {
    const old = shared.mprisPlayer;
    shared.mprisPlayer = null;
    if (!old) return;
    try { old._bus?.disconnect(); } catch (_) {}
}

function _mprisReady() {
    // A D-Bus session bus must actually exist (Linux only); the env vars alone do not prove it.
    return IS_LINUX && hasSessionBus();
}

let _mprisFailures = 0; // consecutive D-Bus errors, for the retry backoff

let _mprisNotBefore = 0; // no reconnect attempt (timer or mpris:update) before this time

export function createMprisPlayer() {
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

        const sendCmd = (cmd) => shared.win?.webContents.send('mpris:cmd', cmd);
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
            shared.win?.webContents.send('mpris:cmd', { type: 'seek', deltaMs: Number(offset) / 1000 });
        });
        player.on('position', (event) => {
            shared.win?.webContents.send('mpris:cmd', { type: 'setPosition', ms: Number(event.position) / 1000 });
        });

        // When D-Bus signals an error, null the player and schedule a reconnect
        // so the next mpris:update (or the retry timer) re-registers the service.
        player.on('error', (err) => {
            console.warn('[Adam] MPRIS D-Bus error:', err?.message ?? err);
            // Disconnect the old bus before nulling so D-Bus releases the name.
            // Without this, retries are rejected (EPIPE) because the zombie
            // player still holds org.mpris.MediaPlayer2.adam.
            if (shared.mprisPlayer === player) _destroyMprisPlayer();
            if (!shared._mprisRetryTimer) {
                const delay = mprisRetryDelay(++_mprisFailures);
                _mprisNotBefore = Date.now() + delay;
                shared._mprisRetryTimer = setTimeout(() => {
                    shared._mprisRetryTimer = null;
                    if (!shared.mprisPlayer) {
                        shared.mprisPlayer = createMprisPlayer();
                        if (shared.mprisPlayer) replayMprisState();
                    }
                }, delay);
            }
        });

        console.log('[Adam] MPRIS2 service registered');
        // A player that is still up after 10 s is healthy: forget earlier failures.
        setTimeout(() => { if (shared.mprisPlayer === player) _mprisFailures = 0; }, 10_000).unref?.();
        return player;
    } catch (e) {
        console.warn('[Adam] MPRIS2 init failed:', e.message);
        return null;
    }
}

export let _lastMprisStatus   = null;

export let _playStoppedAt     = null; // when playback last left 'Playing'; memory maintenance waits a minute after it

export let _lastMprisMetadata = null;

export let _lastMprisPosition = 0; // µs

let _lastMprisShuffle  = false;

let _lastMprisRepeat   = null; // 0=none, 1=all, 2=one

function applyMprisData(data) {
    // Snapshot player — the error event handler may null mprisPlayer
    // synchronously during a property set, causing null-dereference below.
    const p = shared.mprisPlayer;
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
    if (!shared.mprisPlayer) return;
    // Give the D-Bus auth handshake a moment to complete before the first write.
    setTimeout(() => {
        const p = shared.mprisPlayer;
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

// Load-time statements, run by engine-playback.js in their original order.
export function initMpris() {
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

    registerMprisIpc({
        getMprisPlayer: () => shared.mprisPlayer,
        setMprisPlayer: (v) => { shared.mprisPlayer = v; },
        createMprisPlayer, applyMprisData, replayMprisState, destroyMprisPlayer: _destroyMprisPlayer,
        getLastMprisStatus: () => _lastMprisStatus,
        setLastMprisStatus: (v) => { _lastMprisStatus = v; },
        setPlayStoppedAt: (v) => { _playStoppedAt = v; },
        getReloadEngineOnPause: () => shared._reloadEngineOnPause,
        setReloadEngineOnPause: (v) => { shared._reloadEngineOnPause = v; },
        reloadEngine: () => engineLifecycle.reload(),
        setLastMprisMetadata: (v) => { _lastMprisMetadata = v; },
        setLastMprisPosition: (v) => { _lastMprisPosition = v; },
        getLastMprisPosition: () => _lastMprisPosition,
        setLastMprisShuffle: (v) => { _lastMprisShuffle = v; },
        setLastMprisRepeat: (v) => { _lastMprisRepeat = v; },
        sendMiniState, getWinIntegration: () => shared.winIntegration,
    });
}
