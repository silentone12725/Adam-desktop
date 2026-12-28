// Sound Check loudness normalisation.
import { getMKAudio } from '../engine/mk-dom.js';
import { _scFindBox, _scFindPath, _scParseLoudnessBase } from '../engine/soundcheck-mp4.js';
import { registerEqEvents } from '../engine/eq-settings.js';
import { ENGINE } from './boot.js';
import { shared } from './shared.js';

// ── Sound Check (loudness normalization) ──────────────────────────────────────
// OFF by default (experimental — validate against real tracks before trusting).
// Reads the fMP4 `ludt` loudness box, computes Apple's attenuate-only gain
// factor = min(1, 10^((TARGET−LKFS)/20)), and applies it: a WebAudio GainNode
// for AAC/MSE, libvlc software volume for lossless. Only ever attenuates, so the
// worst case is a too-quiet track — never clipping. When disabled, factor stays
// 1.0, so the loudness gain passes audio through unchanged (crossfade or an EQ may
// still have built the graph).
let _soundCheckEnabled = false;

export let _scFactor      = 1.0;   // module-global: read by the VLC _postVlcVol closure

const SC_TARGET_LKFS = -16; // Apple Sound Check reference level

// Shared Web Audio graph (source → analyser → loudness gain → fade gain → destination), created once.
// Loudness Normalisation drives the gain; Adaptive crossfade reads the analyser.
export let _audioCtx = null, _audioSrc = null, _audioGain = null, _audioFadeGain = null, _audioAnalyser = null, _audioGraphFailed = false;

// The saved AutoEQ (the engine's /api/v1/eq) is global: it applies to every sound the page makes. The lossless (libvlc) and
// FFmpeg paths get the same settings from the engine itself; here the song element (MSE) and each music-video audio element
// pass through a chain of biquads. Nothing is built without bands, so a user without an EQ keeps the plain element output.
let _eqNodes = [];

let _eqState = { bands: [], preamp: 0 };

const _eqMv = new Set(); // { el, src, nodes, ctx } for music-video audio elements

function _eqChain(ctx, from) {
    const nodes = [];
    let tail = from;
    const pre = ctx.createGain();
    pre.gain.value = Math.pow(10, (_eqState.preamp || 0) / 20);
    tail.connect(pre); tail = pre; nodes.push(pre);
    for (const b of _eqState.bands) {
        const f = ctx.createBiquadFilter();
        f.type = b.type === 'LSC' ? 'lowshelf' : b.type === 'HSC' ? 'highshelf' : 'peaking';
        f.frequency.value = b.freq; f.gain.value = b.gain; f.Q.value = b.q;
        tail.connect(f); tail = f; nodes.push(f);
    }
    return { nodes, tail };
}

// A music-video audio element: routed through its own chain to the output while an EQ exists.
export function _eqAttachMv(el) {
    if (!_eqState.bands.length || !el) return;
    try {
        const ctx = _audioCtx || new (window.AudioContext || window.webkitAudioContext)();
        const src = ctx.createMediaElementSource(el);
        const ent = { el, src, ctx, nodes: [] };
        const { nodes, tail } = _eqChain(ctx, src);
        tail.connect(ctx.destination);
        ent.nodes = nodes; _eqMv.add(ent);
        if (ctx.state === 'suspended') ctx.resume().catch(() => {});
    } catch (e) { console.warn('[Adam EQ] music video audio not routed:', e?.message); }
}

export async function _eqSync() {
    let s = null;
    try {
        const r = await fetch(`${ENGINE}/api/v1/eq`);
        if (r.ok) s = await r.json();
    } catch (_) { return; }
    _eqState = {
        bands: (s?.bands || []).filter(b => b.enabled && b.freq > 0 && b.q > 0),
        preamp: s?.preamp || 0,
    };
    // Music-video elements already routed: rebuild their chains, and drop those whose element is gone.
    for (const ent of [..._eqMv]) {
        try { ent.src.disconnect(); } catch (_) {}
        for (const n of ent.nodes) { try { n.disconnect(); } catch (_) {} }
        if (!ent.el.isConnected) { _eqMv.delete(ent); continue; }
        const { nodes, tail } = _eqChain(ent.ctx, ent.src);
        tail.connect(ent.ctx.destination); ent.nodes = nodes;
    }
    if (!_eqState.bands.length && !_audioGain) return;
    if (!_ensureAudioGraph()) return;
    try {
        _audioAnalyser.disconnect();
        for (const n of _eqNodes) { try { n.disconnect(); } catch (_) {} }
        _eqNodes = [];
        let tail = _audioAnalyser;
        if (_eqState.bands.length) {
            const c = _eqChain(_audioCtx, _audioAnalyser);
            _eqNodes = c.nodes; tail = c.tail;
        }
        tail.connect(_audioGain);
    } catch (e) { console.warn('[Adam EQ] could not apply:', e?.message); }
}

