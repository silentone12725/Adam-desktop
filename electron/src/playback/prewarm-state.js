// State of prepared next tracks, the MSE pipe and the engine's capabilities.
import { atmosWanted } from '../engine/atmos-settings.js';
import { ENGINE } from './boot.js';
import { shared } from './shared.js';

// ── Hover pre-warm (Android prefetchKeyUri equivalent) ────────────────────────
// Map of adamId → sess for tracks the user hovered over.  LRU cap of 4.
// On _resolveSession hit the entry is consumed (deleted).  Entries that are
// never played expire on the engine side (TTL) — we don't need to track them.
export const _hoverSessions = new Map();   // adamId → sess

export const _hoverInflight = new Set();   // adamIds currently being opened (dedup)

export const GAPLESS_STREAM_LEAD = 8; // seconds before track end to pre-open next stream

// Atmos: on when the user switched it on and the engine reports a renderer (Cavern or FFmpeg). Sent as capabilities.atmos.
export let _atmosOn = false;

export async function _atmosRefresh() {
    try {
        const [prefs, sp] = await Promise.all([
            window.adamBridge?.getPrefs() ?? {},
            fetch(`${ENGINE}/api/v1/spatial`).then(r => (r.ok ? r.json() : null)).catch(() => null),
        ]);
        _atmosOn = atmosWanted(prefs, sp);
    } catch (_) { _atmosOn = false; }
}

// What smart-cache.js (a separate bundle) reads to tell the engine which quality to pre-warm. Updated wherever the
// engine's capabilities or the quality setting change, so a changed setting is not stale until the next engine event.
export function _syncQualityFlags() {
    window._adamLossless = shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality';
    window._adamHiRes = window._adamLossless && shared._streamingQuality === 'hi-res-lossless';
}

// Load-time statements, run by engine-playback.js in their original order.
export function initPrewarmState() {
    shared._seekTarget = -Infinity;

    shared._ourSeekTarget = -Infinity;
}
