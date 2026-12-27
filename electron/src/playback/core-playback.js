// Track change: session resolution and the AAC, lossless and direct-play paths.
import { extractItemId as _extractItemId, isVideoType as _isVideoType } from '../engine/catalog.js';
import { t as _t } from '../engine/i18n.js';
import { playbackMode, leaveLossless } from '../engine/handoff.js';
import { PLAY_STATE } from '../engine/playstate.js';
import { actualDurationSec } from '../engine/track-end.js';
import { getMKAudio, getMUT } from '../engine/mk-dom.js';
import { ENGINE } from './boot.js';
import { T } from './power.js';
import { _vlcVolPersist, _rememberVlcVolume } from './vlc-state.js';
import { _itemTypes, _isVideoId, _startLyricsFreeze, _stopLyricsFreeze } from './session-queue.js';
import { _vlcTransport, _requestVLCTransport } from './vlc-transport.js';
import { _hoverSessions, GAPLESS_STREAM_LEAD, _atmosOn } from './prewarm-state.js';
import { installPlayProxy } from './cdn-block.js';
import { bridgeDuration, unbridgeDuration, setPlayState, genStale } from './mk-session.js';
import { showQualityBadge, deleteSession } from './quality-badge.js';
import { pipeToSourceBuffer, mseSeekToTime } from './mse-pipe.js';
import { stopVLCPoll, startMVPipeline } from './mv-player.js';
import { startVLCPoll, waitForLossless } from './vlc-poll.js';
import {
    _fetchAudioAnalysis, _prewarmNextAac, _prewarmNextMv, _discardNextAacStream, _prefetchNextAacStream,
} from './prewarm.js';
import { _scFactor, _eqSync, _audioFadeGain } from './sound-check.js';
import {
    _crossfadeMode, _crossfadeSec, _xfPlannedSec, _xfPlanSession, _xfCancel, _xfPlanAdaptive,
    _xfAdaptiveDuration, _xfDecision, _xfFadeIn, _xfFadeOut,
} from './crossfade.js';
import { _adamToast, _broadcastNowPlaying } from './hotkeys.js';
import { shared } from './shared.js';

// ── Core playback handler ─────────────────────────────────────────────────────

async function _handleNullNPIDF(mk) {
    // MK fires a null NPIDF during queue transitions (setQueue resets the element).
    // Clear the load() shadow so MK can reset its audio element and proceed with
    // its own CDN URL assignment — the real NPIDF's handleTrackChange re-installs it.
    const tmpAudio = getMKAudio();
    if (tmpAudio) { try { delete tmpAudio.load; } catch (_) {} }
    if (shared._allowCDNTransition) {
        // CDN gate is open: null NPIDF is expected during setQueue; real NPIDF follows.
        console.log('[NPIDF] null-item with CDN gate open — waiting for real NPIDF');
        return null;
    }
    console.log('[NPIDF] null-item (station/queue transition) — load() shadow cleared, waiting for real NPIDF');
    const genSnapshot = shared._generation;
    await new Promise(r => setTimeout(r, 200));
    if (shared._generation !== genSnapshot) return null; // real NPIDF handler already took over
    return mk.nowPlayingItem; // may still be null → caller should return
}

export function _closeCDNGate(mk) {
    if (!shared._allowCDNTransition) return;
    shared._allowCDNTransition = false;
    if (shared._externalPlayGateTimer) { clearTimeout(shared._externalPlayGateTimer); shared._externalPlayGateTimer = null; }
    if (shared._mkApiSaved) { mk.play = shared._mkApiSaved.play; mk.setQueue = shared._mkApiSaved.setQueue; mk.changeToMediaAtIndex = shared._mkApiSaved.changeToMediaAtIndex; shared._mkApiSaved = null; }
    if (shared._savedAacApiRestore) { shared._savedAacApiRestore(); shared._savedAacApiRestore = null; }
    if (shared._savedGateTracingCleanup) { shared._savedGateTracingCleanup(); shared._savedGateTracingCleanup = null; }
    shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1;
    shared._pendingPlaylistFetch = null;
}

let _sessionReleasePending;

function _resetPlaybackState() {
    setPlayState(PLAY_STATE.IDLE, 'reset');
    _xfCancel();
    if (_audioFadeGain) _audioFadeGain.gain.value = 1;
    if (shared._pipeCtrl)  { shared._pipeCtrl.abort();  shared._pipeCtrl  = null; }
    if (shared._abortCtrl) { shared._abortCtrl.abort(); shared._abortCtrl = null; }
    shared._ourBlobUrl = null;
    // Preserve last completed MSE so the user can seek within the ended track
    // until the new track's element src change clears it.
    if (shared._streamComplete && shared._activeMs?.readyState === 'ended') {
        shared._prevMs = shared._activeMs; shared._prevSb = shared._activeSb;
    } else {
        shared._prevMs = null; shared._prevSb = null;
    }
    shared._activeSb = null; shared._activeMs = null; shared._activeStreamBase = '';
    shared._seekable = false; shared._seekTarget = -Infinity; shared._ourSeekPending = false; shared._ourSeekTarget = -Infinity;
    shared._streamComplete = false; shared._chunkCache = null; shared._msePaused = false;
    if (shared._seekFetchCtrl) { shared._seekFetchCtrl.abort(); shared._seekFetchCtrl = null; }
    // VLC state reset
    shared._vlcMode = false; window._adamVlcMode = false; shared._syncVLCControls(); shared._vlcPosMs = 0; shared._vlcPaused = false; _stopLyricsFreeze(); shared._vlcSeekFrozen = false; shared._vlcRetryCount = 0; shared._vlcSeekOffsetMs = 0; shared._vlcPrevState = null; shared._vlcLoading = false; shared._seekBurstLog = 0; shared._vlcPostSeek = false; shared._vlcWasPlaying = false; shared._vlcSeekTargetMs = 0;
    shared._vlcSyncVolume = null;
    shared._vlcRestart = null; // the failed track is gone: Play must not reopen it over the next one
    shared._scVlcReapply = null; // VLC volume closure is per-track; drop the stale reference
    shared._nextAlacTried = false; shared._nextAlacRetries = 0; shared._audioAnalysis = null;
    // Preserve _nextAacSession/_nextMvSession across reset (mirrors the
    // ALAC path above): reset runs at the top of handleTrackChange, BEFORE
    // _resolveSession reads the pre-warm. Nulling it here defeated the gapless
    // HIT entirely and leaked the pre-warmed engine session. _htcDiscardStalePrewarms
    // drops it on a track mismatch; _resolveSession consumes it on a hit.
    shared._nextAacTried = false;
    shared._nextMvTried  = false;
    if (shared._vlcSeekTimer) { clearTimeout(shared._vlcSeekTimer); shared._vlcSeekTimer = null; }
    stopVLCPoll();
    unbridgeDuration();
    // Wait across superseded resets too: reopening the same song must not reuse a session being deleted.
    _sessionReleasePending = Promise.all([_sessionReleasePending, deleteSession(shared._sessionId)]).then(() => {});
    shared._sessionId      = null;
    shared._currentAssetId = null;
    shared._durationSec = 0;
    // Do NOT reset _losslessWaitDone here — it's a one-shot per DRM state change,
    // not per track. Resetting it would re-enable the 2.5 s wait on every skip.
    showQualityBadge(null);
    return _sessionReleasePending;
}

