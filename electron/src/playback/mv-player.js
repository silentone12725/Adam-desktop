// Music-video player.
import { mp4FirstDecodeSeconds } from '../engine/mp4base.js';
import { footerAction as _footerAction } from '../engine/transport-skip.js';
import { PLAY_STATE } from '../engine/playstate.js';
import { avSyncAction } from '../engine/av-sync.js';
import { getMKAudio } from '../engine/mk-dom.js';
import { getMVContainer } from '../engine/mv-container.js';
import { ENGINE } from './boot.js';
import { BUF_POLL_MS, T } from './power.js';
import { _iframePlay, _nativePauseRef, _origFnCall, _origFnApply, _nativeReqFS } from './native-handles.js';
import { _mkInstance, _BUF_BAR_CSS, setPlayState } from './mk-session.js';
import { handleTrackChange } from './core-playback.js';
import { _eqAttachMv } from './sound-check.js';
import { shared } from './shared.js';

// ── VLC poll ──────────────────────────────────────────────────────────────────

export function stopVLCPoll() {
    shared._vlcPollGeneration++;
    if (shared._vlcPollTimer) { clearInterval(shared._vlcPollTimer); shared._vlcPollTimer = null; }
}

// Wait for the MV full-screen container: DIV.container.takeover inside amp-window-takeover.
// amp-window-takeover has no shadow root — .container is plain light DOM.
// DOM: apple-music-video-player shadowRoot → amp-window-takeover → DIV.container.takeover.show
// The container is 908×513, position:fixed, z-index:20 — the actual full player window.
// amp-video-player-internal sits inside it at top:256.5px (only 185px tall, hence the thin strip bug).
export async function startMVPipeline() {
    const _mvGen = shared._generation; // capture at entry; if a second handleTrackChange fires, _generation will differ
    console.log(`[Adam MV-V] enter gen=${_mvGen} session=${shared._sessionId} t=${Date.now()}`);
    shared._mvGateOpen = false; // block play/seek until A/V gate opens

    // Start container poll immediately — runs in parallel with MSE setup below.
    // getMVContainer polls every 100ms for the amp-window-takeover container (300–800ms wait).
    // Starting it non-awaited lets us create video/audio elements and begin MSE negotiation
    // during that window, so sourceopen is likely already resolved when we need it.
    const containerPromise = getMVContainer(shared._abortCtrl.signal);

    // ── Video + audio elements: created early so browser can buffer before container ──
    // myVid is parked off-screen; once the container resolves it is moved into place.
    const myVid = document.createElement('video');
    myVid.muted = true; // audio is on mkAudio
    myVid.style.cssText = 'position:fixed;top:-9999px;left:-9999px;width:1px;height:1px;opacity:0;pointer-events:none;';
    document.body.appendChild(myVid);

    // Separate audio element — own MSE, own SB, pipeToSourceBuffer handles everything.
    const mkAudio = document.createElement('audio');
    mkAudio.style.display = 'none';
    document.body.appendChild(mkAudio);
    _eqAttachMv(mkAudio);
    mkAudio.addEventListener('error',   () => console.error(`[Adam MV-A] mkAudio error code=${mkAudio.error?.code} msg=${mkAudio.error?.message}`));

    // ── Video MSE: started early so browser buffers video frames during container poll ──
    // `let` not `const`: retry path re-creates ms/msBlobUrl/videoSb when Chrome ends the MS
    // after a CHUNK_DEMUXER_ERROR (MSE spec §2.5.3 End of Stream after append error).
    let ms = new MediaSource();
    let msBlobUrl = URL.createObjectURL(ms);
    myVid.src = msBlobUrl;

    // ── Await container (already polling) ────────────────────────────────────────
    // Video: wait for DIV.container.takeover inside amp-window-takeover (the real full-screen
    // player — 908×513, position:fixed, z-index:20). amp-video-player-internal sits inside it
    // at top:256.5px and is only 185px tall, which caused the thin-strip aspect-ratio bug.
    let mvContainer;
    try {
        mvContainer = await containerPromise;
        console.log(`[Adam MV] container found ${mvContainer.offsetWidth}×${mvContainer.offsetHeight}`);
        // Block all user interaction until both A/V streams are ready (tryStart).
        // Directly on mvContainer — avoids z-index fights with the shadow DOM stacking context.
        mvContainer.style.setProperty('pointer-events', 'none', 'important');
        mvContainer.style.setProperty('cursor', 'wait', 'important');
    } catch (e) {
        console.warn('[Adam MV] MV container not found, aborting:', e.message);
        myVid.src = ''; if (myVid.parentNode) myVid.parentNode.removeChild(myVid);
        if (mkAudio.parentNode) mkAudio.parentNode.removeChild(mkAudio);
        URL.revokeObjectURL(msBlobUrl);
        return;
    }

    // amp-video-player-internal sits at top:256.5px / 185px tall inside the 513px container.
    // Expand it to fill the full container and feed our MSE directly to its native <video>
    // element so the native controls (scrim, title, progress bar) work correctly.
    const avpi = mvContainer.querySelector('amp-video-player-internal');
    const avp  = avpi?.shadowRoot?.querySelector('amp-video-player');
    const avpShadow = avp?.shadowRoot;
    const vcDiv = avpShadow?.querySelector('#video-container');
    const nativeVidEl = avpShadow?.querySelector('#apple-music-video-player') ?? avpShadow?.querySelector('video');
    console.log(`[Adam MV-V] shadow traversal: avpi=${!!avpi} avp=${!!avp} avpShadow=${!!avpShadow} vcDiv=${!!vcDiv} nativeVidEl=${!!nativeVidEl} nativeVidEl.id=${nativeVidEl?.id} nativeVidEl.src="${nativeVidEl?.src?.slice(0,60)}"`);

    // ── Counter-pause interceptor ────────────────────────────────────────────────
    // Apple Music saves HTMLMediaElement.prototype.pause at page-load ('savedPause').
    // Their 'playing' listener calls savedPause.call(nativeVidEl) — bypassing instance
    // and prototype overrides. BUT: savedPause.call() is a JS property lookup that
    // resolves through Function.prototype.call, so our override catches it.
    // _nativePauseRef === savedPause (same reference). Reflect.apply prevents recursion.
    if (nativeVidEl) {
        const _vidRef = nativeVidEl;
        Function.prototype.call = function(ctx, ...args) {
            if (this === _nativePauseRef && ctx === _vidRef) {
                console.warn('[Adam MV] intercepted savedPause.call(nativeVidEl) — counter-pause blocked. Stack:', new Error().stack.split('\n').slice(1, 4).join(' | '));
                return;
            }
            return Reflect.apply(_origFnCall, this, [ctx, ...args]);
        };
        Function.prototype.apply = function(ctx, args) {
            if (this === _nativePauseRef && ctx === _vidRef) {
                console.warn('[Adam MV] intercepted savedPause.apply(nativeVidEl) — counter-pause blocked.');
                return;
            }
            return Reflect.apply(_origFnApply, this, [ctx, args]);
        };
        console.log('[Adam MV] Function.prototype.call/apply intercept installed for counter-pause');
    }

    // ── Fullscreen redirect ──────────────────────────────────────────────────────
    // Redirect ALL requestFullscreen() calls (from our UI or from Apple Music's own
    // keyboard handlers) to document.documentElement so the entire overlay (video +
    // controls) enters fullscreen as one unit.  Without this, Adam's native keyboard
    // shortcut may fullscreen only nativeVidEl, showing video without our UI, while
    // our button fullscreens only the document, occasionally without the video.
    const _origReqFS = _nativeReqFS;
    Element.prototype.requestFullscreen = function(opts) {
        return _origReqFS.call(document.documentElement, opts);
    };
    // Put the page-wide overrides back as soon as this session is aborted. The full cleanup is registered much later,
    // after two awaits that return early when the session is aborted during setup (a quick skip or exit): without this
    // those returns left Function.prototype.call/apply and requestFullscreen wrapped for the rest of the page's life.
    shared._abortCtrl.signal.addEventListener('abort', () => {
        Function.prototype.call  = _origFnCall;
        Function.prototype.apply = _origFnApply;
        Element.prototype.requestFullscreen = _nativeReqFS;
    }, { once: true });

    // ── Container: full-viewport overlay (Layer 2) ──────────────────────────────
    // Force mvContainer to cover the entire viewport. avpi's internal top:256.5px
    // layout becomes irrelevant — myVid centers in the full viewport via CSS transform.
    const _containerProps = ['position','top','left','width','height','z-index','background','display','justify-content','align-content'];
    mvContainer.style.setProperty('position', 'fixed', 'important');
    mvContainer.style.setProperty('top', '0', 'important');
    mvContainer.style.setProperty('left', '0', 'important');
    mvContainer.style.setProperty('width', '100vw', 'important');
    mvContainer.style.setProperty('height', '100vh', 'important');
    mvContainer.style.setProperty('z-index', '999990', 'important');
    mvContainer.style.setProperty('background', '#000', 'important');
    mvContainer.style.setProperty('display', 'flex', 'important');
    mvContainer.style.setProperty('justify-content', 'center', 'important');
    mvContainer.style.setProperty('align-content', 'center', 'important');
    mvContainer.style.setProperty('cursor', 'default', 'important');

    // ── Video element (Layer 3): move from off-screen parking into container ──────
    // CSS transform centering: top:50%+left:50%+translate(-50%,-50%) places the video
    // at the true viewport center regardless of avpi's internal layout offsets.
    myVid.style.cssText = 'position:absolute;top:50%;left:50%;transform:translate(-50%,-50%);width:100%;height:100%;object-fit:contain;z-index:1;pointer-events:none;';
    mvContainer.insertAdjacentElement('afterbegin', myVid);
    if (nativeVidEl) nativeVidEl.style.opacity = '0';

    const _vsegVideo = true;
    let _vsegBufferedSec = 0; // furthest buffered end of vseg SourceBuffer (sec); kept for legacy callers
    let _vsegSb = null;       // vseg SourceBuffer reference; set by _setupVsegVideo; used by _updateProgress
    console.log('%c[Adam MV]%c video backend = vseg', 'color:#bf5af2;font-weight:bold', 'color:inherit');
    // Suppress CDN-buffering events from nativeVidEl that cause MK loading-indicator blinking.
    // nativeVidEl keeps loading from Apple CDN in the background; its waiting/stalled/suspend
    // events propagate to MK's state machine and toggle the loading spinner continuously.
    const _nativeVidStopEvt = e => e.stopImmediatePropagation();
    if (nativeVidEl) {
        ['waiting', 'stalled', 'suspend'].forEach(evt =>
            nativeVidEl.addEventListener(evt, _nativeVidStopEvt, true)
        );
    }

    // ── Subtitle / CC overlay ────────────────────────────────────────────────────
    // myVid is fed the real H.264 fMP4; Chromium extracts EIA-608/WebVTT cues from
    // the video stream and surfaces them as TextTrack objects on myVid. We render
    // them ourselves so they appear on top of our video overlay, not on nativeVidEl.
    const _subDiv = document.createElement('div');
    _subDiv.style.cssText = 'position:absolute;bottom:10%;left:5%;right:5%;text-align:center;z-index:20;pointer-events:none;font-family:-apple-system,SF Pro Text,system-ui,sans-serif;transition:bottom 0.25s ease;';
    mvContainer.appendChild(_subDiv);

    // SVG spinner via <img> — SMIL animateTransform runs natively in Chromium and
    // cannot be suppressed by CSS animation:none rules on the page.
    const _spinSvg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44">'
        + '<circle cx="22" cy="22" r="19" fill="none" stroke="rgb(var(--adam-ink,255 255 255) / .2)" stroke-width="3"/>'
        + '<circle cx="22" cy="22" r="19" fill="none" stroke="white" stroke-width="3"'
        + ' stroke-dasharray="24 96" stroke-linecap="round">'
        + '<animateTransform attributeName="transform" type="rotate"'
        + ' from="0 22 22" to="360 22 22" dur=".75s" repeatCount="indefinite"/>'
        + '</circle></svg>';
    const _bufSpinner = document.createElement('img');
    _bufSpinner.src = 'data:image/svg+xml,' + encodeURIComponent(_spinSvg);
    _bufSpinner.style.cssText = 'position:absolute;top:50%;left:50%;transform:translate(-50%,-50%)'
        + ';width:44px;height:44px;pointer-events:none;z-index:3;display:none';
    mvContainer.appendChild(_bufSpinner);
    // _ccEnabled: follows native CC button. Default true — show if tracks exist.
    // Chromium extracts EIA-608 CC from the H.264 MSE stream and surfaces them as
    // TextTrack objects on myVid. We render them ourselves (mode='hidden') so cues
    // appear on our overlay, not on the hidden nativeVidEl.
    let _ccEnabled = true;

    const _renderSubs = () => {
        if (!_ccEnabled) { _subDiv.innerHTML = ''; return; }
        const lines = [];
        for (let i = 0; i < myVid.textTracks.length; i++) {
            const track = myVid.textTracks[i];
            if (track.mode === 'disabled') continue;
            const cues = track.activeCues;
            for (let j = 0; j < (cues?.length ?? 0); j++) {
                const cue = cues[j];
                const text = (cue instanceof VTTCue && cue.getCueAsHTML)
                    ? cue.getCueAsHTML().textContent
                    : (cue.text ?? '');
                if (text.trim()) lines.push(text.replace(/<[^>]+>/g, '').trim());
            }
        }
        if (lines.length) {
            // Content-aware positioning: shift higher when cues are dense
            _subDiv.style.bottom = lines.length > 2 ? '22%' : '10%';
            const escaped = lines.map(l => l.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;')).join('\n');
            _subDiv.innerHTML = `<span style="display:inline-block;background:rgba(20,20,22,0.72);backdrop-filter:blur(14px) saturate(1.8);-webkit-backdrop-filter:blur(14px) saturate(1.8);color:#fff;padding:5px 14px 6px;border-radius:7px;font-size:15px;font-weight:500;line-height:1.55;white-space:pre-wrap;max-width:84%;letter-spacing:-0.1px;text-shadow:0 1px 2px rgba(0,0,0,0.3);">${escaped}</span>`;
        } else {
            _subDiv.innerHTML = '';
        }
    };

    const _attachTrack = track => {
        if (track.kind !== 'captions' && track.kind !== 'subtitles') return;
        track.mode = 'hidden'; // activeCues populated, no native rendering (we do it)
        track.addEventListener('cuechange', _renderSubs);
    };
    for (let i = 0; i < myVid.textTracks.length; i++) _attachTrack(myVid.textTracks[i]);
    myVid.textTracks.addEventListener('addtrack', e => _attachTrack(e.track));

    // ── Lyrics subtitle track ─────────────────────────────────────────────────
    // Fetch lyrics as WebVTT from the engine and inject a <track> element.
    // _attachTrack / _renderSubs already handle any track added to myVid.textTracks,
    // so no extra wiring is needed — just add the element.
    void (async () => {
        const lyricsId = shared._currentAssetId;
        const lyricsSf = _mkInstance?.storefrontId ?? 'us';
        if (!lyricsId) return;
        try {
            const r = await fetch(`${ENGINE}/api/v1/lyrics/${encodeURIComponent(lyricsId)}?sf=${encodeURIComponent(lyricsSf)}&format=vtt`);
            if (shared._generation !== _mvGen || !r.ok) return;
            const vtt = await r.text();
            if (shared._generation !== _mvGen || !vtt || !vtt.startsWith('WEBVTT')) return;
            const blob = new Blob([vtt], { type: 'text/vtt' });
            const url = URL.createObjectURL(blob);
            const trackEl = document.createElement('track');
            trackEl.kind = 'subtitles';
            trackEl.srclang = 'en';
            trackEl.label = 'Lyrics';
            trackEl.src = url;
            trackEl.default = true;
            myVid.appendChild(trackEl);
            shared._abortCtrl.signal.addEventListener('abort', () => URL.revokeObjectURL(url), { once: true });
        } catch (_) {}
    })();

    // ── Wire native CC/Subtitles button ─────────────────────────────────────────
    // amp-captions-control lives in avp's light DOM (slot="footer"). The button
    // is two shadow roots deep: amp-captions-control → amp-contextual-menu-button → button.
    // We intercept in capture phase directly on the innermost button so stopImmediatePropagation
    // prevents the web-component's own bubble-phase handler from opening the native menu.
    const _nativeCCCtrl = avp?.querySelector('amp-captions-control')
        ?? document.querySelector('amp-captions-control');
    const _syncCCOpacity = () => {
        if (_nativeCCCtrl) _nativeCCCtrl.style.opacity = _ccEnabled ? '1' : '0.45';
    };
    const _wireCCBtn = () => {
        const menuComp = _nativeCCCtrl?.shadowRoot?.querySelector('amp-contextual-menu-button');
        const btn = menuComp?.shadowRoot?.querySelector('button');
        if (btn) {
            btn.addEventListener('click', e => {
                e.stopImmediatePropagation();
                e.stopPropagation();
                _ccEnabled = !_ccEnabled;
                _renderSubs();
                _syncCCOpacity();
            }, true);
            _syncCCOpacity();
        } else if (_nativeCCCtrl) {
            setTimeout(_wireCCBtn, 300); // retry until shadow roots hydrate
        }
    };
    _wireCCBtn();

    // Expand avpi + avp to fill the entire container so the native scrim controls
    // span the full viewport (header at top, footer at bottom, clickable in between).
    // Cancel Apple Music's transform:translateY(-256.5px) animation on avpi. Without
    // this, avpi starts at top:0 (our override) but the translateY pushes it to y=-256.5
    // (off-screen above viewport), making scrimClickable cover only the bottom portion.
    const _avpiProps = ['position','top','left','width','height','background','transform'];
    if (avpi) {
        avpi.style.setProperty('position', 'absolute', 'important');
        avpi.style.setProperty('top', '0', 'important');
        avpi.style.setProperty('left', '0', 'important');
        avpi.style.setProperty('width', '100%', 'important');
        avpi.style.setProperty('height', '100%', 'important');
        avpi.style.setProperty('background', 'transparent', 'important');
        avpi.style.setProperty('transform', 'none', 'important');
    }
    const avpEl = avpi?.shadowRoot?.querySelector('amp-video-player');
    if (avpEl) {
        avpEl.style.setProperty('width', '100%', 'important');
        avpEl.style.setProperty('height', '100%', 'important');
        avpEl.style.setProperty('background', 'transparent', 'important');
    }
    if (vcDiv) {
        vcDiv.style.setProperty('width', '100%', 'important');
        vcDiv.style.setProperty('height', '100%', 'important');
        vcDiv.style.setProperty('background', 'transparent', 'important');
    }

    // Force the native .gradient div visible — Apple Music hides it when no native video
    // is active. It adds top/bottom dark vignette over the video frame.
    const gradientDiv = avpShadow?.querySelector('.gradient');
    if (gradientDiv) {
        gradientDiv.style.setProperty('display', 'block', 'important');
        gradientDiv.style.setProperty('opacity', '1', 'important');
        gradientDiv.style.setProperty('visibility', 'visible', 'important');
        gradientDiv.style.setProperty('pointer-events', 'none', 'important');
        gradientDiv.style.setProperty('transition', 'opacity 0.3s ease', 'important');
    }
    const nativeVidInVc = vcDiv?.querySelector('video');
    if (nativeVidInVc && nativeVidInVc !== nativeVidEl) {
        nativeVidInVc.style.setProperty('display', 'none', 'important');
    }

    const mvPlay  = () => {
        _userPaused = false;
        return _iframePlay.call(myVid).then(() => _iframePlay.call(mkAudio).catch(() => {})).catch(() => {});
    };
    const mvPause = () => {
        _userPaused = true;
        myVid.pause();
        mkAudio.pause();
    };
    const togglePlayPause = () => { if (myVid.paused) mvPlay(); else mvPause(); };

    // When Apple Music's center play overlay (or any MK code) calls nativeVidEl.play()
    // on resume, forward it to myVid. nativeVidEl is opacity:0 and never actually plays,
    // so without this intercept myVid stays paused → unrecoverable black screen.
    if (nativeVidEl) {
        nativeVidEl.play = function() {
            if (!_avStarted) return Promise.resolve();
            if (myVid?.paused) mvPlay();
            return Promise.resolve();
        };
        nativeVidEl.pause = function() {
            if (_avStarted) mvPause();
        };
    }

    // ── Fullscreen ────────────────────────────────────────────────────────────
    const toggleFullscreen = () => {
        if (document.fullscreenElement) {
            document.exitFullscreen().catch(() => {});
        } else {
            // Use documentElement — requesting fullscreen on a shadow DOM element is
            // unreliable in Electron/Chromium and causes a black video frame.
            // mvContainer is already position:fixed; width:100vw so it covers the screen.
            document.documentElement.requestFullscreen?.().catch(() => {});
        }
    };
    const onFullscreenChange = () => {
        // Re-fit scrim to video bounds after the viewport size changes.
        _resizeScrim();
        // Force mvContainer dimensions in case fullscreen collapses fixed sizing.
        mvContainer.style.setProperty('width',  '100%',  'important');
        mvContainer.style.setProperty('height', '100%',  'important');
        setTimeout(_resizeScrim, 100); // second pass after browser reflow
    };
    document.addEventListener('fullscreenchange', onFullscreenChange);

    // ── Scrim elements (Layers 4 & 5) ───────────────────────────────────────────
    const scrimEl        = avpShadow?.querySelector('.scrim');
    const scrimClickable = avpShadow?.querySelector('.scrim__clickable');
    const scrimHeader    = avpShadow?.querySelector('.scrim__header');
    const scrimFooter    = avpShadow?.querySelector('.scrim__footer');
    const scrimInfo      = avpShadow?.querySelector('.scrim__info');
    const exitBtn        = mvContainer.querySelector('amp-playback-controls-exit');

    // Fit avpi (and thus avp + scrim) to the rendered video area, excluding letterbox bars.
    // Native scrim is display:grid with children at position:static — the grid distributes
    // space correctly once avpi height matches the actual video frame height.
    const _resizeScrim = () => {
        const cw = mvContainer.offsetWidth  || window.innerWidth;
        const ch = mvContainer.offsetHeight || window.innerHeight;
        const vw = myVid.videoWidth, vh2 = myVid.videoHeight;
        let lv = 0, lh = 0;
        if (vw && vh2) {
            const vr = vw / vh2, cr = cw / ch;
            if (vr > cr) lv = Math.round((ch - cw / vr) / 2);   // wide video → top/bottom bars
            else         lh = Math.round((cw - ch * vr) / 2);    // tall video → left/right bars
        }
        if (avpi) {
            avpi.style.setProperty('top',    lv + 'px', 'important');
            avpi.style.setProperty('left',   lh + 'px', 'important');
            avpi.style.setProperty('width',  (cw - 2 * lh) + 'px', 'important');
            avpi.style.setProperty('height', (ch - 2 * lv) + 'px', 'important');
        }
    };
    myVid.addEventListener('loadedmetadata', _resizeScrim);
    myVid.addEventListener('resize', _resizeScrim);
    const _scrimResizeObs = new ResizeObserver(_resizeScrim);
    _scrimResizeObs.observe(mvContainer);
    _resizeScrim();

    // Force scrim visible — Apple Music keeps opacity:0 when native video isn't playing.
    // Don't override display/position: native display:grid + position:relative is correct,
    // the grid distributes header/info/footer rows automatically via named grid areas.
    if (scrimEl) {
        scrimEl.style.setProperty('opacity', '1', 'important');
        scrimEl.style.setProperty('visibility', 'visible', 'important');
        scrimEl.style.setProperty('transition', 'opacity 0.3s ease', 'important');
        scrimEl.style.setProperty('cursor', 'default', 'important');
    }

    // scrimClickable: native gridArea "1/1/-3/-1" (spans rows 1–4, covers everything above footer).
    // position:static in the native grid — no override needed.
    if (scrimClickable) {
        scrimClickable.style.setProperty('pointer-events', 'auto', 'important');
        scrimClickable.style.setProperty('cursor', 'default', 'important');
    }

    // scrimHeader: hide — exitBtn (amp-playback-controls-exit) handles the X button.
    if (scrimHeader) scrimHeader.style.setProperty('display', 'none', 'important');

    // scrimFooter/scrimInfo: native CSS grid positions them. Force visibility + pointer-events
    // so slotted buttons (skip, play, fullscreen) actually receive clicks.
    if (scrimFooter) {
        scrimFooter.style.setProperty('opacity', '1', 'important');
        scrimFooter.style.setProperty('visibility', 'visible', 'important');
        scrimFooter.style.setProperty('pointer-events', 'auto', 'important');
    }
    if (scrimInfo) {
        scrimInfo.style.setProperty('opacity', '1', 'important');
        scrimInfo.style.setProperty('visibility', 'visible', 'important');
    }

    // Abort reason tracking — set before every _abortCtrl.abort() call so cleanup knows why.
    let _abortReason = 'unknown';
    const _abortMV = (reason) => {
        _abortReason = reason;
        console.log(`[Adam MV] abort: ${reason}`);
        shared._abortCtrl?.abort();
    };

    const onExitClick = (e) => { e.stopPropagation(); _abortMV('exit-button'); };
    if (exitBtn) {
        exitBtn.style.transition = 'opacity 0.3s ease';
        exitBtn.style.setProperty('cursor', 'default', 'important');
        // Raise above avpi's shadow stacking context without touching position — Apple Music
        // already positions exitBtn absolutely in the corner; overriding position moves it.
        exitBtn.style.setProperty('z-index', '999999', 'important');
        // Punch through the load blocker (mvContainer pointer-events:none) so the user
        // can always exit even while the A/V pipeline is still loading.
        exitBtn.style.setProperty('pointer-events', 'auto', 'important');
        exitBtn.addEventListener('click', onExitClick);
    }

    // ── Quality selector — integrated into native footer control bar ─────────────
    // ── Load SF Pro font from bundled engine resource ─────────────────────────────
    // Injected once per page — blob: URL bypasses CSP restrictions on @font-face src.
    if (!document.querySelector('#adam-sfpro-style')) {
        fetch(`${ENGINE}/fonts/SF-Pro.ttf`)
            .then(r => r.ok ? r.blob() : null)
            .then(b => {
                if (!b) return;
                const url = URL.createObjectURL(b);
                const s = document.createElement('style');
                s.id = 'adam-sfpro-style';
                s.textContent = `@font-face{font-family:'SF Pro';src:url('${url}')format('truetype');font-weight:100 900;font-style:normal;}`;
                document.head.appendChild(s);
            })
            .catch(() => {});
    }

    const _sfFont = `'SF Pro',-apple-system,BlinkMacSystemFont,sans-serif`;
    const _qualityLabel = () => shared._mvMaxHeight >= 2160 ? '4K' : `${shared._mvMaxHeight}p`;

    // tv.fill SVG — matches SF Symbols style: filled rounded-rect body + short stand + base bar
    const _tvIcon = `<svg width="20" height="17" viewBox="0 0 20 17" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="flex-shrink:0">` +
        `<rect x="0.75" y="0.75" width="18.5" height="11.5" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.5"/>` +
        `<rect x="8" y="13" width="4" height="1.5" rx="0.6"/>` +
        `<rect x="5.5" y="14.5" width="9" height="2" rx="1"/>` +
        `</svg>`;

    const _qualityBtn = document.createElement('button');
    _qualityBtn.setAttribute('tabindex', '0');
    Object.assign(_qualityBtn.style, {
        background: 'none', border: 'none', color: 'rgb(var(--adam-ink,255 255 255) / 0.9)',
        fontSize: '11px', fontWeight: '510', letterSpacing: '0.02em',
        fontFamily: _sfFont,
        cursor: 'pointer', padding: '5px 8px', borderRadius: '8px',
        display: 'inline-flex', alignItems: 'center', gap: '5px',
        transition: 'background 0.12s, opacity 0.3s', flexShrink: '0',
    });
    const _qualitySpanEl = document.createElement('span');
    _qualitySpanEl.textContent = _qualityLabel();
    _qualityBtn.innerHTML = _tvIcon;
    _qualityBtn.appendChild(_qualitySpanEl);
    _qualityBtn.addEventListener('mouseenter', () => { _qualityBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.1)'; });
    _qualityBtn.addEventListener('mouseleave', () => { _qualityBtn.style.background = 'none'; });

    // Declared here, before the quality button below falls back to it: a const read ahead of its declaration throws, which
    // ended the whole MV setup whenever the fullscreen control was missing.
    const footerRow = avp?.querySelector('[slot="footer"]');
    // Inject before fullscreen button in the native footer control bar.
    const fsCtrl = avp?.querySelector('amp-playback-controls-full-screen');
    if (fsCtrl?.parentNode) {
        fsCtrl.parentNode.insertBefore(_qualityBtn, fsCtrl);
    } else if (footerRow) {
        footerRow.appendChild(_qualityBtn);
    } else {
        Object.assign(_qualityBtn.style, { position: 'fixed', bottom: '64px', right: '56px', zIndex: '999999' });
        mvContainer.appendChild(_qualityBtn);
    }

    // ── Quality menu — macOS vibrancy style ───────────────────────────────────────
    // SF checkmark SVG for selected item (matches SF Symbols checkmark weight)
    const _checkSVG = `<svg width="11" height="9" viewBox="0 0 11 9" fill="none" xmlns="http://www.w3.org/2000/svg">` +
        `<path d="M1 4.5L4 7.5L10 1" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>` +
        `</svg>`;

    // Resolved active/accent tint for hover states.
    // --adam-accent-active is set from the theme palette (main.mjs applyTheme) but is
    // an EMPTY string when no palette is active. An empty custom property still
    // "exists", so `var(--x, fallback)` would NOT use the fallback — it would yield
    // an invalid declaration and drop the background entirely. Resolve it in JS so
    // the fallback is real.
    const _activeTint = () => {
        try {
            const v = getComputedStyle(document.documentElement)
                .getPropertyValue('--adam-accent-active').trim();
            if (v) return v;
        } catch (_) {}
        return 'rgb(var(--adam-ink,255 255 255) / 0.16)';
    };

    const _qualityMenu = document.createElement('div');
    Object.assign(_qualityMenu.style, {
        position: 'fixed', zIndex: '1000001',
        width: '150px',
        // Matches the search-suggestions dropdown (vision-glass.js) so the two
        // popovers read as the same material.
        background: 'rgb(var(--adam-surface,14 14 18) / 0.55)',
        backdropFilter: 'blur(32px) saturate(1.8) brightness(0.92)',
        WebkitBackdropFilter: 'blur(32px) saturate(1.8) brightness(0.92)',
        border: '0.5px solid rgb(var(--adam-ink,255 255 255) / 0.10)',
        borderRadius: '12px',
        padding: '5px 0',
        display: 'none', flexDirection: 'column',
        boxShadow: '0 8px 32px rgba(0,0,0,0.35)',
        fontFamily: _sfFont,
        overflow: 'hidden',
        boxSizing: 'border-box',
    });

    // Available variant heights returned by the engine after parsing the HLS master playlist.
    // Used to filter quality options so we only show tiers that actually differ.
    const _sessHeights = Array.isArray(shared._mvVideoHeights) ? shared._mvVideoHeights : [];
    const _allTiers = [
        { label: '4K',    height: 2160 },
        { label: '1080p', height: 1080 },
        { label: '720p',  height: 720  },
        { label: '480p',  height: 480  },
    ];
    const _bestForMax = max => Math.max(0, ..._sessHeights.filter(h => h <= max));
    const _qualityOptions = _sessHeights.length === 0 ? _allTiers :
        _allTiers.filter((tier, i) => {
            const myBest = _bestForMax(tier.height);
            if (myBest === 0) return false; // no variant at or below this tier
            const below = _allTiers[i + 1];
            return !below || myBest > _bestForMax(below.height); // adds a distinct quality step
        });
    // Snap _mvMaxHeight to highest available tier so the button label is accurate.
    // Also update the button text — it was set before options were computed.
    if (_qualityOptions.length > 0 && !_qualityOptions.some(o => o.height === shared._mvMaxHeight)) {
        shared._mvMaxHeight = _qualityOptions[0].height;
        _qualitySpanEl.textContent = _qualityLabel();
    }

    _qualityOptions.forEach(({ label, height }) => {
        const opt = document.createElement('button');
        Object.assign(opt.style, {
            background: 'none', border: 'none',
            color: 'rgb(var(--adam-ink,255 255 255) / 0.92)',
            padding: '0 14px 0 10px',
            height: '28px',
            textAlign: 'left', fontSize: '13px', fontWeight: '400',
            fontFamily: _sfFont,
            cursor: 'default', width: '100%',
            display: 'flex', alignItems: 'center', gap: '0',
            transition: 'background 0.08s',
        });

        // Left gutter: 22px — checkmark sits here for selected item
        const checkEl = document.createElement('span');
        checkEl.style.cssText = `width:22px;display:flex;align-items:center;flex-shrink:0;color:rgb(var(--adam-ink,255 255 255) / 0.92)`;
        checkEl.innerHTML = height === shared._mvMaxHeight ? _checkSVG : '';

        const labelEl = document.createElement('span');
        labelEl.textContent = label;
        labelEl.style.flex = '1';

        opt.append(checkEl, labelEl);

        opt.addEventListener('mouseenter', () => {
            // Theme "active" tint, not Apple Music pink — matches nav selection and
            // the search-results hover so every popover highlights consistently.
            opt.style.background = _activeTint();
            opt.style.color = '#fff';
        });
        opt.addEventListener('mouseleave', () => {
            opt.style.background = 'none';
            opt.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.92)';
        });
        opt.addEventListener('click', (e) => {
            e.stopPropagation();
            shared._mvMaxHeight = height;
            try { localStorage.setItem('adam-mv-quality', String(height)); } catch (_) {}
            console.log(`[Adam MV quality] set to ${_qualityLabel()} (${height}p)`);
            _qualitySpanEl.textContent = _qualityLabel();
            _qualityMenu.querySelectorAll('button').forEach((b, i) => {
                b.querySelector('span').innerHTML = _qualityOptions[i].height === shared._mvMaxHeight ? _checkSVG : '';
            });
            _qualityMenu.style.display = 'none';
            _qualityMenuOpen = false;
            // Abort the current pipeline. Restoring Function.prototype.call/apply in cleanup
            // may cause MK to fire nowPlayingItemDidChange naturally. Only call handleTrackChange
            // manually if the generation hasn't advanced (i.e. no natural restart happened).
            const _genSnap = shared._generation;
            // Blank the scrubber before tearing down: cleanup stops the sync interval,
            // so otherwise it freezes showing the old session's progress for the whole
            // re-buffer and looks like playback hung.
            shared._mvResetScrubberRef?.();
            _abortMV('quality-change');
            // Hold the scrubber at 0 (loading/blink state) for the full quality-race
            // gap. Apple Music's own RAF loop overwrites value=0 with the old current
            // time; this interval wins each frame until the new session's sync interval
            // takes over (at which point _mvResetScrubberRef is non-null and we stop).
            if (rangeInput) {
                const _holdId = setInterval(() => {
                    if (shared._mvResetScrubberRef) { clearInterval(_holdId); return; }
                    try {
                        rangeInput.value = '0';
                        rangeInput.style.setProperty('--progress', '0%');
                        rangeInput.style.setProperty('--width',    '0%');
                    } catch (_) {}
                }, 16);
                setTimeout(() => clearInterval(_holdId), T().qualityRace + 500);
            }
            setTimeout(() => { if (shared._generation === _genSnap && _mkInstance) handleTrackChange(_mkInstance); }, T().qualityRace);
        });
        _qualityMenu.appendChild(opt);
    });
    // Append to body, not mvContainer — mvContainer may have a CSS transform
    // (Apple Music entrance animation) which makes position:fixed children position
    // relative to it rather than the viewport, breaking getBoundingClientRect math.
    document.body.appendChild(_qualityMenu);

    let _qualityMenuOpen = false;

    const _openQualityMenu = () => {
        _qualityMenuOpen = true;
        _qualityMenu.style.visibility = 'hidden';
        _qualityMenu.style.display = 'flex';
        const mh = _qualityMenu.offsetHeight;
        _qualityMenu.style.visibility = '';
        // btnRect is always viewport-relative; with the menu on body the fixed
        // positioning is also viewport-relative, so the math is exact.
        const btnRect = _qualityBtn.getBoundingClientRect();
        _qualityMenu.style.top    = Math.max(8, btnRect.top - mh - 8) + 'px';
        _qualityMenu.style.right  = (window.innerWidth - btnRect.right) + 'px';
        _qualityMenu.style.bottom = '';
        _qualityMenu.style.left   = '';
        // Focus the currently-selected option for keyboard navigation.
        const selected = [..._qualityMenu.querySelectorAll('button')]
            .find(b => b.querySelector('span')?.innerHTML?.includes('<svg')) ?? _qualityMenu.querySelector('button');
        selected?.focus();
    };
    const _closeQualityMenu = (restoreFocus = true) => {
        _qualityMenuOpen = false;
        _qualityMenu.style.display = 'none';
        if (restoreFocus) _qualityBtn.focus();
    };

    _qualityBtn.addEventListener('click', (e) => {
        e.stopPropagation();
        if (_qualityMenuOpen) _closeQualityMenu(false); else _openQualityMenu();
        _showControls();
    });
    _qualityBtn.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); _qualityBtn.click(); }
        if (e.key === 'Escape') _closeQualityMenu();
        if (e.key === 'ArrowUp' || e.key === 'ArrowDown') { e.preventDefault(); _openQualityMenu(); }
    });
    _qualityMenu.addEventListener('keydown', (e) => {
        const items = [..._qualityMenu.querySelectorAll('button')];
        const idx = items.indexOf(document.activeElement);
        if (e.key === 'ArrowDown') { e.preventDefault(); items[(idx + 1) % items.length]?.focus(); }
        if (e.key === 'ArrowUp')   { e.preventDefault(); items[(idx - 1 + items.length) % items.length]?.focus(); }
        if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); items[idx]?.click(); }
        if (e.key === 'Escape' || e.key === 'Tab') { e.preventDefault(); _closeQualityMenu(); }
    });
    mvContainer.addEventListener('click', () => {
        if (_qualityMenuOpen) _closeQualityMenu(false);
    });

    // MutationObserver: re-force scrim visible whenever Apple Music's JS hides it.
    // _scrimAllowHide gates intentional fade-outs so the observer doesn't fight _showControls.
    let _scrimAllowHide = false;
    const _scrimObs = scrimEl ? new MutationObserver(() => {
        if (_scrimAllowHide) return;
        if (scrimEl.style.opacity !== '1') scrimEl.style.setProperty('opacity', '1', 'important');
        if (scrimEl.style.visibility !== 'visible') scrimEl.style.setProperty('visibility', 'visible', 'important');
    }) : null;
    if (_scrimObs) _scrimObs.observe(scrimEl, { attributes: true, attributeFilter: ['style', 'class'] });

    // ── Slotted light-DOM children of avp (info + footer rows) ──────────────────
    // These have slot="info" / slot="footer" attributes — they are light DOM children
    // of amp-video-player distributed to named slots inside avp's shadow root.
    // Apple Music hides them when no native video is detected — force them visible.
    const infoEls   = avp ? [...avp.querySelectorAll('[slot="info"]')] : [];
    // Force visibility/opacity only — native display values are already correct
    // (info__eyebrow / info__title are display:block; footer rows are display:flex).
    // Overriding display:flex on info elements shifts text layout vs. Chrome reference.
    [...infoEls, footerRow].forEach(el => {
        if (!el) return;
        el.style.setProperty('visibility', 'visible', 'important');
        el.style.setProperty('opacity', '1', 'important');
    });

    // ── Seek bar ──────────────────────────────────────────────────────────────────
    const footerEls  = avp ? [...avp.querySelectorAll('[slot="footer"]')] : [];
    const scrubberEl = footerEls[0]?.querySelector('amp-playback-controls-progress')
                    ?? footerRow?.querySelector('amp-playback-controls-progress');
    const scrubberShadow = scrubberEl?.shadowRoot;
    const rangeInput = scrubberShadow?.querySelector('#playback-progress') ?? scrubberShadow?.querySelector('input[type=range]');
    if (scrubberShadow && !scrubberShadow.getElementById('adam-buf-style')) {
        const st = document.createElement('style');
        st.id = 'adam-buf-style';
        st.textContent = _BUF_BAR_CSS;
        scrubberShadow.appendChild(st);
    }
    if (scrubberEl) {
        scrubberEl.style.setProperty('visibility', 'visible', 'important');
        scrubberEl.style.setProperty('opacity', '1', 'important');
    }
    let _userScrubbing = false;
    if (rangeInput) {
        rangeInput.removeAttribute('disabled');
        rangeInput.style.setProperty('pointer-events', 'auto', 'important');
        rangeInput.addEventListener('mousedown', () => { _userScrubbing = true; }, true);
        rangeInput.addEventListener('touchstart', () => { _userScrubbing = true; }, true);
        rangeInput.addEventListener('input', () => {
            const t = parseFloat(rangeInput.value);
            if (!isNaN(t)) {
                myVid.currentTime = t; mkAudio.currentTime = t;
                _updateProgress();
            }
            _showControls();
        }, true);
        let _lastCommit = -1;
        const _commitScrub = () => {
            _userScrubbing = false;
            const t = parseFloat(rangeInput.value);
            if (isNaN(t)) return;
            // A single click fires both mouseup AND change → dedupe so we don't seek
            // to the same spot twice; the second set aborts Chrome's in-flight
            // range request mid-seek → PIPELINE_ERROR_READ.
            if (Math.abs(t - _lastCommit) < 0.25) return;
            _lastCommit = t;
            // MSE: input handler already sought; nothing extra needed
        };
        const _cancelScrub = () => { _userScrubbing = false; };
        rangeInput.addEventListener('mouseup',     _commitScrub, true);
        rangeInput.addEventListener('touchend',    _commitScrub, true);
        rangeInput.addEventListener('change',      _commitScrub, true); // keyboard adjust / programmatic
        rangeInput.addEventListener('pointercancel', _cancelScrub, true);
        const _durEl = myVid;
        const _setRangeMax = () => {
            if (_durEl.duration && isFinite(_durEl.duration)) rangeInput.max = String(_durEl.duration);
            else if (shared._durationSec > 0) rangeInput.max = String(shared._durationSec);
        };
        _durEl.addEventListener('loadedmetadata', _setRangeMax);
        _durEl.addEventListener('durationchange', _setRangeMax);
        _setRangeMax();
    }

    // ── Play/pause button — our own, injected next to the native controls ────────
    // Native amp-playback-controls-play is hidden by AM's CSS when our synthetic
    // video (not the native one) is playing. Hide it and inject a reliable button.
    const playCtrl = avp?.querySelector('amp-playback-controls-play');
    if (playCtrl) playCtrl.style.setProperty('display', 'none', 'important');

    // play.fill / pause.fill — SF Symbols proportions, sized to match native skip buttons
    const _svgPlay  = `<svg width="28" height="28" viewBox="0 0 28 28" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M9 6L22 14 9 22V6z"/></svg>`;
    const _svgPause = `<svg width="28" height="28" viewBox="0 0 28 28" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><rect x="5" y="4" width="6" height="20" rx="2"/><rect x="17" y="4" width="6" height="20" rx="2"/></svg>`;

    const _mvPlayBtn = document.createElement('button');
    Object.assign(_mvPlayBtn.style, {
        background: 'none', border: 'none', color: 'rgb(var(--adam-ink,255 255 255) / 0.95)',
        cursor: 'pointer', padding: '0',
        width: '40px', height: '40px',
        borderRadius: '50%', flexShrink: '0',
        display: 'inline-flex', alignItems: 'center', justifyContent: 'center',
        transition: 'background 0.15s',
    });
    _mvPlayBtn.addEventListener('mouseenter', () => { _mvPlayBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.15)'; });
    _mvPlayBtn.addEventListener('mouseleave', () => { _mvPlayBtn.style.background = 'none'; });
    _mvPlayBtn.addEventListener('click', (e) => { e.stopImmediatePropagation(); togglePlayPause(); _showControls(); }, true);

    const _playStateEl = myVid;
    const _syncPlayIcon = () => {
        _mvPlayBtn.innerHTML = _playStateEl.paused ? _svgPlay : _svgPause;
        _mvPlayBtn.setAttribute('aria-label', _playStateEl.paused ? 'Play' : 'Pause');
    };
    _playStateEl.addEventListener('play',  _syncPlayIcon);
    _playStateEl.addEventListener('pause', _syncPlayIcon);
    _playStateEl.addEventListener('playing', _syncPlayIcon);
    _syncPlayIcon();

    const _mvCurTime = () => myVid.currentTime || 0;
    const _mvSeekTo = (sec) => {
        const dur = shared._durationSec || myVid.duration || 1e9;
        myVid.currentTime = Math.max(0, Math.min(dur, sec));
        mkAudio.currentTime = myVid.currentTime;
    };

    // Inject between the skip-back and skip-forward controls, or after playCtrl.
    const _skipFwd = avp?.querySelector('amp-playback-controls-skip[direction="forward"]');
    const _insertTarget = playCtrl ?? _skipFwd;
    if (_insertTarget?.parentNode) {
        _insertTarget.parentNode.insertBefore(_mvPlayBtn, _insertTarget);
    } else if (footerRow) {
        footerRow.appendChild(_mvPlayBtn);
    }

    // ── Volume slider ─────────────────────────────────────────────────────────────
    // AMP-VOLUME-CONTROL has a shadow root with a single INPUT[type=range] (min=0 max=1).
    const volCtrl   = avp?.querySelector('amp-volume-control');
    const volInput  = volCtrl?.shadowRoot?.querySelector('input[type=range]');
    if (volInput) {
        volInput.addEventListener('input', () => {
            mkAudio.volume = parseFloat(volInput.value);
            mkAudio.muted  = (parseFloat(volInput.value) === 0);
            _showControls();
        }, true);
    }
    const _syncVolSlider = () => {
        if (volInput && !_userScrubbing) volInput.value = String(mkAudio.muted ? 0 : mkAudio.volume);
    };
    mkAudio.addEventListener('volumechange', _syncVolSlider);

    // ── Auto-hide UI after 3 s of inactivity ─────────────────────────────────────
    let _hideTimer = null;
    const _showControls = () => {
        _scrimAllowHide = false;
        if (scrimEl) { scrimEl.style.setProperty('opacity', '1', 'important'); scrimEl.style.removeProperty('pointer-events'); }
        if (gradientDiv) gradientDiv.style.setProperty('opacity', '1', 'important');
        if (exitBtn) exitBtn.style.opacity = '1';
        _qualityBtn.style.opacity = '1';
        mvContainer.style.setProperty('cursor', 'default', 'important');
        clearTimeout(_hideTimer);
        _hideTimer = setTimeout(() => {
            if (_playStateEl.paused) return;
            _scrimAllowHide = true;
            if (scrimEl) { scrimEl.style.setProperty('opacity', '0', 'important'); scrimEl.style.setProperty('pointer-events', 'none', 'important'); }
            if (gradientDiv) gradientDiv.style.setProperty('opacity', '0', 'important');
            if (exitBtn) exitBtn.style.opacity = '0';
            _qualityBtn.style.opacity = '0';
            _qualityMenuOpen = false; _qualityMenu.style.display = 'none';
            mvContainer.style.setProperty('cursor', 'none', 'important');
        }, 3000);
    };
    mvContainer.addEventListener('mousemove', _showControls);
    // Keyboard shortcuts (document-level so they fire regardless of focus).
    const onKeyDown = (e) => {
        if (e.target.tagName === 'INPUT' || e.target.tagName === 'TEXTAREA') return;
        switch (e.key) {
            case ' ': case 'k': case 'K':
                e.preventDefault(); togglePlayPause(); _showControls(); break;
            case 'f': case 'F':
                e.preventDefault(); toggleFullscreen(); break;
            case 'ArrowLeft':
                e.preventDefault();
                _mvSeekTo(_mvCurTime() - 10); _showControls(); break;
            case 'ArrowRight':
                e.preventDefault();
                _mvSeekTo(_mvCurTime() + 10); _showControls(); break;
            case 'ArrowUp':
                e.preventDefault();
                mkAudio.volume = Math.min(1, mkAudio.volume + 0.1); _showControls(); break;
            case 'ArrowDown':
                e.preventDefault();
                mkAudio.volume = Math.max(0, mkAudio.volume - 0.1); _showControls(); break;
            case 'm': case 'M':
                mkAudio.muted = !mkAudio.muted; _showControls(); break;
            case 'Escape':
                if (!document.fullscreenElement) _abortMV('escape-key'); break;
            default: _showControls();
        }
    };
    document.addEventListener('keydown', onKeyDown);
    _showControls();

    const onScrimClick = (e) => {
        // Don't toggle play/pause if a button, input, or link was the actual target
        if (e.target.closest('button, input, a, [role="button"], [role="slider"]')) {
            _showControls();
            return;
        }
        e.stopImmediatePropagation();
        _showControls();
        togglePlayPause();
    };
    scrimClickable?.addEventListener('click', onScrimClick, true);

    // scrim__footer: native controls bar — non-clickthrough for the container.
    // Intercept play/pause + skip buttons; let scrub bar reach Apple Music natively.
    const onFooterClick = (e) => {
        const btn = e.target.closest('button');
        // Skip our own quality button — it handles its own clicks.
        if (!btn || btn === _qualityBtn) return;
        // What a control does comes from its element and its direction attribute, never from its translated
        // label (see footerAction in transport-skip.js).
        const act = _footerAction(btn.className.toLowerCase(), (sel) => btn.closest(sel));
        if (act?.action === 'play') {
            e.stopImmediatePropagation();
            togglePlayPause(); _showControls();
        } else if (act?.action === 'skip') {
            e.stopImmediatePropagation();
            _mvSeekTo(_mvCurTime() + act.delta); _showControls();
        } else if (act?.action === 'fullscreen') {
            e.stopImmediatePropagation();
            toggleFullscreen();
        }
    };
    scrimFooter?.addEventListener('click', onFooterClick, true);

    // ── Seek bar position + fill sync ─────────────────────────────────────────────
    // nativeVidEl is null in MV mode. Drive thumb (value), filled track (--progress),
    // and the elapsed/remaining <time> text elements directly from myVid.currentTime.
    const _fmtTime = s => {
        const t = Math.max(0, Math.floor(s));
        const m = Math.floor(t / 60), sec = t % 60;
        return `${m}:${String(sec).padStart(2, '0')}`;
    };
    const progShadow   = scrubberEl?.shadowRoot;
    const timeElapsed  = progShadow?.querySelector('.time.elapsed');
    const timeRemain   = progShadow?.querySelector('.time.remaining');

    // Thumb-aligned fill percentage.
    //
    // A range input never lets its thumb overflow the track, so the browser insets
    // it by half the thumb width at each end:
    //     thumbCentre = thumbW/2 + frac * (trackW - thumbW)
    // A naive `frac * 100%` gradient stop instead puts the fill edge at
    //     fillEdge    = frac * trackW
    // The two agree only at frac = 0.5: before it the thumb leads, after it the
    // fill leads — which is why the progress bar visibly ran ahead of the circle in
    // the second half of a track. Mapping the fill through the same inset keeps the
    // gradient edge exactly under the thumb centre for every frac.
    let _thumbW = 0;
    const _measureThumb = () => {
        if (!rangeInput) return 0;
        try {
            const w = parseFloat(getComputedStyle(rangeInput, '::-webkit-slider-thumb').width);
            if (Number.isFinite(w) && w > 0 && w < 60) return w;
        } catch (_) {}
        return 12; // Apple's scrubber knob is ~12px; sane fallback if the pseudo-element is opaque
    };
    const _fillPct = (frac) => {
        const trackW = rangeInput?.clientWidth ?? 0;
        if (!(trackW > 0)) return frac * 100;
        if (_thumbW <= 0) _thumbW = _measureThumb();
        const tw = Math.min(_thumbW, trackW);
        return ((tw / 2 + frac * (trackW - tw)) / trackW) * 100;
    };
    // Re-measure when the layout changes (fullscreen toggle, window resize) — the
    // knob is sized in CSS px and the track width changes underneath it.
    const _thumbResizeObs = rangeInput ? new ResizeObserver(() => { _thumbW = _measureThumb(); }) : null;
    _thumbResizeObs?.observe(rangeInput);

    const _updateProgress = () => {
        if (!rangeInput) return;
        // During drag the input handler owns --progress/--width — overwriting from
        // the clock would snap the thumb back.
        if (_userScrubbing) return;
        // During a WC seek hold, mkAudio is paused — its currentTime is frozen at
        // the seek target. Actively freeze the scrubber here instead of returning
        // early: Adam's own RAF-based scrubber loop runs between our poll ticks and
        // would animate the scrubber forward as if playing. Setting the same frozen
        // value on every poll tick is idempotent and overrides Adam's updates.
        const t   = myVid.currentTime;
        const max = parseFloat(rangeInput.max) || parseFloat(rangeInput.getAttribute('max')) || 1;
        rangeInput.value = String(t);
        const frac = max > 0 ? Math.min(1, Math.max(0, t / max)) : 0;
        const pct  = _fillPct(frac).toFixed(2) + '%';
        rangeInput.style.setProperty('--progress', pct);
        rangeInput.style.setProperty('--width', pct);
        if (max > 0) {
            let bFrac = 0;
            // Read the SourceBuffer directly so the indicator reflects the real
            // buffered state — _vsegBufferedSec can lag when the buffer is evicted
            // or flood to full duration when the fetch loop runs without throttle.
            if (_vsegSb?.buffered.length > 0)
                bFrac = Math.min(1, Math.max(0, _vsegSb.buffered.end(_vsegSb.buffered.length - 1) / max));
            rangeInput.style.setProperty('--adam-buffer', _fillPct(bFrac).toFixed(2) + '%');
        }
        if (timeElapsed) timeElapsed.textContent = _fmtTime(t);
        if (timeRemain)  timeRemain.textContent  = '-' + _fmtTime(max - t);
    };
    // Put the scrubber back into its "loading" look. Cleanup clears the sync
    // interval, so without this the bar freezes showing the *previous* session's
    // progress while the new one buffers — on a quality change that reads as if
    // playback is stuck. Zeroing the value is what makes
    // amp-playback-controls-progress fall back to its own loading/blink state.
    const _resetScrubberToLoading = () => {
        if (!rangeInput) return;
        try {
            rangeInput.value = '0';
            rangeInput.style.setProperty('--progress',   '0%');
            rangeInput.style.setProperty('--width',      '0%');
            rangeInput.style.setProperty('--adam-buffer', '0%');
            if (timeElapsed) timeElapsed.textContent = _fmtTime(0);
            if (timeRemain)  timeRemain.textContent  = '--:--';
        } catch (_) {}
    };
    shared._mvResetScrubberRef = _resetScrubberToLoading;

    const _seekSyncInterval = setInterval(_updateProgress, T().poll);

    // The full cleanup below is registered only after the two MSE sourceopen awaits, which return early when the session
    // is aborted during setup. This releases what exists by then and is page-wide or timed: the progress interval, the
    // document and audio listeners, the observers and Adam's own nodes. (Apple's own player nodes go with its container.)
    const _teardownEarly = () => {
        clearInterval(_seekSyncInterval);
        clearTimeout(_hideTimer);
        if (shared._mvResetScrubberRef === _resetScrubberToLoading) shared._mvResetScrubberRef = null;
        document.removeEventListener('keydown', onKeyDown);
        document.removeEventListener('fullscreenchange', onFullscreenChange);
        mkAudio.removeEventListener('volumechange', _syncVolSlider);
        mvContainer.removeEventListener('mousemove', _showControls);
        _scrimObs?.disconnect();
        _scrimResizeObs?.disconnect();
        _thumbResizeObs?.disconnect();
        if (nativeVidEl) {
            nativeVidEl.style.opacity = '';
            ['waiting', 'stalled', 'suspend'].forEach(evt => nativeVidEl.removeEventListener(evt, _nativeVidStopEvt, true));
        }
        for (const el of [myVid, _subDiv, _bufSpinner, _qualityBtn, _qualityMenu, _mvPlayBtn]) el.remove();
        if (shared._generation === _mvGen) shared._mvGateOpen = true; // a newer session owns the gate otherwise
    };

    console.log(`[Adam MV-V] myVid created in mvContainer; nativeVidEl readyState=${nativeVidEl?.readyState}`);

    // ── Audio MSE — separate element, pipeToSourceBuffer handles caching/seeking ──
    const audioMs = new MediaSource();
    const audioBlobUrl = URL.createObjectURL(audioMs);
    shared._nativeSrcSet.call(mkAudio, audioBlobUrl);
    try {
        await new Promise((resolve, reject) => {
            const sig = shared._abortCtrl.signal;
            sig.addEventListener('abort', () => reject(new Error('aborted')), { once: true });
            audioMs.addEventListener('sourceopen', resolve, { once: true });
        });
    } catch (e) {
        console.warn(`[Adam MV-V] audio MSE sourceopen failed: ${e.message}`);
        if (mkAudio.parentNode) mkAudio.parentNode.removeChild(mkAudio);
        _teardownEarly();
        return;
    }
    URL.revokeObjectURL(audioBlobUrl);
    // ── A/V sync gate ─────────────────────────────────────────────────────────────
    // Both streams must reach canplay AND video must have ≥2s buffered before either
    // starts. Prevents: (a) audio leading video at the start; (b) A/V drift from
    // hitting the first HLS segment boundary before the buffer is established.
    let _audioCanPlay = false, _videoCanPlay = false, _avStarted = false;
    // _videoStalled: set when video fires 'waiting'; cleared in onVideoPlaying
    let _videoStalled = false;

    // ── Proactive buffer guard ──────────────────────────────────────────────────
    // Every 500ms monitors video buffer lead. When lead drops below LOW_WATER we
    // pre-emptively pause (hidden from MK — onVideoPause is guarded by _bufPaused)
    // and mute audio so MK sees "playing but silent" rather than a pause event.
    // We resume only after buffer reaches HIGH_WATER, giving a clear hysteresis gap
    // that prevents oscillation and ensures smooth play windows between pauses.
    //
    // Why watermarks not fill-rate:
    //   Fill-rate projection is noisy at 500ms — it's 0 between segment deliveries
    //   and spikes on arrival. With marginal bandwidth the pattern is: drain at
    //   -1s/s (playback) then spike when a segment lands. At that exact spike tick
    //   the "resume" condition became true even with only 2s buffered, causing
    //   rapid pause→resume oscillation. Fixed watermarks with a 4s hysteresis gap
    //   are predictable and prevent the churn.
    //
    // Why mute instead of pause mkAudio:
    //   MK owns that element; pausing it triggers state=3 which can cause
    //   track-skip under sustained stalls. Muting keeps MK in "playing" state.
    const BUF_LOW      = 2.0;  // pause when lead falls below this
    const BUF_HIGH     = 10.0; // resume only when lead rises above this (8s hysteresis gap, matches Android PLAYER_BUFFER_REBUFFER_MS)
    // vseg: video buffer lead needed before audio restarts after a seek. The video is
    // already playing by then (the seek producer fills the buffer at about real time), so
    // waiting for a multi-second lead only delays the audio; the 'waiting'/'playing'
    // handlers mute and re-sync it if the video then stalls.
    const SEEK_PRE_BUF = 0.4;
    // Video buffer lead needed before a music video first starts. The stream bitrate is
    // often close to the link's throughput, so a 1.5 s lead was gone within a couple of
    // seconds and playback stalled repeatedly in the first ten. A few more seconds up front
    // costs a slightly longer first wait; it stays well below BUF_HIGH, which governs
    // resuming after a stall. Not used after a seek (see SEEK_PRE_BUF).
    const MV_START_LEAD = 3.0;

    let _dynBufTimer  = null;
    let _bufPaused    = false; // true while hidden-paused for buffering
    let _userPaused   = false; // true when user intentionally paused (suppresses stuck-recovery)
    let _bufWaitStart = 0;    // Date.now() when buf:LOW triggered, for timeout detection
    const videoEl = myVid; // alias used by video event handlers and buffer monitor

    const _getVidLead = () => {
        const ct = videoEl.currentTime;
        for (let i = 0; i < videoEl.buffered.length; i++) {
            if (videoEl.buffered.start(i) <= ct + 0.1 && ct <= videoEl.buffered.end(i))
                return videoEl.buffered.end(i) - ct;
        }
        return 0;
    };

    const _startDynBuf = () => {
        if (_dynBufTimer) return;
        _dynBufTimer = setInterval(() => {
            if (!_avStarted || shared._abortCtrl?.signal.aborted) { clearInterval(_dynBufTimer); _dynBufTimer = null; return; }
            if (ms.readyState === 'ended') return; // stream done — let it drain naturally

            const lead = _getVidLead();

            if (_bufPaused) {
                if (lead >= BUF_HIGH) {
                    _bufPaused = false;
                    _bufSpinner.style.display = 'none';
                    if (_userPaused) {
                        // User paused while buffering — buffer is healthy now but honour the pause.
                        mkAudio.muted = false; // unmute audio so volume is restored, but keep paused
                    } else {
                    shared._mvGateOpen = _avStarted; // unblock seeks when buffer recovers
                    mkAudio.currentTime = videoEl.currentTime; // re-anchor while still muted
                    mkAudio.muted = false;
                    _iframePlay.call(videoEl).catch(() => {}); // onVideoPlay → mkAudio.play()
                    }
                } else {
                    // Re-enforce pause if Chrome auto-resumed (MSE 'play' event race).
                    if (!videoEl.paused) {
                        console.warn('[Adam MV buf:waiting] video escaped pause — re-pausing');
                        videoEl.pause();
                    }
                    // Gap-snap: after a seek, the first buffered segment may start slightly
                    // ahead of currentTime (segment boundary misalignment). _getVidLead()
                    // returns 0 when ct is outside all buffered ranges, so buf:waiting
                    // never exits. Snap ct to the nearest ahead range to close the gap.
                    if (lead === 0) {
                        const ct = videoEl.currentTime;
                        let snapped = false;
                        for (let i = 0; i < videoEl.buffered.length; i++) {
                            const s = videoEl.buffered.start(i);
                            if (s > ct && s - ct < 15) {
                                console.log(`[Adam MV buf:gap-snap] ct=${ct.toFixed(2)} → ${s.toFixed(2)} (gap=${(s-ct).toFixed(2)}s)`);
                                videoEl.currentTime = s;
                                snapped = true;
                                break;
                            }
                        }
                        // Ahead-snap: ct is beyond the buffer end entirely (not a gap within
                        // the buffer — there is nothing ahead to snap to). This happens when
                        // the engine's one-segment-back lands the data before the seek point.
                        // The active pipe will grow the buffer forward to ct, but if it takes
                        // more than 8s the pipe is likely stalled or sending from the wrong
                        // position — re-seek to force it to fetch from ct directly.
                        // Resetting _bufWaitStart on fire throttles this to once per 8s
                        // (prevents 500ms spam) and gives the retry a fresh 45s timeout window.
                        if (!snapped && videoEl.buffered.length > 0) {
                            const bufEnd = videoEl.buffered.end(videoEl.buffered.length - 1);
                            if (ct > bufEnd && ct - bufEnd < 30 && Date.now() - _bufWaitStart > 8000) {
                                console.warn(`[Adam MV buf:ahead-snap] ct=${ct.toFixed(2)} ahead of bufEnd=${bufEnd.toFixed(2)} — re-seeking`);
                                _bufWaitStart = Date.now(); // throttle: won't fire again for 8s
                                _mvSeekTo(ct); // vseg re-requests segments from ct
                            }
                        }
                    }
                    // Abort if stalled too long — Chrome MSE resets decoder after ~60s idle,
                    // causing SB error on the next append. 45s gives a clean restart margin.
                    if (Date.now() - _bufWaitStart > 45000) {
                        console.warn(`[Adam MV buf:timeout] stalled ${((Date.now()-_bufWaitStart)/1000).toFixed(0)}s — restarting session`);
                        _abortMV('buf-timeout');
                        return;
                    }
                }
            } else {
                if (lead < BUF_LOW && !videoEl.paused) {
                    _bufPaused = true;
                    _bufSpinner.style.display = 'block';
                    shared._mvGateOpen = false; // block seeks during buffer stall
                    _bufWaitStart = Date.now();
                    videoEl.pause();      // onVideoPause suppressed via _bufPaused guard
                    mkAudio.muted = true; // silent but still "playing" — MK sees no pause
                    console.warn(`[Adam MV buf:LOW] lead=${lead.toFixed(2)}s < ${BUF_LOW}s → pausing. ct=${videoEl.currentTime.toFixed(2)} buffered=${videoEl.buffered?.length ? `${videoEl.buffered.start(0).toFixed(2)}-${videoEl.buffered.end(videoEl.buffered.length-1).toFixed(2)}` : 'empty'}`);
                } else {
                    // videoEl should never be paused here (_bufPaused is false). If it is,
                    // the _bufPaused resume called play() but it didn't stick (e.g. Chrome
                    // fired a waiting event before the first frame decoded). Force play again.
                    if (videoEl.paused && !_userPaused) {
                        console.warn(`[Adam MV buf:stuck] videoEl paused with lead=${lead.toFixed(2)}s — retrying play`);
                        _iframePlay.call(videoEl).catch(() => {});
                    }
                }
            }
        }, BUF_POLL_MS);
    };

    const tryStart = () => {
        if (_avStarted || !_audioCanPlay || !_videoCanPlay || shared._abortCtrl?.signal.aborted) return;
        _avStarted = true;
        mvContainer.style.removeProperty('pointer-events');
        mvContainer.style.removeProperty('cursor');
        if (exitBtn) exitBtn.style.removeProperty('pointer-events');
        shared._mvGateOpen = true; // unblock play/seek now that both streams are ready

        // vseg path: audio drives playback
        _iframePlay.call(mkAudio).catch(e => console.warn('[Adam MV] audio play rejected:', e.message));
    };

    mkAudio.addEventListener('canplay', () => { _audioCanPlay = true; tryStart(); }, { once: true });
    const audioSb = audioMs.addSourceBuffer('audio/mp4; codecs="mp4a.40.2"');
    const audioUrl = `${ENGINE}/api/v1/playback/${shared._sessionId}/audio?raw=1`;
    let _audioPipeCtrl = new AbortController();

    const _waitAudIdle = () => new Promise((res, rej) => {
        if (!audioSb.updating) return res();
        const onEnd = () => { audioSb.removeEventListener('error', onErr); res(); };
        const onErr = (ev) => {
            audioSb.removeEventListener('updateend', onEnd);
            const detail = `code=${ev.target?.error?.code} msg=${ev.target?.error?.message}`;
            console.error(`[Adam MV-A] SourceBuffer ERROR event: ${detail}`);
            rej(new Error(`audio SB error: ${detail}`));
        };
        audioSb.addEventListener('updateend', onEnd, { once: true });
        audioSb.addEventListener('error',     onErr, { once: true });
    });

    // Parse MP4 box chain from a chunk using direct byte access (no DataView).
    const _parseBoxHeader = (buf) => {
        if (!buf || buf.byteLength < 8) return `(${buf?.byteLength ?? 0}B too small)`;
        const b = buf instanceof Uint8Array ? buf : new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
        const results = [];
        let off = 0;
        while (off + 8 <= b.length && off < 512) {
            const size = (b[off]<<24 | b[off+1]<<16 | b[off+2]<<8 | b[off+3]) >>> 0;
            const type = String.fromCharCode(b[off+4], b[off+5], b[off+6], b[off+7]);
            results.push(`[${type}:${size}B]`);
            if (size < 8 || off + size > b.length) break;
            off += size;
        }
        const hex16 = Array.from(b.slice(0, Math.min(16, b.length))).map(x => x.toString(16).padStart(2,'0')).join(' ');
        return `boxes=${results.join('')} hex=${hex16}`;
    };
    const _mvaTs = () => (Date.now() / 1000).toFixed(3);
    const _mvaBufStr = () => {
        if (!audioSb || audioSb.buffered.length === 0) return '(empty)';
        const ranges = [];
        for (let i = 0; i < audioSb.buffered.length; i++)
            ranges.push(`${audioSb.buffered.start(i).toFixed(2)}-${audioSb.buffered.end(i).toFixed(2)}`);
        return ranges.join(' ');
    };
    // signal + evictAudio belong to runAudioPipe (a sibling scope), so they must be
    // passed in — referencing them directly threw ReferenceError on the error paths below.
    async function appendAudioChunk(value, chunkIn, elapsed, bufBefore, signal, evictAudio) {
        try {
            audioSb.appendBuffer(value);
            await _waitAudIdle();
            const chunk = chunkIn + 1;
            const bufAfter = _mvaBufStr();
            const grew = bufBefore !== bufAfter;
            window.__adamCaptureChunk?.('mv-audio', chunk, value, bufBefore, bufAfter, grew);
            if (!grew && chunk > 1)
                console.warn(`[INTERCEPT] chunk#${chunk} DID NOT grow buffer! Encrypted fragment rejected by browser MSE.`);
            return { chunk, shouldBreak: false };
        } catch (e) {
            console.error(`[INTERCEPT APPEND-ERR] chunk#${chunkIn+1} threw ${e.name}: ${e.message}`);
            if (e.name === 'InvalidStateError') {
                console.warn(`[Adam MV-A] InvalidStateError chunk#${chunkIn} t=${_mvaTs()} ct=${mkAudio.currentTime.toFixed(3)} — retrying`);
                await _waitAudIdle();
                if (signal.aborted || audioMs.readyState !== 'open') return { chunk: chunkIn, shouldBreak: true };
                audioSb.appendBuffer(value);
                await _waitAudIdle();
                const chunk = chunkIn + 1;
                return { chunk, shouldBreak: false };
            } else if (e.name === 'QuotaExceededError') {
                console.warn(`[Adam MV-A] QuotaExceeded chunk#${chunkIn} t=${_mvaTs()} ct=${mkAudio.currentTime.toFixed(3)} buf=${_mvaBufStr()} — evicting`);
                await evictAudio();
                await _waitAudIdle();
                if (signal.aborted || audioMs.readyState !== 'open') return { chunk: chunkIn, shouldBreak: true };
                try {
                    audioSb.appendBuffer(value);
                    await _waitAudIdle();
                    const chunk = chunkIn + 1;
                    return { chunk, shouldBreak: false };
                } catch (_) { return { chunk: chunkIn, shouldBreak: false }; }
            } else { throw e; }
        }
    }

    // How much of the audio stream to hold while looking for its start time before giving up and appending as is.
    const MV_AUDIO_HOLD_MAX = 4 * 1024 * 1024;
    const concatBytes = (chunks) => {
        if (chunks.length === 1) return chunks[0];
        const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
        let o = 0;
        for (const c of chunks) { out.set(c, o); o += c.length; }
        return out;
    };
    const runAudioPipe = async (signal) => {
        console.log(`[Adam MV-A] fetch start t=${_mvaTs()} ct=${mkAudio.currentTime.toFixed(3)}`);
        const t0 = performance.now();
        const resp = await fetch(audioUrl, { signal });
        if (!resp.ok) throw new Error(`audio ${resp.status}`);
        const reader = resp.body.getReader();
        let chunk = 0;
        const evictAudio = async () => {
            if (audioMs.readyState !== 'open' || audioSb.buffered.length === 0) return;
            const evictTo = Math.max(0, mkAudio.currentTime - 30);
            if (evictTo > audioSb.buffered.start(0) + 1) {
                console.log(`[Adam MV-A] evict 0-${evictTo.toFixed(2)}s t=${_mvaTs()} ct=${mkAudio.currentTime.toFixed(3)} buf=${_mvaBufStr()}`);
                await _waitAudIdle();
                await new Promise((res, rej) => {
                    audioSb.addEventListener('updateend', res, { once: true });
                    audioSb.addEventListener('error', rej, { once: true });
                    audioSb.remove(audioSb.buffered.start(0), evictTo);
                });
            }
        };
        // INTERCEPT: listen for raw SourceBuffer error events (fires before updateend).
        const _sbErrListener = (ev) => {
            console.error(`[INTERCEPT SB-ERR] SourceBuffer error event fired! code=${ev.target?.error?.code} msg=${ev.target?.error?.message} readyState=${audioMs.readyState} buf=${_mvaBufStr()}`);
        };
        audioSb.addEventListener('error', _sbErrListener);

        let held = [], heldBytes = 0, offsetSet = false;
        try {
            while (true) {
                const { done, value } = await reader.read();
                if (done) break;
                if (signal.aborted || audioMs.readyState !== 'open') break;
                const elapsed = ((performance.now() - t0) / 1000).toFixed(2);
                await _waitAudIdle();
                if (signal.aborted || audioMs.readyState !== 'open') break;

                const bufBefore = _mvaBufStr();

                // The engine sends this audio with Apple's native timestamps (about 10 s in) while the vseg video is
                // remuxed by FFmpeg to start at 0, so the SourceBuffer is shifted by the stream's start to line the two
                // up. The shift has to be set before the first append, and the stream arrives in arbitrary network
                // chunks (often the init segment alone), so hold chunks until the first fragment's time is known.
                if (!offsetSet) {
                    held.push(value);
                    heldBytes += value.length;
                    const joined = concatBytes(held);
                    const base = mp4FirstDecodeSeconds(joined);
                    if (base === null && heldBytes < MV_AUDIO_HOLD_MAX) continue;
                    offsetSet = true;
                    held = [];
                    try {
                        if (base !== null && base > 0.5) {
                            audioSb.timestampOffset = -base;
                            console.log(`[Adam MV-A] timestampOffset=${(-base).toFixed(2)}s (HLS base=${base.toFixed(2)}s)`);
                        } else if (base === null) {
                            console.warn(`[Adam MV-A] could not read the stream start in ${heldBytes} bytes; audio may be offset from the video`);
                        }
                        audioSb.appendBuffer(joined);
                        await _waitAudIdle();
                    } catch (e) {
                        console.warn(`[Adam MV-A] first append failed (${e.name}: ${e.message})`);
                        await _waitAudIdle().catch(() => {});
                    }
                    chunk = 1;
                    continue;
                }
                const r = await appendAudioChunk(value, chunk, elapsed, bufBefore, signal, evictAudio);
                if (r.shouldBreak) break;
                chunk = r.chunk;
            }
            if (!offsetSet && held.length && !signal.aborted && audioMs.readyState === 'open') {
                // A stream too short to tell: append what there is, unshifted.
                audioSb.appendBuffer(concatBytes(held));
                await _waitAudIdle();
            }
        } finally {
            audioSb.removeEventListener('error', _sbErrListener);
            reader.cancel().catch(() => {});
        }
        await _waitAudIdle().catch(() => {});
        if (!signal.aborted && audioMs.readyState === 'open') {
            // Restore native audio.load() before endOfStream so MK can advance
            // the queue when mkAudio fires 'ended'. Same fix as AAC pipeToSourceBuffer.
            try { delete mkAudio.load; } catch (_) {}
            try { audioMs.endOfStream(); } catch (_) {}
        }
    };
    runAudioPipe(_audioPipeCtrl.signal)
        .catch(e => { if (!_audioPipeCtrl.signal.aborted) console.error('[Adam MV] audio pipe error:', e); });

    // ── Video MSE ─────────────────────────────────────────────────────────────────
    // ms/msBlobUrl/myVid.src were set at startMVPipeline entry (parallel with container poll).
    // sourceopen may already be resolved; if not, await it now.
    try {
        if (ms.readyState !== 'open') {
            await new Promise((resolve, reject) => {
                const sig = shared._abortCtrl.signal;
                sig.addEventListener('abort', () => reject(new Error('aborted')), { once: true });
                ms.addEventListener('sourceopen', resolve, { once: true });
            });
        }
    } catch (e) {
        console.warn(`[Adam MV-V] video MSE sourceopen failed: ${e.message}`);
        _audioPipeCtrl.abort();
        mkAudio.pause(); mkAudio.src = '';
        if (audioMs.readyState === 'open') { try { audioMs.endOfStream(); } catch (_) {} }
        if (mkAudio.parentNode) mkAudio.parentNode.removeChild(mkAudio);
        _teardownEarly();
        return;
    }
    URL.revokeObjectURL(msBlobUrl);
    // Set MSE duration so myVid.duration is finite — without this the seek bar's
    // _setRangeMax guard (isFinite check) never writes rangeInput.max, leaving it
    // at the default 100 and breaking the total-duration and time-remaining display.
    if (shared._durationSec > 0) { try { ms.duration = shared._durationSec; } catch (_) {} }

    shared._activeMvControls = {
        play:   mvPlay,
        pause:  mvPause,
        seekTo: _mvSeekTo,
        get currentTime() { return myVid.currentTime || 0; },
        get duration()    { return myVid.duration || shared._durationSec || 0; },
        get paused()      { return myVid.paused; },
        get volume()      { return mkAudio.volume; },
        set volume(v)     { mkAudio.volume = v; },
        get muted()       { return mkAudio.muted; },
        set muted(m)      { mkAudio.muted = m; },
    };

    // Segmented CMAF video path (feat/mv-vseg).
    // Engine re-fragments via FFmpeg and serves per-fragment fMP4; this MSE feeder
    // fetches init + seg/0, seg/1, … and feeds a SourceBuffer on myVid.
    // On seek: engine /vseg/seek?t=X blocks until the covering fragment is complete,
    // returns exact {n, t}. Frontend captures the last frame before draining the
    // SourceBuffer (so the user sees a frozen frame + spinner instead of black).
    const _setupVsegVideo = () => {
        const base = `${ENGINE}/api/v1/playback/${shared._sessionId}/vseg`;
        const BUFFER_AHEAD = 12; // seconds to buffer ahead of playhead

        const ms = new MediaSource();
        const vsegBlobUrl = URL.createObjectURL(ms);
        ms.addEventListener('sourceopen', () => URL.revokeObjectURL(vsegBlobUrl), { once: true });
        myVid.src = vsegBlobUrl;

        // Show spinner immediately — hides on canplay.
        _bufSpinner.style.display = 'block';

        let sb = null;
        let _vsegCodecs = '';
        let fetchGeneration = 0;
        let loopAbort = new AbortController();
        // Prevents re-entry from drain-induced seeking events; cleared on 'seeked'.
        let _seekHandlerActive = false;
        // Freeze-frame canvas shown during seeking while SourceBuffer is drained.
        let _seekFreeze = null;

        const stopFetchLoop = () => { fetchGeneration++; loopAbort.abort(); loopAbort = new AbortController(); };

        const waitUpdateEnd = () => new Promise((resolve, reject) => {
            if (!sb.updating) { resolve(); return; }
            const onDone = () => { sb.removeEventListener('updateend', onDone); sb.removeEventListener('error', onFail); resolve(); };
            const onFail = (e) => { sb.removeEventListener('updateend', onDone); sb.removeEventListener('error', onFail); reject(e); };
            sb.addEventListener('updateend', onDone);
            sb.addEventListener('error', onFail);
        });

        const _showSeekFreeze = () => {
            if (myVid.readyState < 2 || myVid.videoWidth === 0) return;
            if (_seekFreeze) { try { _seekFreeze.remove(); } catch (_) {} }
            const c = document.createElement('canvas');
            c.width = myVid.videoWidth; c.height = myVid.videoHeight;
            c.style.cssText = 'position:absolute;top:50%;left:50%;transform:translate(-50%,-50%);width:100%;height:100%;object-fit:contain;z-index:2;pointer-events:none;';
            c.getContext('2d').drawImage(myVid, 0, 0);
            mvContainer.appendChild(c);
            _seekFreeze = c;
        };

        const _clearSeekFreeze = () => {
            if (_seekFreeze) { try { _seekFreeze.remove(); } catch (_) {} _seekFreeze = null; }
        };

        // Fragment-level ("direct") seeks hand the player the engine's decrypted fragments
        // without the FFmpeg remux. A rejected append kills a media element for good, so
        // the first direct seek per codec is validated in a throwaway MediaSource: Chrome
        // must accept the init + first fragment and place it where the engine says.
        // Verdicts live on window so every MV in the page shares them.
        const _directVerdicts = (window.__adamVsegDirect = window.__adamVsegDirect || {});
        const _probeDirect = async (resp, sig) => {
            let url = null, probeVid = null;
            try {
                const [ir, sr] = await Promise.all([
                    fetch(`${base}/init`, { signal: sig }), fetch(`${base}/seg/0`, { signal: sig })]);
                if (!ir.ok || !sr.ok) return false;
                const [initData, segData] = await Promise.all([ir.arrayBuffer(), sr.arrayBuffer()]);
                const pms = new MediaSource();
                probeVid = document.createElement('video');
                probeVid.muted = true;
                url = URL.createObjectURL(pms);
                probeVid.src = url;
                await new Promise((res, rej) => {
                    pms.addEventListener('sourceopen', res, { once: true });
                    setTimeout(() => rej(new Error('sourceopen timeout')), 3000);
                });
                const psb = pms.addSourceBuffer(`video/mp4; codecs="${_vsegCodecs}"`);
                psb.timestampOffset = resp.tsOffset;
                const append = (buf) => new Promise((res, rej) => {
                    psb.addEventListener('error', () => rej(new Error('append error')), { once: true });
                    psb.addEventListener('updateend', res, { once: true });
                    psb.appendBuffer(buf);
                });
                await append(initData);
                await append(segData);
                if (!psb.buffered.length) throw new Error('nothing buffered');
                const start = psb.buffered.start(0);
                if (Math.abs(start - resp.t) > 0.5) throw new Error(`placed at ${start.toFixed(2)}s, engine said ${resp.t.toFixed(2)}s`);
                console.log(`[Adam vseg] direct probe ok: buffered ${start.toFixed(2)}-${psb.buffered.end(0).toFixed(2)}s (tsOffset=${resp.tsOffset})`);
                return true;
            } catch (e) {
                console.warn('[Adam vseg] direct probe failed:', e?.message || e);
                return false;
            } finally {
                try { if (probeVid) { probeVid.removeAttribute('src'); probeVid.load(); } } catch (_) {}
                try { if (url) URL.revokeObjectURL(url); } catch (_) {}
            }
        };

        const runFetchLoop = async (startN) => {
            const gen = fetchGeneration;
            const sig = loopAbort.signal;
            let nextSeg = startN;
            try {
                while (!sig.aborted && gen === fetchGeneration && !shared._abortCtrl?.signal.aborted) {
                    // Throttle: don't buffer too far ahead of playhead.
                    if (sb && sb.buffered.length > 0) {
                        const ahead = sb.buffered.end(sb.buffered.length - 1) - myVid.currentTime;
                        if (ahead > BUFFER_AHEAD) { await new Promise(r => setTimeout(r, 400)); continue; }
                    }
                    const r = await fetch(`${base}/seg/${nextSeg}`, { signal: sig }).catch(() => null);
                    if (!r || sig.aborted || gen !== fetchGeneration) break;
                    if (r.status === 404) { if (ms.readyState === 'open') ms.endOfStream(); break; }
                    if (!r.ok) { console.warn(`[Adam vseg] seg/${nextSeg} HTTP ${r.status}`); break; }
                    const data = await r.arrayBuffer();
                    if (sig.aborted || gen !== fetchGeneration) break;
                    await waitUpdateEnd();
                    if (sig.aborted || gen !== fetchGeneration) break;
                    sb.appendBuffer(data);
                    await waitUpdateEnd();
                    if (sig.aborted || gen !== fetchGeneration) break;
                    if (sb.buffered.length > 0)
                        _vsegBufferedSec = sb.buffered.end(sb.buffered.length - 1);
                    nextSeg++;
                }
            } catch (e) {
                if (e.name !== 'AbortError') console.warn('[Adam vseg] fetch loop error:', e);
            }
        };

        // Once: 'sourceopen' also fires when an ended MediaSource is reopened by a later append or remove (a seek
        // after the last segment), and this setup would then add a second SourceBuffer and restart from segment 0.
        const _onVsegOpen = async () => {
            // Set MediaSource duration so myVid.duration = full track length,
            // not just the currently buffered end. Without this, _mvSeekTo clamps
            // seeks to the buffer edge instead of the actual seek target.
            if (shared._durationSec > 0) { try { ms.duration = shared._durationSec; } catch (_) {} }

            // Fetch manifest for codec string (may need a retry if producer just started).
            let codecs = '';
            for (let i = 0; i < 10 && !codecs; i++) {
                const m = await fetch(`${base}/manifest`).then(r => r.json()).catch(() => null);
                if (m?.codecs) { codecs = m.codecs; break; }
                await new Promise(r => setTimeout(r, 300));
            }
            if (!codecs) { console.error('[Adam vseg] no codec from manifest'); return; }

            _vsegCodecs = codecs;
            sb = ms.addSourceBuffer(`video/mp4; codecs="${codecs}"`);
            _vsegSb = sb;
            sb.addEventListener('error', e => console.error('[Adam vseg] SourceBuffer error', e));

            // Fetch and append init segment (blocks until engine has indexed first moof).
            const initRes = await fetch(`${base}/init`).catch(() => null);
            if (!initRes?.ok) { console.error('[Adam vseg] init fetch failed'); return; }
            const initData = await initRes.arrayBuffer();
            sb.appendBuffer(initData);
            await waitUpdateEnd();

            runFetchLoop(0);
        };
        ms.addEventListener('sourceopen', _onVsegOpen, { once: true });

        myVid.addEventListener('seeking', async () => {
            if (!sb) return;
            // Drain-induced re-fire guard: when we remove() from the SourceBuffer the
            // browser fires 'seeking' again (buffer empty at currentTime). Ignore it.
            if (_seekHandlerActive) return;
            const seekSec = myVid.currentTime;
            // If seekSec is already in the SourceBuffer, the browser resolves the seek
            // natively. No drain, no engine call, no storm.
            for (let i = 0; i < sb.buffered.length; i++) {
                if (sb.buffered.start(i) <= seekSec && seekSec < sb.buffered.end(i)) return;
            }
            _seekHandlerActive = true;
            // Freeze last rendered frame before clearing buffer so user sees freeze+spinner.
            _showSeekFreeze();
            _bufSpinner.style.display = 'block';
            if (!mkAudio.paused) mkAudio.pause();
            mkAudio.currentTime = seekSec;
            _vsegBufferedSec = seekSec;
            stopFetchLoop();
            const sig = loopAbort.signal;
            console.log(`[Adam vseg] seek to ${seekSec.toFixed(2)}s`);
            // Engine cancels the current producer and starts a new one from the
            // nearest HLS segment boundary — returns immediately with {n:0, t:actualStart}.
            const seekUrl = (noDirect) => `${base}/seek?t=${seekSec}${noDirect ? '&direct=0' : ''}`;
            let resp = await fetch(seekUrl(_directVerdicts[_vsegCodecs] === false), { signal: sig }).then(r => r.json()).catch(() => null);
            if (sig.aborted) { _seekHandlerActive = false; return; }
            if (resp?.direct && _directVerdicts[_vsegCodecs] === undefined) {
                const ok = await _probeDirect(resp, sig);
                if (sig.aborted) { _seekHandlerActive = false; return; }
                _directVerdicts[_vsegCodecs] = ok;
                if (!ok) {
                    console.warn('[Adam vseg] direct seek rejected by the probe — using the FFmpeg path from now on');
                    resp = await fetch(seekUrl(true), { signal: sig }).then(r => r.json()).catch(() => null);
                    if (sig.aborted) { _seekHandlerActive = false; return; }
                }
            }
            // n=0: new seek producer — FFmpeg re-encodes from the HLS boundary at t=resp.t,
            //      resetting timestamps to 0. Set timestampOffset so the SourceBuffer places
            //      the content at the correct absolute position (resp.t onward).
            // n>0: instant from base — base timestamps are already absolute (T=0 for frag#0);
            //      no offset needed.
            const startN = resp?.n ?? 0;
            const startT = resp?.t ?? 0;
            await waitUpdateEnd().catch(() => {});
            if (sb.buffered.length > 0) {
                const end = sb.buffered.end(sb.buffered.length - 1);
                if (end > 0) { sb.remove(0, end + 0.001); await waitUpdateEnd().catch(() => {}); }
            }
            // direct: fragments keep the stream's raw timeline, so the engine states the offset
            // (a negative one: raw = playlist + 10s). Otherwise the rules above apply.
            const tsOff = (typeof resp?.tsOffset === 'number') ? resp.tsOffset : ((startN === 0) ? startT : 0);
            try { sb.timestampOffset = tsOff; } catch (_) {}
            // The engine flips between the FFmpeg and the direct init segment; the
            // SourceBuffer must be given the matching one before any fragment.
            if (resp?.reinit) {
                try {
                    const ir = await fetch(`${base}/init`, { signal: sig });
                    if (!ir.ok) throw new Error(`init HTTP ${ir.status}`);
                    const initData = await ir.arrayBuffer();
                    if (sig.aborted) { _seekHandlerActive = false; return; }
                    await waitUpdateEnd().catch(() => {});
                    sb.appendBuffer(initData);
                    await waitUpdateEnd();
                    console.log(`[Adam vseg] re-initialised SourceBuffer (${resp.direct ? 'direct' : 'ffmpeg'} init, ${initData.byteLength}B, tsOffset=${tsOff})`);
                } catch (e) {
                    if (e?.name !== 'AbortError') console.error('[Adam vseg] re-init failed:', e?.message || e);
                    _seekHandlerActive = false;
                    return;
                }
            }
            // _seekHandlerActive stays true until 'seeked' — blocks drain-induced re-fires.
            if (!sig.aborted) runFetchLoop(startN);
        });

        myVid.addEventListener('seeked', () => {
            _seekHandlerActive = false;
            _clearSeekFreeze();
            if (!myVid.paused && mkAudio.paused) {
                // Wait for SEEK_PRE_BUF seconds of buffer lead before resuming audio
                // so playback doesn't immediately stall when the SourceBuffer is thin.
                const tryResume = () => {
                    if (shared._abortCtrl?.signal.aborted) { _bufSpinner.style.display = 'none'; return; }
                    if (myVid.paused) { _bufSpinner.style.display = 'none'; return; } // dynBuf took over
                    if (_getVidLead() >= SEEK_PRE_BUF) {
                        _bufSpinner.style.display = 'none';
                        if (myVid.paused) _iframePlay.call(myVid).catch(() => {});
                        _iframePlay.call(mkAudio).catch(() => {});
                    } else {
                        setTimeout(tryResume, 200);
                    }
                };
                tryResume();
            } else {
                _bufSpinner.style.display = 'none';
            }
        });

        // mkAudio → myVid mirroring: if the user pauses/plays audio directly (e.g. via
        // MK controls or a media key), mirror the state to myVid.
        // myVid → mkAudio is already handled by onVideoPlay / onVideoPause below.
        // Guards:
        //   _seekHandlerActive: seeking handler pauses mkAudio but NOT myVid; skip.
        //   _bufPaused: dynBuf pauses myVid while mkAudio stays playing (muted); skip.
        //   _playMirrorBusy: onVideoPlay is currently playing mkAudio; the resulting
        //     mkAudio 'play' event must not re-trigger _iframePlay(myVid).
        mkAudio.addEventListener('play',  () => {
            if (_seekHandlerActive || _bufPaused || _playMirrorBusy) return;
            if (myVid.paused) _iframePlay.call(myVid).catch(() => {});
        });
        mkAudio.addEventListener('pause', () => {
            if (_seekHandlerActive || _bufPaused) return;
            if (!myVid.paused) myVid.pause();
        });

        // Buffer stall recovery: when myVid fires 'waiting' (SourceBuffer evicted or
        // fetch loop too slow), mute mkAudio so it doesn't play ahead of the video.
        // On 'playing', re-sync mkAudio.currentTime and unmute.
        // Without these handlers a long pause that causes SourceBuffer eviction lets
        // mkAudio run seconds ahead of myVid on resume, causing A/V desync and a
        // "haywire" time display until the two elements drift back together.
        let _vsegStalled = false;
        let _vsegMutedForStall = false;
        myVid.addEventListener('waiting', () => {
            if (!_avStarted || _seekHandlerActive || _vsegStalled) return;
            _vsegStalled = true;
            if (!mkAudio.muted) { mkAudio.muted = true; _vsegMutedForStall = true; }
            _bufSpinner.style.display = 'block';
            console.log(`[Adam vseg] waiting at ct=${myVid.currentTime.toFixed(2)}`);
        });
        myVid.addEventListener('playing', () => {
            _clearSeekFreeze();
            _bufSpinner.style.display = 'none';
            if (_vsegStalled) {
                _vsegStalled = false;
                const drift = mkAudio.currentTime - myVid.currentTime;
                if (Math.abs(drift) > 0.05) {
                    console.log(`[Adam vseg] playing: snap mkAudio ${mkAudio.currentTime.toFixed(2)} → ${myVid.currentTime.toFixed(2)} (drift=${drift.toFixed(2)}s)`);
                    mkAudio.currentTime = myVid.currentTime;
                }
                if (_vsegMutedForStall) { mkAudio.muted = false; _vsegMutedForStall = false; }
            }
        });

        // Continuous A/V drift correction. Audio is the master clock, so the picture is brought to it: a small drift is
        // closed by running the video a few percent slower or faster, and only a large one seeks the audio, rarely.
        // Seeking the audio for every 350 ms of drift fed itself (the seek stalls the audio, the picture moves on, the
        // drift returns) and was heard as crackle; see engine/av-sync.js.
        let _vsegLastNudge = -Infinity;
        let _vsegRateActive = false;
        myVid.addEventListener('timeupdate', () => {
            // Also skip during a stall: mkAudio is muted and the 'playing' handler
            // will snap precisely on recovery; nudging here would fight that snap.
            if (!_avStarted || _seekHandlerActive || _vsegStalled) return;
            const drift = mkAudio.currentTime - myVid.currentTime;
            const now = performance.now();
            const fix = avSyncAction({ driftSec: drift, sinceSnapMs: now - _vsegLastNudge });
            if (fix.action === 'snap') {
                _vsegLastNudge = now;
                console.log(`[Adam vseg] A/V drift ${drift.toFixed(3)}s is too large to correct by rate: snapping the audio`);
                mkAudio.currentTime = myVid.currentTime;
            }
            if (fix.action === 'rate' && !_vsegRateActive) {
                console.log(`[Adam vseg] A/V drift ${drift.toFixed(3)}s: running the video at ${fix.rate.toFixed(2)}x until they match`);
            } else if (fix.action === 'none' && _vsegRateActive) {
                console.log('[Adam vseg] A/V back in sync');
            }
            _vsegRateActive = fix.action === 'rate';
            if (myVid.playbackRate !== fix.rate) myVid.playbackRate = fix.rate;
        });

        myVid.addEventListener('canplay', () => {
            _bufSpinner.style.display = 'none';
            _clearSeekFreeze();
            _videoCanPlay = true;
            tryStart();
            _iframePlay.call(myVid).catch(e => console.warn('[Adam vseg] myVid play rejected:', e.message));
        }, { once: true });

        // Stop the engine producer when this MV session ends (exit-button or track change).
        // Without this the goroutine keeps downloading MV fragments until GC.
        shared._abortCtrl.signal.addEventListener('abort', () => {
            stopFetchLoop();
            fetch(`${base}`, { method: 'DELETE' }).catch(() => {});
            _vsegSb = null;
            // If a stall was in progress when the session ended, restore mute state
            // so the next track doesn't start with silent audio.
            if (_vsegMutedForStall) { mkAudio.muted = false; _vsegMutedForStall = false; }
        }, { once: true });

        console.log('[Adam vseg] setup done, waiting for sourceopen');
    };

    _setupVsegVideo();

    // ── MSE video seek / event handlers ─────────────────────────────────────────
    let _mvVidSeeking = false;
    let _ignoreSeekUntil = 0;
    // Freeze-frame overlay: captures the last video frame before the buffer is
    // cleared on a seek, so the user sees a frozen frame instead of black while
    // FFmpeg remuxes from the new position. Removed on first timeupdate after
    // the new stream delivers frames (readyState >= HAVE_CURRENT_DATA).
    let _seekSnapCanvas = null;
    const _showSeekSnap = () => {
        if (videoEl.readyState < 2 || videoEl.videoWidth === 0) return;
        if (_seekSnapCanvas) { try { _seekSnapCanvas.remove(); } catch (_) {} }
        const c = document.createElement('canvas');
        c.width  = videoEl.videoWidth;
        c.height = videoEl.videoHeight;
        c.getContext('2d').drawImage(videoEl, 0, 0);
        c.style.cssText = 'position:absolute;top:50%;left:50%;transform:translate(-50%,-50%);max-width:100%;max-height:100%;width:auto;height:auto;object-fit:contain;z-index:3;pointer-events:none;';
        mvContainer.appendChild(c);
        _seekSnapCanvas = c;
    };
    const _hideSeekSnap = () => {
        if (!_seekSnapCanvas) return;
        try { _seekSnapCanvas.remove(); } catch (_) {}
        _seekSnapCanvas = null;
    };
    // Set while onVideoPlay is playing mkAudio — suppresses the mkAudio 'play' →
    // _iframePlay(myVid) mirror so it doesn't create a feedback loop when Chrome
    // keeps re-pausing myVid (e.g. after CHUNK_DEMUXER_ERROR_APPEND_FAILED).
    let _playMirrorBusy = false;
    const onVideoPlay  = () => {
        console.log(`[Adam MV-V] videoEl play ct=${videoEl.currentTime.toFixed(2)} mkAudio.paused=${mkAudio.paused} mkAudio.muted=${mkAudio.muted} mkAudio.volume=${mkAudio.volume} mkAudio.readyState=${mkAudio.readyState}`);
        if (Math.abs(mkAudio.currentTime - videoEl.currentTime) > 0.5)
            mkAudio.currentTime = videoEl.currentTime;
        const doPlay = () => {
            _playMirrorBusy = true;
            return _iframePlay.call(mkAudio)
                .then(() => console.log('[Adam MV-A] mkAudio.play() resolved'))
                .catch(e => console.warn('[Adam MV-A] mkAudio.play() rejected:', e.message))
                .finally(() => { _playMirrorBusy = false; });
        };
        if (mkAudio.readyState >= 3) { doPlay(); return; }
        mkAudio.addEventListener('canplay', doPlay, { once: true });
    };
    const onVideoPlaying = () => {
        _hideSeekSnap();       // new frames decoded — remove the freeze-frame overlay
        _ignoreSeekUntil = 0; // re-enable seeks now that the new stream is rendering
        nativeVidEl?.dispatchEvent(new Event('playing', { bubbles: false }));
        getMKAudio()?.dispatchEvent(new Event('playing', { bubbles: false }));
        if (_videoStalled) {
            _videoStalled = false;
            shared._mvGateOpen = _avStarted;
            _bufSpinner.style.display = 'none'; // hide buffering spinner on resume
            const drift = mkAudio.currentTime - videoEl.currentTime;
            if (Math.abs(drift) > 0.05) {
                console.log(`[Adam MV buf:sync] stall recovery drift=${drift.toFixed(2)}s, snapping audio ct=${videoEl.currentTime.toFixed(2)}`);
                mkAudio.currentTime = videoEl.currentTime;
            }
            mkAudio.muted = false;
            console.log(`[Adam MV buf:sync] audio unmuted, video resumed ct=${videoEl.currentTime.toFixed(2)}`);
        }
    };
    const onVideoPause = () => {
        if (_bufPaused) return;
        console.log(`[Adam MV-V] videoEl pause ct=${videoEl.currentTime.toFixed(2)}`);
        mkAudio.pause();
        nativeVidEl?.dispatchEvent(new Event('pause', { bubbles: false }));
        getMKAudio()?.dispatchEvent(new Event('pause', { bubbles: false }));
    };
    const onVideoSeek  = () => {
        if (_mvVidSeeking) return;
        console.log(`[Adam MV-V] videoEl seeked ct=${videoEl.currentTime.toFixed(2)}`);
        if (Math.abs(mkAudio.currentTime - videoEl.currentTime) > 0.5)
            mkAudio.currentTime = videoEl.currentTime;
    };

    const onEnded = (ev) => {
        if (shared._abortCtrl?.signal.aborted) return;
        const src = ev?.target === videoEl ? 'video' : 'audio';
        console.log(`[Adam MV] ${src} ended ct=${(videoEl.currentTime || mkAudio.currentTime)?.toFixed(2)}`);
        try { delete mkAudio.load; } catch (_) {}
        _abortMV('track-ended');
        shared._adamNextRef?.().catch(() => {});
        setTimeout(() => exitBtn?.click(), 200);
    };

    let _decodeRetryCount = 0;
    const onVideoError  = () => {
        const code = videoEl.error?.code;
        const msg  = videoEl.error?.message ?? '';
        console.error(`[Adam MV-V] videoEl error code=${code} msg="${msg}" buffered=${videoEl.buffered?.length ? `${videoEl.buffered.start(0).toFixed(2)}-${videoEl.buffered.end(videoEl.buffered.length-1).toFixed(2)}` : 'empty'} ct=${videoEl.currentTime.toFixed(2)} readyState=${videoEl.readyState}`);
        if (code === 3) {
            if (_decodeRetryCount === 0) { console.warn(`[Adam MV-V] decode error code=3 — deferring to pipe restart`); return; }
            if (_decodeRetryCount < 3) return;
            console.warn(`[Adam MV] decode error code=3 — pipe retries exhausted, advancing track`);
            _abortMV(`video-error-3`); shared._adamNextRef?.().catch(() => {}); setTimeout(() => exitBtn?.click(), 200);
        } else if (code === 4) {
            console.warn(`[Adam MV] src-not-supported (code=4) — not retryable, advancing track`);
            _abortMV(`video-error-${code}`); shared._adamNextRef?.().catch(() => {}); setTimeout(() => exitBtn?.click(), 200);
        }
    };
    const onVideoStall  = () => console.warn(`[Adam MV-V] videoEl stalled ct=${videoEl.currentTime.toFixed(2)} readyState=${videoEl.readyState}`);
    const onVideoWait = () => {
        console.warn(`[Adam MV buf:stall] videoEl waiting ct=${videoEl.currentTime.toFixed(2)} readyState=${videoEl.readyState}`);
        if (_avStarted && !_videoStalled && !_bufPaused) {
            _videoStalled = true;
            shared._mvGateOpen = false;
            mkAudio.muted = true;
            _bufSpinner.style.display = 'block'; // show buffering spinner during stall
            console.warn(`[Adam MV buf:stall] audio muted during video stall ct=${mkAudio.currentTime.toFixed(2)}`);
        }
    };

    videoEl.addEventListener('play',    onVideoPlay);
    videoEl.addEventListener('playing', onVideoPlaying);
    videoEl.addEventListener('pause',   onVideoPause);
    videoEl.addEventListener('seeked',  onVideoSeek);
    videoEl.addEventListener('error',   onVideoError);
    videoEl.addEventListener('stalled', onVideoStall);
    videoEl.addEventListener('waiting', onVideoWait);
    videoEl.addEventListener('ended',   onEnded);
    videoEl.addEventListener('canplay', () => {
        if (shared._abortCtrl?.signal.aborted) return;
        console.log(`[Adam MV] canplay videoWidth=${videoEl.videoWidth} videoHeight=${videoEl.videoHeight} readyState=${videoEl.readyState}`);
        const checkBuf = () => {
            if (shared._abortCtrl?.signal.aborted) return;
            const b = videoEl.buffered;
            const lead = b.length > 0 ? b.end(b.length - 1) : 0;
            if (lead >= MV_START_LEAD) {
                console.log(`[Adam MV buf:gate] video gate satisfied lead=${lead.toFixed(2)}s`);
                _videoCanPlay = true;
                tryStart();
            } else {
                console.log(`[Adam MV buf:gate] video gate waiting lead=${lead.toFixed(2)}s (need ${MV_START_LEAD}s)`);
                videoEl.addEventListener('progress', checkBuf, { once: true });
            }
        };
        checkBuf();
    }, { once: true });

    mkAudio.addEventListener('ended', onEnded);

    const cleanupScrimStyles = () => {
        if (scrimEl)       { ['opacity','visibility','transition','cursor'].forEach(p => scrimEl.style.removeProperty(p)); }
        if (scrimClickable){ ['pointer-events','cursor'].forEach(p => scrimClickable.style.removeProperty(p)); }
        if (scrimFooter)   { ['opacity','visibility','pointer-events'].forEach(p => scrimFooter.style.removeProperty(p)); }
        if (scrimHeader)   { scrimHeader.style.removeProperty('display'); }
        if (scrimInfo)     { ['opacity','visibility'].forEach(p => scrimInfo.style.removeProperty(p)); }
    };

    const cleanupVideoContainerStyles = () => {
        if (avpi) { for (const p of _avpiProps) avpi.style.removeProperty(p); }
        if (avpEl) { avpEl.style.removeProperty('width'); avpEl.style.removeProperty('height'); avpEl.style.removeProperty('background'); }
        if (vcDiv) { vcDiv.style.removeProperty('width'); vcDiv.style.removeProperty('height'); vcDiv.style.removeProperty('background'); }
        if (gradientDiv) { ['display','opacity','visibility','pointer-events','transition'].forEach(p => gradientDiv.style.removeProperty(p)); }
    };

    const cleanup = () => {
        console.log(`[Adam MV-V] cleanup gen=${_mvGen} curGen=${shared._generation} reason=${_abortReason}`);
        _hideSeekSnap(); // remove any lingering freeze-frame overlay
        shared._activeMvControls = null;
        // Always clear the load() shadow so the next handleTrackChange or MK queue
        // advance isn't blocked. Harmless if already deleted; re-set by handleTrackChange.
        try { delete mkAudio.load; } catch (_) {}
        clearInterval(_dynBufTimer); _dynBufTimer = null;
        if (mkAudio.muted) mkAudio.muted = false; // restore mute state on session end
        _audioPipeCtrl.abort();
        mkAudio.pause();
        // For user-initiated exit, explicitly remove the play() proxy so MK's auto-resume
        // mechanism doesn't bypass the pause above and restart audio through our proxy.
        // Also reset play state so subsequent MK state-machine calls see a clean slate.
        if (_abortReason === 'exit-button') {
            try { delete mkAudio.play; } catch (_) {}
            shared._proxyInstalled = false;
            shared._msePaused = false;
            setPlayState(PLAY_STATE.IDLE, 'mv:exit');
        }
        // Signal MK's state machine: session ended
        nativeVidEl?.dispatchEvent(new Event('pause', { bubbles: false }));
        if (myVid.parentNode) myVid.parentNode.removeChild(myVid);
        mvContainer.removeEventListener('mousemove', _showControls);
        document.removeEventListener('keydown', onKeyDown);
        document.removeEventListener('fullscreenchange', onFullscreenChange);
        if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
        scrimClickable?.removeEventListener('click', onScrimClick, true);
        scrimFooter?.removeEventListener('click', onFooterClick, true);
        // Restore container forced styles.
        for (const p of _containerProps) mvContainer.style.removeProperty(p);
        mvContainer.style.removeProperty('cursor');
        mvContainer.style.removeProperty('pointer-events');
        // Restore scrim forced styles.
        _scrimObs?.disconnect();
        _scrimResizeObs?.disconnect();
        myVid.removeEventListener('loadedmetadata', _resizeScrim);
        myVid.removeEventListener('resize', _resizeScrim);
        cleanupScrimStyles();
        if (exitBtn)  { exitBtn.removeEventListener('click', onExitClick); exitBtn.style.opacity = ''; exitBtn.style.transition = ''; ['cursor','z-index','pointer-events'].forEach(p => exitBtn.style.removeProperty(p)); }
        if (_qualityBtn.parentNode) _qualityBtn.parentNode.removeChild(_qualityBtn);
        if (_qualityMenu.parentNode) _qualityMenu.parentNode.removeChild(_qualityMenu);
        if (vcDiv) vcDiv.classList.remove('hide-cursor');
        clearTimeout(_hideTimer);
        clearInterval(_seekSyncInterval);
        _thumbResizeObs?.disconnect();
        // Only clear the shared ref if it still points at THIS pipeline — a newer
        // pipeline may already have installed its own during a fast quality change.
        if (shared._mvResetScrubberRef === _resetScrubberToLoading) shared._mvResetScrubberRef = null;
        shared._nativeSeekRef = null; // drop native-dl seek handler for this session
        // Restore avpi / avpEl / vcDiv expansions.
        cleanupVideoContainerStyles();
        mvContainer.style.removeProperty('cursor');
        if (nativeVidInVc) nativeVidInVc.style.removeProperty('display');
        if (nativeVidEl) {
            nativeVidEl.style.opacity = '';
            ['waiting', 'stalled', 'suspend'].forEach(evt =>
                nativeVidEl.removeEventListener(evt, _nativeVidStopEvt, true)
            );
        }
        Element.prototype.requestFullscreen = _origReqFS;
        _mvPlayBtn.remove();
        _playStateEl.removeEventListener('play',    _syncPlayIcon);
        _playStateEl.removeEventListener('pause',   _syncPlayIcon);
        _playStateEl.removeEventListener('playing', _syncPlayIcon);
        mkAudio.removeEventListener('volumechange', _syncVolSlider);
        Function.prototype.call  = _origFnCall;
        Function.prototype.apply = _origFnApply;
        shared._mvGateOpen = true; // restore for next session
        _bufSpinner.style.display = 'none';
        if (_bufSpinner.parentNode) _bufSpinner.parentNode.removeChild(_bufSpinner);
        // Subtitle cleanup
        if (_subDiv.parentNode) _subDiv.parentNode.removeChild(_subDiv);
        for (let i = 0; i < myVid.textTracks.length; i++)
            myVid.textTracks[i].removeEventListener('cuechange', _renderSubs);
    };
    shared._abortCtrl.signal.addEventListener('abort', cleanup, { once: true });
    console.log(`[Adam MV] pipeline started session=${shared._sessionId}`);
}
