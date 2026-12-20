// Pure helpers for rendering synced/syllable lyrics: time parsing and per-element highlight style.
// No shared state — each call acts only on the element/values passed in.

// _ttmlMs — "H:MM:SS", "MM:SS", or a bare seconds value, as TTML/LRC-derived lyric APIs use, to ms.
export function _ttmlMs(t) {
    if (!t) return 0;
    const p = t.split(':').map(Number);
    if (p.length === 3) return Math.round((p[0]*3600 + p[1]*60 + p[2]) * 1000);
    if (p.length === 2) return Math.round((p[0]*60 + p[1]) * 1000);
    return Math.round(parseFloat(t) * 1000);
}

// _slApplyLineStyle — fade/scale a synced-lyrics line relative to the currently active line index li.
export function _slApplyLineStyle(e, i, li) {
    if (i === li) { e.style.opacity = '1'; e.style.transform = 'scale(1)'; e.scrollIntoView?.({behavior: 'smooth', block: 'center'}); }
    else if (i < li) { e.style.opacity = '0.15'; e.style.transform = 'scale(0.91)'; }
    else { e.style.opacity = '0.22'; e.style.transform = 'scale(0.93)'; }
}

// _slApplyWordStyle — highlight one syllable/word span against the current playback position.
export function _slApplyWordStyle(sp, w, posMs, wi, lastWi) {
    const on   = posMs >= w.begin && (posMs < w.end || wi === lastWi);
    const past = posMs >= w.end && wi < lastWi;
    if (on)        { sp.style.color = '#fff'; sp.style.transform = 'scale(1.06)'; }
    else if (past) { sp.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.48)'; sp.style.transform = 'scale(1)'; }
    else           { sp.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.28)'; sp.style.transform = 'scale(1)'; }
}
