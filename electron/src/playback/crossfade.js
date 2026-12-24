// Crossfade (AAC/MSE only).
import { getMKAudio } from '../engine/mk-dom.js';
import { _xfAreSequential } from '../engine/crossfade-eligibility.js';
import { _mkInstance } from './mk-session.js';
import { _audioCtx, _audioAnalyser, _ensureAudioGraph } from './sound-check.js';
import { shared } from './shared.js';

// ── Crossfade (AAC/MSE only) ──────────────────────────────────────────────────
// OFF by default. True overlapping crossfade would require a second audio element
// running the next track while MusicKit reloads it on the primary element —
// desyncing the queue state machine. Instead this does a reversible fade
// transition on the single element: ramp the tail of the outgoing track down and
// the head of the incoming track up (element volume only, restored when off).
// Combined with gapless auto-advance, the two ramps meet at the boundary for a
// smooth handoff. Never touches the VLC/lossless path.
// Mode: 'off' | 'auto' (smart default) | 'adaptive' (analysis) | 'manual'.
// _crossfadeSec is the EFFECTIVE arming window the fade engine reads;
// _xfRecompute() derives it from the mode + manual seconds.
export let _crossfadeMode   = 'off';

let _crossfadeManual = 6;   // manual slider seconds (pref 'crossfade-sec')

const XF_AUTO_SEC    = 6;   // Smart Automatic: Apple's default length + dynamic skip

const XF_ADAPT_MAX   = 10;  // Adaptive: longest fade (abrupt endings) / arming window

const XF_ADAPT_MIN   = 2;   // Adaptive: shortest fade (song already fading out)

export let _crossfadeSec    = 0;   // effective seconds (0 = off) — read throughout the fade engine

let _xfBaseVol    = null; // user's chosen volume (0..1), tracked outside our ramps

let _xfRamping    = false;

let _xfTimer      = null;

let _xfRmsHist = [];           // recent {t, rms} samples — Adaptive live-sampling fallback

let _xfRmsBuf  = null;         // reused analyser buffer (avoids per-sample allocation)

// Adaptive precompute: analyse the outgoing track's ending offline (from the
// already-cached bytes) after gapless caching, so the fade length is known
// before we reach the tail — no live sampling on the hot path.
export let _xfPlannedSec  = null;     // precomputed fade length for the current track

export let _xfPlanSession = null;     // session id the plan belongs to

let _xfDecodeCtx   = null;     // throwaway AudioContext for offline decode

// Derive the effective crossfade arming window from the current mode.
function _xfRecompute() {
    _crossfadeSec = _crossfadeMode === 'auto'     ? XF_AUTO_SEC
                  : _crossfadeMode === 'adaptive' ? XF_ADAPT_MAX
                  : _crossfadeMode === 'manual'   ? _crossfadeManual
                  : 0;
    if (_crossfadeSec <= 0) {
        _xfCancel();
        const a = getMKAudio();
        if (a && _xfBaseVol != null) { try { a.volume = _xfBaseVol; } catch (_) {} }
    }
}

function _xfCancel() { if (_xfTimer) { clearInterval(_xfTimer); _xfTimer = null; } _xfRamping = false; }

let _xfWrote     = null;     // the level a ramp last set

export function _xfTrackUserVolume(audio) {
    // 'volumechange' is delivered late: the one for a ramp's last step arrives after the ramp has ended.
    if (_xfRamping || audio.volume === _xfWrote) return;
    _xfWrote = null;
    _xfBaseVol = audio.volume;
}

// Fade-in length for the incoming track: match the manual seconds, else the
// smart default (Adaptive fades in over the default; the outgoing tail is what
// varies per song).
function _xfFadeInSec() {
    return _crossfadeMode === 'manual' ? _crossfadeManual : XF_AUTO_SEC;
}

// Root-mean-square level of the currently-playing audio (0..~1) via the shared
// analyser. Reuses one buffer to avoid per-sample allocation. Returns null if
// the Web Audio graph isn't available.
function _xfSampleRms() {
    if (!_ensureAudioGraph() || !_audioAnalyser) return null;
    try { if (_audioCtx.state === 'suspended') _audioCtx.resume(); } catch (_) {}
    const n = _audioAnalyser.fftSize;
    if (!_xfRmsBuf || _xfRmsBuf.length !== n) _xfRmsBuf = new Float32Array(n);
    _audioAnalyser.getFloatTimeDomainData(_xfRmsBuf);
    let s = 0;
    for (let i = 0; i < n; i++) s += _xfRmsBuf[i] * _xfRmsBuf[i];
    return Math.sqrt(s / n);
}