async function _resolveSession(item, adamId, sf, mk) {
    const isVideo = _isVideoType(item.type);
    // NPIDF is the most reliable place to learn a track's type — record it so a
    // later cross-container jump rebuilds the queue with the right descriptor.
    if (adamId) _itemTypes.set(adamId, isVideo ? 'music-videos' : 'songs');
    const losslessWanted = shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality';
    if (!isVideo && losslessWanted && shared._nextAlacSession?.adamId === adamId) {
        const sess = shared._nextAlacSession.sess;
        shared._nextAlacSession = null;
        console.log(`[Adam Gapless] ✓ HIT — using pre-warmed ${sess.sessionId} codec=${sess.codec} dur=${(sess.durationMs/1000).toFixed(1)}s (saved ~2–5s webplayback+CDN)`);
        return sess;
    }
    if (!isVideo && !losslessWanted && shared._nextAacSession?.adamId === adamId) {
        const sess = shared._nextAacSession.sess;
        shared._nextAacSession = null;
        console.log(`[Adam Gapless AAC] ✓ HIT — using pre-warmed ${sess.sessionId} codec=${sess.codec} dur=${(sess.durationMs/1000).toFixed(1)}s`);
        return sess;
    }
    if (isVideo && shared._nextMvSession?.adamId === adamId) {
        const sess = shared._nextMvSession.sess;
        shared._nextMvSession = null;
        console.log(`[Adam Gapless MV] ✓ HIT — using pre-warmed ${sess.sessionId} dur=${(sess.durationMs/1000).toFixed(1)}s`);
        return sess;
    }
    if (_hoverSessions.has(adamId)) {
        const entry = _hoverSessions.get(adamId);
        // Only use if the pre-warmed type matches (song vs MV) — same-ID conflicts are
        // theoretically impossible but guard anyway to avoid handing a song session to MV.
        if (entry.isVideo === isVideo) {
            _hoverSessions.delete(adamId);
            console.log(`[Adam Hover] ✓ HIT — using hover pre-warmed ${isVideo ? 'MV' : 'audio'} ${entry.sess.sessionId} codec=${entry.sess.codec} dur=${(entry.sess.durationMs/1000).toFixed(1)}s`);
            return entry.sess;
        }
    }
    if (isVideo) console.log(`[Adam MV quality] opening ${adamId} with a ${shared._mvMaxHeight >= 2160 ? '4K (2160p)' : shared._mvMaxHeight + 'p'} limit`);
    const sessResp = await fetch(`${ENGINE}/api/v1/playback`, {
        method:  'POST',
        signal: AbortSignal.timeout(20000),
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
            assetId:    adamId,
            storefront: sf,
            capabilities: {
                lossless: losslessWanted,
                hiRes:    losslessWanted && shared._streamingQuality === 'hi-res-lossless',
                atmos:    _atmosOn,
                video:    isVideo,
            },
            mvMaxHeight:    shared._mvMaxHeight,
            token:          mk.developerToken ?? '',
            mediaUserToken: getMUT(),
        }),
    });
    if (!sessResp.ok) throw new Error(`Session ${sessResp.status}: ${await sessResp.text()}`);
    return sessResp.json();
}

async function _mseRecoverPipe(err, sb, mkAudio, ms, myStreamBase, pipeCtrl, durationSec, t0) {
    if (pipeCtrl.signal.aborted) return;
    const bufEnd = sb.buffered.length > 0 ? sb.buffered.end(sb.buffered.length - 1) : 0;
    console.warn('[Adam MSE] pipe error — recovering from', bufEnd.toFixed(1) + 's:', err.message);
    // 'ended' means Chrome called endOfStream('decode') internally due to a bad
    // fragment — it is NOT a terminal state: calling appendBuffer on a SB whose
    // MS is ended re-opens the MS to 'open' per the MSE spec. Treat 'ended' the
    // same as 'open' for recovery purposes so we can resume after the bad frame.
    if (ms.readyState === 'closed') { console.error('[Adam MSE] ms=closed, no recovery'); return; }
    if (ms.readyState === 'ended') console.warn('[Adam MSE] ms=ended (Chrome decode-error path) — attempting resume');
    try {
        const resumeUrl = bufEnd > 1 ? `${myStreamBase}&t=${bufEnd.toFixed(3)}` : myStreamBase;
        const resp = await fetch(resumeUrl, { signal: pipeCtrl.signal });
        if (!resp.ok || pipeCtrl.signal.aborted) { resp?.body?.cancel(); return; }
        await pipeToSourceBuffer(sb, mkAudio, resp, pipeCtrl.signal, ms, durationSec, t0);
    } catch (e2) {
        if (!pipeCtrl.signal.aborted) {
            console.error('[Adam MSE] recovery failed:', e2.message);
            if (ms.readyState === 'open') try { ms.endOfStream(); } catch (_) {}
        }
    }
}

