// Keeps Apple's player off the media element: CDN blocker, play() proxy and seek interceptor.
import { getMKAudio } from '../engine/mk-dom.js';
import { _guardSourceBufferMethods } from '../engine/mse-buffer.js';
import { ENGINE } from './boot.js';
import { T } from './power.js';
import { _vlcTransport, _requestVLCTransport } from './vlc-transport.js';
import { shared } from './shared.js';

// ── DRM key system stub (prevents MKError mk-140 in Electron) ─────────────────
// Electron doesn't ship Widevine/FairPlay CDM. MusicKit probes for a key system
// via navigator.requestMediaKeySystemAccess() before setting nowPlayingItem;
// if none found it throws CONTENT_UNSUPPORTED and nowPlayingItemDidChange never
// fires. We stub the probe so MusicKit proceeds to change the queue, then our
// MSE pipeline takes over. Since MSE pipes raw AAC (no encryption), no actual
// DRM license is ever requested.

// Guards SourceBuffer methods against InvalidStateError when buffers are detached.
// VLC mode installs a silent MediaSource; MK's AudioPlayer reads .buffered on
// every timeupdate and throws InvalidStateError on the stale SourceBuffer references.
// ── CDN blocker (prototype-level, runs at parse time) ─────────────────────────

function _warnIfOurSourceCleared(el, how) {
    if (!shared._activeMs || shared._activeMs.readyState === 'closed' || !shared._ourBlobUrl) return;
    if (how.startsWith('src=') && how !== 'src=""') return; // only a clear detaches our stream here
    console.warn('[Adam MSE] our MediaSource is being detached by ' + how + '\n' +
        (new Error().stack || '').split('\n').slice(2, 8).join('\n'));
}

export function blockAppleCDN() {
    if (window.__adamCDNBlocked) return;
    window.__adamCDNBlocked = true;

    const desc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'src');
    shared._nativeSrcSet = desc.set;
    shared._nativeCTSet  = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'currentTime').set;

    const isAppleCDN = url =>
        url && !url.startsWith('blob:') && !url.startsWith('data:') && url !== '' &&
        /mzstatic\.com|audio-ssl\.itunes\.apple\.com|akamaized\.net|cdn-apple\.com/i.test(url);

    Object.defineProperty(HTMLMediaElement.prototype, 'src', {
        get: desc.get,
        set(val) {
            if (isAppleCDN(val) && !shared._allowCDNTransition) { console.log('[Adam Engine] Blocked CDN src:', val.slice(0, 80)); return; }
            if (isAppleCDN(val) && shared._allowCDNTransition) { console.log('[Adam Engine] CDN src THROUGH (gate open):', val.slice(0, 80)); }
            if (shared._allowCDNTransition && val !== undefined) { console.log('[AUDIO-SRC] gate-open src set → "' + String(val).slice(0,60) + '"'); }
            // Block foreign blob URLs: always when _ourBlobUrl is set (original guard),
            // and also during an active goto transition before our stream is open.
            if (val?.startsWith('blob:') && (shared._ourBlobUrl ? val !== shared._ourBlobUrl : shared._adamInGotoTransition)) {
                if (shared._adamInGotoTransition && !shared._ourBlobUrl) console.log('[Adam Engine] Blocked MK blob during goto:', val.slice(0, 60));
                return;
            }
            _warnIfOurSourceCleared(this, 'src=' + JSON.stringify(String(val).slice(0, 24)));
            desc.set.call(this, val);
        },
        configurable: true,
        enumerable: desc.enumerable,
    });

    // Diagnostics only: if anything detaches our MediaSource while an AAC stream is live, say who.
    const realRemoveAttr = Element.prototype.removeAttribute;
    Element.prototype.removeAttribute = function(name) {
        if (name === 'src' && this instanceof HTMLMediaElement) _warnIfOurSourceCleared(this, 'removeAttribute(src)');
        return realRemoveAttr.call(this, name);
    };

    const realSetAttr = HTMLMediaElement.prototype.setAttribute;
    HTMLMediaElement.prototype.setAttribute = function(name, val) {
        if (name === 'src' && isAppleCDN(val) && !shared._allowCDNTransition) return;
        return realSetAttr.call(this, name, val);
    };

    console.log('[Adam Engine] Apple CDN audio blocked');

    _guardSourceBufferMethods();
}

