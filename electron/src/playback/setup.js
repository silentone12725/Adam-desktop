// Page setup: listeners, queue advancement, MPRIS commands and the click interceptor.
import { extractItemId as _extractItemId } from '../engine/catalog.js';
import { resolveAlbumQueue } from '../engine/album-queue.js';
import { SKIP_SELECTOR as _SKIP_SELECTOR, skipDirection as _skipDirection } from '../engine/transport-skip.js';
import { accountSignedIn } from '../engine/auth.js';
import { installTransportControls } from '../engine/transport-controls.js';
import { leaveLossless } from '../engine/handoff.js';
import { PLAY_STATE } from '../engine/playstate.js';
import { getMKAudio } from '../engine/mk-dom.js';
import { t as _t } from '../engine/i18n.js';
import { _authStateSetup } from '../engine/auth-wiring.js';
import { registerEqEvents } from '../engine/eq-settings.js';
import { syncToEngine as syncDirectOutput } from '../engine/direct-output.js';
import { _accountSheet } from './account.js';
import { ENGINE, _ADAM_DEBUG } from './boot.js';
import { T } from './power.js';
import { _itemTypes, _recordItemTypes, _isVideoId } from './session-queue.js';
import { _requestVLCTransport } from './vlc-transport.js';
import { _atmosRefresh, _syncQualityFlags } from './prewarm-state.js';
import { blockAppleCDN, installMKSeekInterceptor } from './cdn-block.js';
import { _mprisPosMs, waitForMusicKit, unbridgeDuration, _playState } from './mk-session.js';
import { showQualityBadge, deleteSession } from './quality-badge.js';
import { stopVLCPoll } from './mv-player.js';
import { _LONG_PAUSE_MS, _sessionLost, _touchSession, _reopenCurrentTrack, startVLCPoll } from './vlc-poll.js';
import { _installHoverPrewarm } from './prewarm.js';
import { _closeCDNGate, _triggerDirectPlay, _htcDiscardStalePrewarms, handleTrackChange } from './core-playback.js';
import { _resumeMark, _resumeSetup } from './resume.js';
import { _deepLinkSetup, _discordSetup, _scrobbleSetup } from './integrations.js';
import { _eqSync, _scSetup } from './sound-check.js';
import { _xfSetup } from './crossfade.js';
import { _adamToast, _lovedState, _toggleLove, _hotkeysSetup, setupQueueHistory } from './hotkeys.js';
import { shared } from './shared.js';

// ── Setup ─────────────────────────────────────────────────────────────────────

