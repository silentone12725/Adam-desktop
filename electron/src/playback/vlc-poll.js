// VLC status poll, end-of-track handling and session keep-alive.
import { classifyVlcEnd } from '../engine/vlc-end.js';
import { _adamToast } from './hotkeys.js';
import { t as _t } from '../engine/i18n.js';
import { createSilenceWatch } from '../engine/silent-playback.js';
import { lengthAfterOverrun } from '../engine/track-end.js';
import { reconcileVlcMprisStatus } from '../engine/mpris-status.js';
import { ENGINE } from './boot.js';
import { T } from './power.js';
import { _startLyricsFreeze, _stopLyricsFreeze } from './session-queue.js';
import { _requestVLCTransport, _vlcTransport } from './vlc-transport.js';
import { _mkInstance, bridgeDuration } from './mk-session.js';
import { stopVLCPoll } from './mv-player.js';
import { _prewarmNextAlac, _prewarmNextMv } from './prewarm.js';
import { handleTrackChange } from './core-playback.js';
import { _resumeCurrentPositionSec, _resumeSeekWhenReady } from './resume.js';
import { shared } from './shared.js';

function _vlcHandleLength(lengthMs) {
    if (!shared._vlcLengthSet && lengthMs > 0) {
        shared._vlcLengthSet = true;
        shared._durationSec = lengthMs / 1000;
        // _mkInstance is set by bridgeDuration in handleTrackChange when the
        // session opens. Use it here since mk is not in scope in startVLCPoll.
        if (_mkInstance) bridgeDuration(_mkInstance, shared._durationSec);
    }
    // Gapless: pre-warm next ALAC session as soon as VLC reports the duration
    // (first poll after track starts). Maximises time for the background
    // disk-cache download to complete before the track ends.
    if (!shared._nextAlacTried && !shared._nextAlacSession && shared._durationSec > 0) {
        shared._nextAlacTried = true;
        console.log(`[Adam Gapless] trigger at track start (dur=${shared._durationSec.toFixed(1)}s) — starting ALAC pre-warm`);
        _prewarmNextAlac().catch(() => {});
    }
    if (!shared._nextMvTried && !shared._nextMvSession && shared._durationSec > 0) {
        shared._nextMvTried = true;
        _prewarmNextMv().catch(() => {});
    }
}

function _vlcUpdatePosition(posMs, state, mkAudio) {
    const prevPos = shared._vlcPosMs;
    // VLC reports absolute fMP4 tfdt timestamps, so posMs is already the
    // correct song-timeline position. Guard posMs > 0: VLC returns -1/0
    // briefly before first decode; keep the snapped seek position during that window.
    if (!shared._vlcSeekFrozen && posMs > 0) shared._vlcPosMs = posMs;
    // Playing past the reported length means the audio is longer than reported: grow the length, never cut at it.
    const grown = lengthAfterOverrun(shared._vlcPosMs / 1000, shared._durationSec);
    if (grown !== shared._durationSec) {
        if (!shared._vlcOverrunLogged) { shared._vlcOverrunLogged = true; console.log(`[Adam VLC] playing past the reported ${shared._durationSec.toFixed(1)}s: the audio is longer, extending the length with it`); }
        shared._durationSec = grown;
        if (_mkInstance) bridgeDuration(_mkInstance, shared._durationSec);
    }
    if (shared._vlcPosMs !== prevPos) mkAudio.dispatchEvent(new Event('timeupdate'));
    // Update MPRIS position every ~1s (every 4 ticks × 250ms). A MusicKit
    // "playing" event may have been skipped while the VLC position was still
    // zero, leaving KDE stuck on Stopped despite audible lossless playback.
    // Only the active, settled VLC playback poll can repair that state.
    if (++shared._vlcTickCount % 4 === 0) {
        const status = reconcileVlcMprisStatus({
            state, positionMs: posMs, reportedStatus: shared._rendererMprisStatus,
            paused: shared._vlcPaused, loading: shared._vlcLoading, seeking: shared._vlcSeekFrozen,
        });
        const update = { position: shared._vlcPosMs * 1000 }; // ms → µs
        if (status) {
            update.status = status;
            shared._rendererMprisStatus = status;
        }
        window.adamBridge?.mprisUpdate?.(update);
    }
    // Burst-log every tick for 20 ticks (5s) after a seek.
    if (shared._seekBurstLog > 0) {
        shared._seekBurstLog--;
        const delta = posMs > 0 ? posMs - shared._vlcSeekTargetMs : null;
        const deltaStr = delta !== null ? ` Δ=${delta >= 0 ? '+' : ''}${delta}ms` : '';
        console.log(`[Adam VLC seek] poll  vlc.posMs=${posMs}ms  ui.pos=${shared._vlcPosMs}ms  target=${shared._vlcSeekTargetMs}ms${deltaStr}  state=${state}  frozen=${shared._vlcSeekFrozen}`);
        // Detect seek failure: VLC rewound (range request returned 416 or timed out).
        // _seekBurstLog > 10 means we're in the first ~2.5s of the seek window, so this
        // is a fresh rewind — not drift at the end of the burst. Use SeekReload (vlc/load
        // with startMs) which restarts VLC from the target time without a byte-range seek.
        if (delta !== null && delta < -5000 && shared._seekBurstLog > 10 && shared._sessionId && !shared._vlcSeekFrozen) {
            shared._seekBurstLog = 0;
            const reloadMs = shared._vlcSeekTargetMs;
            const seekRevision = shared._vlcSeekRevision;
            console.warn(`[Adam VLC seek] rewind detected Δ=${delta}ms — SeekReload fallback to ${reloadMs}ms`);
            shared._vlcSeekFrozen = true;
            shared._vlcPosMs = reloadMs;
            fetch(`${ENGINE}/api/v1/vlc/load`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ sessionId: shared._sessionId, assetId: shared._currentAssetId, startMs: reloadMs }),
                signal: shared._abortCtrl.signal,
            }).then(() => {
                if (seekRevision !== shared._vlcSeekRevision) return;
                shared._vlcSeekFrozen = false;
                shared._seekBurstLog = 20;
                shared._vlcPrevState = null;
            }).catch(() => { if (seekRevision === shared._vlcSeekRevision) shared._vlcSeekFrozen = false; });
        }
    } else if (shared._vlcTickCount % 20 === 0) {
        // Log position every ~5 seconds during normal playback.
        console.log(`[Adam VLC] pos=${posMs}ms state=${state}`);
    }
}

