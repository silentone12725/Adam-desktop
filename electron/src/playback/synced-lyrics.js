// Syllable-synced lyrics overlay.
import { _ttmlMs, _slApplyLineStyle, _slApplyWordStyle } from '../engine/lyrics-style.js';
import { ENGINE } from './boot.js';
import { _powerMode } from './power.js';
import { _mkInstance } from './mk-session.js';
import { _svgCloseLg } from './quality-badge.js';

// ══════════════════════════════════════════════════════════════════════════
// Syllable / Word-level Lyrics Overlay
// Fetches TTML (syllable-lyrics type) from engine, parses per-span timings,
// drives word highlighting via requestAnimationFrame at display-refresh cadence.
// ══════════════════════════════════════════════════════════════════════════
let _slGen = 0, _slLines = null, _slRAFId = null, _slOverlay = null;

let _slLastPaint = 0; // rAF timestamp of the last highlight pass (frame-rate gate)

let _slLinesEls = [], _slWordEls = [], _slCurLine = -1, _slActive = false;

function _parseTTML(ttml) {
    const doc = new DOMParser().parseFromString(ttml, 'text/xml');
    if (doc.querySelector('parsererror')) return null;
    const tt = doc.querySelector('tt');
    if (!tt) return null;
    let timing = 'Line';
    for (const a of tt.attributes) { if (a.localName === 'timing') { timing = a.value; break; } }
    const out = [];
    for (const p of doc.querySelectorAll('body p')) {
        const begin = _ttmlMs(p.getAttribute('begin')), end = _ttmlMs(p.getAttribute('end'));
        if (!end) continue;
        let agent = '';
        for (const a of p.attributes) { if (a.localName === 'agent') { agent = a.value; break; } }
        const words = [];
        if (timing === 'Word') {
            for (const child of p.childNodes) {
                if (child.nodeType === Node.TEXT_NODE) {
                    if (child.textContent.trim()) words.push({begin: 0, end: 0, text: child.textContent, ws: true});
                } else if (child.nodeType === Node.ELEMENT_NODE) {
                    const wb = _ttmlMs(child.getAttribute('begin')), we = _ttmlMs(child.getAttribute('end'));
                    const text = child.getAttribute('text') || child.textContent;
                    words.push({begin: wb, end: we, text, ws: !wb && !we && /^\s+$/.test(text)});
                }
            }
        } else {
            const text = (p.getAttribute('text') || p.textContent).trim();
            if (text) words.push({begin, end, text, ws: false});
        }
        if (words.some(w => !w.ws)) out.push({begin, end, agent, words, timing});
    }
    return out;
}

function _slStop() {
    if (_slRAFId) { cancelAnimationFrame(_slRAFId); _slRAFId = null; }
    _slLines = null; _slCurLine = -1; _slWordEls = []; _slLinesEls = [];
}

function _slHide() {
    _slActive = false;
    // The highlight loop only has work while the overlay is open: leaving it running woke the page every frame for the rest of the session.
    if (_slRAFId) { cancelAnimationFrame(_slRAFId); _slRAFId = null; }
    if (_slOverlay) { _slOverlay.style.opacity = '0'; setTimeout(() => { if (_slOverlay && !_slActive) _slOverlay.style.display = 'none'; }, 350); }
}

function _slShow() {
    _slActive = true;
    if (!_slOverlay) _slBuildOverlay();
    _slOverlay.style.display = 'flex';
    requestAnimationFrame(() => { if (_slOverlay) _slOverlay.style.opacity = '1'; });
    if (_slLines && !_slLinesEls.length) _slRenderLines(_slLines);
    if (!_slRAFId) _slRAFId = requestAnimationFrame(_slRAFLoop);
}

function _slToggle() { _slActive ? _slHide() : _slShow(); }

function _slBuildOverlay() {
    if (_slOverlay) return;
    const el = document.createElement('div');
    el.id = 'adam-lyrics-overlay';
    el.style.cssText = 'position:fixed;top:0;left:0;right:0;bottom:0;z-index:99998;display:none;flex-direction:column;align-items:center;justify-content:center;background:rgba(0,0,0,0.86);backdrop-filter:blur(28px);-webkit-backdrop-filter:blur(28px);transition:opacity 0.35s;opacity:0;overflow:hidden;font-family:-apple-system,SF Pro Display,system-ui,sans-serif;box-sizing:border-box;';
    const closeBtn = document.createElement('div');
    closeBtn.innerHTML = _svgCloseLg;
    closeBtn.style.cssText = 'position:absolute;top:20px;right:24px;width:32px;height:32px;display:flex;align-items:center;justify-content:center;color:rgb(var(--adam-ink,255 255 255) / 0.45);cursor:pointer;user-select:none;transition:color 0.15s;z-index:1;border-radius:50%;';
    closeBtn.onmouseenter = () => { closeBtn.style.color = '#fff'; };
    closeBtn.onmouseleave = () => { closeBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.45)'; };
    closeBtn.onclick = () => _slHide();
    const inner = document.createElement('div');
    inner.id = 'adam-sl-inner';
    inner.style.cssText = 'width:100%;max-width:700px;display:flex;flex-direction:column;align-items:center;gap:4px;padding:80px 32px 48px;box-sizing:border-box;overflow-y:auto;max-height:100%;scroll-behavior:smooth;scrollbar-width:none;';
    el.append(closeBtn, inner);
    document.body.appendChild(el);
    _slOverlay = el;
}