async function setup() {
    if (window.__adamEngineMounted) return;
    window.__adamEngineMounted = true;

    blockAppleCDN();

    // Suppress Apple Music's spurious error dialog triggered by PlayActivity.stop()
    // throwing "A method was called without a previous descriptor" during setQueue.
    // Two issues to handle:
    //   1. Apple Music opens the dialog with showModal(), not setAttribute('open'),
    //      so a setAttribute intercept alone is insufficient.
    //   2. React defers rendering, so the dialog can open AFTER _adamTransitioning is
    //      already cleared by NPIDF — use a 1s timestamp window instead.
    // _adamLastGotoMs is declared at module scope (see its definition) so handleTrackChange can
    // stamp it too, not just this function.
    // Suppress errors while: (a) within 1s of a goto call, (b) while a session is opening, OR (c) in the first seconds
    // of streaming — VLC can take 2-5s to start, well past the 1s window. Later errors are real ones and are shown.
    const _inGotoWindow = () =>
        performance.now() - shared._adamLastGotoMs < 1000 ||
        _playState === PLAY_STATE.OPENING ||
        (_playState === PLAY_STATE.STREAMING && performance.now() - shared._adamLastGotoMs < 8000);
    const _isSpuriousDialog = (el) =>
        el?.tagName === 'DIALOG' &&
        el?.dataset?.testid === 'dialog' &&
        el?.classList?.contains('error');

    const _origShowModal = HTMLDialogElement.prototype.showModal;
    HTMLDialogElement.prototype.showModal = function() {
        if (_isSpuriousDialog(this)) {
            const mkAudio = getMKAudio();
            const mk2 = window.MusicKit?.getInstance?.();
            console.error('[Adam] Error dialog showModal triggered — dumping state:',
                '\n  playState   =', _playState,
                '\n  generation  =', shared._generation,
                '\n  sessionId   =', shared._sessionId,
                '\n  adamId      =', shared._currentAssetId,
                '\n  allowCDN    =', shared._allowCDNTransition,
                '\n  mk.state    =', mk2?.playbackState,
                '\n  mk.item     =', mk2?.nowPlayingItem?.id ?? 'null',
                '\n  mk.queuePos =', mk2?.queue?.position,
                '\n  audio.src   =', mkAudio?.src?.slice(0,80) ?? 'null',
                '\n  audio.loadShadowed =', mkAudio?.load?.toString?.()?.includes('{}') ?? 'no',
                '\n  dialogText  =', this.innerText?.slice(0, 200)
            );
            if (_inGotoWindow()) {
                console.log('[Adam] Suppressed error dialog showModal (goto window)');
                return;
            }
        }
        return _origShowModal.call(this);
    };

    // Fallback: MutationObserver catches dialogs that slip through (e.g. show() path).
    new MutationObserver(() => {
        if (!_inGotoWindow()) return;
        const dlg = document.querySelector('dialog[data-testid="dialog"].error[open]');
        if (dlg) { dlg.close(); console.log('[Adam] Closed spurious error dialog (goto window)'); }
    }).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['open'] });

    // Feature-detect native ALAC MSE support (Chromium 116+ / Electron 38+).
    // Wait for the engine's SSE snapshot instead of polling GET /api/v1/status.
    // _adamEngine is injected by engine-sse-bundle.js which loads before us.
    try {
        const msg = await window._adamEngine?.waitFor('engine.snapshot', T().sseWait);
        const snap = msg?.payload?.snapshot;
        const gen  = msg?.meta?.generation ?? '?';
        const why  = msg?.meta?.reason     ?? '?';
        shared._snapshotEventId = msg?.meta?.id ?? -1;  // used to filter stale replayed drm events
        if (snap?.capabilities) {
            shared._engineCaps = { lossless: !!(snap.capabilities.cbcs ?? snap.capabilities.alac ?? snap.capabilities.lossless), atmos: !!snap.capabilities.atmos };
            _syncQualityFlags();
        }
        console.log(`[Adam Engine] Engine ready — drm.session=${snap?.drm?.session ?? 'unknown'} lossless=${shared._engineCaps.lossless} gen=${gen} reason=${why} snapshotId=${shared._snapshotEventId}`);
    } catch (e) {
        console.warn('[Adam Engine] Engine snapshot timeout:', e.message, '— continuing');
    }

    _atmosRefresh();
    _eqSync();
    window._adamEqQuick?.refresh();
    // Push saved cache config to engine now that it's up; also load quality pref.
    window.adamBridge?.getPrefs().then(p => {
        if (p['streaming-quality']) shared._streamingQuality = p['streaming-quality'];
        // lossless-enabled=false overrides streaming-quality → force AAC regardless.
        if (p['lossless-enabled'] === false) shared._streamingQuality = 'high-quality';
        // The Downloads dropdown saves 'dl-quality'; 'downloads-quality' is what older builds read.
        if (p['dl-quality'] || p['downloads-quality']) shared._downloadsQuality = p['dl-quality'] || p['downloads-quality'];
        _syncQualityFlags();
        // The engine forgets the direct-output switch on every start: a saved "on" is sent again.
        syncDirectOutput(ENGINE, p).catch(() => {});

        const body = {};
        if (p.prewarmLimitMB  != null) body.prewarmLimitMB  = p.prewarmLimitMB;
        if (p.persistLimitMB  != null) body.persistLimitMB  = p.persistLimitMB;
        if (p.persistTTLDays  != null) body.persistTTLDays  = p.persistTTLDays;
        if (Object.keys(body).length)
            fetch(`${ENGINE}/api/v1/cache/config`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).catch(() => {});
    }).catch(() => {});

    // React to DRM state changes pushed over SSE (session lost, re-auth, lossless ready).
    // SSE events arrive as {meta:{id,generation,...}, payload:<DRMSnapshot>} — unwrap payload.
    registerEqEvents(); // the engine's "eq" events (output change, preset edits) re-sync the EQ chain and the open section
    window._adamEngine?.on('drm', (msg) => {
        // Skip events that predate our last engine.snapshot — they are stale ring-buffer
        // replays whose state is already captured in the snapshot. Applying them would
        // overwrite newer snapshot data (e.g. lossless=true → false).
        const eventId = msg?.meta?.id ?? Infinity;
        if (eventId <= shared._snapshotEventId) {
            console.log(`[Adam Engine] DRM event ${eventId} skipped (predates snapshot ${shared._snapshotEventId})`);
            return;
        }

        const snap = msg?.payload;  // DRMSnapshot: {state:{session,...}, capabilities:{alac,...}}
        const wasLossless = shared._engineCaps.lossless;
        const sess = snap?.state?.session ?? 'unknown';
        if (snap?.capabilities) {
            shared._engineCaps = { lossless: !!(snap.capabilities.cbcs ?? snap.capabilities.alac ?? snap.capabilities.lossless), atmos: !!snap.capabilities.atmos };
            _syncQualityFlags();
        }
        console.log(`[Adam Engine] DRM state → session=${sess} lossless=${shared._engineCaps.lossless}`);

        // DRM just became lossless-capable — reset so the next track gets a wait window.
        if (!wasLossless && shared._engineCaps.lossless) shared._losslessWaitDone = false;

        // Sign-in progress: Apple asking for the verification code, success, failure.
        _accountSheet().onSnapshot(snap);

        // Binary needs credentials but none are stored — open the sign-in form
        // automatically so the user doesn't have to navigate to Settings.
        // Once per challenge: every later snapshot repeats it, and reopening Settings each time would
        // bring the dialog back after the user closed it.
        const wantsCredentials = snap?.challenge?.type === 'credentials';
        if (wantsCredentials && !shared._credentialChallengeShown) {
            console.log('[Adam Engine] DRM credential challenge — opening sign-in form');
            window.__adamOpenEngineSettings?.();
        }
        shared._credentialChallengeShown = wantsCredentials;

        // Note: mid-track seamless lossless upgrade is intentionally not attempted here.
        // FLAC transcode streams start at position 0 with no seek support, making a
        // buffer-safe splice impossible. The next track will start in FLAC via
        // waitForLossless() at the top of handleTrackChange.
    });

    const mk = await waitForMusicKit();
    console.log('[Adam Engine] MusicKit ready');

    // Push MusicKit JS credentials to the engine so the library API can use
    // the web-auth token pair instead of the Android DRM session token.
    // Pushed at startup, whenever the SSE stream (re)connects (the engine forgets
    // the tokens when it restarts) and when the web authorisation changes. No timer.
    const _pushLibraryTokens = () => {
        try {
            const mkut = mk.musicUserToken;
            const devToken = mk.developerToken || '';
            if (mkut) {
                fetch(ENGINE + '/api/v1/library/token', {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ musicUserToken: mkut, developerToken: devToken })
                }).catch(() => {});
            }
        } catch (_) {}
    };
    _pushLibraryTokens();
    window._adamEngine?.on('sse.open', _pushLibraryTokens);
    mk.addEventListener('authorizationStatusDidChange', _pushLibraryTokens);

    // Web sign-in may offer lossless setup, but the separate form owns all credentials.
    let webSignedIn = mk.authorizationStatus === 3;
    let webAuthRevision = 0;
    mk.addEventListener('authorizationStatusDidChange', async () => {
        const authorized = mk.authorizationStatus === 3;
        if (webSignedIn === authorized) return;
        webSignedIn = authorized;
        const revision = ++webAuthRevision;
        if (!authorized || _accountSheet().isOpen()) return;
        try {
            const r = await fetch(`${ENGINE}/api/v1/drm/status`, { signal: AbortSignal.timeout(4000) });
            if (!r.ok) return;
            const status = await r.json();
            if (revision !== webAuthRevision || !webSignedIn || _accountSheet().isOpen()) return;
            const auth = status?.state?.authentication;
            if (!status?.state || accountSignedIn(status) || status.challenge && status.challenge.type !== 'credentials' ||
                ['signing_in', 'challenging'].includes(auth)) return;
            await _accountSheet().openSignIn({ optionalLossless: true,
                shouldOpen: () => revision === webAuthRevision && webSignedIn });
        } catch (_) { /* Account settings remain available when the engine is offline. */ }
    });

    // _mkFetchAll paginates a MusicKit library endpoint until exhausted.
    // Extracted from _syncLibraryViaJS so its CC stays independent.
    async function _mkFetchAll(mkInst, basePath, extraParams, onProgress, strict = false) {
        const items = [];
        const [pathOnly, qs] = basePath.split('?');
        const baseParams = Object.assign({ limit: 100 }, extraParams);
        if (qs) qs.split('&').forEach(kv => { const [k,v] = kv.split('='); if (k && !(k in baseParams)) baseParams[k] = v; });
        let nextOffset = null;
        const offsets = new Set();
        while (true) {
            if (items.length > 50_000) {
                if (strict) throw new Error('Album pagination exceeded track limit');
                break;
            }
            const params = Object.assign({}, baseParams);
            if (nextOffset !== null) params.offset = nextOffset;
            const res = await mkInst.api.music(pathOnly, params);
            const body = res?.data;
            if (body?.errors?.length) throw new Error(body.errors[0]?.detail || body.errors[0]?.title || 'API error');
            if (strict && !Array.isArray(body?.data)) throw new Error('Album page has no track list');
            const page = body?.data || [];
            items.push(...page);
            onProgress(items.length, pathOnly);
            const nextUrl = body?.next || null;
            if (!nextUrl) break;
            const m = nextUrl.match(/[?&]offset=(\d+)/);
            nextOffset = m ? parseInt(m[1], 10) : null;
            if (nextOffset === null || offsets.has(nextOffset)) {
                if (strict) throw new Error('Invalid album pagination cursor');
                break;
            }
            offsets.add(nextOffset);
        }
        return items;
    }

    // ── Library sync via MusicKit JS ────────────────────────────────────────
    // Uses mk.api.music() which handles auth internally — no token management.
    // Mirrors Windows' AMPLibraryAgent pattern: native app fetches, stores locally.
    async function _syncLibraryViaJS(onProgress) {
        if (!onProgress) onProgress = () => {};
        const mkInst = window.MusicKit?.getInstance?.();
        if (!mkInst) throw new Error('MusicKit not ready');

        // Songs: include catalog (for cid) + albums (for library album_id → track ordering).
        // trackNumber + discNumber from attributes give correct album track ordering.
        const songs = await _mkFetchAll(mkInst, '/v1/me/library/songs', { include: 'catalog,albums' }, onProgress);
        onProgress(songs.length, 'albums');

        // Albums: fetch all library albums so album → track lookup is instant.
        const albums = await _mkFetchAll(mkInst, '/v1/me/library/albums', { include: 'catalog' }, onProgress);
        onProgress(albums.length, 'playlists');
        const playlists = await _mkFetchAll(mkInst, '/v1/me/library/playlists', {}, onProgress);

        const playlistTracks = {};
        for (let i = 0; i < playlists.length; i++) {
            onProgress(i, 'tracks:' + (playlists[i].attributes?.name || playlists[i].id));
            const tracks = await _mkFetchAll(mkInst, `/v1/me/library/playlists/${playlists[i].id}/tracks`, {}, onProgress);
            playlistTracks[playlists[i].id] = tracks;
        }

        // Fetch current library revision for delta-sync on next launch.
        let revision = '';
        try {
            const libRes = await mkInst.api.music('/v1/me/library');
            revision = libRes?.data?.data?.[0]?.attributes?.revision
                    || libRes?.data?.revision
                    || libRes?.data?.data?.[0]?.id
                    || '';
        } catch (_) {}

        const resp = await fetch(ENGINE + '/api/v1/library/ingest', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ songs, albums, playlists, playlistTracks, revision }),
        });
        if (!resp.ok) throw new Error(await resp.text());
        return await resp.json();
    }
    window._syncLibraryViaJS = _syncLibraryViaJS;

    // ── Auto-sync on startup if cache is empty or stale ──────────────────────
    // Uses MusicKit JS web auth only — DRM session not required.
    // The engine's NeedsSync() is time-gated: if the last sync was within 24h
    // (even if it returned 0 songs), this does nothing — prevents loops on
    // genuinely empty libraries.
    const _maybeAutoSync = async () => {
        try {
            const mkForAuth = window.MusicKit?.getInstance?.();
            if (!mkForAuth) return;
            if (mkForAuth.authorizationStatus !== 3) {
                // Not yet authorized — arm a one-shot listener for when the user
                // logs into the web UI. Runs without waiting for DRM login.
                console.log('[Adam Library] auto-sync: waiting for web UI login (MK status=' + mkForAuth.authorizationStatus + ')');
                const _onAuth = async () => {
                    mk.removeEventListener('authorizationStatusDidChange', _onAuth);
                    await _maybeAutoSync();
                };
                mk.addEventListener('authorizationStatusDidChange', _onAuth);
                return;
            }
            const status = await fetch(ENGINE + '/api/v1/library/status').then(r => r.json()).catch(() => null);
            if (!status?.needsSync) return;
            console.log('[Adam Library] auto-sync: cache needs refresh (web auth)');
            const result = await _syncLibraryViaJS();
            if (result.songs === 0) {
                console.log('[Adam Library] auto-sync: library is empty — will not retry for 24h');
            } else {
                console.log(`[Adam Library] auto-sync done: ${result.songs} songs, ${result.playlists} playlists`);
            }
        } catch (e) {
            console.log('[Adam Library] auto-sync failed:', e.message || e);
        }
    };
    // 2s delay: auth usually settles quickly; the authorizationStatusDidChange
    // listener catches the case where the user logs in after the initial check.
    setTimeout(_maybeAutoSync, 2000);

    // Override mk.play() and mk.pause() so VLC handles audio while MK's own
    // state machine and UI stay in sync.  This is the most reliable interception
    // point: the play button always goes through mk.play()/mk.pause() before
    // reaching the audio element, so we never miss a user-initiated play/pause.
    const _origMKPlay  = mk.play.bind(mk);
    const _origMKPause = mk.pause.bind(mk);
    mk.play = async function() {
        if (shared._vlcMode) {
            if (shared._vlcPaused) {
                console.log('[Adam VLC] mk.play() → resume');
                _requestVLCTransport(false);
            }
        } else if (shared._activeMvControls) {
            // MV: route through mode-aware mvPlay (myVid in MSE, mkAudio in WC).
            shared._msePaused = false;
            shared._activeMvControls.play();
        } else {
            // Clear the manual-pause guard so the next audio.play() proxy call
            // is allowed through.
            shared._msePaused = false;
        }
        // Always call original: its internal audio.play() call hits our proxy
        // (which now resolves immediately) so MK's AudioPlayer finishes its
        // state transition and the UI shows the pause button.
        return _origMKPlay().catch(() => {});
    };
    mk.pause = function() {
        if (shared._vlcMode) {
            console.log('[Adam VLC] mk.pause() → pause');
            _requestVLCTransport(true);
            getMKAudio()?.dispatchEvent(new Event('pause'));
        } else if (shared._activeMvControls) {
            // MV: route through mode-aware mvPause.
            shared._msePaused = true;
            shared._activeMvControls.pause();
        } else {
            // MSE: _origMKPause() updates MK's internal state but may not call
            // audio.pause() directly. Call it explicitly so the native element
            // actually stops, then set the guard so proxy-triggered play() calls
            // (MK internal retries) don't resume it.
            shared._msePaused = true;
            getMKAudio()?.pause();
        }
        return _origMKPause();
    };

    installMKSeekInterceptor(mk);

    const transportControls = installTransportControls({
        state: () => {
            const ci = shared._sessionContainerIdx;
            const ii = shared._sessionItemIdx;
            const cur = shared._sessionContainers[ci];
            return {active: shared._vlcLive, paused: shared._pendingVLCIntent ?? shared._vlcPaused,
                canPrevious: !!cur,
                canNext: !!cur && ((mk.repeatMode ?? 0) !== 0 || ii + 1 < cur.items.length || (!cur.playlistId && ci + 1 < shared._sessionContainers.length) || mk.queue?.playbackMode === 1)};
        },
        command: action => {
            if (!shared._vlcMode && (action === 'play' || action === 'pause')) {
                shared._pendingVLCIntent = action === 'pause';
                shared._syncVLCControls();
                return;
            }
            const result = action === 'play' ? mk.play() : action === 'pause' ? mk.pause()
                : action === 'next' ? shared._adamNextRef?.(true) : shared._adamPrevRef?.();
            Promise.resolve(result).catch(error => console.warn('[Adam] transport control:', error.message));
        },
    });
    shared._syncVLCControls = transportControls.sync;

    // ── Owned queue advancement ────────────────────────────────────────────────
    // MK's skipToNextItem/skipToPreviousItem are unreliable wrappers — they can
    // stall, reject, or double-fire. We block them entirely and own the logic:
    // compute the target index ourselves, call changeToMediaAtIndex directly.
    // changeToMediaAtIndex always fires nowPlayingItemDidChange with a settled item.
    //
    // _adamAdvancing prevents concurrent invocations from double-advancing.
    // The nowPlayingItemDidChange listener resets it once a change is confirmed.

    let _adamAdvancing = false;
    let _adamQueuedGoto = null;
    let _adamNavRevision = 0;
    let _adamCommandRevision = 0;
    let _adamReadyRevision = 0;
    let _adamAdvancingTimer = null;
    let _adamGotoTarget = null;   // queue index we're transitioning TO (set by _adamGoto)
    let _adamGotoTargetId = null; // catalog ID of the target track — fallback for stale queue.items

    function _clearAdvancing() {
        _adamAdvancing = false;
        // NOTE: do NOT clear _adamGotoTarget here. It stays set until the target
        // track's NPIDF fires (or the 6s timeout), so the NPIDF filter can still
        // block spurious events for the old track after the null NPIDF clears _adamAdvancing.
        clearTimeout(_adamAdvancingTimer);
        _adamAdvancingTimer = null;
        queueMicrotask(() => {
            if (_adamAdvancing || !_adamQueuedGoto) return;
            const [ci, ii] = _adamQueuedGoto;
            _adamQueuedGoto = null;
            _adamGoto(ci, ii).catch(err => console.warn('[Adam] queued navigation:', err.message));
        });
    }

    let _libraryPlaylistRequest = 0;
    function _cancelNavigation() {
        ++_libraryPlaylistRequest;
        // An external Play replaces the queue, so the old target must no longer filter its events.
        ++_adamNavRevision;
        ++trackEventRevision;
        _adamQueuedGoto = null;
        _adamGotoTarget = null;
        _adamGotoTargetId = null;
        shared._adamInGotoTransition = false;
        shared._adamTransitioning = false;
        shared._adamNavInternal = false;
        shared._adamPendingCI = -1;
        shared._adamPendingII = -1;
        _clearAdvancing();
    }

    // MusicKit's visible queue owns insertion, removal, reordering and shuffle order.
    // Ignore replacement events until controlled navigation has settled on its item.
    function _syncOwnedQueue(reason) {
        const container = shared._sessionContainers[shared._sessionContainerIdx];
        if (!container || container.queueNeedsReset || shared._adamNavInternal || _adamAdvancing || _adamGotoTarget !== null) return false;
        const nativeItems = mk.queue?.items ?? [];
        const position = mk.queue?.position ?? -1;
        const currentId = _extractItemId(mk.nowPlayingItem);
        if (!currentId || currentId !== container.items[shared._sessionItemIdx]) return false;
        const ids = nativeItems.map(_extractItemId);
        if (!ids.length || ids.some(id => !id) || ids[position] !== currentId) return false;
        const changed = position !== shared._sessionItemIdx || ids.length !== container.items.length
            || ids.some((id, index) => id !== container.items[index]);
        container.queueMirrored = true;
        container.isShuffled = mk.shuffleMode === 1;
        if (!changed) return false;
        container.items = ids;
        shared._sessionItemIdx = position;
        _recordItemTypes(nativeItems);
        _htcDiscardStalePrewarms(ids[position + 1] ?? null);
        shared._nextAlacTried = false;
        shared._nextAacTried = false;
        shared._nextMvTried = false;
        shared._nextAlacRetries = 0;
        _updateTransportButtons();
        _resumeMark();
        console.log('[Adam Queue] synced reason=' + reason + ' count=' + ids.length + ' position=' + position);
        return true;
    }

    let _queueSyncPending = false;
    function _scheduleOwnedQueueSync() {
        if (_queueSyncPending) return;
        _queueSyncPending = true;
        queueMicrotask(() => {
            _queueSyncPending = false;
            _syncOwnedQueue('edit');
        });
    }

    // Navigate to container ci, item ii within that container.
    async function _adamGoto(ci, ii) {
        if (_adamAdvancing) { _adamQueuedGoto = [ci, ii]; return; }
        const navigationRevision = ++_adamNavRevision;
        const targetContainer = shared._sessionContainers[ci];
        _adamAdvancing = true;
        shared._adamTransitioning = true;
        shared._adamLastGotoMs = performance.now(); // open 1s suppression window for error dialog (handleTrackChange also stamps this)
        shared._adamNavInternal = true;
        shared._adamPendingCI = ci;
        shared._adamPendingII = ii;
        _adamGotoTarget = ii;
        shared._adamInGotoTransition = true;
        console.log('[Adam] _adamGoto ci=', ci, 'ii=', ii);

        // Stop the VLC poll first — it dispatches timeupdate events that cause MK's
        // AudioPlayer to access its detached SourceBuffer (InvalidStateError) on
        // every tick. Must stop before changeToMediaAtIndex so MK gets a clean run.
        stopVLCPoll();

        // Reset the audio element src to empty using the native setter so MK gets
        // a clean HAVE_NOTHING state before changeToMediaAtIndex. The silent MediaSource
        // URL (from VLC mode) has no data, so MK's internal state machine would wait
        // forever for audio to be playable. Setting src='' fires 'emptied' cleanly
        // (no 'error' event) so MK resets state without losing the queue context.
        // We do NOT revoke _silentUrl here — the abort will happen in handleTrackChange.
        const _gotoAudio = getMKAudio();
        if (_gotoAudio && shared._nativeSrcSet) {
            shared._nativeSrcSet.call(_gotoAudio, '');
            HTMLMediaElement.prototype.load.call(_gotoAudio);
        }
        if (_gotoAudio) {
            try { delete _gotoAudio.load;        } catch (_) {}
            try { delete _gotoAudio.paused;      } catch (_) {}
            try { delete _gotoAudio.currentTime; } catch (_) {}
            try { delete _gotoAudio.volume;      } catch (_) {}
            try { delete _gotoAudio.muted;       } catch (_) {}
            try { delete _gotoAudio.pause;       } catch (_) {}
            // Delete the play proxy so MK's internal audio.play() call during
            // changeToMediaAtIndex uses native play. The VLC-mode proxy would
            // dispatch 'playing' for the OLD track and call vlc/resume, causing
            // MK's AudioPlayer to crash before nowPlayingItemDidChange fires.
            try { delete _gotoAudio.play;        } catch (_) {}
        }
        // Allow handleTrackChange to reinstall the proxy for the next track.
        shared._proxyInstalled = false;
        // Clear VLC mode so the mk.play()/mk.pause() overrides use MSE paths during
        // the transition. While in VLC mode, mk.play() calls vlc/resume for the OLD
        // track, which prevents MK's changeToMediaAtIndex from advancing the queue.
        shared._vlcMode = false;

        // Publish metadata only after the target pipeline is ready in the item-change handler.
        const targetSongId = shared._sessionContainers[ci]?.items[ii];

        // Safety valve: this timeout only covers a missing MusicKit track event (ctmi failed silently). Once the event
        // arrives, the pipeline's own readiness check owns the barrier. A valve left by an earlier goto cannot fire in
        // the middle of this one: its callback compares its navigation revision with the current one and returns.
        _adamAdvancingTimer = setTimeout(() => {
            if (navigationRevision !== _adamNavRevision || _adamGotoTarget === null) return;
            ++_adamNavRevision;
            _adamGotoTarget = null;
            _adamGotoTargetId = null;
            shared._adamInGotoTransition = false;
            shared._allowCDNTransition = false;
            shared._adamTransitioning = false;
            shared._adamNavInternal = false;
            shared._adamPendingCI = -1;
            shared._adamPendingII = -1;
            // Belt-and-suspenders: also clear advancing in case ctmi truly never fired.
            _clearAdvancing();
        }, 6000);

        // Navigate to the target track. Prefer changeToMediaAtIndex alone when the target
        // is already in MK's current queue — calling setQueue({songs:[...]}) first destroys
        // the existing playlist context and triggers MK's "linear and non-linear traversal
        // in same playlist" error on subsequent skips. Only rebuild with setQueue when the
        // target track is not yet in MK's queue (cross-container/cross-playlist jump).
        const mkCurrentItems = mk.queue?.items ?? [];
        const mkDirectIdx = targetContainer?.queueMirrored && _extractItemId(mkCurrentItems[ii]) === targetSongId
            ? ii
            : targetSongId ? mkCurrentItems.findIndex(it => _extractItemId(it) === targetSongId) : -1;

        // Music videos must always go through setQueue({musicVideo}) + ctmi(0) even when
        // the item is already in MK's queue. If MK is already at that position, ctmi alone
        // is a no-op and nowPlayingItemDidChange never fires, leaving the player stuck.
        const targetIsVideo = _isVideoId(targetSongId);
        // A shared track in another album or playlist does not make its queue the target container.
        const withinContainer = shared._sessionContainers.length === 1 || ci === shared._sessionContainerIdx;
        if (withinContainer && mkDirectIdx >= 0 && !targetIsVideo && !targetContainer?.queueNeedsReset) {
            _adamGotoTarget = mkDirectIdx;
            _adamGotoTargetId = targetSongId ?? null;
            await mk.changeToMediaAtIndex(mkDirectIdx).catch(() => {});
        } else {
            const allIds = (targetContainer?.queueNeedsReset ? targetContainer.sourceItems : targetContainer?.items) ?? [];
            if (!allIds.length) {
                clearTimeout(_adamAdvancingTimer);
                _clearAdvancing();
                _adamGotoTarget = null;
                _adamGotoTargetId = null;
                shared._adamInGotoTransition = false;
                shared._allowCDNTransition = false;
                shared._adamTransitioning = false;
                shared._adamNavInternal = false;
                shared._adamPendingCI = -1;
                shared._adamPendingII = -1;
                return;
            }
            // {songs:[...]} can only carry catalog songs. A music-video ID sent that way
            // is not a valid song and the whole setQueue fails, so when the session list
            // contains one we set the queue to just the target under its own descriptor
            // key. Context is not lost for long: the NPIDF sync folds MK's live queue
            // back into the active container on the next track load.
            // A song target does not need the single-item fallback: drop the videos from the
            // list and queue the songs normally. Using a bare {song:id} descriptor let MK
            // append the whole album and jump to its first track, so clicking track 6 of an
            // album played track 1 whenever a music video had been played earlier.
            const songIds = targetIsVideo ? allIds : allIds.filter(id => !_isVideoId(id));
            const songIdx = targetIsVideo ? -1 : songIds.indexOf(targetSongId);
            if (targetIsVideo) {
                const desc = { musicVideo: targetSongId };
                console.log('[Adam] _adamGoto mixed/MV session — targeted setQueue ' + JSON.stringify(desc));
                _adamGotoTarget = 0;
                _adamGotoTargetId = targetSongId ?? null;
                await mk.setQueue(desc).catch(() => {});
                if (navigationRevision !== _adamNavRevision) return;
                await mk.changeToMediaAtIndex(0).catch(() => {});
            } else if (songIdx >= 0 && songIds.length !== allIds.length) {
                console.log('[Adam] _adamGoto mixed session — songs only, idx=' + songIdx + ' of ' + songIds.length);
                _adamGotoTarget = songIdx;
                _adamGotoTargetId = targetSongId ?? null;
                await mk.setQueue({ songs: songIds }).catch(() => {});
                if (navigationRevision !== _adamNavRevision) return;
                await mk.changeToMediaAtIndex(songIdx).catch(() => {});
            } else {
                const targetIdx = Math.max(0, Math.min(ii, allIds.length - 1));
                _adamGotoTarget = targetIdx;
                _adamGotoTargetId = targetSongId ?? null;
                // Use setQueue+play() rather than setQueue+ctmi. ctmi hangs when MK tries to
                // set up the audio pipeline from a cold start (FairPlay CDN setup never resolves
                // on ALAC tracks). play() fires NPIDF as soon as MK accepts the queue start
                // position without waiting for the full audio pipeline to settle.
                const sqDesc = targetSongId
                    ? { songs: allIds, startWith: { id: targetSongId } }
                    : { songs: allIds };
                try {
                    await mk.setQueue(sqDesc);
                } catch (error) {
                    if (navigationRevision !== _adamNavRevision) return;
                    _cancelNavigation();
                    console.warn('[Adam Queue] replacement failed:', error.message);
                    _adamToast(_t('playbackFailed'));
                    return;
                }
                if (navigationRevision !== _adamNavRevision) return;
                if (targetContainer?.playlistId) {
                    targetContainer.queueNeedsReset = false;
                    mk.shuffleMode = targetContainer.isShuffled ? 1 : 0;
                    const queueIds = (mk.queue?.items ?? []).map(_extractItemId);
                    const targetIndex = queueIds.indexOf(targetSongId);
                    if (targetIndex >= 0 && queueIds.every(Boolean)) {
                        targetContainer.items = queueIds;
                        targetContainer.queueMirrored = true;
                        shared._adamPendingII = targetIndex;
                        _adamGotoTarget = targetIndex;
                    }
                }
                await mk.play().catch(() => {});
            }
        }

        if (navigationRevision !== _adamNavRevision) return;
        _adamCommandRevision = navigationRevision;
        if (_adamReadyRevision === navigationRevision) _clearAdvancing();
        _scheduleOwnedQueueSync();

        // Keep navigation locked until the target's pipeline is ready; queued skips
        // otherwise detach its audio element while it is still being configured.
        _updateTransportButtons();

        // Show MK's native loading spinner on the MSE path. Not needed for VLC —
        // that path has its own loading state via _vlcLoading.
        const mkAudio = document.querySelector('audio');
        if (mkAudio && !shared._vlcMode) mkAudio.dispatchEvent(new Event('waiting'));
    }

    // manual=false → auto-advance (respects repeat-one: restarts same track)
    // manual=true  → explicit user skip (always advances past current track)
    async function _adamNext(manual = false) {
        _syncOwnedQueue('next');
        if (!manual && shared._adamInGotoTransition) return;
        const repeat = mk.repeatMode ?? 0; // 0=none, 1=one, 2=all
        const [ci, ii] = _adamQueuedGoto ?? (shared._adamPendingCI >= 0
            ? [shared._adamPendingCI, shared._adamPendingII] : [shared._sessionContainerIdx, shared._sessionItemIdx]);
        const cur = shared._sessionContainers[ci];

        if (repeat === 1 && !manual) {
            // Repeat-one: restart same track (ci/ii unchanged).
            if (ci >= 0) await _adamGoto(ci, ii);
            return;
        }

        if (!cur) return; // no container yet

        if (ii + 1 < cur.items.length) {
            // Next item within the same container.
            await _adamGoto(ci, ii + 1);
        } else if (repeat === 2) {
            // Repeat-all: wrap to start of current container only (Android-matching).
            await _adamGoto(ci, 0);
        } else if (!cur.playlistId && ci + 1 < shared._sessionContainers.length) {
            // Cross into the next container.
            await _adamGoto(ci + 1, 0);
        } else {
            // End of our snapshot — check if MK already loaded more tracks.
            const mkItems = mk.queue?.items ?? [];
            const freshIds = mkItems.map(_extractItemId).filter(id => id && !cur.items.includes(id));
            if (freshIds.length) {
                cur.items.push(...freshIds);
                await _adamGoto(ci, ii + 1);
            } else if (mk.queue?.playbackMode === 1 && _mkOrigSkipToNext) {
                // Station mode: MK fetches the next batch lazily when its own
                // skip logic runs. Call the original skipToNextItem so MK triggers
                // the /v1/me/stations/next-tracks/ API, then wait for queueItemsDidChange
                // (our persistent listener will extend the container and _adamGoto from there).
                console.log('[Adam Station] end of snapshot — delegating to MK native skip for station fetch');
                _mkOrigSkipToNext();
            }
            // else: truly at the end (live radio — MK handles it natively)
        }
    }

    async function _adamPrev() {
        _syncOwnedQueue('previous');
        const [ci, ii] = _adamQueuedGoto ?? (shared._adamPendingCI >= 0
            ? [shared._adamPendingCI, shared._adamPendingII] : [shared._sessionContainerIdx, shared._sessionItemIdx]);
        if (ci < 0) return; // no container yet
        if (ii > 0) {
            // Previous item within the same container.
            await _adamGoto(ci, ii - 1);
        } else if (ci > 0) {
            // Cross back into the previous container, land at its last item.
            await _adamGoto(ci - 1, shared._sessionContainers[ci - 1].items.length - 1);
        }
        // else: at the very beginning of the session
    }

    // Save MK's original skip before overriding — needed to trigger station refetch.
    const _mkOrigSkipToNext = mk.skipToNextItem?.bind(mk);

    // Block MK's native skip functions — UI skip buttons and all external callers
    // now go through our owned logic.
    mk.skipToNextItem     = () => _adamNext(true);  // UI skip: always advances
    mk.skipToPreviousItem = _adamPrev;
    shared._adamNextRef = _adamNext;  // publish to top-level ended-handlers (VLC / MV / MSE)
    shared._adamPrevRef = _adamPrev;

    // ── Shared owned-track-change helpers (used by the AAC and VLC click paths) ──
    // Both click branches resolve a descriptor to a track-ID list and then need the
    // same navigation. Keeping that in one place stops the two paths drifting apart.

    // Own the track change rather than handing a descriptor back to MK: seed (or reuse)
    // a session container for `ids` and drive _adamGoto — the same path prev/next and
    // auto-advance use. _adamGoto resets the audio element through the native setter and
    // drops every override before navigating, which MK's own setQueue never does (it
    // hangs whenever a MediaSource from the previous track is still attached).
    function _ownedGoto(ids, startId, label, closeGate) {
        const items  = ids.slice();
        const target = (startId && items.includes(startId)) ? startId : items[0];
        // Reuse a container holding this exact track list so replaying the same shelf
        // reactivates it instead of stacking duplicates.
        let ci = shared._sessionContainers.findIndex(c =>
            c.items.length === items.length && c.items.every((v, i) => v === items[i]));
        if (ci < 0) {
            shared._sessionContainers.push({ items });
            ci = shared._sessionContainers.length - 1;
        }
        const ii = Math.max(0, shared._sessionContainers[ci].items.indexOf(target));
        if (_ADAM_DEBUG) console.log(`[MK-DBG] ${label} → owned change: ${items.length} track(s) ci=${ci} ii=${ii} target=${target}`);
        if (closeGate) closeGate();
        // _aacCloseGate sets _allowCDNTransition=false, but changeToMediaAtIndex needs
        // the CDN gate open so MK can set audio.src=CDN_URL and advance its state
        // machine to fire NPIDF. Re-open it here; handleTrackChange will close it.
        shared._allowCDNTransition = true;
        return _adamGoto(ci, ii)
            .then(()  => _ADAM_DEBUG && console.log(`[MK-DBG] ${label} → owned change dispatched`))
            .catch(err => _ADAM_DEBUG && console.log(`[MK-DBG] ${label} → owned change failed:`, err?.message || err));
    }

    async function _libraryAlbumGoto(desc, closeGate, fallback) {
        const revision = _adamNavRevision;
        const albumId = desc.albums[0];
        const clickedId = shared._pendingExternalClickCatalogId;
        clearTimeout(shared._externalPlayGateTimer);
        shared._externalPlayGateTimer = setTimeout(closeGate, 20000);
        const signal = AbortSignal.timeout(8000);
        const cached = fetch(`${ENGINE}/api/v1/library/albums/${encodeURIComponent(albumId)}/tracks`, {
            signal: AbortSignal.timeout(1000),
        }).then(r => r.ok ? r.json() : null).catch(() => null);
        let rejectTimeout;
        const timeout = new Promise((_, reject) => { rejectTimeout = () => reject(signal.reason); });
        signal.addEventListener('abort', rejectTimeout, { once: true });
        let queue;
        try {
            queue = await Promise.race([timeout, cached.then(result => resolveAlbumQueue(mk, albumId, desc.startWith?.id,
                path => _mkFetchAll(mk, path, {}, () => {}, true), { clickedId, cachedTracks: result?.tracks ?? [] }))]);
        } catch (err) {
            if (revision !== _adamNavRevision || !shared._allowCDNTransition) return;
            console.warn('[Adam Album] queue resolution failed:', err.message);
            clearTimeout(shared._externalPlayGateTimer);
            shared._externalPlayGateTimer = setTimeout(closeGate, mk.playbackState === 2 ? 65000 : 45000);
            try { return await fallback(); }
            catch (error) { if (revision === _adamNavRevision) closeGate(); throw error; }
        } finally {
            signal.removeEventListener('abort', rejectTimeout);
        }
        if (revision !== _adamNavRevision || !shared._allowCDNTransition) return;
        return _ownedGoto(queue.ids, queue.startId, 'album/catalog', closeGate);
    }

    // Map opaque library identifiers only using explicit catalog metadata.
    function _normalizeStartId(desc) {
        const raw = desc?.startWith?.id;
        if (!raw) return null;
        if (/^\d{6,}$/.test(raw)) return raw;
        // Opaque library ID ("i.XXXX") — resolve via queue items first (avoids needing DOM
        // data-id attribute, handles albums descriptor startWith without extra API calls).
        const qItems = mk?.queue?.items;
        if (qItems?.length) {
            for (const it of qItems) {
                const lid = it?.id ?? it?.playParams?.id ?? it?.attributes?.playParams?.id;
                if (lid === raw) {
                    const cid = _extractItemId(it);
                    if (cid && /^\d{6,}$/.test(String(cid))) return String(cid);
                }
            }
        }
        return shared._pendingExternalClickCatalogId || null;
    }

    // Resolve the library-playlist tracks the click handler pre-fetched into catalog IDs.
    // _prewarmLibraryPlaylist starts at click time, so this is usually already resolved;
    // the 3s race keeps a cold engine DB from stalling the track change.
    function _resolvePlaylistCatalogIds() {
        if (!shared._pendingPlaylistFetch) return Promise.resolve([]);
        return Promise.race([
            shared._pendingPlaylistFetch,
            new Promise(res => setTimeout(() => res(null), 3000)),
        ]).then(result => (result?.tracks || [])
            .map(t => t.cid)
            .filter(id => id && /^\d{6,}$/.test(id))
        ).catch(() => []);
    }

    // Grey out next/previous transport buttons when no track to go to.
    function _updateTransportButtons() {
        const ci = shared._sessionContainerIdx, ii = shared._sessionItemIdx;
        const cur = shared._sessionContainers[ci];
        const repeat = mk.repeatMode ?? 0;

        const hasPrev = ci > 0 || ii > 0;
        const hasNext = repeat !== 0 || (cur && (ii + 1 < cur.items.length || (!cur.playlistId && ci + 1 < shared._sessionContainers.length)));

        // The transport skip controls, found by element and not by their translated labels (see transport-skip.js).
        // Queue and menu buttons are neither, so they are left alone.
        for (const el of document.querySelectorAll(_SKIP_SELECTOR)) {
            const direction = _skipDirection(el);
            if (!direction) continue;
            const enabled = direction === 'previous' ? hasPrev : hasNext;
            el.style.opacity       = enabled ? '' : '0.35';
            el.style.pointerEvents = enabled ? '' : 'none';
        }
    }

    // ── MPRIS helpers ──────────────────────────────────────────────────────────
    function mprisTrackId(item) {
        const id = item?.id ?? item?.playParams?.id ?? item?.attributes?.playParams?.id ?? 'unknown';
        // D-Bus object paths only allow [A-Za-z0-9_/]. Sanitize Apple catalog IDs
        // which can contain hyphens/dots — invalid chars corrupt the dbus-next stream.
        return `/com/apple/music/track/${String(id).replace(/[^A-Za-z0-9_]/g, '_')}`;
    }

    function sendMprisMetadata(item) {
        if (!window.adamBridge?.mprisUpdate || !item) return;
        const a = item.attributes ?? {};
        const artTemplate = a.artwork?.url ?? '';
        const artUrl = artTemplate.replace('{w}', '1000').replace('{h}', '1000');
        const meta = {
            'mpris:trackid': mprisTrackId(item),
            'mpris:length':  Math.round((a.durationInMillis ?? 0) * 1000),
            'xesam:title':   a.name ?? '',
            'xesam:artist':  [a.artistName ?? ''],
            'xesam:album':   a.albumName ?? '',
            'mpris:artUrl':  artUrl,
        };
        // Richer xesam fields — desktops (KDE, GNOME) surface these in the media
        // applet and lock screen. Only include when present so unrated/absent
        // values don't misrepresent the track (e.g. a false 0-star rating).
        if (a.albumArtistName || a.artistName) meta['xesam:albumArtist'] = [a.albumArtistName ?? a.artistName];
        if (Array.isArray(a.genreNames) && a.genreNames.length) meta['xesam:genre'] = a.genreNames;
        if (Number.isFinite(a.trackNumber)) meta['xesam:trackNumber'] = a.trackNumber;
        if (Number.isFinite(a.discNumber))  meta['xesam:discNumber']  = a.discNumber;
        if (a.composerName) meta['xesam:composer'] = [a.composerName];
        if (a.releaseDate)  meta['xesam:contentCreated'] = a.releaseDate;
        // Ratings: userRating (0–5 → 0.0–1.0) only when the user has rated;
        // autoRating from catalog popularity (0–100 → 0.0–1.0) when available.
        if (Number.isFinite(a.userRating)) meta['xesam:userRating'] = Math.max(0, Math.min(1, a.userRating / 5));
        if (Number.isFinite(a.popularity)) meta['xesam:autoRating'] = Math.max(0, Math.min(1, a.popularity / 100));
        // Love/Favorite override — reflects our own toggle so the desktop applet
        // shows the heart immediately (bidirectional with _toggleLove).
        const iid = _extractItemId(item);
        if (iid && iid in _lovedState) meta['xesam:userRating'] = _lovedState[iid] ? 1 : 0;
        window.adamBridge.mprisUpdate({
            metadata: meta,
            shuffle: mk.shuffleMode === 1,
        });
    }
    // Expose a re-emit so _toggleLove (module scope) can refresh MPRIS rating.
    shared._reemitMpris = () => { try { sendMprisMetadata(mk.nowPlayingItem); } catch (_) {} };

    function sendMprisStatus(status, { isResume = false } = {}) {
        // Emit seeked only on resume-from-pause so clients re-anchor without
        // jumping: on fresh track starts _vlcPosMs is 0/stale until VLC reports
        // its first tick, which causes the seek bar to visibly skip ahead.
        const seeked = isResume && status === 'Playing' && shared._vlcPosMs > 0;
        shared._rendererMprisStatus = status;
        window.adamBridge?.mprisUpdate?.({ status, position: _mprisPosMs() * 1000, seeked });
    }

    // Handle MPRIS commands from system media controls / media keys.
    // Commands are either plain strings (play/pause/next/previous) or objects
    // { type: 'seek', deltaMs } / { type: 'setPosition', ms } for seek.
    // Push mini-player-specific state (volume/repeat/shuffle/loved) — carried on
    // the mprisUpdate payload; MPRIS ignores the extra keys, main forwards them
    // to the mini window.
    function _pushMiniState() {
        const a = getMKAudio();
        window.adamBridge?.mprisUpdate?.({
            volume:  a && Number.isFinite(a.volume) ? Math.round(a.volume * 100) : 100,
            repeat:  mk.repeatMode ?? 0,
            shuffle: mk.shuffleMode === 1,
            loved:   !!_lovedState[shared._currentAssetId],
        });
    }
    shared._pushMiniStateRef = _pushMiniState;

    // Main asks for a full refresh when the mini player opens.
    window.adamBridge?.onMiniSync?.(() => {
        try {
            if (mk.nowPlayingItem) sendMprisMetadata(mk.nowPlayingItem);
            _pushMiniState();
            const playing = mk.playbackState === window.MusicKit?.PlaybackStates?.playing;
            sendMprisStatus(playing ? 'Playing' : 'Paused');
        } catch (_) {}
    });

    window.adamBridge?.onMprisCmd?.((cmd) => {
        if (cmd && typeof cmd === 'object') {
            if ((cmd.type === 'seek' && !Number.isFinite(cmd.deltaMs)) ||
                (cmd.type === 'setPosition' && !Number.isFinite(cmd.ms)) ||
                (cmd.type === 'setVolume' && !Number.isFinite(cmd.value))) {
                return; // a NaN would reach seekToTime / volume, which throw or mute
            }
            if (cmd.type === 'seek') {
                // MPRIS Seek is a relative delta in µs; deltaMs is already in ms.
                const targetMs = Math.max(0, _mprisPosMs() + cmd.deltaMs);
                mk.seekToTime(targetMs / 1000);
                // Spec: emit Seeked after the call (position in µs).
                window.adamBridge?.mprisUpdate?.({ position: targetMs * 1000, seeked: true });
            } else if (cmd.type === 'setPosition') {
                // MPRIS SetPosition: absolute ms (converted from µs by main.mjs).
                const targetMs = Math.max(0, cmd.ms);
                mk.seekToTime(targetMs / 1000);
                window.adamBridge?.mprisUpdate?.({ position: targetMs * 1000, seeked: true });
            } else if (cmd.type === 'setLoopStatus') {
                // MPRIS LoopStatus string → MusicKit repeatMode (0=none,1=one,2=all).
                const loopMap = { 'None': 0, 'Track': 1, 'Playlist': 2 };
                const mode = loopMap[cmd.value];
                if (mode != null) { mk.repeatMode = mode; _pushMiniState(); }
            } else if (cmd.type === 'shuffle') {
                mk.shuffleMode = cmd.value ? 1 : 0;
            } else if (cmd.type === 'setVolume') {
                const v = Math.max(0, Math.min(1, cmd.value / 100));
                if (shared._activeMvControls) { try { shared._activeMvControls.volume = v; } catch (_) {} }
                else { const a = getMKAudio(); if (a) { try { a.volume = v; } catch (_) {} } }
                _pushMiniState();
            } else if (cmd.type === 'repeat') {
                // Cycle none → all → one → none (MK: 0 none, 1 one, 2 all).
                const cur = mk.repeatMode ?? 0;
                mk.repeatMode = cur === 0 ? 2 : cur === 2 ? 1 : 0;
                _pushMiniState();
            } else if (cmd.type === 'love') {
                _toggleLove().then(() => _pushMiniState());
            }
            return;
        }
        // After a memory-maintenance reload the queue is gone until the Resume chip is used: let a
        // media key or the tray's Play do that, so the reload never costs a keystroke.
        const _wantsPlay = cmd === 'play' || (cmd === 'playpause' && mk.playbackState !== window.MusicKit?.PlaybackStates?.playing);
        if (_wantsPlay) {
            const chip = document.getElementById('adam-resume-chip');
            if (chip?.dataset.keep === '1') { chip.querySelector('button')?.click(); return; }
        }
        switch (cmd) {
            case 'play':      mk.play().catch(() => {}); break;
            case 'pause':     mk.pause(); break;
            case 'playpause': mk.playbackState === window.MusicKit?.PlaybackStates?.playing
                ? mk.pause() : mk.play().catch(() => {}); break;
            case 'next':      _adamNext(true).catch(() => {}); break;
            case 'previous':
                // Android GoBackAsync: restart if past 3s, else go to previous item.
                if (mk.currentPlaybackTime > 3) mk.seekToTime(0);
                else _adamPrev().catch(() => {});
                break;
        }
    });

    mk.addEventListener('shuffleModeDidChange', () => {
        _syncOwnedQueue('shuffle');
        window.adamBridge?.mprisUpdate?.({ shuffle: mk.shuffleMode === 1 });
        _updateTransportButtons();
    });
    mk.addEventListener('repeatModeDidChange', () => {
        window.adamBridge?.mprisUpdate?.({ repeat: mk.repeatMode ?? 0 });
    });

    // Stable ID from any MusicKit MediaItem regardless of whether the item came
    // from the catalog, library, or a queue insertion (each uses a different path).
    const _qId = _extractItemId;

    // ── Track-row play button interceptor ────────────────────────────────────────
    // Fetch playlist tracks from the engine cache (DB → live Apple API fallback).
    // Returns Promise<{tracks:[{lid,cid}]}|null>. Used by the CDN gate setQueue
    // interceptor to build {songs:[catalogIds]} without touching Apple's slow
    // setQueue({playlists:[...]}) path. The engine handles DB miss via a live fetch
    // using the DRM token; returns empty tracks if neither is available.
    let _appleOwnsClick = false;
    // The engine has no list for this playlist (no music token, only uploaded songs): give the click back to Apple's page.
    function _clickThrough(target) {
        if (!target?.isConnected) throw new Error('The playlist page is gone');
        _appleOwnsClick = true;
        try { target.dispatchEvent(new MouseEvent('click', { bubbles: true, composed: true, cancelable: true })); }
        finally { _appleOwnsClick = false; }
    }

    async function _startLibraryPlaylist(playlistId, shuffled, target) {
        _cancelNavigation();
        const request = ++_libraryPlaylistRequest;
        // fresh: a playlist edited since the library sync must play as it is now.
        const result = await _prewarmLibraryPlaylist(playlistId, true);
        if (request !== _libraryPlaylistRequest) return;
        // Uploaded and unmatched songs have no catalog id: they are left out and the rest plays.
        const sourceItems = (result?.tracks || []).map(track => String(track.cid || '')).filter(id => /^\d{6,}$/.test(id));
        if (!sourceItems.length) return _clickThrough(target);
        _closeCDNGate(mk);
        const container = {
            playlistId, sourceItems, items: sourceItems.slice(),
            isShuffled: shuffled, queueNeedsReset: true,
        };
        shared._sessionContainers = [container];
        shared._sessionContainerIdx = 0;
        shared._sessionItemIdx = shuffled ? Math.floor(Math.random() * sourceItems.length) : 0;
        mk.shuffleMode = shuffled ? 1 : 0;
        window.adamBridge?.mprisUpdate?.({ shuffle: shuffled });
        shared._ourBlobUrl = null;
        shared._allowCDNTransition = true;
        await _adamGoto(0, shared._sessionItemIdx);
    }

    function _prewarmLibraryPlaylist(playlistId, fresh = false) {
        return fetch(ENGINE + '/api/v1/library/playlists/' + encodeURIComponent(playlistId) + '/tracks' + (fresh ? '?fresh=1' : ''))
            .then(r => r.ok ? r.json() : null)
            .catch(() => null);
    }

    // When a user clicks a track in a playlist, Apple Music inserts it at
    // queue.position+1 ("Play Next") but does NOT fire nowPlayingItemDidChange.
    // We detect the queue mutation via queueItemsDidChange (MK v3) or queueDidChange
    // (older), fall back to a 200ms timeout if neither fires, then call _adamNext.
    document.addEventListener('click', (e) => {
        // Exclude context-menu clicks ("Play Next", "Add to Queue" etc.) — those
        // insert at pos+1 intentionally without immediate playback advance.
        if (e.target.closest('.contextual-menu')) return;

        const playlistMatch = location.pathname.match(/\/library\/playlist\/(p\.[A-Za-z0-9]+)/);
        const playlistAction = e.target.closest('.primary-actions__button--shuffle, .primary-actions__button--play');
        if (playlistMatch && playlistAction && !_appleOwnsClick) {
            e.preventDefault();
            e.stopImmediatePropagation();
            const shuffled = playlistAction.matches('.primary-actions__button--shuffle');
            const activePlaylist = shared._sessionContainers[shared._sessionContainerIdx];
            if (shuffled && activePlaylist?.playlistId === playlistMatch[1]) {
                ++_libraryPlaylistRequest;
                mk.shuffleMode = mk.shuffleMode === 1 ? 0 : 1;
                return;
            }
            _startLibraryPlaylist(playlistMatch[1], shuffled, e.composedPath?.()[0] ?? e.target).catch(error => {
                console.warn('[Adam Playlist] start failed:', error.message);
                _adamToast(_t('playbackFailed'));
            });
            return;
        }

        // When VLC is playing and the user clicks a play button for a new track,
        // MK calls audio.load() BEFORE changing the queue or firing NPIDF. Our VLC
        // no-op blocks it, MK bails out, nothing happens. Delete the override here
        // (capture phase, before MK's handler) so MK can reset the audio element.
        // Also clear _ourBlobUrl so MK's subsequent blob src assignment isn't blocked.
        // handleTrackChange restores everything once the real NPIDF fires.
        const _dbgPlaySel = e.target.closest(
            '[data-testid="play-button"], ' +      // track-row play button
            '[data-testid="click-action"], ' +     // album/playlist pill play button
            '[data-testid="library-track"], ' +    // library song row (dblclick to play)
            '.primary-actions__button--play, ' +   // pill wrapper (ancestor match)
            '[class*="play-button"]'               // any play-button class variant
            // NOTE: [aria-label*="Play"] removed — matches product-lockup nav links (false positive)
        );
        if (!shared._vlcMode && _dbgPlaySel) {
            console.log('[Adam AAC-GATE] click caught vlc=' + shared._vlcMode + ' sel=' + (_dbgPlaySel?.dataset?.testid || _dbgPlaySel?.className?.toString()?.slice(0,30) || '?'));
            // data-testid="click-action" is always an <A> tag that covers the entire card
            // (recently-searched rows, search result lockups, vertical-video artwork, etc.).
            // For music videos it is always a navigation link — clicking the card/artwork
            // should route to the MV detail page, not start playback from our interceptor.
            // For songs/albums the bubble-phase MK handler still fires setQueue so we keep
            // click-action in the selector for those; only skip it when the href is an MV URL.
            if (_dbgPlaySel?.dataset?.testid === 'click-action'
                    && (_dbgPlaySel?.href?.includes('/music-video/')
                        || !!e.target?.closest?.('[class*="vertical-video"]'))) {
                console.log('[Adam AAC-GATE] MV click-action — skipping interceptor, allowing navigation');
                return;
            }
            // AAC mode: user clicked a play button on a browse/album/single/library page.
            // Four things block MK from completing its track-change sequence:
            //   1. mkAudio.load = () => {} (no-op) — MK calls load() to reset the element;
            //      no emptied/loadstart fires → MK hangs waiting for those events.
            //   2. blockAppleCDN line 580 — if _ourBlobUrl is set, any other blob URL
            //      (MK's own internal MSE blob) is blocked → MK can't set up its pipeline.
            //   3. blockAppleCDN CDN gate closed — MK's audio.src = CDN_URL is blocked.
            //   4. installPlayProxy guard: `if (_msePaused) return new Promise(()=>{})` —
            //      MK calls pause() (sets _msePaused=true) then play() during its track-change
            //      sequence; the proxy returns a never-resolving Promise → MK hangs forever.
            // Fixes mirror the VLC path: delete load/play overrides, clear _ourBlobUrl, open gate.
            _cancelNavigation();
            if (shared._allowCDNTransition) return; // gate already open from a previous click
            const _aacMkAudio = getMKAudio();
            if (_aacMkAudio) {
                try { delete _aacMkAudio.load; } catch (_) {}
                try { delete _aacMkAudio.play; } catch (_) {}
                // Also delete paused/pause overrides — mirrors VLC path (lines 4412-4413).
                // With paused getter returning false (playing), MK calls mkAudio.pause() before
                // setQueue. Our pause override sets _msePaused=true then returns. MK may then
                // call mkAudio.play() before we reinstall the proxy — hitting native play() on
                // an element with no src and hanging. Expose native paused/pause so MK's
                // pause→setQueue sequence completes without touching our state machine.
                try { delete _aacMkAudio.paused; } catch (_) {}
                try { delete _aacMkAudio.pause;  } catch (_) {}
            }
            shared._proxyInstalled = false; // handleTrackChange will reinstall for the new track
            shared._msePaused = false;       // clear pause state so reinstalled proxy doesn't block
            shared._ourBlobUrl = null; // allow MK's internal blob URL through blockAppleCDN line 580
            shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1;
            let aacCatalogId = null;
            let aacSetQueueDesc = null;
            let _domWalkIsMV = false;
            try {
                let el = e.target;
                // If the click originates from inside a vertical video card, mark as MV now
                // before the full walk so the URL fallback below skips the song path.
                if (e.target?.closest?.('[class*="vertical-video"]')) _domWalkIsMV = true;
                for (let depth = 0; depth < 12 && el; depth++) {
                    // Library song IDs carry an "a." prefix — strip before testing.
                    const did = el.dataset?.id || el.dataset?.contentId || el.dataset?.songId;
                    if (did) {
                        const numId = did.startsWith('a.') ? did.slice(2) : did;
                        if (/^\d{7,12}$/.test(numId)) {
                            aacCatalogId = numId;
                            if (_domWalkIsMV) {
                                _itemTypes.set(aacCatalogId, 'music-videos');
                                aacSetQueueDesc = { musicVideo: aacCatalogId };
                            }
                            break;
                        }
                    }
                    if (el.tagName === 'A' && el.href) {
                        const mvM = el.href.match(/\/music-video\/[^/]+\/(\d{7,12})(?:[/?#]|$)/);
                        if (mvM) {
                            aacCatalogId = mvM[1];
                            _itemTypes.set(aacCatalogId, 'music-videos');
                            aacSetQueueDesc = { musicVideo: aacCatalogId };
                            break;
                        }
                        const m = el.href.match(/\/(\d{7,12})(?:[/?#]|$)/);
                        if (m) { aacCatalogId = m[1]; break; }
                    }
                    if (el.className && typeof el.className === 'string' && el.className.includes('vertical-video')) {
                        _domWalkIsMV = true;
                    }
                    el = el.parentElement;
                }
            } catch (_) {}
            // Fallback: derive setQueue descriptor from the page URL when DOM walk misses.
            // .../song/title/ID → {song:ID}, .../album/title/ID → {album:ID},
            // .../playlist/title/pl.XXX → {playlist:pl.XXX}
            shared._pendingPlaylistFetch = null;
            let _aacPlaylistId = null;
            if (!aacCatalogId) {
                try {
                    const href = location.href;
                    let m;
                    if ((m = href.match(/\/music-video\/[^/]+\/(\d{7,12})(?:[/?#]|$)/))) {
                        // Type it now — _itemTypes has never seen this ID, and _adamGoto's
                        // rebuild would otherwise send a music video as {songs:[id]}.
                        aacCatalogId = m[1];
                        _itemTypes.set(aacCatalogId, 'music-videos');
                        aacSetQueueDesc = { musicVideo: aacCatalogId };
                    } else if ((m = href.match(/\/song\/[^/]+\/(\d{7,12})(?:[/?#]|$)/))) {
                        aacCatalogId = m[1];
                        aacSetQueueDesc = { song: aacCatalogId };
                    } else if ((m = href.match(/\/album\/[^/]+\/(\d{7,12})(?:[/?#]|$)/))) {
                        aacSetQueueDesc = { album: m[1] };
                    } else if ((m = href.match(/\/playlist\/[^/]+\/(pl\.[A-Za-z0-9]+)(?:[/?#]|$)/))) {
                        aacSetQueueDesc = { playlist: m[1] };
                    }
                } catch (_) {}
            }
            // Pre-fetch library playlist tracks (same as VLC path) so MK's setQueue can
            // use engine DB instead of a slow Apple API call.
            try {
                const m = location.href.match(/\/library\/playlist\/(p\.[A-Za-z0-9]+)/);
                if (m) {
                    _aacPlaylistId = m[1];
                    shared._pendingPlaylistFetch = _prewarmLibraryPlaylist(_aacPlaylistId);
                }
            } catch (_) {}
            shared._pendingExternalClickCatalogId = aacCatalogId;
            // Fast-path: start engine session immediately without waiting for NPIDF.
            // Store the promise so the setQueue wrapper can await it before calling MK's
            // setQueue — this ensures MSE has claimed mkAudio before MK touches it.
            shared._directPlayPromise = aacCatalogId ? _triggerDirectPlay(aacCatalogId, mk) : null;
            if (shared._directPlayPromise) shared._directPlayPromise.catch(() => {});
            if (_ADAM_DEBUG) console.log('[Adam click] external play in AAC mode — opening CDN gate'
                + ' playbackState=' + mk.playbackState
                + ' nowPlaying=' + (mk.nowPlayingItem?.attributes?.name || 'null')
                + ' catalogId=' + (aacCatalogId || 'not-found')
                + (aacSetQueueDesc ? ' desc=' + JSON.stringify(aacSetQueueDesc) : '')
                + (_aacPlaylistId ? ' playlist=' + _aacPlaylistId + ' (pre-fetching)' : '')
                + ' target=' + (e.target?.tagName || '?')
                + ' testId=' + (e.target?.closest('[data-testid]')?.dataset?.testid || 'none')
                + ' matched=' + (_dbgPlaySel?.dataset?.testid || _dbgPlaySel?.className?.toString()?.slice(0,40) || '?'));
            shared._allowCDNTransition = true;

            // ── Instrument mk.setQueue / changeToMediaAtIndex for diagnostics ─────
            // Passthrough wrappers: log what MK's own click handler calls during the
            // gate window. Matches the VLC path's approach so we can compare logs.
            // A wrapper left by an earlier click (the gate can be closed elsewhere without restoring) is removed
            // BEFORE the originals are captured; captured afterwards, the old wrapper would be saved as the
            // original and then put back for good when this click's gate closes.
            if (shared._savedAacApiRestore) shared._savedAacApiRestore();
            const _aacMkApiSaved = {
                setQueue: mk.setQueue,
                changeToMediaAtIndex: mk.changeToMediaAtIndex,
            };
            const _aacRestoreApi = () => {
                mk.setQueue             = _aacMkApiSaved.setQueue;
                mk.changeToMediaAtIndex = _aacMkApiSaved.changeToMediaAtIndex;
                shared._savedAacApiRestore = null;
            };
            shared._savedAacApiRestore = _aacRestoreApi;
            const _aacCloseGate = () => {
                if (shared._externalPlayGateTimer) { clearTimeout(shared._externalPlayGateTimer); shared._externalPlayGateTimer = null; }
                shared._allowCDNTransition = false;
                shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1;
                shared._pendingPlaylistFetch = null;
                if (shared._savedAacApiRestore) { shared._savedAacApiRestore(); shared._savedAacApiRestore = null; }
                if (shared._savedGateTracingCleanup) { shared._savedGateTracingCleanup(); shared._savedGateTracingCleanup = null; }
            };
            // Own the track change rather than handing a descriptor back to MK. Seeds (or
            // reuses) a session container for `ids` and drives _adamGoto — the same path
            // prev/next and auto-advance already use. _adamGoto resets the audio element
            // through the native setter and drops every override before navigating, which
            // is what MK's own setQueue never does: it hangs whenever an MSE session is
            // still attached to the element (it waits on the previous MediaSource forever).
            const _aacOwnedGoto = (ids, startId, label) => _ownedGoto(ids, startId, label, _aacCloseGate);
            mk.setQueue = (...a) => {
                const desc = a[0];
                if (_ADAM_DEBUG) console.log('[MK-DBG AAC] mk.setQueue() args=' + JSON.stringify(a).slice(0, 400));

                // Library playlist — borrowed from the VLC path, which was the only branch
                // consuming _pendingPlaylistFetch. The AAC click handler has always started
                // that pre-fetch and then thrown the result away, so a playlist click while
                // AAC was playing fell through to Apple's network-bound setQueue({playlists})
                // and stalled. Serve it from the engine DB and own the change instead.
                if (desc?.playlists && desc?.startWith?.id) {
                    const startWithLid = desc.startWith?.id ?? null;
                    if (_ADAM_DEBUG) console.log('[MK-DBG AAC] playlists → resolving pre-fetched tracks, startWithLid=' + startWithLid);
                    // Use _pendingPlaylistFetch directly so we keep the lid→cid mapping
                    // needed to resolve opaque library item IDs like "i.XXXX".
                    const fetchResult = shared._pendingPlaylistFetch
                        ? Promise.race([shared._pendingPlaylistFetch, new Promise(res => setTimeout(() => res(null), 3000))])
                        : Promise.resolve(null);
                    return fetchResult.then(result => {
                        const tracks = result?.tracks || [];
                        const catalogIds = tracks.map(t => t.cid).filter(id => id && /^\d{6,}$/.test(id));
                        if (catalogIds.length > 1) {
                            // Resolution order (mirrors VLC gate): DOM-extracted catalog ID
                            // first (captured at click time, most reliable), then numeric
                            // form of an "a." library prefix, then lid→cid map lookup.
                            const _lidNumeric = startWithLid?.startsWith('a.') ? startWithLid.slice(2) : startWithLid;
                            let startCid = shared._pendingExternalClickCatalogId
                                || (/^\d{6,}$/.test(_lidNumeric) ? _lidNumeric : null);
                            if (!startCid && startWithLid) {
                                const match = tracks.find(t => t.lid === startWithLid || t.lid === startWithLid.replace(/^[a-z]\./, ''));
                                startCid = match?.cid ?? null;
                            }
                            if (_ADAM_DEBUG) console.log('[MK-DBG AAC] playlists → ' + catalogIds.length + ' tracks, startCid=' + startCid);
                            return _aacOwnedGoto(catalogIds, startCid, 'playlist/local');
                        }
                        // Cache cold and the engine's live fetch came back empty — nothing to
                        // build a container from, so fall back to Apple's slow-but-reliable path.
                        if (_ADAM_DEBUG) console.log('[MK-DBG AAC] playlists → cache cold, passthrough');
                        if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
                        shared._externalPlayGateTimer = setTimeout(() => { if (_ADAM_DEBUG) console.log('[Adam click] AAC CDN gate reset (safety timeout)'); _aacCloseGate(); }, 45000);
                        const p = _aacMkApiSaved.setQueue.apply(mk, a);
                        if (p?.then) p.then(
                            () => _ADAM_DEBUG && console.log('[MK-DBG AAC] playlists → passthrough resolved'),
                            err => { if (_ADAM_DEBUG) console.log('[MK-DBG AAC] playlists → passthrough rejected:', err?.message || err); _aacCloseGate(); }
                        );
                        return p;
                    });
                }

                if (desc?.albums?.length === 1 && desc.albums[0]?.startsWith('l.')) {
                    const original = _aacMkApiSaved.setQueue;
                    return _libraryAlbumGoto(desc, _aacCloseGate, () => original.apply(mk, a));
                }

                // Context-queue descriptor with a concrete startWith.id (catalog song ID):
                // MK's native {url+startWith} descriptor inserts the track as "Play Next"
                // instead of switching to it, and handing it back to MK in any shape hangs
                // whenever an MSE session is already attached (MK waits forever on an audio
                // element that still holds the previous track's MediaSource).
                //
                // So we do not hand it back at all. We own the change: seed a container for
                // the new context and drive _adamGoto, which resets the audio element through
                // the native setter, drops every override, then prefers changeToMediaAtIndex
                // and only rebuilds the queue when the target is not already loaded — the
                // same path prev/next/auto-advance already use (Android's changeToMediaItem).
                // _normalizeStartId is borrowed from the VLC path: it strips the "a." library
                // prefix and falls back to the catalog ID the click handler read off the DOM.
                // The old bare /^\d{7,12}$/ test let every library-track descriptor ("a.123…",
                // "i.XXXX") fall through to MK.
                const startWithId = _normalizeStartId(desc);
                if (startWithId) {
                    // startWith.type === "albums" or "playlists" means the ID is a
                    // container, not a playable item. Owning it would feed an album ID
                    // to mk.setQueue({songs:[albumId]}) which silently fails and leaves
                    // the player stuck — the user has to click multiple times before MK
                    // retries and eventually succeeds. Pass through to MK for containers.
                    const swType = desc?.startWith?.type;
                    if (swType === 'albums') {
                        if (_ADAM_DEBUG) console.log('[MK-DBG AAC] startWith type=albums, id=' + startWithId + ' → fetching tracks');
                        if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
                        shared._externalPlayGateTimer = setTimeout(() => { if (_ADAM_DEBUG) console.log('[Adam click] AAC CDN gate reset (safety timeout)'); _aacCloseGate(); }, 20000);
                        const mkInst = window.MusicKit?.getInstance?.();
                        const albumFetch = mkInst
                            ? mkInst.api.music(`/v1/catalog/${mkInst.storefrontId}/albums/${encodeURIComponent(startWithId)}/tracks`, { limit: 100 })
                                .then(res => res?.data?.data || []).catch(() => [])
                            : Promise.resolve([]);
                        return albumFetch.then(items => {
                            const trackIds = items.map(item => item?.id).filter(id => id && /^\d{6,}$/.test(id));
                            if (trackIds.length > 0) {
                                if (_ADAM_DEBUG) console.log('[MK-DBG AAC] album resolved: ' + trackIds.length + ' tracks');
                                return _aacOwnedGoto(trackIds, trackIds[0], 'albums/catalog');
                            }
                            if (_ADAM_DEBUG) console.log('[MK-DBG AAC] album fetch empty, passthrough');
                            const p = _aacMkApiSaved.setQueue.apply(mk, a);
                            if (p?.then) p.then(
                                () => _ADAM_DEBUG && console.log('[MK-DBG AAC] album passthrough resolved'),
                                err => { if (_ADAM_DEBUG) console.log('[MK-DBG AAC] album passthrough rejected:', err?.message || err); _aacCloseGate(); }
                            );
                            return p;
                        });
                    }
                    if (swType === 'playlists') {
                        if (_ADAM_DEBUG) console.log('[MK-DBG AAC] startWith type=playlists, id=' + startWithId + ' → resolving');
                        return _resolvePlaylistCatalogIds().then(catalogIds => {
                            if (catalogIds.length > 1) {
                                return _aacOwnedGoto(catalogIds, catalogIds[0], 'playlists/startWith');
                            }
                            if (_ADAM_DEBUG) console.log('[MK-DBG AAC] playlist resolve empty, passthrough');
                            if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
                            shared._externalPlayGateTimer = setTimeout(() => { if (_ADAM_DEBUG) console.log('[Adam click] AAC CDN gate reset (safety timeout)'); _aacCloseGate(); }, 45000);
                            const p = _aacMkApiSaved.setQueue.apply(mk, a);
                            if (p?.then) p.then(
                                () => _ADAM_DEBUG && console.log('[MK-DBG AAC] playlists passthrough resolved'),
                                err => { if (_ADAM_DEBUG) console.log('[MK-DBG AAC] playlists passthrough rejected:', err?.message || err); _aacCloseGate(); }
                            );
                            return p;
                        });
                    }
                    // If the descriptor reveals this is a music video, register it so
                    // _isVideoId() returns true when _adamGoto runs — without this,
                    // play buttons on MV rows in search results produce catalogId=not-found
                    // and the ID never gets into _itemTypes, causing _adamGoto to treat
                    // the MV as a song and open the wrong session type.
                    if (swType === 'music-videos' || desc?.url?.includes('/music-video/')) {
                        _itemTypes.set(startWithId, 'music-videos');
                    }
                    // A row click inside an album arrives as {url: .../album/<slug>/<id>, startWith:
                    // {id, type:'songs'}}. Queuing just that track makes MK expand the queue to
                    // the whole album afterwards and reset to position 0, so clicking track 6
                    // played track 1. Seed the container with the album's tracks instead and
                    // start at the clicked one (the same shape the albums branches use).
                    const albumUrlId = typeof desc?.url === 'string' ? desc.url.match(/\/album\/[^/?#]+\/(\d{6,})/)?.[1] : null;
                    const mkInstAlbum = window.MusicKit?.getInstance?.();
                    if (albumUrlId && mkInstAlbum?.storefrontId) {
                        if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
                        shared._externalPlayGateTimer = setTimeout(() => { if (_ADAM_DEBUG) console.log('[Adam click] AAC CDN gate reset (safety timeout)'); _aacCloseGate(); }, 20000);
                        return mkInstAlbum.api.music(`/v1/catalog/${mkInstAlbum.storefrontId}/albums/${encodeURIComponent(albumUrlId)}/tracks`, { limit: 100 })
                            .then(res => res?.data?.data || []).catch(() => [])
                            .then(items => {
                                const trackIds = items.map(item => item?.id).filter(id => id && /^\d{6,}$/.test(id));
                                if (trackIds.includes(startWithId)) {
                                    return _aacOwnedGoto(trackIds, startWithId, 'album/startWith');
                                }
                                return _aacOwnedGoto([startWithId], startWithId, 'startWith');
                            });
                    }
                    // Single-item container. The NPIDF handler syncs MK's live queue into
                    // the active container on every track load, so the rest of the context
                    // fills itself in without an extra fetch here.
                    return _aacOwnedGoto([startWithId], startWithId, 'startWith');
                }

                // Non-album descriptor — extend safety timer and pass through.
                if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
                shared._externalPlayGateTimer = setTimeout(() => {
                    if (_ADAM_DEBUG) console.log('[Adam click] AAC CDN gate reset (safety timeout after setQueue)');
                    _aacCloseGate();
                }, 45000);
                const p = _aacMkApiSaved.setQueue.apply(mk, a);
                if (p?.then) p.then(
                    () => _ADAM_DEBUG && console.log('[MK-DBG AAC] setQueue resolved'),
                    err => {
                        if (_ADAM_DEBUG) console.log('[MK-DBG AAC] setQueue rejected:', err?.message || err);
                        _aacCloseGate();
                    }
                );
                return p;
            };
            mk.changeToMediaAtIndex = (idx) => {
                if (_ADAM_DEBUG) console.log('[MK-DBG AAC] mk.changeToMediaAtIndex(' + idx + ')');
                const p = _aacMkApiSaved.changeToMediaAtIndex.call(mk, idx);
                if (p?.then) p.then(() => _ADAM_DEBUG && console.log('[MK-DBG AAC] ctmi resolved'),
                                    err => _ADAM_DEBUG && console.log('[MK-DBG AAC] ctmi rejected:', err?.message || err));
                return p;
            };

            // ── Audio element + MK state tracing during CDN gate window ──────────
            const _aacGateAudioEl = getMKAudio();
            const _aacGateEvts = ['pause','play','playing','waiting','stalled','error','emptied','loadstart','canplay','canplaythrough','ended'];
            const _aacGateEvtHandler = (ev) => {
                const el = _aacGateAudioEl;
                if (_ADAM_DEBUG) console.log('[AUDIO-EVT] ' + ev.type + ' paused=' + el?.paused + ' readyState=' + el?.readyState + ' src=' + (el?.src||'').slice(0,60));
            };
            if (_aacGateAudioEl) _aacGateEvts.forEach(t => _aacGateAudioEl.addEventListener(t, _aacGateEvtHandler));
            const _aacGateStateListener = () => _ADAM_DEBUG && console.log('[MK-DBG] playbackStateDidChange → ' + mk.playbackState + ' nowPlaying=' + (mk.nowPlayingItem?.attributes?.name || 'null'));
            mk.addEventListener('playbackStateDidChange', _aacGateStateListener);
            const _aacGateTracingCleanup = () => {
                if (_aacGateAudioEl) _aacGateEvts.forEach(t => _aacGateAudioEl.removeEventListener(t, _aacGateEvtHandler));
                mk.removeEventListener('playbackStateDidChange', _aacGateStateListener);
            };
            if (typeof shared._savedGateTracingCleanup === 'function') shared._savedGateTracingCleanup();
            shared._savedGateTracingCleanup = _aacGateTracingCleanup;

            if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
            // 20s initial timeout; extends to 45s if MK calls setQueue (library auth can be slow).
            shared._externalPlayGateTimer = setTimeout(() => {
                if (_ADAM_DEBUG) console.log('[Adam click] AAC CDN gate reset (safety timeout)');
                _aacCloseGate();
            }, 20000);
            // For MV play buttons inside vertical-video cards: do NOT call setQueue directly.
            // MK's own bubble-phase handler will call mk.setQueue({musicVideo:id, startWith:{id:id}})
            // through our wrapper, which routes it through _aacOwnedGoto → _adamGoto — a single
            // clean transition. Calling setQueue here too causes a double setQueue: MK processes
            // ours first (navigating/firing an old-track NPIDF) and then processes its own through
            // the wrapper, making the NPIDF filter see the old track as spurious and block it.
            const _aacDesc = (_domWalkIsMV && _isVideoId(aacCatalogId))
                ? null  // MV play button: let MK's bubble-phase handler drive via our wrapper
                : aacSetQueueDesc ?? (aacCatalogId ? { song: aacCatalogId } : null);
            if (_aacDesc) {
                // Use the original (not our wrapper) to avoid double-logging for our own call.
                _aacMkApiSaved.setQueue.call(mk, _aacDesc).then(() => _aacMkApiSaved.setQueue && mk.play()).catch(() => {});
            }
            // If no descriptor: gate is open + MK API wrappers installed; MK's own bubble-phase
            // handler will call mk.setQueue or mk.changeToMediaAtIndex — logged by our wrappers.
            return; // handleTrackChange fires on NPIDF; no need for queue-change polling here
        }

        if (shared._vlcMode && _dbgPlaySel) {
            // Guard: if the CDN gate is already open from a previous click, a second
            // click would overwrite _mkApiSaved with already-patched methods, permanently
            // corrupting mk.play/setQueue/changeToMediaAtIndex until page reload.
            console.log('[Adam VLC-GATE] click caught vlc=' + shared._vlcMode + ' saved=' + !!shared._mkApiSaved + ' sel=' + (_dbgPlaySel?.dataset?.testid || _dbgPlaySel?.className?.toString()?.slice(0,30) || '?'));
            // Same MV navigation guard as the AAC path: click-action on any MV card/row is
            // a navigation link pointing to /music-video/ — skip the VLC gate for those.
            if (_dbgPlaySel?.dataset?.testid === 'click-action'
                    && (_dbgPlaySel?.href?.includes('/music-video/')
                        || !!e.target?.closest?.('[class*="vertical-video"]'))) {
                console.log('[Adam VLC-GATE] MV click-action — skipping interceptor, allowing navigation');
                return;
            }
            _cancelNavigation();
            if (shared._mkApiSaved) return;
            // MK's setQueue reuses the existing mkAudio element. It calls:
            //   mkAudio.src = ''  → fine
            //   mkAudio.load()    → BLOCKED by our instance override → Promise hangs, NPIDF never fires
            //   mkAudio.src = CDN → would be blocked by CDN gate too
            // Fix: delete the load override and open the CDN gate so MK can complete setQueue.
            // handleTrackChange reinstalls mkAudio.load for the new track.
            const mkAudioEl = getMKAudio();
            if (mkAudioEl) {
                try { delete mkAudioEl.load; } catch (_) {}
                try { delete mkAudioEl.play; } catch (_) {}
                // Delete the VLC-mode property overrides so MK sees a clean audio element.
                // Root cause: 'paused' override returns false (playing). MK calls audio.pause()
                // as part of its track-change sequence, but the native element is already paused
                // (we never natively played it), so no 'pause' event fires. MK's stop() hangs
                // waiting for that event → setQueue never runs → NPIDF never fires → 20s timeout.
                // Deleting 'paused' exposes native paused=true; MK skips the pause step entirely.
                // Deleting 'currentTime' avoids MK treating VLC's position (e.g. 35s) as the
                // start position of the new track, which could cause a seek into unbuffered data.
                try { delete mkAudioEl.paused; } catch (_) {}
                try { delete mkAudioEl.currentTime; } catch (_) {}
            }
            shared._proxyInstalled = false; // handleTrackChange will reinstall for the new track
            // Stop VLC poll: its timeupdate/playing events confuse MK's audio pipeline
            // while setQueue is resolving the new context (same reason as _adamGoto).
            stopVLCPoll();
            // Try to extract the catalog song ID from the clicked DOM element so the
            // setQueue wrapper can substitute {songs:[catalogId]} for cross-playlist clicks
            // (which otherwise stall on a network fetch for the full playlist).
            shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1;
            try {
                let el = e.target;
                for (let depth = 0; depth < 12 && el; depth++) {
                    // data-id or data-content-id attributes. Library song IDs carry an "a." prefix
                    // (e.g. "a.264849919") — strip it before testing so they aren't silently missed.
                    const did = el.dataset?.id || el.dataset?.contentId || el.dataset?.songId;
                    if (did) {
                        const numId = did.startsWith('a.') ? did.slice(2) : did;
                        if (/^\d{7,12}$/.test(numId)) { shared._pendingExternalClickCatalogId = numId; break; }
                    }
                    // href on anchor containing a numeric song ID
                    if (el.tagName === 'A' && el.href) {
                        const m = el.href.match(/\/(\d{7,12})(?:[/?#]|$)/);
                        if (m) { shared._pendingExternalClickCatalogId = m[1]; break; }
                    }
                    el = el.parentElement;
                }
            } catch (_) {}
            // Capture the queue index of the clicked track at click time — before setQueue
            // reshuffles mk.queue.items. This is the JS equivalent of CURRENT_CONTAINER_INDEX
            // from Android's MediaSession metadata and is the only slot-unique key MusicKit JS
            // exposes. Stored so _vlcGotoById can skip ID resolution entirely when available.
            try {
                const qItems = mk.queue?.items;
                if (qItems?.length && shared._pendingExternalClickCatalogId) {
                    shared._pendingExternalClickQueueIdx = qItems.findIndex(it => _extractItemId(it) === shared._pendingExternalClickCatalogId);
                }
                // One-shot diagnostic: dump all own + hidden properties of a queue item so we
                // can check whether MusicKit surfaces playlistItemPersistentId internally.
                if (_ADAM_DEBUG && qItems?.length && !window._adamQueueItemDumped) {
                    window._adamQueueItemDumped = true;
                    const it = qItems[0];
                    const allKeys = new Set();
                    let proto = it;
                    while (proto && proto !== Object.prototype) {
                        Object.getOwnPropertyNames(proto).forEach(k => allKeys.add(k));
                        proto = Object.getPrototypeOf(proto);
                    }
                    const dump = {};
                    for (const k of allKeys) { try { dump[k] = it[k]; } catch (_) {} }
                    console.log('[Adam queue-item dump]', JSON.stringify(dump, (_, v) => typeof v === 'function' ? '[fn]' : v, 2).slice(0, 4000));
                }
            } catch (_) {}
            // Pre-fetch playlist tracks from the local engine cache so the setQueue
            // wrapper can build a full {songs:[...all]} descriptor without touching
            // Apple's API — same as Android's LibraryItemListPlaybackQueueItemProvider
            // building from a local SQLite snapshot at tap time.
            shared._pendingPlaylistFetch = null;
            let _pendingPlaylistId = null;
            try {
                const m = location.href.match(/\/library\/playlist\/(p\.[A-Za-z0-9]+)/);
                if (m) {
                    _pendingPlaylistId = m[1];
                    shared._pendingPlaylistFetch = _prewarmLibraryPlaylist(_pendingPlaylistId);
                }
            } catch (_) {}
            if (_ADAM_DEBUG) console.log('[Adam click] external play while VLC active — opening CDN gate'
                + ' playbackState=' + mk.playbackState
                + ' adamGotoTarget=' + _adamGotoTarget
                + ' nowPlaying=' + (mk.nowPlayingItem?.attributes?.name || 'null')
                + ' catalogId=' + (shared._pendingExternalClickCatalogId || 'not-found')
                + (_pendingPlaylistId ? ' playlist=' + _pendingPlaylistId + ' (pre-fetching)' : ''));
            shared._allowCDNTransition = true;
            shared._ourBlobUrl = null;

            // ── MK API + audio-element instrumentation during CDN gate window ──────
            shared._mkApiSaved = { play: mk.play, setQueue: mk.setQueue, changeToMediaAtIndex: mk.changeToMediaAtIndex };
            mk.play = (...a) => {
                console.log('[VLC-MK] mk.play() state=' + mk.playbackState);
                const p = shared._mkApiSaved.play.apply(mk, a);
                if (p?.then) p.then(() => console.log('[VLC-MK] mk.play() resolved'), e => console.log('[VLC-MK] mk.play() rejected:', e?.message || e));
                return p;
            };
            mk.setQueue = (...a) => {
                console.log('[VLC-MK] mk.setQueue() args=' + JSON.stringify(a).slice(0,200));
                // setQueue({playlists:[...]}) fetches tracks from Apple's network — this stalls
                // when DNS/network is slow, hanging for >20s and preventing NPIDF from firing.
                // If the target startWith item is already in mk.queue.items, redirect to
                // changeToMediaAtIndex which fires NPIDF synchronously with no network fetch.
                const desc = a[0];
                if (desc?.albums?.length === 1 && desc.albums[0]?.startsWith('l.')) {
                    const original = shared._mkApiSaved.setQueue;
                    return _libraryAlbumGoto(desc, () => _closeCDNGate(mk), () => original.apply(mk, a));
                }

                if (desc?.playlists && desc?.startWith?.id) {
                    const targetId = desc.startWith.id;
                    // Library song IDs carry an "a." or "i." prefix. "a." is a library song ID
                    // with a numeric part; "i." is an opaque library item ID (no numeric form).
                    // Both resolve via the playlist track cache (lid→cid mapping).
                    const isLibraryTrack = typeof targetId === 'string' && (targetId.startsWith('a.') || targetId.startsWith('i.'));
                    if (isLibraryTrack) {
                        const startWithLid = targetId;
                        // Pre-computed numeric catalog ID from DOM extraction or "a." prefix strip.
                        const targetNumId = targetId.startsWith('a.') ? targetId.slice(2) : targetId;
                        const domCatalogId = shared._pendingExternalClickCatalogId ||
                            (/^\d{6,}$/.test(targetNumId) ? targetNumId : null);
                        const fetchPromise = shared._pendingPlaylistFetch
                            ? Promise.race([shared._pendingPlaylistFetch, new Promise(res => setTimeout(() => res(null), 3000))])
                            : Promise.resolve(null);
                        return fetchPromise.then(result => {
                            const tracks = result?.tracks || [];
                            // Filter to catalog songs only (library-only uploads have no catalogId digit string)
                            const catalogIds = tracks
                                .map(t => t.cid)
                                .filter(id => id && /^\d{6,}$/.test(id));
                            if (catalogIds.length > 1) {
                                // Resolve the startWith catalogId: prefer DOM-extracted id, fall back to
                                // lid→cid lookup which handles opaque "i.XXXX" library item IDs.
                                let catalogId = domCatalogId;
                                if (!catalogId && startWithLid) {
                                    const match = tracks.find(t => t.lid === startWithLid || t.lid === startWithLid.replace(/^[a-z]\./, ''));
                                    catalogId = match?.cid ?? null;
                                }
                                // Local cache hit — build songs descriptor without touching Apple's CDN setQueue.
                                if (_ADAM_DEBUG) console.log('[MK-DBG] setQueue → local cache: ' + catalogIds.length + ' tracks, startWith=' + catalogId);
                                const pDesc = {songs: catalogIds};
                                if (catalogId && catalogIds.includes(catalogId)) pDesc.startWith = {id: catalogId};
                                const p = shared._mkApiSaved.setQueue.call(mk, pDesc);
                                if (p?.then) p.then(() => _ADAM_DEBUG && console.log('[MK-DBG] local cache resolved'), e2 => _ADAM_DEBUG && console.log('[MK-DBG] local cache rejected:', e2?.message || String(e2)));
                                return p;
                            }
                            // Cache cold (DB empty + engine live-fetch failed/DRM not available).
                            // Fall through to Apple's setQueue({playlists:[...]}) — slow but reliable.
                            // ctmi is NOT used here: the CDN gate is open only during VLC mode where
                            // the audio element is synthetic (paused=true, no src). ctmi's stop→load
                            // sequence hangs waiting for element events that never fire → 20s timeout.
                            if (_ADAM_DEBUG) console.log('[MK-DBG] setQueue → passthrough (cache cold) startWithLid=' + startWithLid);
                            const p = shared._mkApiSaved.setQueue.apply(mk, a);
                            if (p?.then) p.then(() => _ADAM_DEBUG && console.log('[MK-DBG] passthrough resolved'), e2 => _ADAM_DEBUG && console.log('[MK-DBG] passthrough rejected:', e2?.message || String(e2)));
                            return p;
                        });
                    }
                }
                // Helper: find catalogId in session containers or add from mk.queue, then _adamGoto.
                // _adamGoto is the ONLY safe path in VLC mode — it stops the poll, tears down
                // audio element overrides, and clears _vlcMode before calling changeToMediaAtIndex.
                // Bare ctmi calls skip that teardown and fail silently.
                const _vlcGotoById = (id) => {
                    // Fast path: click-time queue index. This is the JS equivalent of
                    // CURRENT_CONTAINER_INDEX (Android MediaSession) — the only slot-unique
                    // key MusicKit JS exposes, unambiguous even for duplicate tracks.
                    if (shared._pendingExternalClickQueueIdx >= 0 && id) {
                        const mkQ     = mk.queue?.items;
                        const slotIt  = mkQ?.[shared._pendingExternalClickQueueIdx];
                        if (slotIt && _extractItemId(slotIt) === id) {
                            const ci  = shared._sessionContainerIdx;
                            const cur = shared._sessionContainers[ci];
                            if (cur) {
                                if (!cur.items.includes(id)) cur.items.push(id);
                                const ii = cur.items.indexOf(id);
                                console.log('[Adam VLC] → _adamGoto(' + ci + ',' + ii + ') id=' + id + ' via click-idx=' + shared._pendingExternalClickQueueIdx);
                                _adamGoto(ci, ii).catch(() => {});
                                return true;
                            }
                        }
                    }
                    // Fallback: search all session containers by ID
                    for (let c = 0; c < shared._sessionContainers.length; c++) {
                        const ii = (shared._sessionContainers[c]?.items ?? []).indexOf(id);
                        if (ii >= 0) {
                            console.log('[Adam VLC] → _adamGoto(' + c + ',' + ii + ') id=' + id);
                            _adamGoto(c, ii).catch(() => {});
                            return true;
                        }
                    }
                    // Not in any container — add from mk.queue.items then navigate
                    const mkQ2 = mk.queue?.items;
                    const ci   = shared._sessionContainerIdx;
                    const cur  = shared._sessionContainers[ci];
                    if (cur && mkQ2?.length && mkQ2.findIndex(it => _extractItemId(it) === id) >= 0) {
                        if (!cur.items.includes(id)) cur.items.push(id);
                        const ii = cur.items.indexOf(id);
                        console.log('[Adam VLC] → _adamGoto(' + ci + ',' + ii + ') id=' + id + ' (added to container)');
                        _adamGoto(ci, ii).catch(() => {});
                        return true;
                    }
                    return false;
                };

                // URL-based descriptor: {url, startWith:{id}} — catalog album/playlist click.
                if (desc?.url && desc?.startWith?.id) {
                    const startId = _normalizeStartId(desc);
                    if (startId) {
                        if (_vlcGotoById(startId)) return;
                        console.log('[Adam VLC] url-setQueue → passthrough (not in queue, id=' + startId + ')');
                    }
                }
                // Any other descriptor (albums, songs, stationId) — use click-time DOM ID.
                const clickId = shared._pendingExternalClickCatalogId;
                if (clickId) {
                    if (_vlcGotoById(clickId)) return;
                    console.log('[Adam VLC] setQueue(' + Object.keys(desc ?? {}).join('/') + ') → passthrough (id=' + clickId + ' not in queue)');
                }
                // Can't resolve to a specific track. Tear VLC down BEFORE letting MK run
                // setQueue — otherwise VLC keeps playing while MK rebuilds the queue,
                // corrupting the container index mapping and causing wrong-track navigation.
                // After teardown, handleTrackChange re-enters lossless mode on next NPIDF.
                console.log('[Adam VLC] passthrough with teardown — handing off to MK');
                const _origSQ = shared._mkApiSaved.setQueue;
                if (shared._externalPlayGateTimer) { clearTimeout(shared._externalPlayGateTimer); shared._externalPlayGateTimer = null; }
                stopVLCPoll();
                unbridgeDuration();
                // Stop VLC subprocess immediately so it doesn't compete with MK's incoming media.
                // Awaited below, before MK's setQueue runs, so VLC is silent when MK's media starts.
                const _vlcStopped = leaveLossless({
                    live: true, nextMode: 'aac',
                    stop: () => fetch(ENGINE + '/api/v1/vlc/stop', { method: 'POST' }),
                }).then(r => { if (r.ok) shared._vlcLive = false; });
                deleteSession(shared._sessionId);
                shared._sessionId = null; shared._currentAssetId = null; shared._durationSec = 0;
                showQualityBadge(null);
                shared._vlcMode = false;
                const _ae = document.getElementById('apple-music-player');
                if (_ae) {
                    for (const _p of ['load','paused','currentTime','volume','muted','pause','play']) {
                        try { delete _ae[_p]; } catch (_) {}
                    }
                    // Stop VLC audio from competing with MK's incoming media
                    try { _ae.pause(); _ae.src = ''; _ae.load(); } catch (_) {}
                }
                mk.play                = shared._mkApiSaved.play;
                mk.setQueue            = shared._mkApiSaved.setQueue;
                mk.changeToMediaAtIndex = shared._mkApiSaved.changeToMediaAtIndex;
                shared._mkApiSaved            = null;
                shared._allowCDNTransition    = false;
                shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1;
                return _vlcStopped.then(() => _origSQ.apply(mk, a));
            };
            mk.changeToMediaAtIndex = (idx) => {
                console.log('[VLC-MK] mk.changeToMediaAtIndex(' + idx + ')');
                const p = shared._mkApiSaved.changeToMediaAtIndex.call(mk, idx);
                if (p?.then) p.then(() => console.log('[VLC-MK] ctmi(' + idx + ') resolved'), e => console.log('[VLC-MK] ctmi(' + idx + ') rejected:', e?.message || e));
                return p;
            };
            // Trace audio element events in the gate window so we can see MK's internal flow.
            const _gateAudioEl = getMKAudio();
            const _gateEvts = ['pause','play','playing','waiting','stalled','error','emptied','loadstart','canplay','canplaythrough','ended'];
            const _gateEvtHandler = (ev) => {
                const el = _gateAudioEl;
                if (_ADAM_DEBUG) console.log('[AUDIO-EVT] ' + ev.type + ' paused=' + el?.paused + ' readyState=' + el?.readyState + ' src=' + (el?.src||'').slice(0,60));
            };
            if (_gateAudioEl) _gateEvts.forEach(t => _gateAudioEl.addEventListener(t, _gateEvtHandler));
            const _gateStateListener = () => _ADAM_DEBUG && console.log('[MK-DBG] playbackStateDidChange → ' + mk.playbackState + ' nowPlaying=' + (mk.nowPlayingItem?.attributes?.name || 'null'));
            mk.addEventListener('playbackStateDidChange', _gateStateListener);
            // Cleanup: call this when the gate closes (success or timeout).
            const _gateTracingCleanup = () => {
                if (_gateAudioEl) _gateEvts.forEach(t => _gateAudioEl.removeEventListener(t, _gateEvtHandler));
                mk.removeEventListener('playbackStateDidChange', _gateStateListener);
            };
            if (typeof shared._savedGateTracingCleanup === 'function') shared._savedGateTracingCleanup();
            shared._savedGateTracingCleanup = _gateTracingCleanup;

            if (shared._externalPlayGateTimer) clearTimeout(shared._externalPlayGateTimer);
            shared._externalPlayGateTimer = setTimeout(() => {
                // No track change happened — restore VLC state and close gate.
                if (shared._mkApiSaved) { mk.play = shared._mkApiSaved.play; mk.setQueue = shared._mkApiSaved.setQueue; mk.changeToMediaAtIndex = shared._mkApiSaved.changeToMediaAtIndex; shared._mkApiSaved = null; }
                if (shared._savedGateTracingCleanup) { shared._savedGateTracingCleanup(); shared._savedGateTracingCleanup = null; }
                shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1;
                shared._pendingPlaylistFetch = null;
                const el = getMKAudio();
                if (el && shared._vlcMode) {
                    el.load = () => {};
                    // Restore the property overrides torn down above.
                    Object.defineProperty(el, 'paused', { get: () => shared._vlcPaused, configurable: true });
                    Object.defineProperty(el, 'currentTime', { get: () => shared._vlcPosMs / 1000, set: () => {}, configurable: true });
                    startVLCPoll(el);
                }
                shared._allowCDNTransition = false;
                shared._externalPlayGateTimer = null;
                if (_ADAM_DEBUG) console.log('[Adam click] CDN gate reset (safety timeout)');
            }, 20000);
        }

        const PS = window.MusicKit?.PlaybackStates;
        // Only intercept during active playback. Other states use setQueue/changeToMediaAtIndex
        // which fires nowPlayingItemDidChange directly — no interception needed.
        if (mk.playbackState !== PS?.playing && mk.playbackState !== PS?.paused) return;

        const pos      = mk.queue?.position ?? 0;
        const snapNext = _qId(mk.queue?.items?.[pos + 1]);
        const snapNow  = _qId(mk.nowPlayingItem);

        let done = false;

        // Called once — either by a queue event or the 200ms fallback, never both.
        const check = (itemChangeFired) => {
            if (done) return;
            done = true;
            mk.removeEventListener('queueItemsDidChange', onQueue);
            mk.removeEventListener('queueDidChange',      onQueue);
            mk.removeEventListener('nowPlayingItemDidChange', onItem);

            if (itemChangeFired) return; // MK handled it; our main listener fires handleTrackChange.

            const curPos = mk.queue?.position ?? 0;
            if (curPos !== pos) return; // position already advanced (context switch)

            // Guard pos=0 context switch: queue.items[0] updates before nowPlayingItemDidChange.
            if ((_qId(mk.queue?.items?.[curPos]) ?? null) !== snapNow) return;

            const newNext = _qId(mk.queue?.items?.[curPos + 1]);
            if (newNext && newNext !== snapNext) {
                // MK inserted the clicked track at the next queue position (common for
                // same-playlist non-linear clicks). Find it in the session containers so
                // we can jump directly rather than advancing by one via _adamNext.
                const ci = shared._sessionContainerIdx;
                const cur2 = shared._sessionContainers[ci];
                const intraIdx = cur2 ? cur2.items.indexOf(newNext) : -1;
                if (intraIdx >= 0 && intraIdx !== shared._sessionItemIdx + 1) {
                    console.log('[adam] track-click: non-linear same-playlist jump to ci=', ci, 'ii=', intraIdx);
                    _adamGoto(ci, intraIdx).catch(() => {});
                } else {
                    console.log('[adam] track-click: inserted at next, calling _adamNext');
                    _adamNext(true).catch(() => {});
                }
            }
        };

        const onItem  = () => check(true);
        const onQueue = () => check(false);

        mk.addEventListener('nowPlayingItemDidChange', onItem,  { once: true });
        mk.addEventListener('queueItemsDidChange',     onQueue, { once: true });
        mk.addEventListener('queueDidChange',          onQueue, { once: true });
        setTimeout(() => check(false), 200);
    }, true);

    setupQueueHistory(mk); // async; fire-and-forget: loads history, then enables listener + inject
    _resumeSetup(mk);      // async; fire-and-forget: install save hooks + offer resume chip
    _discordSetup(mk);     // async; fire-and-forget: install Discord Rich Presence hooks
    _scrobbleSetup();      // async; fire-and-forget: load Last.fm + ListenBrainz status
    _deepLinkSetup(mk);    // install adam:open / music.apple.com URL handler
    _authStateSetup(mk);   // tell the main process when the user signs in or out (theme depends on it)
    _scSetup();            // async; fire-and-forget: load Sound Check enabled state
    _xfSetup();            // async; fire-and-forget: load crossfade duration
    _hotkeysSetup();       // async; fire-and-forget: install in-app media hotkeys
    _installHoverPrewarm(); // hover → pre-warm DRM+HLS so external clicks are instant

    // Queue edits may publish several events in one drag operation.
    mk.addEventListener('queueItemsDidChange', _scheduleOwnedQueueSync);
    mk.addEventListener('queueDidChange', _scheduleOwnedQueueSync);

    // True for the whole lifetime of one NPIDF handler run (including its own internal polling for a
    // settled item, well before handleTrackChange sets _currentAssetId). The playbackStateDidChange
    // fallback below only has _currentAssetId to tell a real-but-slow NPIDF from a missing one; without
    // this flag it mistakes "still processing" for "never fired" and calls handleTrackChange a second
    // time for the same track, opening a duplicate engine session (confirmed from a hardware log: two
    // concurrent /api/v1/audio GETs for the same asset ~1s apart).
    let _npidfInFlight = false;

    let trackEventRevision = 0;
    let trackChangePending = Promise.resolve(true);
    mk.addEventListener('nowPlayingItemDidChange', async () => {
        const eventRevision = ++trackEventRevision;
        const navigationRevision = _adamNavRevision;
        const externalPlay = shared._allowCDNTransition;
        console.log('[NPIDF] fired item=' + (mk.nowPlayingItem?.attributes?.name || 'null') + ' allowCDN=' + shared._allowCDNTransition + ' adamGotoTarget=' + _adamGotoTarget);
        _npidfInFlight = true;
        try {
            await _npidfHandler(eventRevision, navigationRevision, externalPlay);
        } finally {
            _npidfInFlight = false;
        }
    });
    async function _npidfHandler(eventRevision, navigationRevision, externalPlay) {
        // During a controlled _adamGoto transition, filter out spurious NPIDFs.
        // setQueue fires a null NPIDF (item === null) that must be fully suppressed —
        // if we let it through, _clearAdvancing() releases the lock early and
        // _adamNavInternal is consumed before the real NPIDF arrives from ctmi().
        // Spurious non-null NPIDFs (old track, different ID) are also dropped.
        if (_adamGotoTarget !== null) {
            const item = mk.nowPlayingItem;
            if (!item) return; // null NPIDF from setQueue — suppress entirely, wait for ctmi NPIDF
            // Normalize IDs: _extractItemId strips the "a." library prefix so library
            // track IDs ("a.1880097631" → "1880097631") compare correctly against
            // _adamGotoTargetId which is always stored without the prefix.
            const itemId = _extractItemId(item);
            const targetItem = mk.queue?.items?.[_adamGotoTarget];
            // Prefer the stored target ID over queue.items lookup: after setQueue()
            // MK's queue.items[0] is the queue head (not the startWith target), so the
            // lookup would match the wrong track and accept a spurious NPIDF early.
            const targetId = _adamGotoTargetId || _extractItemId(targetItem);
            if (targetId && itemId !== targetId) {
                // Spurious NPIDF for the wrong track during transition — drop it.
                console.log('[Adam] NPIDF filtered: spurious event for', item?.attributes?.name, '(advancing to idx', _adamGotoTarget, 'target id', targetId, ')');
                // If the external play gate is still open, MK will route the wrong track.
                // Close the gate and retry navigation so the correct track plays.
                if (shared._allowCDNTransition || shared._mkApiSaved) {
                    if (shared._mkApiSaved) {
                        mk.play = shared._mkApiSaved.play;
                        mk.setQueue = shared._mkApiSaved.setQueue;
                        mk.changeToMediaAtIndex = shared._mkApiSaved.changeToMediaAtIndex;
                        if (typeof shared._savedGateTracingCleanup === 'function') { shared._savedGateTracingCleanup(); shared._savedGateTracingCleanup = null; }
                        shared._mkApiSaved = null;
                    }
                    shared._allowCDNTransition = false;
                    clearTimeout(shared._externalPlayGateTimer); shared._externalPlayGateTimer = null;
                    if (shared._adamPendingCI >= 0) {
                        const retry = [shared._adamPendingCI, shared._adamPendingII];
                        if (_adamAdvancing && shared._currentAssetId !== targetId) {
                            // No decoder owns this target yet. Invalidate the blocked cold-start
                            // command and retry through the existing serialized navigation path.
                            ++_adamNavRevision;
                            _adamQueuedGoto ??= retry;
                            _clearAdvancing();
                        } else if (!_adamAdvancing) {
                            setTimeout(() => _adamGoto(...retry), 250);
                        }
                    }
                }
                return;
            }
            // Do not allow the missing-event watchdog to tear down an opening decoder.
            clearTimeout(_adamAdvancingTimer);
            _adamAdvancingTimer = null;
            _adamGotoTarget = null; _adamGotoTargetId = null; shared._adamInGotoTransition = false; shared._adamTransitioning = false;
        }
        // MK briefly fires null during queue transitions. Poll up to 250 ms for the
        // item to settle so handleTrackChange always sees a real item, and MPRIS
        // never gets a spurious Stopped between tracks.
        let item = mk.nowPlayingItem;
        if (!item) {
            for (let i = 0; i < 5; i++) {
                await new Promise(r => setTimeout(r, 50));
                if (eventRevision !== trackEventRevision) return;
                item = mk.nowPlayingItem;
                if (item) break;
            }
        }
        // Close the VLC CDN gate when a real track NPIDF arrives. Doing it here (after
        // the item poll) rather than in check(true) avoids restoring mk.play to the VLC
        // override during the null NPIDF window — which would otherwise cause MK to resume
        // the old track via vlc/resume before the real NPIDF fires.
        if (shared._mkApiSaved && item) {
            clearTimeout(shared._externalPlayGateTimer); shared._externalPlayGateTimer = null;
            mk.play = shared._mkApiSaved.play; mk.setQueue = shared._mkApiSaved.setQueue;
            mk.changeToMediaAtIndex = shared._mkApiSaved.changeToMediaAtIndex; shared._mkApiSaved = null;
            if (typeof shared._savedGateTracingCleanup === 'function') { shared._savedGateTracingCleanup(); shared._savedGateTracingCleanup = null; }
            shared._pendingExternalClickCatalogId = null; shared._pendingExternalClickQueueIdx = -1; shared._pendingPlaylistFetch = null;
            shared._allowCDNTransition = false;
        }
        // Maintain session container state so next/prev navigate correctly.
        const wasInternal = shared._adamNavInternal;
        shared._adamNavInternal = false;
        if (item) {
            const songId = _extractItemId(item);
            if (wasInternal && shared._adamPendingCI >= 0) {
                // Internal navigation (_adamGoto): apply the pre-computed coordinates.
                shared._sessionContainerIdx = shared._adamPendingCI;
                shared._sessionItemIdx      = shared._adamPendingII;
                shared._adamPendingCI = -1;
                shared._adamPendingII = -1;
            } else if (songId) {
                // External NPIDF (user clicked a new playlist/album, or MK auto-advanced AAC).
                const cur = shared._sessionContainers[shared._sessionContainerIdx];
                if (cur && cur.items[shared._sessionItemIdx] === songId) {
                    // Same track (repeat-one, restart) — no change.
                } else if (cur && cur.items[shared._sessionItemIdx + 1] === songId) {
                    // Auto-advance within the current container (MK-driven for AAC).
                    shared._sessionItemIdx++;
                } else {
                    // Check if the new track is elsewhere in the current container
                    // (user clicked track 7 while at track 2 in the same playlist).
                    const intraIdx = cur ? cur.items.indexOf(songId) : -1;
                    if (intraIdx >= 0) {
                        // Intra-container non-linear jump (user clicked track 7 while at track 2).
                        shared._sessionItemIdx = intraIdx;
                    } else {
                        // Search previously visited containers (most-recent first) before creating
                        // a new one — inter-playlist returns (A→B→A) should reactivate the original
                        // container rather than accumulating duplicates.
                        let interIdx = -1;
                        let interCI  = -1;
                        for (let ci = shared._sessionContainers.length - 1; ci >= 0; ci--) {
                            if (ci === shared._sessionContainerIdx) continue;
                            const idx = shared._sessionContainers[ci].items.indexOf(songId);
                            if (idx >= 0) { interCI = ci; interIdx = idx; break; }
                        }
                        if (interCI >= 0) {
                            // Return to a previously visited container.
                            shared._sessionContainerIdx = interCI;
                            shared._sessionItemIdx      = interIdx;
                        } else {
                            const mkItems2 = mk.queue?.items ?? [];
                            const mkPos2   = mk.queue?.position ?? 0;
                            const newIds   = mkItems2.map(_extractItemId).filter(Boolean);
                            if (newIds.length) {
                                // If every item we already know about appears in the new MK queue,
                                // this is the same playlist with lazy-loaded tracks now visible —
                                // extend the current container in place rather than creating a duplicate.
                                const curItems  = cur?.items ?? [];
                                const newIdsSet = new Set(newIds);
                                const sameCtx   = curItems.length >= 2 &&
                                    curItems.every(id => newIdsSet.has(id));
                                if (sameCtx) {
                                    const curSet = new Set(curItems);
                                    for (const id of newIds) {
                                        if (!curSet.has(id)) { cur.items.push(id); curSet.add(id); }
                                    }
                                    shared._sessionItemIdx = cur.items.indexOf(songId);
                                } else {
                                    // Genuinely new play context.
                                    shared._sessionContainers.push({ items: newIds });
                                    shared._sessionContainerIdx = shared._sessionContainers.length - 1;
                                    shared._sessionItemIdx      = mkPos2;
                                }
                            }
                        }
                    }
                }
            }

        }
        // Duplicate notifications (including library/favorite refreshes) must not restart the decoder.
        if (wasInternal || externalPlay || _extractItemId(item) !== shared._currentAssetId) trackChangePending = handleTrackChange(mk);
        const ready = await trackChangePending;
        if (eventRevision !== trackEventRevision) return;
        if (ready === false) {
            // A failed target cannot settle MusicKit's command; release queued user skips now.
            if (navigationRevision === _adamNavRevision) ++_adamNavRevision;
            _clearAdvancing();
            _updateTransportButtons();
            sendMprisStatus('Stopped');
            return;
        }
        _adamReadyRevision = navigationRevision;
        if (_adamCommandRevision === navigationRevision) _clearAdvancing();
        else if (_adamAdvancing && navigationRevision === _adamNavRevision) {
            // The decoder is ready even if MusicKit's intercepted command is still pending.
            _adamAdvancingTimer ??= setTimeout(() => {
                if (navigationRevision === _adamNavRevision) _clearAdvancing();
            }, 6000);
        }
        _syncOwnedQueue('track');
        _scheduleOwnedQueueSync();
        _updateTransportButtons();
        // Signal queue context to the prefetch scheduler.
        window._adamSmartCache?.onTrackChange(mk);
        if (item) {
            const id = item.id ?? item.playParams?.id ?? item.attributes?.playParams?.id;
            window._adamSmartCache?.recordPlay(id);
            sendMprisMetadata(item);
        } else {
            sendMprisStatus('Stopped');
        }
    }

    let trackFallbackTimer;
    mk.addEventListener('playbackStateDidChange', () => {
        const PS = window.MusicKit?.PlaybackStates;
        console.log(`[Adam Engine] state=${mk.playbackState} (playing=${PS?.playing})`);

        // MusicKit can enter loading/playing without emitting nowPlayingItemDidChange (a programmatic queue change
        // while CDN playback is gated). Wait for the ordinary event first, then start only a still-unhandled item
        // (from PR #1).
        clearTimeout(trackFallbackTimer);
        if (mk.playbackState === PS?.loading || mk.playbackState === PS?.playing) {
            trackFallbackTimer = setTimeout(() => {
                const item = mk.nowPlayingItem;
                const id = _extractItemId(item);
                if (!id || String(id) === String(shared._currentAssetId) || String(id) === String(shared._directPlayAdamId)) return;
                if (_npidfInFlight) return; // a real NPIDF is already being processed for this change — not missing, just slow
                if (item === shared._htcSkippedItem) return; // handleTrackChange already declined it
                if (mk.playbackState !== PS?.loading && mk.playbackState !== PS?.playing) return;
                console.warn('[Adam Engine] recovering missing track-change event');
                handleTrackChange(mk).catch(e => console.warn('[Adam Engine] track recovery:', e.message));
            }, 300);
        }

        // Long pause: make sure the open session survived, and reopen the track at its position if it did not.
        if (mk.playbackState === PS?.paused) shared._lastPauseAt = Date.now();
        if (mk.playbackState === PS?.playing) {
            const pausedFor = shared._lastPauseAt ? Date.now() - shared._lastPauseAt : 0;
            shared._lastPauseAt = 0;
            const check = pausedFor > _LONG_PAUSE_MS ? _touchSession() : Promise.resolve();
            check.then(() => {
                if (_sessionLost && _sessionLost.sessionId === shared._sessionId) _reopenCurrentTrack(_sessionLost.positionSec);
            });
        }

        // Sync MPRIS status.
        const s = mk.playbackState;
        if (s === PS?.playing) {
            // In VLC mode, skip 'Playing' until VLC has actually reported a valid
            // position (_vlcPosMs > 0). This prevents MPRIS showing "Playing" during
            // track pre-warming when VLC is still in "opening" state. The poll
            // dispatches a 'playing' event (triggering this listener again) once VLC
            // actually transitions to playing with posMs > 0.
            if (!shared._vlcMode || shared._vlcPosMs > 0) sendMprisStatus('Playing', { isResume: shared._vlcPaused });
        } else if (s === PS?.paused) {
            sendMprisStatus('Paused');
        } else if (s === PS?.stopped || s === PS?.none) {
            sendMprisStatus('Stopped');
        }

        if (!shared._vlcMode) return;
        // Sync MK's authoritative playback state to VLC.  MK is the source of truth
        // here — the user clicked play or pause and MK has already committed the
        // transition.  MK's play button click does NOT always call audio.play() (it
        // has its own internal AudioPlayer path), so this listener is more reliable
        // than intercepting audio.play() for user-initiated resumes.
        if (s === PS?.playing) {
            // mk.play() already sent resume and cleared _vlcPaused; skip duplicate fetch.
            if (shared._vlcRestart) {
                _requestVLCTransport(false); // the track failed for good: opens it again
            } else if (shared._vlcPaused) {
                console.log('[Adam VLC] playbackStateDidChange → playing → resume');
                shared._vlcPaused = false;
                fetch(`${ENGINE}/api/v1/vlc/resume`, { method: 'POST' }).catch(() => {});
            }
        } else if (s === PS?.paused) {
            console.log('[Adam VLC] playbackStateDidChange → paused → pause');
            shared._vlcPaused = true;
            fetch(`${ENGINE}/api/v1/vlc/pause`, { method: 'POST' }).catch(() => {});
        }
    });

    // Initialise smart cache: navigation observer + startup warm.
    const cache = window._adamSmartCache;
    if (cache) {
        cache.observeNavigation(() => mk);
        cache.warmOnStartup(mk);
    }

    if (mk.nowPlayingItem) handleTrackChange(mk);
}

// Load-time statements, run by engine-playback.js in their original order.
export function initSetup() {
    setup().catch(e => console.error('[Adam Engine] setup:', e));
}