// The engine drops a session nothing has used for hours, and also when it restarts. Pausing a track for a long time
// would then leave Play with nothing to resume. While a track is open the session is touched periodically; if the engine
// reports it gone (404), the track is reopened at the saved position the next time the user presses Play.
export const _SESSION_KEEPALIVE_MS = 10 * 60 * 1000;

export const _LONG_PAUSE_MS        = 5 * 60 * 1000;

export let _sessionLost  = null; // { sessionId, adamId, positionSec } once the engine no longer knows the open session

export async function _touchSession() {
    const sessionId = shared._sessionId;
    if (!sessionId) return;
    try {
        const r = await fetch(`${ENGINE}/api/v1/playback/${encodeURIComponent(sessionId)}/touch`,
            { method: 'POST', signal: AbortSignal.timeout(5000) });
        if (r.status === 404 && shared._sessionId === sessionId && !_sessionLost) {
            _sessionLost = { sessionId, adamId: shared._currentAssetId, positionSec: _resumeCurrentPositionSec() };
            console.warn(`[Adam Engine] session ${sessionId} expired at ${_sessionLost.positionSec.toFixed(1)}s — will reopen on play`);
        }
    } catch (_) { /* engine unreachable: nothing to learn, the next tick retries */ }
}

export async function _reopenCurrentTrack(positionSec) {
    const mk = _mkInstance;
    const adamId = shared._currentAssetId;
    _sessionLost = null;
    if (!mk?.nowPlayingItem || !adamId) return false;
    _resumeSeekWhenReady(mk, { adamId, positionSec });
    try { return await handleTrackChange(mk); }
    catch (e) { console.warn('[Adam Engine] reopen after expired session failed:', e?.message || e); return false; }
}

// Bounded reload-from-position recovery (PR #1).
function _vlcRetryFrom(posMs, mkAudio, delay) {
    const sessionId = shared._sessionId;
    const assetId = shared._currentAssetId;
    setTimeout(async () => {
        if (shared._sessionId !== sessionId || !shared._vlcMode) return;
        try {
            const response = await fetch(`${ENGINE}/api/v1/vlc/load`, {
                method: 'POST', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ sessionId, assetId, startMs: posMs }),
                signal: AbortSignal.any([AbortSignal.timeout(15000), shared._abortCtrl.signal]),
            });
            if (response.status === 404) { _reopenCurrentTrack(posMs / 1000); return; } // session expired: open a new one
            if (!response.ok) throw new Error(`VLC reload: HTTP ${response.status}`);
            if (shared._sessionId !== sessionId) return;
            shared._vlcPosMs = posMs;
            shared._vlcLoading = true;
            // A pause pressed while the reload was on its way reached no media: send it again.
            if (shared._vlcPaused) { _vlcTransport.reset(); await _requestVLCTransport(true); }
        } catch (error) {
            if (shared._sessionId === sessionId) console.warn('[Adam VLC] recovery failed:', error.message);
        } finally {
            if (shared._sessionId === sessionId && shared._vlcMode) startVLCPoll(mkAudio);
        }
    }, delay);
}