// Analyse a decoded AudioBuffer's final seconds → a fade length. A song that
// already fades out gets a short crossfade; one that ends abruptly gets a long
// one. Runs off the hot path (offline decode).
function _xfAnalyzeEnding(audioBuf) {
    const sr = audioBuf.sampleRate;
    const ch = audioBuf.getChannelData(0);
    const tail = Math.min(12, audioBuf.duration);
    const start = Math.max(0, ch.length - Math.floor(tail * sr));
    const win = Math.max(1, Math.floor(sr * 0.5)); // 0.5s windows
    let peak = 0, final = 0;
    for (let i = start; i < ch.length; i += win) {
        let s = 0, n = 0;
        for (let j = i; j < Math.min(i + win, ch.length); j++) { s += ch[j] * ch[j]; n++; }
        const rms = Math.sqrt(s / Math.max(1, n));
        final = rms; if (rms > peak) peak = rms;
    }
    if (peak < 1e-4) return XF_ADAPT_MIN;             // silent tail → minimal fade
    const ratio = final / peak;                        // ~1 abrupt, ~0 fully faded
    if (ratio >= 0.7) return XF_ADAPT_MAX;
    if (ratio <= 0.3) return XF_ADAPT_MIN;
    return XF_ADAPT_MIN + (XF_ADAPT_MAX - XF_ADAPT_MIN) * ((ratio - 0.3) / 0.4);
}

// Precompute the Adaptive fade length by decoding the current track's cached
// bytes and analysing its ending. Runs in the background after gapless caching;
// non-blocking, best-effort (falls back to live sampling if decode fails).
export async function _xfPlanAdaptive() {
    if (_crossfadeMode !== 'adaptive') return;
    const cache = shared._chunkCache;
    if (!cache || !cache.chunks || !cache.chunks.length) return;
    if (_xfPlanSession === cache.sessionId && _xfPlannedSec != null) return; // already planned
    try {
        let total = 0;
        for (const c of cache.chunks) total += c.byteLength;
        const bytes = new Uint8Array(total);
        let o = 0;
        for (const c of cache.chunks) { bytes.set(c, o); o += c.byteLength; }
        if (!_xfDecodeCtx) _xfDecodeCtx = new (window.AudioContext || window.webkitAudioContext)();
        const audioBuf = await _xfDecodeCtx.decodeAudioData(bytes.buffer);
        _xfPlannedSec  = _xfAnalyzeEnding(audioBuf);
        _xfPlanSession = cache.sessionId;
        console.log(`[Adam Crossfade] adaptive plan: ${_xfPlannedSec.toFixed(1)}s fade (session ${cache.sessionId})`);
    } catch (e) {
        // Decode unsupported/incomplete → tail handler falls back to live sampling.
        console.log('[Adam Crossfade] adaptive offline analysis unavailable, using live sampling:', e?.message);
    }
}

// Adaptive fade-out length: watch the outgoing track's loudness trend and pick a
// shorter fade when the song is already fading out (or near-silent), a longer
// one when it ends abruptly at full level. Called each tick inside the window.
export function _xfAdaptiveDuration() {
    const rms = _xfSampleRms();
    if (rms == null) return XF_AUTO_SEC; // no analyser → smart default
    const now = performance.now();
    _xfRmsHist.push({ t: now, rms });
    while (_xfRmsHist.length && now - _xfRmsHist[0].t > 3000) _xfRmsHist.shift();
    if (rms < 0.015) return XF_ADAPT_MIN;             // already ~silent → minimal fade
    const past = _xfRmsHist[0]?.rms ?? rms;
    const ratio = past > 0 ? rms / past : 1;          // <1 means declining (fading out)
    if (ratio >= 0.7) return XF_ADAPT_MAX;            // steady/rising → full crossfade
    // Declining: map ratio 0.3..0.7 → MIN..MAX (steeper drop ⇒ shorter fade).
    const f = Math.max(0, Math.min(1, (ratio - 0.3) / 0.4));
    return XF_ADAPT_MIN + (XF_ADAPT_MAX - XF_ADAPT_MIN) * f;
}

// Ports Apple Music Android's PlayerAudioFadeControl.areSequentialItems: two
// items are sequential when they're consecutive tracks of the same album
// (same album, same disc, next track number). Such pairs are meant to play
// gapless, so crossfade is skipped for them.
// Ports shouldCrossFadeToNextItem into a tri-state so the tail handler can tell
// "genuinely skip" apart from "the station hasn't appended its pick yet":
//   'fade'         — crossfade this transition
//   'skip-gapless' — sequential same-album track; keep it seamless (no fades)
//   'skip'         — repeat-one, a music video, or a real end of queue
//   'wait'         — no next item yet but autoplay/station will append one; the
//                    caller keeps polling so recommendations crossfade every time
export function _xfDecision() {
    if (_crossfadeSec <= 0) return 'skip';
    const mk = _mkInstance;
    if (!mk) return 'skip';
    if ((mk.repeatMode ?? 0) === 1) return 'skip'; // repeat-one: never crossfade
    const items = mk.queue?.items;
    const pos = mk.queue?.position ?? -1;
    if (!items || pos < 0) return 'skip';
    if (pos + 1 >= items.length) {
        // Next pick not queued yet. Stations/autoplay append it asynchronously —
        // wait for it (when the toggle is on) instead of skipping "sometimes".
        return (shared._xfStationEnabled && (mk.autoplayEnabled ?? true)) ? 'wait' : 'skip';
    }
    const nextItem = items[pos + 1];
    const nextType = nextItem?.type ?? nextItem?.attributes?.playParams?.kind;
    if (nextType && String(nextType).includes('video')) return 'skip'; // songs only
    if (shared._xfPreserveGapless && _xfAreSequential(mk.nowPlayingItem?.attributes, nextItem?.attributes)) {
        return 'skip-gapless';
    }
    return 'fade';
}