const _playResolvers = []; // promises returned by the proxied play(), settled by the next 'playing' event

/**
 * Override audio.play() on the element instance.
 *
 * MK calls audio.play() before our MSE stream has data.  If we returned a
 * Promise that eventually resolved, MK's "after play() settled" handler would
 * run and call audio.pause() — because it detects CDN loading never completed.
 * Instead we return a Promise that never resolves; MK's handler never fires.
 * MK's state machine still transitions to "playing" through DOM events
 * (the 'playing' event from _nativePlay() in our canplay handler).
 */
export function installPlayProxy(mkAudio) {
    if (shared._proxyInstalled) return;
    shared._proxyInstalled = true;

    shared._nativePlay = HTMLMediaElement.prototype.play.bind(mkAudio);

    // The proxy is reinstalled on every click-to-play (the click handler clears _proxyInstalled), so the listener is
    // added once per element: a new one each time stacked up for the life of the page and all ran on every 'playing'.
    const _resolvers = _playResolvers;
    if (!mkAudio.__adamPlayingHook) {
        mkAudio.__adamPlayingHook = true;
        mkAudio.addEventListener('playing', () => {
            const batch = _playResolvers.splice(0);
            batch.forEach(r => r());
        });
    }

    mkAudio.play = () => {
        if (shared._vlcMode) {
            if (_vlcTransport.desired === true) return Promise.resolve();
            // Push a resolver BEFORE dispatching 'playing' so the event resolves it
            // synchronously.  MK's AudioPlayer awaits this Promise for its state
            // transition — the never-resolving version caused MK to hang in paused
            // state forever after the first manual pause/resume cycle.
            console.log(`[Adam VLC] audio.play() → resume`);
            shared._vlcPaused = false;
            const p = new Promise(resolve => _resolvers.push(resolve));
            mkAudio.dispatchEvent(new Event('playing')); // fires listener above synchronously → resolves p
            // While VLC is still opening, follow with 'waiting' so MK shows a
            // buffering indicator instead of the playing animation. The poll clears
            // this by dispatching 'playing' once VLC enters 'playing' state.
            if (shared._vlcLoading) mkAudio.dispatchEvent(new Event('waiting'));
            return p;
        }
        // MSE mode: if the user explicitly paused, block MK's internal play()
        // retries from overriding the manual pause state.
        if (shared._msePaused) return new Promise(() => {});
        if (!shared._sessionId) {
            if (!shared._directPlayAdamId) {
                // Session not open yet — push a resolver so the 'playing' event
                // that fires when _setupMSEPath / VLC starts audio resolves this
                // promise.  Previously returned new Promise(() => {}) which left
                // MK's state machine stuck in loading even after audio started.
                return new Promise(resolve => _resolvers.push(resolve));
            }
            // Direct play is in progress — session arrives shortly via _triggerDirectPlay.
            // Advance MK's state machine with a synthetic 'playing' so NPIDF fires now
            // (updating the bottom bar), but don't start native playback yet; _setupMSEPath
            // will call _nativePlay once the blob URL is ready.
            const p = new Promise(resolve => _resolvers.push(resolve));
            mkAudio.dispatchEvent(new Event('playing'));
            return p;
        }
        // Same synchronous-resolve trick as VLC so MK's state machine settles into
        // "playing" before its "after play() settled" handler runs.
        const p = new Promise(resolve => _resolvers.push(resolve));
        mkAudio.dispatchEvent(new Event('playing')); // resolves p synchronously
        shared._nativePlay().catch(() => {});
        return p;
    };

    console.log('[Adam Engine] Play proxy installed');
}

