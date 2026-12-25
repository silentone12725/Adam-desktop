// Console helpers exposed on window.
import { getMUT } from '../engine/mk-dom.js';
import { ENGINE } from './boot.js';
import { _hoverSessions, _hoverInflight, _atmosOn } from './prewarm-state.js';
import { _mkInstance, unbridgeDuration } from './mk-session.js';
import { deleteSession } from './quality-badge.js';
import { stopVLCPoll } from './mv-player.js';
import { _discardNextAacStream } from './prewarm.js';
import { shared } from './shared.js';

// Load-time statements, run by engine-playback.js in their original order.
export function initDebugHooks() {
    // ── Debug / console helpers ────────────────────────────────────────────────
    // Exposed on window so they can be called from DevTools or CDP.

    // Stop all playback (VLC, MSE, MK) and release the engine session.
    // After this the UI is idle and a fresh handleTrackChange is needed to resume.
    window.adamClearSession = function () {
        stopVLCPoll();
        if (shared._pipeCtrl)  { shared._pipeCtrl.abort();  shared._pipeCtrl  = null; }
        if (shared._abortCtrl) { shared._abortCtrl.abort(); shared._abortCtrl = null; }
        if (shared._seekFetchCtrl) { shared._seekFetchCtrl.abort(); shared._seekFetchCtrl = null; }
        deleteSession(shared._sessionId);
        shared._sessionId = null; shared._currentAssetId = null; shared._durationSec = 0;
        shared._vlcMode = false; shared._vlcPosMs = 0; shared._ourBlobUrl = null;
        if (shared._nextAlacSession) { deleteSession(shared._nextAlacSession.sess.sessionId); shared._nextAlacSession = null; }
        shared._nextAlacTried = false; shared._nextAlacRetries = 0;
        if (shared._nextAacSession) { deleteSession(shared._nextAacSession.sess.sessionId); shared._nextAacSession = null; }
        shared._nextAacTried = false; _discardNextAacStream();
        if (shared._nextMvSession) { deleteSession(shared._nextMvSession.sess.sessionId); shared._nextMvSession = null; }
        shared._nextMvTried = false;
        for (const [, { sess }] of _hoverSessions) deleteSession(sess.sessionId);
        _hoverSessions.clear(); _hoverInflight.clear();
        unbridgeDuration();
        try { _mkInstance?.pause?.(); } catch (_) {}
        console.log('[Adam] adamClearSession: all playback stopped and session released');
    };

    // Open a fresh engine session for adamId and return the session object.
    // Does not start playback — call handleTrackChange or pipe manually.
    window.adamStartSession = async function (adamId, sf) {
        const mk = _mkInstance;
        if (!mk) { console.warn('[Adam] adamStartSession: no MK instance'); return null; }
        const storefront = sf ?? mk.storefrontId ?? 'us';
        const losslessWanted = shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality';
        console.log(`[Adam] adamStartSession adamId=${adamId} sf=${storefront} lossless=${losslessWanted}`);
        const r = await fetch(`${ENGINE}/api/v1/playback`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                assetId: adamId, storefront,
                capabilities: { lossless: losslessWanted, atmos: _atmosOn, video: false },
                token: mk.developerToken ?? '',
                mediaUserToken: getMUT(),
            }),
        });
        if (!r.ok) { console.error(`[Adam] adamStartSession: engine ${r.status}`); return null; }
        const sess = await r.json();
        console.log(`[Adam] adamStartSession: session=${sess.sessionId} codec=${sess.codec} dur=${(sess.durationMs/1000).toFixed(1)}s`);
        return sess;
    };

    // Return current MK queue snapshot — useful for debugging from DevTools.
    window.adamGetQueueInfo = function () {
        const mk = _mkInstance;
        return {
            items:       mk?.queue?.items       ?? [],
            position:    mk?.queue?.position    ?? -1,
            nowPlaying:  mk?.nowPlayingItem     ?? null,
            storefrontId: mk?.storefrontId      ?? 'us',
            sessionId:   shared._sessionId,
            codec:       shared._vlcMode ? 'alac/vlc' : 'aac/mse',
            durationSec: shared._durationSec,
            posMs:       shared._vlcPosMs,
        };
    };
}