async function _setupMSEPath(mkAudio, sess, mk, ctrl, t0) {
    shared._seekable    = sess.capabilities?.seekable ?? false;
    shared._chunkCache  = { sessionId: shared._sessionId, chunks: [], byteSize: 0 };
    const audioPath  = sess.streams?.audio ?? `/api/v1/playback/${shared._sessionId}/audio`;
    const streamBase = `${ENGINE}${audioPath}?raw=1`;
    shared._activeStreamBase = streamBase;

    const ms      = new MediaSource();
    const blobUrl = URL.createObjectURL(ms);
    shared._ourBlobUrl   = blobUrl;
    // New src detaches the old MediaSource — prev session can no longer be seeked.
    shared._prevMs = null; shared._prevSb = null;
    shared._nativeSrcSet.call(mkAudio, blobUrl);

    delete mkAudio.load;
    HTMLMediaElement.prototype.load.call(mkAudio);
    mkAudio.load = () => {};

    try {
        await new Promise((resolve, reject) => {
            ctrl.signal.addEventListener('abort', () => reject(new Error('aborted')), { once: true });
            ms.addEventListener('sourceopen', resolve, { once: true });
        });
    } finally {
        URL.revokeObjectURL(blobUrl);
    }
    if (ctrl.signal.aborted) return;
    if (shared._durationSec > 0) { try { ms.duration = shared._durationSec; } catch (_) {} }

    const sb = ms.addSourceBuffer('audio/mp4; codecs="mp4a.40.2"');
    sb.addEventListener('error', () => {
        console.error('[Adam MSE] SourceBuffer error — audio.error=' + (mkAudio.error ? mkAudio.error.code + ' ' + mkAudio.error.message : 'none') +
            ' src=' + (mkAudio.currentSrc ? mkAudio.currentSrc.slice(0, 24) : '(empty)') + ' ms=' + ms.readyState + ' updating=' + sb.updating +
            ' buf=' + (sb.buffered.length > 0 ? sb.buffered.start(0).toFixed(1) + '-' + sb.buffered.end(sb.buffered.length-1).toFixed(1) + 's' : 'empty'));
    });
    shared._activeSb = sb; shared._activeMs = ms;

    // Mirror VLC play/pause pattern — override pause/paused on the element instance
    const _nativeMSEPause = HTMLMediaElement.prototype.pause.bind(mkAudio);
    shared._msePaused = false;
    Object.defineProperty(mkAudio, 'paused', {
        get: () => shared._msePaused,
        configurable: true,
    });
    mkAudio.pause = () => {
        shared._msePaused = true;
        _nativeMSEPause();
    };

    mkAudio.addEventListener('loadedmetadata', function onMeta() {
        try {
            if (sb.buffered.length > 0 && sb.buffered.start(0) > mkAudio.currentTime + 0.1)
                mkAudio.currentTime = sb.buffered.start(0);
            else if (sb.buffered.length === 0)
                sb.addEventListener('updateend', () => { try { if (sb.buffered.length > 0 && sb.buffered.start(0) > mkAudio.currentTime + 0.1) mkAudio.currentTime = sb.buffered.start(0); } catch(_){} }, { once: true });
        } catch (_) {}
    }, { once: true });

    shared._pipeCtrl = new AbortController();
    const pipeCtrl = shared._pipeCtrl;
    const myStreamBase = streamBase;
    // Gapless: if the next-track stream was pre-opened during the previous
    // track's tail and matches this session, feed the already-connected Response
    // to the pipe (skips connect+TTFB). Otherwise open a fresh fetch by URL.
    // Take ownership without aborting its ctrl — that would kill the body stream.
    let pipeInput = streamBase;
    if (shared._nextAacStreamResp?.sessionId === shared._sessionId) {
        pipeInput = shared._nextAacStreamResp.resp;
        shared._nextAacStreamResp = null; // ownership transferred; do NOT abort its ctrl
        console.log(`[Adam Gapless AAC] ✓ stream HIT — using pre-opened response for ${shared._sessionId}`);
    } else if (shared._nextAacStreamResp) {
        _discardNextAacStream(); // pre-opened for a different session — drop it
    }
    pipeToSourceBuffer(sb, mkAudio, pipeInput, pipeCtrl.signal, ms, shared._durationSec, t0)
        .catch(err => _mseRecoverPipe(err, sb, mkAudio, ms, myStreamBase, pipeCtrl, shared._durationSec, t0));

    // Fade independently of the user's volume and mute controls.
    _xfFadeIn(mkAudio);

    // Pre-open the next track's stream near this track's end (once per session);
    // also fade the outgoing track's tail out when crossfade is enabled.
    let _gaplessArmed = false, _xfFadedOut = false;
    const onGaplessTick = () => {
        // The audio that will actually play decides where this track ends (see engine/track-end.js).
        const trackSec = actualDurationSec({ elementDurationSec: mkAudio.duration, streamComplete: shared._streamComplete, reportedSec: shared._durationSec });
        if (ctrl.signal.aborted || trackSec <= 0) return;
        const remaining = trackSec - mkAudio.currentTime;

        // When audio analysis is available, use fadeOut.startMs as the actual
        // gapless-arm point — this is where the track naturally starts decaying,
        // matching Android's PlayerAudioFadeControl which arms at fadeOut.startInMilliseconds.
        // Fall back to the fixed GAPLESS_STREAM_LEAD constant when analysis is absent.
        const analysisLeadSec = shared._audioAnalysis?.fadeOut
            ? Math.max(GAPLESS_STREAM_LEAD, (trackSec * 1000 - shared._audioAnalysis.fadeOut.startMs) / 1000)
            : GAPLESS_STREAM_LEAD;

        if (!_gaplessArmed && remaining <= analysisLeadSec) {
            _gaplessArmed = true;
            _prefetchNextAacStream();
            // After gapless caching, precompute the Adaptive fade length offline
            // (background, non-blocking) so the tail handler needs no live sampling.
            if (_crossfadeMode === 'adaptive') _xfPlanAdaptive();
        }

        // When audio analysis reports a fadeOut window, use it as the effective
        // crossfade duration instead of the user-configured or adaptive value.
        // fadeOut.endMs marks full silence; startMs is when the decay begins.
        const analysisCrossfadeSec = shared._audioAnalysis?.fadeOut
            ? Math.max(1, (shared._audioAnalysis.fadeOut.endMs - shared._audioAnalysis.fadeOut.startMs) / 1000)
            : null;
        const effectiveCrossfadeSec = analysisCrossfadeSec ?? _crossfadeSec;

        if (!_xfFadedOut && effectiveCrossfadeSec > 0 && remaining <= effectiveCrossfadeSec) {
            // Dynamic decision (Apple Music Android parity). 'wait' leaves
            // _xfFadedOut false so we keep polling: if the station appends its
            // pick before the track ends we still fade over the time that's left,
            // turning "sometimes" into "every time".
            const d = _xfDecision();
            if (d === 'fade') {
                if (analysisCrossfadeSec != null) {
                    // Audio analysis path: use the actual fade window from Apple's data.
                    // This is the exact duration Android uses in PlayerAudioFadeControl
                    // when CrossFadeState.AUTOMATIC mode is backed by audio-analysis data.
                    _xfFadedOut = true; _xfFadeOut(mkAudio, remaining, analysisCrossfadeSec);
                } else if (_crossfadeMode === 'adaptive') {
                    // Prefer the offline plan (computed from the cached ending);
                    // fall back to live loudness sampling if it isn't ready.
                    const dur = (_xfPlanSession === shared._sessionId && _xfPlannedSec != null)
                        ? _xfPlannedSec : _xfAdaptiveDuration();
                    if (remaining <= dur) { _xfFadedOut = true; _xfFadeOut(mkAudio, remaining, dur); }
                    // else keep polling — re-evaluate as the ending approaches.
                } else {
                    _xfFadedOut = true; _xfFadeOut(mkAudio, remaining);
                }
            }
            else if (d === 'skip-gapless') { _xfFadedOut = true; shared._xfSkipNextFadeIn = true; }
            else if (d === 'skip')         { _xfFadedOut = true; }
            // 'wait' → do nothing this tick; re-evaluate on the next timeupdate.
        }
        if (_gaplessArmed && (_xfFadedOut || effectiveCrossfadeSec <= 0)) {
            mkAudio.removeEventListener('timeupdate', onGaplessTick);
        }
    };
    mkAudio.addEventListener('timeupdate', onGaplessTick);
    // A seek after the fade-out began must bring the level back; the next tick fades again if it lands in the tail.
    const onXfSeek = () => {
        if (!_xfFadedOut) return;
        _xfFadedOut = false;
        shared._xfSkipNextFadeIn = false;
        _xfCancel();
        mkAudio.addEventListener('timeupdate', onGaplessTick);
    };
    mkAudio.addEventListener('seeking', onXfSeek);
    ctrl.signal.addEventListener('abort', () => {
        mkAudio.removeEventListener('timeupdate', onGaplessTick);
        mkAudio.removeEventListener('seeking', onXfSeek);
    }, { once: true });

    const onSeeking = () => {
        if (ctrl.signal.aborted) return;
        if (!shared._ourSeekPending) return;
        shared._ourSeekPending = false;
        mseSeekToTime(shared._ourSeekTarget, mkAudio, sb, ms);
    };

    const tryPlay = () => {
        if (ctrl.signal.aborted) return;
        mkAudio.addEventListener('seeking', onSeeking);
        if (shared._ourSeekPending) {
            shared._ourSeekPending = false;
            mseSeekToTime(shared._ourSeekTarget, mkAudio, sb, ms);
            return;
        }
        shared._nativePlay().catch(e => console.warn('[Adam MSE] play():', e));
    };

    if (mkAudio.readyState >= 3) tryPlay();
    else mkAudio.addEventListener('canplay', tryPlay, { once: true });

    // Gapless: when the MSE stream ends and audio plays through, advance to the
    // next track directly. MK's own auto-advance is blocked by our load no-op and
    // the CDN gate, so we mirror the VLC path's explicit _adamNext() call.
    const onAACEnded = () => {
        if (ctrl.signal.aborted) return;
        if (shared._allowCDNTransition) { console.log('[Adam MSE] ended — _adamNext suppressed (CDN gate open)'); return; }
        console.log('[Adam MSE] audio ended → _adamNext');
        shared._adamNextRef?.().catch(() => {});
    };
    mkAudio.addEventListener('ended', onAACEnded);

    ctrl.signal.addEventListener('abort', () => {
        mkAudio.removeEventListener('seeking', onSeeking);
        mkAudio.removeEventListener('canplay', tryPlay);
        mkAudio.removeEventListener('ended', onAACEnded);
        delete mkAudio.paused;
        delete mkAudio.pause;
        shared._msePaused = false;
        unbridgeDuration();
    }, { once: true });

    console.log(`[Adam MSE] AAC stream open +${((performance.now()-t0)/1000).toFixed(2)}s`);
}