// Volume ramp for crossfade.
//
// Step count and spacing follow Apple's Android PlayerAudioFadeControl:
// NUM_MESSAGES = 0x14 (20 steps for the whole fade, regardless of duration),
// spaced between MIN_MS_BETWEEN_MESSAGES (0xc8 = 200 ms) and
// MAX_MS_BETWEEN_MESSAGES (0x1f4 = 500 ms). A 6 s fade is therefore 20 writes
// 300 ms apart, not the 120 writes at 50 ms this used to do — six times fewer
// timer wakeups for a ramp nobody can hear the difference in. Short fades clamp
// to the 200 ms floor, which reduces the step count rather than the smoothness.
const XF_STEPS      = 20;

const XF_MIN_STEP_MS = 200;

const XF_MAX_STEP_MS = 500;

function _xfRamp(audio, to, durSec, onDone) {
    _xfCancel();
    const from = audio.volume;
    // Derive spacing from the duration, then clamp; recompute steps so the ramp
    // still finishes in durSec after clamping.
    const rawMs   = (durSec * 1000) / XF_STEPS;
    const stepMs  = Math.max(XF_MIN_STEP_MS, Math.min(XF_MAX_STEP_MS, rawMs));
    const steps   = Math.max(1, Math.round((durSec * 1000) / stepMs));
    let i = 0; _xfRamping = true;
    _xfTimer = setInterval(() => {
        i++;
        try { audio.volume = Math.max(0, Math.min(1, from + (to - from) * (i / steps))); _xfWrote = audio.volume; } catch (_) {}
        if (i >= steps) { _xfCancel(); onDone?.(); }
    }, stepMs);
}

export function _xfFadeIn(audio) {
    if (_crossfadeSec <= 0 || !audio) return;
    _xfRmsHist = []; _xfPlannedSec = null; _xfPlanSession = null; // fresh track — reset Adaptive state
    // Gapless album pair: the previous track skipped its fade-out, so this track
    // must start at full volume (no dip) to preserve the seamless transition.
    if (shared._xfSkipNextFadeIn) { shared._xfSkipNextFadeIn = false; return; }
    if (_xfBaseVol == null) _xfBaseVol = audio.volume || 1;
    _xfRamping = true;
    try { audio.volume = 0; } catch (_) {}
    _xfRamp(audio, _xfBaseVol, _xfFadeInSec());
}

// forceDur (Adaptive) overrides the effective seconds when given.
export function _xfFadeOut(audio, remainingSec, forceDur) {
    if (_crossfadeSec <= 0 || !audio) return;
    const len = forceDur != null ? forceDur : _crossfadeSec;
    _xfRamp(audio, 0, Math.max(0.2, Math.min(len, remainingSec)));
}

export function _xfSetMode(mode) {
    _crossfadeMode = mode;
    window.adamBridge?.setTweak('crossfade-mode', mode);
    _xfRecompute();
}

export function _xfSetManualSec(sec) {
    _crossfadeManual = Math.max(0, Math.min(12, sec));
    window.adamBridge?.setTweak('crossfade-sec', _crossfadeManual);
    if (_crossfadeMode === 'manual') _xfRecompute();
}

export async function _xfSetup() {
    try {
        const prefs = await window.adamBridge?.getPrefs();
        const v = Number(prefs?.['crossfade-sec']);
        if (Number.isFinite(v) && v >= 0) _crossfadeManual = Math.min(12, v);
        // Mode: explicit pref wins; else infer from a legacy manual-seconds value.
        const m = prefs?.['crossfade-mode'];
        _crossfadeMode = (m === 'off' || m === 'auto' || m === 'adaptive' || m === 'manual') ? m
                       : (_crossfadeManual > 0 ? 'manual' : 'off');
        _xfRecompute();
        if (prefs?.['xf-preserve-gapless'] === false) shared._xfPreserveGapless = false;
        if (prefs?.['xf-station'] === false) shared._xfStationEnabled = false;
    } catch (_) {}
}