function _vlcHandleEnded(posMs, mkAudio, reason = 'ended') {
    stopVLCPoll();
    // Reload the cached source and apply startMs after playback opens: SetTime alone cannot restart a player that has
    // reached EOF. A failed read is retried a bounded number of times; the real end of the data is not (see vlc-end.js),
    // which is what made a track whose length MusicKit overstated replay its last seconds 2-3 times.
    const trackEndMs = Math.round(shared._durationSec * 1000);
    const end = classifyVlcEnd({ posMs, trackEndMs, reason, retryCount: shared._vlcRetryCount, sourceEof: shared._vlcSourceEof, sourceFailed: shared._vlcSourceFailed });
    if (end.action === 'retry') {
        shared._vlcRetryCount++;
        if (end.fromMs === 0) shared._vlcSeekOffsetMs = 0;
        console.warn(`[Adam VLC] ${end.fromMs === 0 ? 'premature end' : 'false end'} at ${posMs}ms (track=${trackEndMs}ms) — reloading to resume at ${end.fromMs}ms attempt ${shared._vlcRetryCount}`);
        _vlcRetryFrom(end.fromMs, mkAudio, end.delayMs);
        return;
    }
    if (end.action === 'stop') {
        shared._vlcPaused = true;
        shared._vlcLoading = false;
        mkAudio.dispatchEvent(new Event('pause'));
        // VLC is already terminal. Its source is closed by the existing
        // stop/reload lifecycle; do not enqueue a stop against a later track.
        // libvlc is finished with this source, so Play opens the track again instead of resuming.
        const resumeSec = posMs > 2000 ? posMs / 1000 : 0;
        shared._vlcRestart = () => _reopenCurrentTrack(resumeSec);
        _adamToast(_t('playbackFailed'));
        return;
    }
    if (end.shortOfReported) {
        console.log(`[Adam VLC] the track's data ends at ${posMs}ms, short of the reported ${trackEndMs}ms — advancing`);
    }
    if (shared._allowCDNTransition) {
        // CDN gate is open: user already clicked an external play button.
        // The NPIDF triggered by that click will handle the track change;
        // calling _adamNext here would advance to the wrong track.
        console.log('[Adam VLC] ended — _adamNext suppressed (CDN gate open)');
    } else {
        console.log('[Adam VLC] ended → _adamNext');
        shared._adamNextRef?.().catch(() => {});
    }
}

function _vlcHandleStateChange(state, prev, posMs, mkAudio) {
    if (state === 'playing') {
        shared._vlcPaused = false;
        _stopLyricsFreeze();
        // Capture before clearing: wasLoading=true means VLC's initial startup sequence
        // went through a transient 'paused' state (opening→paused→playing). In that case
        // audio.play() never fired, so MK is still stuck in paused UI — dispatch 'playing'.
        const wasLoading = shared._vlcLoading;
        shared._vlcLoading = false;
        // Dispatch 'playing' for:
        //   a) Initial start or loading transition (prev !== 'paused', or wasLoading)
        //   b) Post-seek resume (fromSeek)
        // Skip when user resumed from a manual pause — audio.play() override already
        // dispatched 'playing' and resolved MK's internal promise to avoid double-play.
        const fromSeek = shared._vlcPostSeek;
        shared._vlcPostSeek = false;
        if (prev !== 'paused' || fromSeek || wasLoading) mkAudio.dispatchEvent(new Event('playing'));
    }
    if (state === 'paused') {
        // Suppress spurious pause events during initial load (opening→paused→playing)
        // and during post-seek (SetTime→paused→playing). Both are transient VLC states
        // that the user did not trigger and should not be surfaced to MusicKit.
        if (!shared._vlcPostSeek && !shared._vlcLoading) {
            shared._vlcPaused = true;
            mkAudio.dispatchEvent(new Event('pause'));
            _startLyricsFreeze(mkAudio);
        }
    }
    // VLC goes playing → ended → stopped in quick succession.
    // If the 250ms poll fires after the ended state has already passed,
    // we see playing → stopped and must treat it as a track end too.
    if (state === 'error' || state === 'ended' || (state === 'stopped' && (prev === 'playing' || prev === 'ended'))) {
        _vlcHandleEnded(Math.max(posMs, shared._vlcPosMs), mkAudio, state);
    }
}