async function _setupVLCPath(mkAudio, sess, adamId, ctrl, t0) {
    _vlcTransport.reset(false);
    shared._vlcMode = true;
    window._adamVlcMode = true; // expose for CDP diagnostics
    shared._syncVLCControls();

    // Keep mkAudio in a perpetual loading state via an open MediaSource.
    // MK's state machine reads DOM events (playing, pause, timeupdate, ended)
    // from this element; actual audio comes from libvlc → system sound device.
    shared._allowCDNTransition = false;
    const _silentMs  = new MediaSource();
    const _silentUrl = URL.createObjectURL(_silentMs);
    shared._prevMs = null; shared._prevSb = null;
    shared._nativeSrcSet.call(mkAudio, _silentUrl);
    delete mkAudio.load;
    HTMLMediaElement.prototype.load.call(mkAudio);
    mkAudio.load = () => {};

    shared._vlcPaused = false;
    shared._syncVLCControls();
    Object.defineProperty(mkAudio, 'paused', {
        get: () => shared._vlcPaused,
        configurable: true,
    });

    shared._vlcPosMs = 0;
    Object.defineProperty(mkAudio, 'currentTime', {
        get: () => shared._vlcPosMs / 1000,
        set: () => {},
        configurable: true,
    });

    let _vlcVolume = _vlcVolPersist; // restore volume from previous track
    let _vlcMuted = false;
    let _vlcPreMuteVol = _vlcVolume;
    let _vlcVolSetting = false;
    // Sound Check scales the posted volume by _scFactor (1.0 = off/no attenuation).
    let _vlcVolPostedAt = 0;
    const _postVlcVol = (vol) => (_vlcVolPostedAt = performance.now(), fetch(`${ENGINE}/api/v1/vlc/volume`, {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ volume: Math.round(vol * _scFactor) }),
    }).catch(() => {}));
    // Expose a scaled-volume repost so Sound Check can reapply when the factor
    // changes mid-track. Cleared on the next reset via _resetPlaybackState.
    shared._scVlcReapply = () => _postVlcVol(_vlcMuted ? 0 : _vlcVolume);
    const _dispatchVolChange = () => {
        if (_vlcVolSetting) return;
        _vlcVolSetting = true;
        try { mkAudio.dispatchEvent(new Event('volumechange')); }
        finally { _vlcVolSetting = false; }
    };
    shared._vlcSyncVolume = (volume, muted) => {
        if (!Number.isFinite(volume)) return;
        // A poll reply can predate our own volume POST; never let it undo the user's change.
        if (performance.now() - _vlcVolPostedAt < 1500) return;
        // Compare in the engine's (scaled) domain so rounding cannot fake a mixer change.
        if (Math.round(_vlcVolume * _scFactor) === volume && _vlcMuted === !!muted) return;
        const requested = Math.round(volume / (_scFactor || 1));
        _vlcVolume = requested;
        _rememberVlcVolume(requested);
        _vlcMuted = !!muted;
        _dispatchVolChange();
    };
    Object.defineProperty(mkAudio, 'volume', {
        get: () => _vlcVolume / 100,
        set: (v) => {
            if (_vlcVolSetting) return;
            const newVol = Math.max(0, Math.min(200, Math.round(v * 100)));
            if (newVol === _vlcVolume) return;
            _vlcVolume = newVol;
            _rememberVlcVolume(newVol);
            if (_vlcVolume > 0) _vlcMuted = false;
            _postVlcVol(_vlcMuted ? 0 : _vlcVolume);
            _dispatchVolChange();
        },
        configurable: true,
    });
    Object.defineProperty(mkAudio, 'muted', {
        get: () => _vlcMuted,
        set: (v) => {
            _vlcMuted = !!v;
            if (_vlcMuted) { _vlcPreMuteVol = _vlcVolume || 100; _postVlcVol(0); }
            else { _vlcVolume = _vlcPreMuteVol; _rememberVlcVolume(_vlcVolume); _postVlcVol(_vlcVolume); }
            _dispatchVolChange();
        },
        configurable: true,
    });

    mkAudio.pause = () => {
        // SDK cleanup/retry callbacks are observations, not user intent.
        // Explicit mk.pause() already owns the native command.
        if (_vlcTransport.desired !== true) return;
        console.log(`[Adam VLC] pause() → pause`);
        shared._vlcPaused = true;
        mkAudio.dispatchEvent(new Event('pause'));
        _startLyricsFreeze(mkAudio);
    };

    ctrl.signal.addEventListener('abort', () => {
        unbridgeDuration();
        stopVLCPoll();
        _stopLyricsFreeze();
        shared._vlcLoading = false;
        URL.revokeObjectURL(_silentUrl);
        delete mkAudio.paused;
        delete mkAudio.currentTime;
        delete mkAudio.volume;
        delete mkAudio.muted;
        delete mkAudio.pause;
        shared._vlcPaused = false;
    }, { once: true });

    shared._vlcLoading = true;
    const mkLive = window.MusicKit?.getInstance?.();
    const vlcResp = sess.live
        ? await fetch(`${ENGINE}/api/v1/radio/play`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                stationId: sess.live.id, stationHash: sess.live.hash,
                token: mkLive?.developerToken ?? '', mediaUserToken: mkLive?.musicUserToken ?? '',
            }),
            signal: AbortSignal.any([ctrl.signal, AbortSignal.timeout(30000)]),
        })
        : await fetch(`${ENGINE}/api/v1/vlc/load`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ sessionId: shared._sessionId, assetId: adamId, startMs: 0 }),
            signal: AbortSignal.any([ctrl.signal, AbortSignal.timeout(15000)]),
        });
    if (!vlcResp.ok) throw new Error(`VLC load: ${await vlcResp.text()}`);

    if (ctrl.signal.aborted) return;

    // Every track opens unmuted at the remembered level. The player otherwise
    // keeps whatever the previous track left it at, including a mute or a 0.
    // Mixer changes still reach _vlcVolPersist through _vlcSyncVolume.
    _postVlcVol(_vlcVolume);

    if (ctrl.signal.aborted) return;

    mkAudio.addEventListener('canplay', () => {
        if (!ctrl.signal.aborted) {
            shared._vlcPaused = false;
            mkAudio.dispatchEvent(new Event('playing'));
            if (shared._vlcLoading) mkAudio.dispatchEvent(new Event('waiting'));
        }
    }, { once: true });
    mkAudio.dispatchEvent(new Event('canplay'));

    if (shared._pendingVLCIntent !== null) {
        const paused = shared._pendingVLCIntent; shared._pendingVLCIntent = null;
        await _requestVLCTransport(paused);
        if (ctrl.signal.aborted) return;
        if (paused) mkAudio.dispatchEvent(new Event('pause'));
    }
    // A load response only means VLC accepted the media. Wait for its first
    // decoded-playing poll before another queued navigation tears the element down.
    const playerReady = new Promise((resolve, reject) => {
        const cleanup = () => {
            clearTimeout(timer);
            mkAudio.removeEventListener('playing', done);
            ctrl.signal.removeEventListener('abort', done);
        };
        const done = () => {
            if (!ctrl.signal.aborted && shared._vlcLoading && !shared._vlcPaused) return;
            cleanup();
            resolve();
        };
        const timer = setTimeout(() => {
            cleanup();
            reject(new Error('Timed out waiting for native audio'));
        }, 20000);
        mkAudio.addEventListener('playing', done);
        ctrl.signal.addEventListener('abort', done, { once: true });
        done();
    });
    startVLCPoll(mkAudio);
    await playerReady;
    if (ctrl.signal.aborted) return;
    console.log(`[Adam Engine] VLC playing +${((performance.now()-t0)/1000).toFixed(2)}s`);
}

