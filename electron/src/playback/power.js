// Power budget: UI timing constants that follow battery and frame jitter.
import { getMKAudio } from '../engine/mk-dom.js';
import { startVLCPoll } from './vlc-poll.js';
import { shared } from './shared.js';

// ── Last.fm API credentials ────────────────────────────────────────────────────
// Last.fm's API guidelines for native desktop applications require the key and
// shared secret to be embedded in the binary. The secret signs API method calls
// (HMAC-MD5) and does not grant access to any user account — each user
// authenticates separately via OAuth and their session key is stored locally.
// See: https://www.last.fm/api/authentication (desktop auth flow)
export const LASTFM_API_KEY    = 'de5f164dcf024dc00e0aab05ba464d17';

export const LASTFM_API_SECRET = 'c03db782a5d29db42da06edcbf76d89a';

// ── Power Budget ───────────────────────────────────────────────────────────────
// Classifies runtime into full / reduced / minimal based on battery state and
// measured RAF jitter (proxy for CPU throttle). UI timing constants adapt;
// playback-critical intervals (bufPoll) are fixed regardless of power mode.
// Only throttle what actually repeats. `debounce` fires once per seek (it is how long
// the scrub bar stays frozen after a drag) and `mkCheck` is a startup poll that stops
// as soon as MusicKit is ready — stretching either buys no measurable power but makes
// the UI feel sluggish exactly when the user is interacting with it, so both now hold
// their full-speed values on battery. The graded values are the ones that either repeat
// forever (`poll`) or are patience windows where waiting longer avoids redundant work
// (`losslessWait`, `sseWait`, `qualityRace`).
// Every downgrade is now the smallest step that still buys something. The old curve
// (debounce 150→700, losslessWait 1500→6000, sseWait 4000→12000) degraded the feel of
// the app far more than it saved: these are one-shot latencies and patience windows, so
// stretching them mostly just makes the user wait. `poll` gets a small bump in minimal
// only — it is the one timer that repeats for the whole session, and minimal is reached
// only on a low battery AND measured RAF jitter, i.e. the machine is genuinely struggling.
const _TIMINGS = {
    full:    { poll: 250, debounce: 150, losslessWait: 1500, sseWait: 4000, qualityRace: 200, mkCheck: 50 },
    reduced: { poll: 250, debounce: 150, losslessWait: 2000, sseWait: 5000, qualityRace: 250, mkCheck: 50 },
    minimal: { poll: 300, debounce: 150, losslessWait: 2500, sseWait: 6000, qualityRace: 300, mkCheck: 50 },
};

// MV buffer poll is always 250ms regardless of power mode.
// Downloads happen in the Go engine (out-of-process) and are unaffected by
// Chromium throttling; keeping the poll fixed prevents coarser stall detection
// that would make pauses feel longer on battery.
export const BUF_POLL_MS = 250;

export let _powerMode = 'full';

// null = unknown (assume plugged in until Battery API resolves)
export let _isCharging = null;

// Minimum power mode allowed based on user's system power profile:
//   'full'    — performance / balanced profile: never throttle below full
//   'reduced' — quiet / cool profile: allow reduced but not minimal
//   null      — profile unknown: battery heuristics decide freely
let _sysPowerFloor = null;

export function T() { return _TIMINGS[_powerMode]; }

export function _setPowerMode(mode) {
    // Apply system power floor: if the user chose a high power budget,
    // don't throttle below what their profile allows.
    if (_sysPowerFloor === 'full' && mode !== 'full') return;
    if (_sysPowerFloor === 'reduced' && mode === 'minimal') mode = 'reduced';
    if (mode === _powerMode) return;
    // Never throttle when definitively on AC power.
    if (_isCharging === true && mode !== 'full') return;
    _powerMode = mode;
    console.log(`[Adam Power] mode=${mode} (floor=${_sysPowerFloor ?? 'none'})`);
    // Restart VLC poll at new interval if one is active
    if (shared._vlcMode && shared._vlcPollTimer) { const a = getMKAudio(); if (a) startVLCPoll(a); }
}

let _lastBatLevel = null;

// Single source of truth: re-derive the correct power mode from current battery
// state and apply it. Called both by the Battery API callbacks and by profile
// changes so both paths stay in sync without duplicating the heuristic.
function _recomputePowerMode() {
    if (_isCharging === true)                           _setPowerMode('full');
    else if (_isCharging === false && _lastBatLevel !== null)
        _setPowerMode(_lastBatLevel > 0.25 ? 'reduced' : 'minimal');
}

let _lastLoggedFloor;

function _applySysPowerProfile(profile) {
    if (!profile) { _sysPowerFloor = null; }
    else if (profile === 'performance' || profile === 'balanced') { _sysPowerFloor = 'full'; }
    else if (profile === 'cool' || profile === 'quiet') { _sysPowerFloor = 'reduced'; }
    else { _sysPowerFloor = null; }
    if (_sysPowerFloor !== _lastLoggedFloor) {
        _lastLoggedFloor = _sysPowerFloor;
        console.log(`[Adam Power] sys profile=${profile} → floor=${_sysPowerFloor ?? 'none'}`);
    }
    _recomputePowerMode();
}

// Load-time statements, run by engine-playback.js in their original order.
export function initPower() {
    // Battery API — reclassify on charge/level changes
    navigator.getBattery?.().then(bat => {
        const upd = () => {
            _isCharging = bat.charging;
            _lastBatLevel = bat.level;
            _recomputePowerMode();
        };
        bat.addEventListener('chargingchange', upd);
        bat.addEventListener('levelchange', upd);
        upd();
    }).catch(() => {
        // No Battery API (desktop without battery) — always full.
        _isCharging = true;
    });

    // Read the system power profile via Electron IPC at startup and again on window
    // focus/visibility (power-profiles-daemon responds to a GUI toggle made elsewhere).
    ;

    (function _pollSysPowerProfile() {
        const fetch = () => window.adamBridge?.getPowerProfile()
            .then(_applySysPowerProfile).catch(() => {});
        fetch();
        // Event-driven: re-read when the window becomes visible/focused, not on a timer.
        // The profile is a user setting, so it can only change while they are elsewhere.
        document.addEventListener('visibilitychange', () => { if (!document.hidden) fetch(); });
        window.addEventListener('focus', fetch);
    })();
}