async function _vlcPollTick(mkAudio, mySession, generation = shared._vlcPollGeneration) {
    if (shared._vlcFetching || generation !== shared._vlcPollGeneration) return;
    shared._vlcFetching = true;
    const transportRevision = _vlcTransport.revision;
    try {
        const r = await fetch(`${ENGINE}/api/v1/vlc/time`, { signal: AbortSignal.timeout(4000) });
        if (!r.ok) throw new Error(`VLC status: HTTP ${r.status}`);
        if (shared._sessionId !== mySession || generation !== shared._vlcPollGeneration) return;
        shared._vlcErrCount = 0;
        const { posMs, lengthMs, state, volume, muted, eof, failed, audioPlayed } = await r.json();
        if (shared._sessionId !== mySession || generation !== shared._vlcPollGeneration || transportRevision !== _vlcTransport.revision || _vlcTransport.pending) return; // stale after command/skip
        shared._vlcSyncVolume?.(volume, muted);
        shared._vlcSourceEof = eof === true;
        shared._vlcSourceFailed = failed === true;
        _vlcHandleLength(lengthMs);
        _vlcUpdatePosition(posMs, state, mkAudio);
        // VLC keeps saying "playing" while it decodes nothing: treat the stall as a failed read and reload from here.
        if (!shared._vlcSeekFrozen && _vlcSilence.observe({ state, posMs, played: audioPlayed })) {
            console.warn(`[Adam VLC] playing but silent at ${posMs}ms (no audio buffers played) — reloading`);
            _vlcHandleEnded(Math.max(posMs, shared._vlcPosMs), mkAudio, 'error');
            return;
        }
        if (state === shared._vlcPrevState) return;
        const prev = shared._vlcPrevState;
        shared._vlcPrevState = state;
        console.log(`[Adam VLC] state: ${prev ?? 'null'} → ${state}  posMs=${posMs}  frozen=${shared._vlcSeekFrozen}`);
        // Suppress playing/pause events while a seek is in-flight.
        // Go's pause→SetMediaTime→resume emits paused/playing transitions that
        // would trigger MK's PlayActivity crash cascade if dispatched mid-seek.
        if (shared._vlcSeekFrozen) return;
        _vlcHandleStateChange(state, prev, posMs, mkAudio);
    } catch (_) {
        if (shared._sessionId !== mySession || generation !== shared._vlcPollGeneration) return;
        // Keep checking for engine recovery; a transient failure must not
        // permanently stop status updates and strand the controls.
        if (++shared._vlcErrCount === 5) mkAudio.dispatchEvent(new Event('waiting'));
    } finally {
        if (generation === shared._vlcPollGeneration) shared._vlcFetching = false;
    }
}

let _vlcSilence;

export function startVLCPoll(mkAudio) {
    stopVLCPoll();
    _vlcSilence.reset();
    shared._vlcPrevState = null;
    shared._vlcErrCount  = 0;
    shared._vlcTickCount = 0;
    shared._vlcLengthSet = false;
    shared._vlcSourceEof = false;
    shared._vlcSourceFailed = false;
    shared._vlcRestart = null;
    shared._vlcOverrunLogged = false;
    shared._vlcFetching  = false;
    const mySession = shared._sessionId; // capture — discard responses that arrive after a track skip
    const generation = shared._vlcPollGeneration;
    shared._vlcPollTimer = setInterval(() => _vlcPollTick(mkAudio, mySession, generation), T().poll);
}

// Polls _engineCaps.lossless every 100 ms until true or timeoutMs elapses.
// Only waits on the first call after startup (or after a DRM re-auth resets
// _losslessWaitDone). Once it times out once we skip all future waits — CBCS
// state won't flip mid-session and we can't pay +2.5 s per track when unavailable.
export function waitForLossless(timeoutMs) {
    if (shared._streamingQuality === 'high-quality') return Promise.resolve(); // user forced AAC
    if (shared._engineCaps.lossless || shared._losslessWaitDone) return Promise.resolve();
    return new Promise(resolve => {
        const deadline = Date.now() + timeoutMs;
        const tick = () => {
            if (shared._engineCaps.lossless || Date.now() >= deadline) {
                shared._losslessWaitDone = true;
                resolve();
            } else {
                setTimeout(tick, 100);
            }
        };
        tick();
    });
}

// Load-time statements, run by engine-playback.js in their original order.
export function initVlcPoll() {
    _vlcSilence = createSilenceWatch();
}