export function installMKSeekInterceptor(mk) {
    if (mk.__adamSeekIntercepted) return;
    mk.__adamSeekIntercepted = true;

    const _origSeek = mk.seekToTime.bind(mk);

    mk.seekToTime = async function(seekSec) {
        const audio = getMKAudio();
        if (shared._vlcMode) {
            const seekRevision = ++shared._vlcSeekRevision;
            shared._vlcPosMs = Math.round(seekSec * 1000);
            shared._vlcSeekFrozen = true;
            console.log(`[Adam VLC] seekToTime(${seekSec.toFixed(3)})  target=${shared._vlcPosMs}ms  debounce-reset`);
            if (audio) {
                audio.dispatchEvent(new Event('seeking'));
                audio.dispatchEvent(new Event('seeked'));
            }
            // Capture playback state on first seek call; MK may pause() during the
            // scrub gesture which would flip _vlcPaused before the timer fires.
            if (!shared._vlcSeekTimer) shared._vlcWasPlaying = !shared._vlcPaused;
            clearTimeout(shared._vlcSeekTimer);
            shared._vlcSeekTimer = setTimeout(async () => {
                shared._vlcSeekTimer = null;
                const seekTarget = shared._vlcPosMs;
                shared._vlcSeekTargetMs = seekTarget;
                console.log(`[Adam VLC seek] ► SEND  posMs=${seekTarget}ms  wasPlaying=${shared._vlcWasPlaying}  uiPos=${shared._vlcPosMs}ms`);
                let actualStartMs = seekTarget;
                try {
                    const t0 = performance.now();
                    const seekResp = await fetch(`${ENGINE}/api/v1/vlc/seek`, {
                        method: 'POST',
                        headers: { 'Content-Type': 'application/json' },
                        body: JSON.stringify({ posMs: seekTarget, sessionId: shared._sessionId }),
                    });
                    const rtt = (performance.now() - t0).toFixed(0);
                    const seekData = await seekResp.json().catch(() => ({}));
                    if (seekRevision !== shared._vlcSeekRevision) return;
                    actualStartMs = seekData.actualStartMs ?? seekTarget;
                    console.log(`[Adam VLC seek] ◄ RECV  target=${seekTarget}ms  engine.actualStart=${actualStartMs}ms  rtt=${rtt}ms`);
                    // Snap seek bar to the requested target while VLC reloads.
                    shared._vlcPosMs = seekTarget;
                } catch (e) {
                    console.warn(`[Adam VLC seek] ✗ ERROR`, e);
                }
                if (seekRevision !== shared._vlcSeekRevision) return;
                shared._vlcSeekOffsetMs = 0;
                shared._vlcPrevState = null;
                shared._vlcSeekFrozen = false;
                shared._seekBurstLog = 20;            // log every tick for 5s after seek
                if (shared._vlcWasPlaying) {
                    shared._vlcPaused   = false;
                    shared._vlcPostSeek = true;
                    _requestVLCTransport(false);
                }
                console.log(`[Adam VLC seek] ↺ UNFREEZE  uiPos=${shared._vlcPosMs}ms  postSeek=${shared._vlcPostSeek}`);
                // Emit Seeked signal so MPRIS clients re-anchor their seek bar.
                window.adamBridge?.mprisUpdate?.({ position: shared._vlcPosMs * 1000, seeked: true });
            }, T().debounce);
        } else if (shared._activeMvControls) {
            // MV: drive seek through _activeMvControls (mode-aware: myVid in MSE, mkAudio in WC).
            // Vseg seeks are always allowed — the seek handler restarts the fetch loop and
            // re-syncs A/V internally. Blocking on _mvGateOpen during stalls would prevent
            // the user from seeking out of a stall (circular dependency).
            shared._activeMvControls.seekTo(seekSec);
        } else {
            // MSE path: set currentTime via the native prototype setter.
            // Block seeks while MV A/V gate is pending — audio and video are not
            // yet synced, so seeking one independently would break alignment.
            if (!shared._mvGateOpen) { console.log(`[Adam MV] seek blocked — A/V gate not open yet (seekSec=${seekSec.toFixed(2)})`); return; }
            // This fires the DOM 'seeking' event which our onSeeking handler
            // (installed after canplay) picks up to call mseSeekToTime().
            shared._ourSeekPending = true;
            shared._ourSeekTarget  = seekSec;
            if (audio) shared._nativeCTSet.call(audio, seekSec);
        }
    };

    console.log('[Adam Engine] MK seek interceptor installed');
}