export function _ensureAudioGraph() {
    if (_audioGraphFailed) return false;
    if (_audioGain) return true;
    try {
        const audio = getMKAudio();
        if (!audio) return false;
        const Ctx = window.AudioContext || window.webkitAudioContext;
        _audioCtx = new Ctx();
        _audioAnalyser = _audioCtx.createAnalyser();
        _audioAnalyser.fftSize = 1024;
        _audioGain = _audioCtx.createGain();
        _audioFadeGain = _audioCtx.createGain();
        _audioAnalyser.connect(_audioGain);
        _audioGain.connect(_audioFadeGain);
        _audioFadeGain.connect(_audioCtx.destination);
        // Capturing the element redirects its native output. Do it only after the effects chain is ready.
        _audioSrc = _audioCtx.createMediaElementSource(audio);
        _audioSrc.connect(_audioAnalyser);
        return true;
    } catch (e) {
        console.warn('[Adam Audio] WebAudio graph unavailable, so crossfade and loudness normalisation are off:', e?.message);
        _audioGraphFailed = true;
        _audioGain = _audioFadeGain = _audioAnalyser = null;
        if (_audioSrc) {
            // Already captured: play it straight to the output, or it would be silent.
            try {
                _audioSrc.connect(_audioCtx.destination);
                if (_audioCtx.state === 'suspended') _audioCtx.resume().catch(() => {});
            } catch (error) { console.warn('[Adam Audio] Direct output unavailable:', error?.message); }
        } else if (_audioCtx) {
            _audioCtx.close().catch(() => {});
            _audioCtx = null;
        }
        return false;
    }
}

async function _scFetchLoudness() {
    if (!shared._sessionId) return NaN;
    try {
        // The engine honours the Range only for a track already on disk; otherwise it streams the whole track. Read
        // the first 256 KB (the ludt box is in the moov at the start) and drop the rest, instead of downloading it all.
        const LIMIT = 262144;
        const ctrl = new AbortController();
        const resp = await fetch(`${ENGINE}/api/v1/playback/${shared._sessionId}/audio?raw=1`,
            { headers: { Range: `bytes=0-${LIMIT - 1}` }, signal: ctrl.signal });
        if (!resp.ok) return NaN;
        const reader = resp.body.getReader();
        const parts = []; let got = 0;
        try {
            while (got < LIMIT) {
                const { done, value } = await reader.read();
                if (done) break;
                parts.push(value); got += value.length;
            }
        } finally { ctrl.abort(); reader.cancel().catch(() => {}); }
        const head = new Uint8Array(Math.min(got, LIMIT));
        let at = 0;
        for (const part of parts) { if (at >= head.length) break; const take = part.subarray(0, head.length - at); head.set(take, at); at += take.length; }
        const dv = new DataView(head.buffer);
        const box = _scFindPath(dv, 0, dv.byteLength, ['moov', 'udta', 'ludt'])
                 || _scFindPath(dv, 0, dv.byteLength, ['moov', 'trak', 'udta', 'ludt']);
        if (!box) return NaN;
        const leaf = _scFindBox(dv, box.start, box.end, 'tlou') || _scFindBox(dv, box.start, box.end, 'alou');
        if (!leaf) return NaN;
        return _scParseLoudnessBase(dv, leaf.start, leaf.end);
    } catch (_) { return NaN; }
}

export async function _scApplyForTrack() {
    _scFactor = 1.0;
    if (_audioGain) _audioGain.gain.value = 1.0;
    if (!_soundCheckEnabled || !shared._sessionId) return;
    const sid = shared._sessionId;
    const lkfs = await _scFetchLoudness();
    // The track changed (or Sound Check was turned off) while the stream was read.
    if (sid !== shared._sessionId || !_soundCheckEnabled) return;
    if (!Number.isFinite(lkfs)) { console.log('[Adam SoundCheck] no ludt loudness in stream'); return; }
    const factor = Math.max(0, Math.min(1, Math.pow(10, (SC_TARGET_LKFS - lkfs) / 20)));
    _scFactor = factor;
    console.log(`[Adam SoundCheck] loudness=${lkfs.toFixed(2)} LKFS → factor=${factor.toFixed(3)} (${(20 * Math.log10(factor || 1)).toFixed(2)} dB)`);
    if (factor >= 0.999) return; // no meaningful attenuation — leave playback untouched
    if (shared._vlcMode) {
        shared._scVlcReapply?.();
    } else if (_ensureAudioGraph()) {
        try { if (_audioCtx.state === 'suspended') await _audioCtx.resume(); } catch (_) {}
        _audioGain.gain.value = factor;
    }
}

export function _scSetEnabled(on) {
    _soundCheckEnabled = on;
    if (on) { _scApplyForTrack(); return; }
    _scFactor = 1.0;
    if (_audioGain) _audioGain.gain.value = 1.0;
    shared._scVlcReapply?.(); // restore unscaled VLC volume
}

export async function _scSetup() {
    try {
        const raw = await window.adamBridge?.storeRead('soundCheckEnabled');
        _soundCheckEnabled = (raw === 'true' || raw === true);
    } catch (_) {}
}

// Load-time statements, run by engine-playback.js in their original order.
export function initSoundCheck() {
    window._adamEqSync = _eqSync;

    window._adamSampleRate = () => _audioCtx?.sampleRate || 0;

    // Quick control (the EQ button in the nav bar): on = something is playing through an EQ; click bypasses it, or restores it.
    window._adamEqQuick = {
        async refresh() {
            try {
                const st = await (await fetch(`${ENGINE}/api/v1/eq`)).json();
                const anyEq = (st.manual?.bands || []).some(b => b.enabled) || st.mode === 'device' || st.enabled;
                const on = st.mode !== 'bypass' && (st.bands || []).some(b => b.enabled);
                window._adamEqQuickState = { available: !!anyEq, on };
                window.dispatchEvent(new CustomEvent('adam-eq-state', { detail: window._adamEqQuickState }));
            } catch (_) { /* engine not up yet */ }
        },
        async toggle() {
            const on = window._adamEqQuickState?.on;
            try {
                await fetch(`${ENGINE}/api/v1/eq/active`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ mode: on ? 'bypass' : 'restore' }) });
            } catch (_) { /* the eq event refreshes the button either way */ }
            this.refresh();
        },
    };

    registerEqEvents();
}
