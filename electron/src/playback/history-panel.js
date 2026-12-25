// Queue history panel.
import { extractItemId as _extractItemId } from '../engine/catalog.js';
import { _histArtUrl, _histFmtDur } from '../engine/queue-history-view.js';
import { _histRender } from './hotkeys.js';

// ── Queue History Panel ───────────────────────────────────────────────────────

const _HIST_KEY = 'adam_play_history';

const _HIST_MAX = 50;

export let _queueHistory = [];

// Load from encrypted store (async). Falls back to legacy localStorage on first run.
export async function _histLoadAsync() {
    try {
        const raw = await window.adamBridge?.storeRead(_HIST_KEY);
        if (raw) { const h = JSON.parse(raw); if (Array.isArray(h)) { _queueHistory = h; return; } }
    } catch (_) {}
    // Migration: read legacy plaintext localStorage and re-save encrypted
    try {
        const legacy = localStorage.getItem(_HIST_KEY);
        if (legacy) {
            const h = JSON.parse(legacy);
            if (Array.isArray(h)) _queueHistory = h;
            await window.adamBridge?.storeWrite(_HIST_KEY, JSON.stringify(_queueHistory));
            localStorage.removeItem(_HIST_KEY);
        }
    } catch (_) {}
}

async function _histSaveAsync() {
    try {
        await window.adamBridge?.storeWrite(_HIST_KEY, JSON.stringify(_queueHistory));
    } catch (_) {}
}

export function _histPush(item) {
    if (!item) return;
    const entry = {
        name:       item.attributes?.name       || '',
        artist:     item.attributes?.artistName || '',
        artworkUrl: _histArtUrl(item.attributes?.artwork),
        duration:   _histFmtDur(item.attributes?.durationInMillis),
        id:         item.id,
        catalogId:  _extractItemId(item),
        ts:         Date.now(),
    };
    if (!entry.name || !entry.catalogId) return;
    const same = (h) => h.catalogId === entry.catalogId || h.id === entry.id;
    if (_queueHistory[0] && same(_queueHistory[0])) return; // the track playing again straight away is not a new entry
    _queueHistory = _queueHistory.filter(h => !same(h));
    _queueHistory.unshift(entry);
    if (_queueHistory.length > _HIST_MAX) _queueHistory.length = _HIST_MAX;
    _histSaveAsync();
    _histRender();
}

export function _histClear() {
    _queueHistory = [];
    window.adamBridge?.storeDelete(_HIST_KEY).catch(() => {});
    _histRender();
}