// Fast-path: start engine session + MSE immediately at click time, before NPIDF fires.
// Only for AAC non-video tracks where adamId is extractable from the DOM.
// handleTrackChange detects this and skips re-opening the session.
export async function _triggerDirectPlay(adamId, mk) {
    if (!adamId) return;
    // Music videos are never handled here: the session below is opened with
    // capabilities.video=false, so the engine resolves a music-video adamId as a
    // song and returns 500 ("MV catalog lookup ... 404"). That 500 both leaves the
    // MV showing a black screen AND counts against the engine's session-open
    // circuit breaker — three of them in a row trip it and every subsequent open
    // (songs included) fails with 503 "Apple servers appear unreachable".
    // The NPIDF path (handleTrackChange) opens MVs correctly with video=true.
    if (_isVideoId(adamId)) {
        console.log(`[Adam DirectPlay] skip ${adamId} — music video, deferring to NPIDF path`);
        return;
    }
    const mkAudio = getMKAudio();
    if (!mkAudio) return;

    const myGen = ++shared._generation;
    shared._directPlayGen    = myGen;
    shared._directPlayAdamId = adamId;
    const released = _resetPlaybackState();
    setPlayState(PLAY_STATE.OPENING, `direct:${adamId}`);

    if (!mkAudio.paused && !mkAudio.ended) mkAudio.pause();
    // The pause above goes through our MSE override which sets _msePaused=true.
    // This is a programmatic track-switch pause, not a user pause — clear it so
    // MK's subsequent play() call (after setQueue resolves) is not blocked.
    shared._msePaused = false;
    // Do NOT override mkAudio.load — MK needs to call load() to advance its internal state
    // machine and fire NPIDF (which updates the UI). We let CDN go through up to _setupMSEPath,
    // where we close the gate and replace the CDN src with our blob URL.
    installPlayProxy(mkAudio);

    const sf = mk.storefrontId ?? 'us';
    const t0 = performance.now();
    console.log(`[Adam DirectPlay] → ${adamId} (pre-NPIDF fast path)`);

    await Promise.all([released, waitForLossless(T().losslessWait)]);
    if (genStale(myGen)) return;
    // CDN gate stays open here so MK's concurrent setQueue can set audio.src=CDN and fire NPIDF.
    // We close it below, just before _setupMSEPath takes over the audio element.

    try {
        const losslessWanted = shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality';
        const sessResp = await fetch(`${ENGINE}/api/v1/playback`, {
            method:  'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                assetId:    adamId,
                storefront: sf,
                capabilities: { lossless: losslessWanted, hiRes: losslessWanted && shared._streamingQuality === 'hi-res-lossless', atmos: _atmosOn, video: false },
                mvMaxHeight: shared._mvMaxHeight,
                token:          mk.developerToken ?? '',
                mediaUserToken: getMUT(),
            }),
        });
        // Overtaken while asking: release the session, unless the newer request is for the same track (the engine
        // hands both the same one).
        const release = id => { if (id && id !== shared._sessionId && shared._directPlayAdamId !== adamId && shared._currentAssetId !== adamId) deleteSession(id); };
        if (genStale(myGen)) {
            if (sessResp.ok) release((await sessResp.json().catch(() => null))?.sessionId);
            return;
        }
        if (!sessResp.ok) {
            console.error('[Adam DirectPlay] Session error:', sessResp.status);
            shared._directPlayAdamId = null;
            setPlayState(PLAY_STATE.IDLE, 'direct:session-error');
            return;
        }
        const sess = await sessResp.json();
        if (genStale(myGen)) { release(sess.sessionId); return; }

        // Only handle AAC (non-lossless, non-video) — let NPIDF handle other codecs.
        if (sess.capabilities?.video || sess.codec !== 'aac') {
            shared._directPlayAdamId = null;
            deleteSession(sess.sessionId);
            setPlayState(PLAY_STATE.IDLE, 'direct:codec-fallback');
            // If NPIDF fired while _directPlayAdamId was set, handleTrackChange was short-
            // circuited (returned early via _htcConfirmDirectPlay). For ALAC/MV tracks the
            // VLC/MV path must take over — re-call handleTrackChange with the saved item
            // so the correct path runs now that we know the codec is not AAC.
            if (shared._htcSkippedItem) {
                const pendingItem = shared._htcSkippedItem;
                shared._htcSkippedItem = null;
                const pendingId = _extractItemId(pendingItem);
                if (pendingId === adamId) handleTrackChange(mk);
            }
            return;
        }

        const left = await leaveLossless({
            live: shared._vlcLive, nextMode: 'aac',
            stop: () => fetch(`${ENGINE}/api/v1/vlc/stop`, { method: 'POST' }),
        });
        if (genStale(myGen)) return;
        if (!left.ok) throw new Error('Could not stop the previous lossless track');
        if (left.stopped) shared._vlcLive = false;

        shared._sessionId      = sess.sessionId;
        shared._directPlayAdamId = null; // session live — play proxy can now use _sessionId branch
        shared._durationSec    = (sess.durationMs ?? 0) / 1000;
        shared._currentAssetId = adamId;
        shared._videoCodec     = null;
        shared._mvVideoHeights = [];

        console.log(`[Adam DirectPlay] Session ${shared._sessionId} codec=${sess.codec} dur=${shared._durationSec.toFixed(1)}s +${((performance.now()-t0)/1000).toFixed(2)}s`);
        showQualityBadge(sess.codec, sess.sampleRate, sess.bitDepth, sess.spatialAudio);
        bridgeDuration(mk, shared._durationSec);
        _broadcastNowPlaying(); // Discord presence + Last.fm now-playing/scrobble + resume snapshot

        // Close CDN gate now — MK has had ~1s to fire NPIDF via its CDN URL.
        // _setupMSEPath will set our blob URL, overriding whatever MK set on audio.src.
        shared._allowCDNTransition = false;
        setPlayState(PLAY_STATE.CDN_SETTLING, `direct:${adamId}`);

        shared._abortCtrl = new AbortController();
        setPlayState(PLAY_STATE.STREAMING, `direct:${adamId}`);
        await _setupMSEPath(mkAudio, sess, mk, shared._abortCtrl, t0);
        if (!genStale(myGen)) {
            setPlayState(PLAY_STATE.COMPLETE, `direct:${adamId}`);
            shared._directPlayAdamId = null; // already null; defensive clear
            if (!shared._nextAacTried && !shared._nextAacSession) {
                shared._nextAacTried = true;
                _prewarmNextAac().catch(() => {});
            }
            if (!shared._nextMvTried && !shared._nextMvSession) {
                shared._nextMvTried = true;
                _prewarmNextMv().catch(() => {});
            }
        }
    } catch (err) {
        if (!genStale(myGen)) {
            console.error('[Adam DirectPlay] Error:', err);
            shared._directPlayAdamId = null;
            setPlayState(PLAY_STATE.IDLE, 'direct:error');
        }
    }
}

