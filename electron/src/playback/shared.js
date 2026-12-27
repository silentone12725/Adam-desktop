// Page state that more than one module reassigns (an imported `let` cannot be assigned).
export const shared = {
    // Updated by renderer-sent status changes; the authoritative VLC poll can
    // repair a missed MusicKit state event once real audio playback is observed.
    _rendererMprisStatus: null,
    _onAccountSignedIn: null, // set by the open Settings dialog to refresh itself
    _accountNote: null, // { text, error } shown once under the account row after a sign-out
    _credentialChallengeShown: false, // a credentials challenge is on screen: Settings is opened once for it
    // ── Native handles ─────────────────────────────────────────────────────────────

    _nativeSrcSet: null, // saved by blockAppleCDN() for our own src writes
    _nativeCTSet: null, // native currentTime setter — used by MSE seek to fire 'seeking'
    _nativePlay: null, // saved when play() proxy is installed on the element
    _ourBlobUrl: null, // current blob URL we own; blocks MK from replacing it
    _allowCDNTransition: false, // temporarily lifted during changeToMediaAtIndex so MK can settle NPIDF
    _externalPlayGateTimer: null, // safety reset timer for _allowCDNTransition
    _adamInGotoTransition: false, // true from _adamGoto call until target NPIDF fires; blocks MK blob URLs
    _mkApiSaved: null, // saved MK API methods during external-play gate window (VLC path)
    _savedAacApiRestore: null, // restore fn for AAC-path MK API wrappers (setQueue/ctmi)
    _savedGateTracingCleanup: null, // cleanup fn for audio/MK event tracing added during gate
    _pendingExternalClickCatalogId: null, // catalog song ID extracted from DOM at click time
    _pendingExternalClickQueueIdx: -1, // mk.queue.items index of clicked track at click time
    _pendingPlaylistFetch: null, // Promise<API response> started at click time for cross-playlist queue rebuild
    _directPlayAdamId: null, // adamId currently being played via _triggerDirectPlay (pre-NPIDF fast path)
    _directPlayGen: 0, // _generation value when _triggerDirectPlay started; guards early-return against stale NPIDF
    _directPlayPromise: null, // in-flight _triggerDirectPlay promise; setQueue wrapper awaits this before calling MK's setQueue
    // _adamNext lives inside setup() (it closes over mk and _mkOrigSkipToNext), but the VLC,
    // MV and MSE ended-handlers are top-level and can't see it. setup() publishes it here.
    _adamNextRef: null, // set by setup(); null until MusicKit is ready
    _adamPrevRef: null, // set by setup(); null until MusicKit is ready
    // ── VLC state ─────────────────────────────────────────────────────────────────

    _vlcMode: false, // true when VLC is handling playback (MSE bypassed)
    _vlcPosMs: 0, // last polled VLC position (frozen during seek)
    _vlcPaused: false, // virtual paused state (overrides audio.paused in VLC mode)
    // Mixer follow, transport controller, poll generation and EOF tolerance below are adapted from PR #1 (https://github.com/silentone12725/apple-music-linux/pull/1).
    _vlcSyncVolume: null, // current track UI follows external mixer changes
    _adamTransitioning: false, // true during _adamGoto (set before setQueue, cleared after NPIDF)
    // ── Session queue ─────────────────────────────────────────────────────────────
    // The session queue is a list of containers. Each container is one play context
    // (album, playlist, single) represented as an ordered array of song IDs.
    // next/prev traverse within the current container first, then cross into adjacent
    // containers. repeat-all loops only the current container — matching Android.
    // Cross-container prev gives history navigation Android doesn't have.
    _sessionContainers: [], // [{items:[songId,...]}, ...]
    _sessionContainerIdx: -1, // which container is active (-1 = nothing yet)
    _sessionItemIdx: -1, // position within current container
    _adamNavInternal: false, // true when NPIDF is expected from our _adamGoto call
    _adamPendingCI: -1, // container index to apply in NPIDF (set by _adamGoto)
    _adamPendingII: -1, // item index to apply in NPIDF
    // Transport intent is serialised so a command for an old track never reaches its replacement (PR #1).
    _syncVLCControls: undefined,
    _pendingVLCIntent: null,
    _vlcSeekRevision: 0,
    _vlcPollGeneration: 0, // invalidates status replies after stop/skip
    _vlcPollTimer: null, // setInterval handle
    _vlcSeekTimer: null, // debounce: actual VLC seek fires after scrubbing stops
    _vlcSeekFrozen: false, // true during scrub → poll won't overwrite _vlcPosMs
    _vlcSeekOffsetMs: 0, // song-position base of current VLC HTTP stream (ms)
    _vlcOverrunLogged: false, // the 'audio is longer than reported' line is logged once per track
    _vlcSourceEof: false, // engine: the source ended cleanly, so an 'ended' state is the real end of the data
    _vlcRestart: null, // after a lossless track failed for good: what Play does instead of resuming
    _vlcSourceFailed: false, // engine: reading the source failed, so an end is never the real end
    _vlcRetryCount: 0, // premature-end retries for current track (reset on track change)
    _vlcPrevState: null, // last VLC state seen by the poll (null forces re-emit after seek)
    _vlcLoading: false, // true from VLC.Load until VLC first enters 'playing' state
    _seekBurstLog: 0, // ticks remaining in post-seek burst logging window
    _vlcPostSeek: false, // true after seek fires, clears on next 'playing' tick
    _vlcWasPlaying: false, // playback state captured at seek initiation
    _vlcSeekTargetMs: 0, // requested seek position; used in burst logs to show Δ from actual
    _vlcErrCount: 0, // consecutive poll fetch errors (reset on track change)
    _vlcTickCount: 0, // poll ticks since session start (for MPRIS every 4 ticks)
    _vlcLengthSet: false, // true once VLC has reported a valid lengthMs for this track
    _vlcFetching: false, // prevents overlapping poll fetches
    // ── Gapless ALAC pre-warm ─────────────────────────────────────────────────────
    _nextAlacSession: null, // { adamId, sess } — pre-warmed session for the next ALAC track
    _nextAlacTried: false, // prevents re-triggering within the same track
    // ── Gapless AAC pre-warm ──────────────────────────────────────────────────────
    _nextAacSession: null, // { adamId, sess } — pre-warmed session for the next AAC track
    _nextAacTried: false, // prevents re-triggering within the same track
    _nextAlacRetries: 0, // retry attempts so far for current track (max 3)
    // ── Gapless MV pre-warm ───────────────────────────────────────────────────────
    _nextMvSession: null, // { adamId, sess } — pre-warmed session for the next MV track
    _nextMvTried: false, // prevents re-triggering within the same track
    // Gapless AAC stream pre-open: during the current track's tail, open the next
    // track's audio stream fetch so its TTFB is paid before 'ended' fires. The
    // pre-warmed *session* skips the /api/v1/playback POST; this skips the audio
    // GET's connect+TTFB, closing the remaining audible gap on auto-advance.
    _nextAacStreamResp: null, // { sessionId, resp, ctrl } — pre-opened audio Response
    // ── MSE state (AAC-only path) ─────────────────────────────────────────────────

    _seekable: false,
    _seekTarget: undefined,
    _seekFetchCtrl: null,
    _pipeCtrl: null,
    _activeSb: null,
    _activeMs: null,
    _activeStreamBase: '',
    _ourSeekPending: false,
    _ourSeekTarget: undefined,
    _streamComplete: false,
    _chunkCache: null,
    _msePaused: false, // true while user has manually paused in MSE mode
    // Active MV control surface — set while an MV session is live so that
    // global interceptors (mk.play/pause, mk.seekToTime, MPRIS) drive the right clock.
    _activeMvControls: null,
    _vlcLive: false, // libvlc may be playing: set when a track starts on the ALAC path, cleared once stopped
    // Last completed MSE session — kept alive until new track's MSE takes over so
    // the user can seek within the just-ended track before the next one loads.
    _prevMs: null,
    _prevSb: null,
    // ── Queue snapshot (for auto-advance detection) ───────────────────────────────
    // Saved after every nowPlayingItemDidChange so queueDidChange can compare
    // old vs new state to distinguish "play next" insertions from "play now" replacements.


    // ── Engine capability snapshot (from SSE) ─────────────────────────────────────

    _engineCaps: { lossless: false, atmos: false },
    _streamingQuality: 'lossless', // 'high-quality' | 'lossless' | 'hi-res-lossless'
    _downloadsQuality: 'lossless', // same options, applied to export requests
    _losslessWaitDone: false, // true after waitForLossless has timed out once — skip future waits
    _snapshotEventId: -1, // SSE meta.id of the last engine.snapshot — drm events older than this are stale replays
    // ── Play proxy (instance-level, installed lazily on first track change) ────────

    _proxyInstalled: false,
    // ── Session state ─────────────────────────────────────────────────────────────

    _sessionId: null,
    _currentAssetId: null,
    _durationSec: 0,
    // Audio analysis for the current track (null = not yet fetched or unavailable).
    // Populated asynchronously after session open; used to refine gapless/crossfade timing.
    _audioAnalysis: null,
    _abortCtrl: null, // session-level abort — killed on track change
    _generation: 0,
    _htcSkippedItem: null, // item saved when _htcConfirmDirectPlay skips handleTrackChange
    _videoCodec: null, // HLS CODECS= for the video track (MV sessions only)
    _mvGateOpen: true, // false while MV A/V gate is pending; blocks play/seek
    // Set by the active MV pipeline; resets the native scrubber to its loading look.
    // Held at module scope so a quality change can call it without depending on the
    // declaration order inside the pipeline function.
    _mvResetScrubberRef: null,
    // Native-dl seek handler, set by _setupNativeVideo. Progressive fMP4 can't be
    // seeked past its buffered range via myVid.currentTime (myVid.duration only spans
    // what's streamed), so seeks route here to re-stream from the real target via ?t=.
    _nativeSeekRef: null,
    // Timestamp of the most recent track-change we are responsible for — opens a 1s window in which
    // Apple's own spurious "An error occurred" dialog (fired by its internal stopMediaElement cleanup
    // during the transition) is suppressed. Stamped from handleTrackChange itself, not just from
    // _adamGoto: handleTrackChange is the one function every track-change path funnels through —
    // a real nowPlayingItemDidChange, the playbackStateDidChange fallback, or MK's own native advance
    // slipping past our blocking — and a hardware log showed the dialog reaching the user because the
    // window was only ever opened by _adamGoto, which none of those paths go through when MK itself
    // drives the transition.
    _adamLastGotoMs: 0,
    _mvMaxHeight: undefined,
    _mvVideoHeights: [], // available variant heights from HLS master, set per-session
    _lastPauseAt: 0,
    _resumeEnabled: true, // pref 'resumeEnabled' (default on)
    // ── Discord Rich Presence (renderer side) ─────────────────────────────────────
    _discordEnabled: false,
    // ── Last.fm scrobbling (renderer side) ────────────────────────────────────────
    // The scrobble threshold follows Last.fm's rules: track > 30s, and scrobble
    // after min(4 min, half the track). Signing + session key live in main.
    _lastfmConnected: false,
    _lbConnected: false,
    _scVlcReapply: null, // set by _setupVLCPath; reposts current volume × _scFactor
    _xfSkipNextFadeIn: false, // set when a gapless album pair skips the fade-out
    _xfPreserveGapless: true, // pref 'xf-preserve-gapless': skip crossfade for sequential album tracks
    _xfStationEnabled: true, // pref 'xf-station': wait for async station/autoplay picks so they crossfade consistently
    _reemitMpris: null, // set by sendMprisMetadata; refreshes MPRIS rating
    _pushMiniStateRef: null, // set in setup; pushes volume/repeat/shuffle/loved to the mini
    // ── In-app media keyboard shortcuts (reassignable) ────────────────────────────
    _hotkeysEnabled: true, // pref 'hotkeysEnabled' (default on)
    // When a capture is active (settings reassignment), the next keydown is routed
    // here instead of triggering an action.
    _hotkeyCapture: null, // (key) => void
    _histEnabled: true,
};
