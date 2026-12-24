// MusicKit helpers, the duration bridge, session state and the playback state machine.
import { PLAY_STATE, isLegalPlayTransition } from '../engine/playstate.js';
import { getMKAudio } from '../engine/mk-dom.js';
import { T } from './power.js';
import { shared } from './shared.js';

// ── MusicKit helpers ──────────────────────────────────────────────────────────

// Current playback position in ms for MPRIS. VLC (ALAC) tracks it in _vlcPosMs
// via the poll; MSE (AAC) has no poll, so read the <audio> element directly.
// Without this, MPRIS position was frozen at 0 for every AAC track (all four
// mprisUpdate position emitters used _vlcPosMs, which stays 0 in MSE mode).
export function _mprisPosMs() {
    if (shared._vlcMode) return shared._vlcPosMs;
    if (shared._activeMvControls) return Math.round(shared._activeMvControls.currentTime * 1000);
    const a = getMKAudio();
    return a && Number.isFinite(a.currentTime) ? Math.round(a.currentTime * 1000) : shared._vlcPosMs;
}

// ─────────────────────────────────────────────────────────────────────────────

export function waitForMusicKit() {
    return new Promise(resolve => {
        const check = () => {
            try {
                const mk = window.MusicKit?.getInstance?.();
                if (mk && 'nowPlayingItem' in mk) return resolve(mk);
            } catch (_) {}
            setTimeout(check, T().mkCheck);
        };
        check();
    });
}

// ── Duration bridge ───────────────────────────────────────────────────────────

export let _mkInstance = null;

export function bridgeDuration(mk, durationSec) {
    _mkInstance = mk;
    try {
        Object.defineProperty(mk, 'currentPlaybackDuration', {
            get: () => durationSec, configurable: true,
        });
    } catch (_) {}
    const item = mk.nowPlayingItem;
    if (item && durationSec > 0) {
        const durMs = Math.round(durationSec * 1000);
        for (const obj of [item, item.attributes].filter(Boolean)) {
            try { Object.defineProperty(obj, 'durationInMillis', { get: () => durMs, configurable: true }); }
            catch (_) {}
        }
    }
}

export function unbridgeDuration() {
    if (_mkInstance) {
        try { delete _mkInstance.currentPlaybackDuration; } catch (_) {}
        _mkInstance = null;
    }
}

export let _BUF_BAR_CSS;

export let _playState;

export function setPlayState(next, ctx) {
    const prev = _playState;
    // Not enforced: this machine is shared by the AAC and lossless paths. An edge outside the design is
    // surfaced so it can be found and fixed rather than tolerated silently.
    if (!isLegalPlayTransition(prev, next)) console.warn(`[Adam State] unexpected transition ${prev} → ${next}${ctx ? ' | ' + ctx : ''}`);
    _playState = next;
    if (prev !== next) console.log(`[Adam State] ${prev} → ${next}${ctx ? ' | ' + ctx : ''}`);
}

// genStale(myGen) — returns true when myGen no longer matches _generation.
// Use at every await point instead of inlining the comparison so the intent
// is searchable and the check is impossible to misspell.
export function genStale(myGen) { return myGen !== shared._generation; }

// Load-time statements, run by engine-playback.js in their original order.
export function initMkSession() {
    // Periodic MPRIS position tick for the MSE/AAC and WC MV paths (VLC poll covers ALAC).
    setInterval(() => {
        if (shared._vlcMode) return;
        if (shared._activeMvControls) {
            if (shared._activeMvControls.paused) return;
            window.adamBridge?.mprisUpdate?.({ position: Math.round(shared._activeMvControls.currentTime * 1000) * 1000 });
            return;
        }
        const a = getMKAudio();
        if (!a || a.paused || !Number.isFinite(a.currentTime) || a.currentTime <= 0) return;
        window.adamBridge?.mprisUpdate?.({ position: Math.round(a.currentTime * 1000) * 1000 }); // ms → µs
    }, 1000);

    // CSS injected into any amp-playback-controls-progress shadow root to show a
    // YouTube-style buffer indicator on the seek track (uses --adam-buffer CSS var).
    _BUF_BAR_CSS = [
        '#playback-progress::-webkit-slider-runnable-track,',
        'input[type=range]::-webkit-slider-runnable-track{',
        'background:linear-gradient(to right,',
        '#fff var(--progress,0%),',
        'rgb(var(--adam-ink,255 255 255) / .26) var(--progress,0%),',
        'rgb(var(--adam-ink,255 255 255) / .26) var(--adam-buffer,var(--progress,0%)),',
        'rgb(var(--adam-ink,255 255 255) / .12) var(--adam-buffer,var(--progress,0%))',
        ')!important}',
    ].join('');

    // ── Playback state machine ─────────────────────────────────────────────────────
    // Encodes the current phase of one playback attempt so call sites can read a
    // single variable instead of a conjunction of four boolean/null flags.
    // Transitions are logged at trace level for diagnosis.
    _playState = PLAY_STATE.IDLE;

    shared._mvMaxHeight = (() => { // 480/720/1080/2160; storage can be blocked, and a bad value must not become NaN
        try { const n = parseInt(localStorage.getItem('adam-mv-quality') || '2160', 10); return Number.isFinite(n) && n > 0 ? n : 2160; } catch (_) { return 2160; }
    })();
}