// Returns true if a direct-play session is already active for this track (NPIDF arrived late).
function _htcConfirmDirectPlay(htcAdamId) {
    if (!shared._directPlayAdamId || shared._directPlayAdamId !== htcAdamId || shared._directPlayGen !== shared._generation) return false;
    // Do NOT clear _directPlayAdamId here — the play proxy needs it set when MK calls
    // mkAudio.play() after setQueue resolves, in case _sessionId isn't assigned yet.
    // _triggerDirectPlay clears it after _sessionId is stored.
    shared._directPlayGen    = 0;
    shared._currentAssetId   = htcAdamId;
    if (shared._savedAacApiRestore)      { shared._savedAacApiRestore(); shared._savedAacApiRestore = null; }
    if (shared._savedGateTracingCleanup) { shared._savedGateTracingCleanup(); shared._savedGateTracingCleanup = null; }
    if (shared._externalPlayGateTimer)   { clearTimeout(shared._externalPlayGateTimer); shared._externalPlayGateTimer = null; }
    console.log(`[Adam Engine] NPIDF confirmed — direct play in progress/active for ${htcAdamId}, skipping re-open`);
    return true;
}

// Discard stale ALAC/AAC pre-warm sessions if the user skipped to a different track.
export function _htcDiscardStalePrewarms(adamId) {
    if (shared._nextAlacSession && shared._nextAlacSession.adamId !== adamId) {
        console.log(`[Adam Gapless] MISS — pre-warm was for ${shared._nextAlacSession.adamId}, playing ${adamId} — discarding`);
        deleteSession(shared._nextAlacSession.sess.sessionId);
        shared._nextAlacSession = null;
    }
    if (shared._nextAacSession && shared._nextAacSession.adamId !== adamId) {
        deleteSession(shared._nextAacSession.sess.sessionId);
        shared._nextAacSession = null;
        _discardNextAacStream(); // stream was pre-opened for the discarded session
    }
    if (shared._nextMvSession && shared._nextMvSession.adamId !== adamId) {
        console.log(`[Adam Gapless MV] MISS — pre-warm was for ${shared._nextMvSession.adamId}, playing ${adamId} — discarding`);
        deleteSession(shared._nextMvSession.sess.sessionId);
        shared._nextMvSession = null;
    }
}

