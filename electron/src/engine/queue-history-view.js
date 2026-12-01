// Pure rendering helpers for the sidebar Queue History panel. No shared state.

// _histArtUrl — an artwork URL template at a fixed square size, or null if the item has none.
export function _histArtUrl(artwork, size = 48) {
    if (!artwork?.url) return null;
    return artwork.url.replace('{w}', size).replace('{h}', size);
}

// _histEscape — HTML-escape a string for safe interpolation into the panel's innerHTML.
export function _histEscape(s) {
    return String(s || '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;');
}

// _histFmtDur — milliseconds to "m:ss".
export function _histFmtDur(ms) {
    if (!ms) return '';
    const s = Math.round(ms / 1000);
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

// _histInjectStyles — injects the panel's CSS once (idempotent: checks for its own <style> tag).
export function _histInjectStyles() {
    if (document.getElementById('adam-hist-css')) return;
    const s = document.createElement('style');
    s.id = 'adam-hist-css';
    s.textContent = `
.side-panel[data-adam-queue-view]:not([hidden]):not([inert]):not([aria-hidden="true"]) {
    display: flex;
    flex-direction: column;
}
.side-panel[data-adam-queue-view] > .side-panel-header-wrapper { flex: 0 0 auto; }
.adam-queue-tabs {
    display: flex;
    gap: 4px;
    padding: 4px 20px 12px;
    flex: 0 0 auto;
    z-index: 7;
}
.adam-queue-tabs button {
    flex: 1;
    padding: 7px 10px;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: inherit;
    font: inherit;
    cursor: pointer;
}
.adam-queue-tabs button[aria-selected="true"] { background: rgba(128,128,128,.2); }
.adam-queue-tabs button:focus-visible { outline: 2px solid currentColor !important; outline-offset: -2px; }
.side-panel[data-adam-queue-view] > .side-panel-content {
    flex: 1;
    min-height: 0;
    height: auto !important;
}
.side-panel[data-adam-queue-view="history"] > .side-panel-content,
.side-panel[data-adam-queue-view="history"] > .side-panel-empty,
.side-panel[data-adam-queue-view="history"] .side-panel-controls { display: none !important; }
#adam-history-section {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: thin;
    padding-bottom: 16px;
}
#adam-history-section[hidden] { display: none !important; }
.adam-hs-list { padding-bottom: 4px; }
.adam-hs-item {
    width: 100%;
    border: 0;
    background: transparent;
    color: inherit;
    text-align: start;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 4px var(--side-panel-horizontal-padding, 20px);
    min-height: 44px;
    cursor: pointer;
    border-radius: 6px;
    transition: background .12s;
    box-sizing: border-box;
}
.adam-hs-item:focus-visible { outline: 2px solid currentColor !important; outline-offset: -2px; }
.adam-hs-item:hover { background: var(--systemFillTertiary, rgba(128,128,128,.14)); }
.adam-hs-art {
    width: 40px;
    height: 40px;
    border-radius: 4px;
    object-fit: cover;
    flex-shrink: 0;
    background: rgba(128,128,128,.18);
}
.adam-hs-art-ph { background: rgba(128,128,128,.18); }
.adam-hs-meta { min-width: 0; flex: 1; }
.adam-hs-name {
    font-size: 13px;
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.adam-hs-artist {
    font-size: 11px;
    opacity: .55;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.adam-hs-dur {
    font-size: 11px;
    font-variant-numeric: tabular-nums;
    opacity: .55;
    flex-shrink: 0;
    padding-left: 6px;
}`;
    document.head.appendChild(s);
}
