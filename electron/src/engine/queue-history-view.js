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
#adam-history-section {
    border-bottom: 1px solid var(--separator, rgba(128,128,128,.18));
    padding-bottom: 8px;
    margin-bottom: 4px;
}
.adam-hs-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 10px var(--side-panel-horizontal-padding, 20px) 8px;
}
.adam-hs-title {
    font-size: 17px;
    font-weight: 700;
    letter-spacing: normal;
    text-transform: none;
    opacity: 1;
}
.adam-hs-list { padding-bottom: 4px; max-height: 300px; overflow-y: auto; scrollbar-width: thin; }
.adam-hs-item {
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