// A live broadcast station (Apple Music 1 and the like): Apple's player would need a Widevine CDM Electron does not
// ship, so the engine's radio route plays it through libvlc instead. Returns {id, hash} or null.
function _liveStationOf(item) {
    const id = item?.id ?? item?.attributes?.playParams?.id;
    const pp = item?.attributes?.playParams ?? {};
    const live = item?.isLiveRadioStation === true || item?.attributes?.isLive === true || pp.format === 'stream';
    if (!live || typeof id !== 'string' || !id.startsWith('ra.')) return null;
    return { id, hash: pp.stationHash ?? '' };
}

export async function handleTrackChange(mk) {
    let item = mk.nowPlayingItem;
    if (!item) {
        item = await _handleNullNPIDF(mk);
        if (!item) return false;
    }
    shared._adamLastGotoMs = performance.now(); // see the declaration above for why this isn't just in _adamGoto

    _closeCDNGate(mk);

    const _htcAdamId = _extractItemId(item);
    if (_htcConfirmDirectPlay(_htcAdamId)) {
        shared._htcSkippedItem = item; // codec-fallback in _triggerDirectPlay will retry if ALAC/MV
        return true;
    }
    shared._htcSkippedItem = null;
    shared._directPlayAdamId = null;
    shared._directPlayGen    = 0;

    const myGen = ++shared._generation;
    const released = _resetPlaybackState();
    setPlayState(PLAY_STATE.OPENING, `htc:${_htcAdamId ?? '?'}`);

    // Library tracks have an `i.` prefixed id; the engine needs the catalog id.
    const adamId = _extractItemId(item);
    const sf     = mk.storefrontId ?? 'us';
    if (!adamId) { console.warn('[Adam Engine] No Adam ID'); return false; }
    shared._currentAssetId = adamId;


    _htcDiscardStalePrewarms(adamId);

    // Music videos play natively through MusicKit — don't intercept.

    const t0 = performance.now();
    console.log(`[Adam Engine] → ${item.attributes?.name ?? adamId} (id=${adamId} sf=${sf})`);

    const mkAudio = getMKAudio();
    if (mkAudio) {
        // Skip pause if audio already ended (natural track end): calling pause() on an ended
        // MediaSource element re-fires 'ended', causing a spurious double-advance through the queue.
        if (!mkAudio.paused && !mkAudio.ended) mkAudio.pause();
        // Absorb MK's load() calls so it can't reset our MSE stream.
        // We lift this shadow for our own controlled _nativeLoad() call below.
        mkAudio.load = () => {};
        // Install play() proxy on first use.
        installPlayProxy(mkAudio);
    }

    // Wait for DRM to report lossless capability before opening the session.
    // Timeout scales with power mode: throttled CPUs need more time for DRM to report in.
    await Promise.all([released, waitForLossless(T().losslessWait)]);
    if (genStale(myGen)) return false;

    try {
        const live = _liveStationOf(item);
        const sess = live
            ? { sessionId: 'radio:' + live.id, durationMs: 0, codec: 'aac-live', live, capabilities: {}, videoHeights: [] }
            : await _resolveSession(item, adamId, sf, mk);

        if (genStale(myGen)) {
            // The engine singleflight may return the same session ID to the live call,
            // which is still awaiting _resolveSession and hasn't set _sessionId yet.
            // queueMicrotask is too early: _sessionId is still null if the live call
            // is mid-fetch. Strategy: if _sessionId is already a different session → true
            // orphan, delete now. If null → live call is in-flight, recheck in 5s.
            queueMicrotask(() => {
                if (shared._sessionId === sess.sessionId) return;           // live call claimed it
                if (shared._sessionId !== null) { deleteSession(sess.sessionId); return; } // true orphan
                setTimeout(() => { if (shared._sessionId !== sess.sessionId) deleteSession(sess.sessionId); }, 5000);
            });
            return false;
        }

        shared._sessionId      = sess.sessionId;
        shared._durationSec    = (sess.durationMs ?? 0) / 1000;
        shared._videoCodec     = sess.capabilities?.videoCodec || null;
        shared._mvVideoHeights = sess.videoHeights ?? [];
        shared._audioAnalysis  = null; // reset; async fetch below may populate it
        console.log(`[Adam Engine] Session ${shared._sessionId} codec=${sess.codec} dur=${shared._durationSec.toFixed(1)}s +${((performance.now()-t0)/1000).toFixed(2)}s`);

        // Confirm native playback has stopped before another player starts, including when
        // session release failed or timed out. _vlcLive survives a
        // superseded track change, so the stop is never lost.
        {
            const left = await leaveLossless({
                live: shared._vlcLive, nextMode: playbackMode(sess),
                stop: () => fetch(`${ENGINE}/api/v1/vlc/stop`, { method: 'POST' }),
            });
            if (left.stopped) {
                if (left.ok) shared._vlcLive = false;
                else throw new Error('Could not stop the previous lossless track');
                if (genStale(myGen)) return false;
            }
        }

        showQualityBadge(sess.codec, sess.sampleRate, sess.bitDepth, sess.spatialAudio);
        _broadcastNowPlaying(); // Discord presence + Last.fm now-playing/scrobble + resume snapshot

        shared._abortCtrl = new AbortController();
        const ctrl = shared._abortCtrl;

        // Music video: route to MV pipeline before mkAudio check (MV creates its own audio)
        if (sess.capabilities?.video) {
            bridgeDuration(mk, shared._durationSec);
            setPlayState(PLAY_STATE.STREAMING, `htc:mv:${adamId}`);
            await startMVPipeline();
            return !genStale(myGen);
        }

        if (!mkAudio) throw new Error('MK audio element not found');

        bridgeDuration(mk, shared._durationSec);

        if (sess.codec === 'aac') {
            // Fetch audio analysis for smarter crossfade/gapless timing (non-blocking).
            _fetchAudioAnalysis(adamId, sf).catch(() => {});

            // Pre-warm the next track's AAC session in the background so _adamNext()
            // can skip the /api/v1/playback round-trip on gapless advance.
            if (!shared._nextAacTried && !shared._nextAacSession) {
                shared._nextAacTried = true;
                _prewarmNextAac().catch(() => {});
            }
            if (!shared._nextMvTried && !shared._nextMvSession) {
                shared._nextMvTried = true;
                _prewarmNextMv().catch(() => {});
            }
            setPlayState(PLAY_STATE.STREAMING, `htc:aac:${adamId}`);
            _eqSync().catch(() => {}); // pick up an EQ saved since the last track
            await _setupMSEPath(mkAudio, sess, mk, ctrl, t0);
        } else {
            shared._vlcLive = true;
            setPlayState(PLAY_STATE.STREAMING, `htc:alac:${adamId}`);
            await _setupVLCPath(mkAudio, sess, adamId, ctrl, t0);
        }

        return !genStale(myGen) && !ctrl.signal.aborted;
    } catch (err) {
        // A call a newer track change has superseded failed because that change aborted it. The newer call owns the
        // element and the play state now: resetting them here would stop the track that is starting.
        if (genStale(myGen)) return false;
        if (!shared._abortCtrl?.signal.aborted) {
            const mk2 = window.MusicKit?.getInstance?.();
            console.error('[Adam Engine] Playback error:', err,
                '\n  adamId=', shared._currentAssetId, 'gen=', myGen, 'currentGen=', shared._generation,
                '\n  mk.state=', mk2?.playbackState, 'mk.item=', mk2?.nowPlayingItem?.id ?? 'null'
            );
        }
        await _resetPlaybackState();
        if (genStale(myGen)) return false;
        if (mkAudio) delete mkAudio.load;
        _adamToast(_t('playbackFailed'));
        return false;
    }
}

// Load-time statements, run by engine-playback.js in their original order.
export function initCorePlayback() {
    _sessionReleasePending = Promise.resolve();
}