function _slRenderLines(lines) {
    if (!_slOverlay) _slBuildOverlay();
    const c = _slOverlay.querySelector('#adam-sl-inner');
    c.innerHTML = '';
    _slLinesEls = []; _slWordEls = []; _slCurLine = -1;
    const FF = '-apple-system,SF Pro Display,system-ui,sans-serif';
    for (const ld of lines) {
        const lineEl = document.createElement('div');
        lineEl.style.cssText = `display:flex;flex-wrap:wrap;align-items:baseline;justify-content:center;gap:2px 4px;padding:8px 12px;border-radius:12px;transition:opacity 0.4s,transform 0.4s;opacity:0.22;transform:scale(0.93);font-size:clamp(17px,3vw,30px);font-weight:600;line-height:1.4;text-align:center;font-family:${FF};cursor:default;width:100%;`;
        const wordEls = [];
        for (const w of ld.words) {
            if (w.ws) { const sp = document.createElement('span'); sp.style.cssText = 'display:inline-block;min-width:5px;'; lineEl.appendChild(sp); wordEls.push(null); continue; }
            const span = document.createElement('span');
            span.textContent = w.text;
            span.style.cssText = 'display:inline-block;border-radius:4px;padding:0 1px;transition:color 0.12s,transform 0.12s;color:rgb(var(--adam-ink,255 255 255) / 0.28);will-change:color,transform;';
            lineEl.appendChild(span);
            wordEls.push(span);
        }
        _slLinesEls.push(lineEl);
        _slWordEls.push(wordEls);
        c.appendChild(lineEl);
    }
}

function _slUpdateHighlight(posMs) {
    if (!_slLines || !_slLinesEls.length) return;
    const lines = _slLines;
    let li = lines.findIndex((l, i) => posMs >= l.begin && (posMs < l.end || i === lines.length - 1 && posMs >= l.begin));
    if (li < 0 && posMs < lines[0].begin) li = -1;
    if (li !== _slCurLine) {
        _slCurLine = li;
        for (let i = 0; i < _slLinesEls.length; i++) _slApplyLineStyle(_slLinesEls[i], i, li);
    }
    if (li >= 0 && _slWordEls[li]) {
        const words  = lines[li].words;
        const wEls   = _slWordEls[li];
        const lastWi = words.reduce((a, w, i) => (!w.ws ? i : a), -1);
        for (let wi = 0; wi < words.length; wi++) {
            const w = words[wi]; if (w.ws || !wEls[wi]) continue;
            _slApplyWordStyle(wEls[wi], w, posMs, wi, lastWi);
        }
    }
}

function _slRAFLoop(ts) {
    _slRAFId = requestAnimationFrame(_slRAFLoop);
    if (!_slActive || !_slLines) return;
    // _slUpdateHighlight rescans every line and restyles every word of the active
    // line, so at a 120 Hz display refresh it is doing that work ~120x/second. Word
    // highlighting is a progress fill: 30 fps is visually indistinguishable and does
    // a quarter of the style writes. Halve it again on battery, where the display is
    // usually 60 Hz anyway and the saving goes straight to runtime.
    const minGapMs = _powerMode === 'full' ? 33 : 66;
    if (ts !== undefined && ts - _slLastPaint < minGapMs) return;
    _slLastPaint = ts ?? 0;
    _slUpdateHighlight((_mkInstance?.currentPlaybackTime || 0) * 1000);
}

export async function _slInitForTrack(assetId) {
    const gen = ++_slGen;
    _slStop();
    // _slStop has just emptied the line lists, so they cannot tell whether the overlay still shows the last track's
    // lyrics: clear it outright, or a track without lyrics keeps displaying the previous one's.
    const slInner = _slOverlay?.querySelector('#adam-sl-inner');
    if (slInner) slInner.innerHTML = '';
    if (!assetId) return;
    try {
        const sf = encodeURIComponent(_mkInstance?.storefrontId ?? 'us');
        const id = encodeURIComponent(assetId);
        let ttml = null;
        // Try syllable-lyrics (word-level) first, fall back to line-level lyrics.
        for (const type of ['syllable-lyrics', 'lyrics']) {
            const r = await fetch(`${ENGINE}/api/v1/lyrics/${id}?sf=${sf}&format=ttml&type=${type}`);
            if (_slGen !== gen) return;
            if (!r.ok) continue;
            const t = await r.text();
            if (_slGen !== gen) return;
            if (t && t.includes('<tt')) { ttml = t; break; }
        }
        if (!ttml || _slGen !== gen) return;
        const lines = _parseTTML(ttml);
        if (!lines?.length || _slGen !== gen) return;
        _slLines = lines;
        // If overlay is already open, render immediately.
        if (_slActive) { _slRenderLines(lines); if (!_slRAFId) _slRAFId = requestAnimationFrame(_slRAFLoop); }
    } catch (_) {}
}
