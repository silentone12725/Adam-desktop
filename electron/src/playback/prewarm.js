// Gapless and hover pre-warming.
import { extractItemId as _extractItemId, isVideoType as _isVideoType } from '../engine/catalog.js';
import { getMUT } from '../engine/mk-dom.js';
import { _prewarmHandlePrecache } from '../engine/gapless-prewarm.js';
import { ENGINE } from './boot.js';
import { _hoverSessions, _hoverInflight, _atmosOn } from './prewarm-state.js';
import { _mkInstance } from './mk-session.js';
import { deleteSession } from './quality-badge.js';
import { shared } from './shared.js';

// A session that arrives after the queue moved on: nothing will take it, so it is released, unless the engine shared it
// with the track now playing.
function _superseded(mk, adamId, sess) {
    const items = mk.queue?.items, pos = mk.queue?.position ?? -1;
    if (pos >= 0 && _extractItemId(items?.[pos + 1]) === adamId) return false;
    if (_extractItemId(mk.nowPlayingItem) !== adamId && sess.sessionId !== shared._sessionId) deleteSession(sess.sessionId);
    return true;
}

// ── Gapless ALAC pre-warm ─────────────────────────────────────────────────────
// Creates an ALAC session for the next queue item and kicks off a background
// disk-cache download on the engine side so VLC can load the track instantly.
// Schedules a gapless retry in 5s. Only retries transient failures — not
// permanent ones (auth errors, codec mismatches). Uses module-level globals.
function _prewarmScheduleRetry(reason) {
    if (shared._nextAlacRetries >= 3) {
        console.warn(`[Adam Gapless] ${reason} — max retries reached, giving up`);
        return;
    }
    shared._nextAlacRetries++;
    console.log(`[Adam Gapless] ${reason} — retry ${shared._nextAlacRetries}/3 in 5s`);
    setTimeout(() => {
        if (shared._nextAlacSession || !shared._nextAlacTried) return;
        shared._nextAlacTried = false;
    }, 5000);
}

// ── Hover pre-warm ────────────────────────────────────────────────────────────
// Fire-and-forget session open triggered on pointerenter over a track element.
// Android does the same thing via HlsKeyConfiguration.prefetchKeyUri — the DRM
// key is fetched as soon as the item enters focus/hover, so the tap/click finds
// everything already resolved.  On desktop every click is preceded by a hover
// giving us ~200–600ms head start on the HLS fetch + DRM license acquisition.

async function _hoverPrewarmById(adamId, isVideo = false) {
    const mk = _mkInstance;
    if (!mk) return;
    if (_hoverSessions.has(adamId) || _hoverInflight.has(adamId)) return;
    _hoverInflight.add(adamId);
    try {
        const sf = mk.storefrontId ?? 'us';
        const lossless = !isVideo && shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality';
        const sessResp = await fetch(`${ENGINE}/api/v1/playback`, {
            method:  'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                assetId:    adamId,
                storefront: sf,
                capabilities: { lossless, hiRes: lossless && shared._streamingQuality === 'hi-res-lossless', atmos: _atmosOn, video: isVideo },
                ...(isVideo ? { mvMaxHeight: shared._mvMaxHeight } : {}),
                token:          mk.developerToken ?? '',
                mediaUserToken: getMUT(),
            }),
        });
        if (!sessResp.ok) return;
        const sess = await sessResp.json();
        // Evict oldest entry when at cap (Map preserves insertion order)
        if (_hoverSessions.size >= 4) {
            const oldest = _hoverSessions.keys().next().value;
            const { sess: old } = _hoverSessions.get(oldest);
            // The engine hands the same session to a later request for the same track: one that is playing now
            // must not be released because it also sat in this list.
            if (old.sessionId !== shared._sessionId) deleteSession(old.sessionId);
            _hoverSessions.delete(oldest);
        }
        _hoverSessions.set(adamId, { sess, isVideo });
        console.log(`[Adam Hover] pre-warmed ${isVideo ? 'MV' : 'audio'} ${adamId} → ${sess.sessionId} codec=${sess.codec} dur=${(sess.durationMs/1000).toFixed(1)}s`);
    } catch (_) {
        // fire-and-forget; ignore all errors
    } finally {
        _hoverInflight.delete(adamId);
    }
}

// Pre-warm only when the pointer rests on an item: sweeping across a grid must not
// open (and evict) an engine session for every song it passes.
const HOVER_INTENT_MS = 350;

export function _installHoverPrewarm() {
    let pendingId = null, timer = null;
    const prewarmSoon = (id, isVideo = false) => {
        if (id === pendingId) return;
        clearTimeout(timer);
        pendingId = id;
        timer = setTimeout(() => { pendingId = null; _hoverPrewarmById(id, isVideo); }, HOVER_INTENT_MS);
    };
    document.addEventListener('pointerenter', (e) => {
        // No capability check: the guard here read _engineCaps.aac, which nothing ever sets, so the pre-warm was
        // off for everyone without lossless. An engine that is not up simply fails the request, which is ignored.
        try {
            let el = e.target;
            for (let depth = 0; depth < 12 && el; depth++) {
                // Same extraction logic as the external-click handler (line ~6442)
                const did = el.dataset?.id || el.dataset?.contentId || el.dataset?.songId;
                if (did) {
                    const numId = did.startsWith('a.') ? did.slice(2) : did;
                    if (/^\d{7,12}$/.test(numId) && numId !== shared._currentAssetId) {
                        prewarmSoon(numId);
                        return;
                    }
                }
                // href on an anchor containing a numeric song/MV ID
                if (el.tagName === 'A' && el.href) {
                    const m = el.href.match(/\/(\d{7,12})(?:[/?#]|$)/);
                    if (m && m[1] !== shared._currentAssetId) {
                        const isMV = el.href.includes('/music-video/');
                        prewarmSoon(m[1], isMV);
                        return;
                    }
                }
                el = el.parentElement;
            }
        } catch (_) {}
    }, { capture: true, passive: true });
}

export async function _prewarmNextAlac() {
    const mk = _mkInstance;
    if (!mk) return;
    const items = mk.queue?.items;
    const pos   = mk.queue?.position ?? -1;
    if (!items || pos < 0 || pos + 1 >= items.length) return;
    const nextItem   = items[pos + 1];
    const nextAdamId = _extractItemId(nextItem);
    if (!nextAdamId) return;
    if (nextItem?.type === 'music-videos' || nextItem?.type === 'musicVideo' ||
        nextItem?.type === 'library-music-videos') return;
    if (!shared._engineCaps.lossless || shared._streamingQuality === 'high-quality') return;

    const nextName = nextItem?.attributes?.name ?? nextAdamId;
    console.log(`[Adam Gapless] opening session for "${nextName}" (${nextAdamId}) attempt=${shared._nextAlacRetries + 1}`);
    const t0 = performance.now();

    try {
        const sf = mk.storefrontId ?? 'us';
        const sessResp = await fetch(`${ENGINE}/api/v1/playback`, {
            method:  'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                assetId:    nextAdamId,
                storefront: sf,
                capabilities: { lossless: true, hiRes: shared._streamingQuality === 'hi-res-lossless', atmos: _atmosOn, video: false },
                token:          mk.developerToken ?? '',
                mediaUserToken: getMUT(),
            }),
        });
        if (!sessResp.ok) {
            const permanent = sessResp.status === 401 || sessResp.status === 403 || sessResp.status === 404;
            if (permanent) {
                console.warn(`[Adam Gapless] session open failed ${sessResp.status} (permanent) — will not retry`);
            } else {
                _prewarmScheduleRetry(`session open failed ${sessResp.status}`);
            }
            return;
        }
        const sess = await sessResp.json();
        const elapsed = ((performance.now() - t0) / 1000).toFixed(2);
        if (sess.codec !== 'alac') {
            console.log(`[Adam Gapless] skipped — engine returned ${sess.codec} (not lossless) in ${elapsed}s — will not retry`);
            deleteSession(sess.sessionId);
            return;
        }
        if (_superseded(mk, nextAdamId, sess)) return;
        shared._nextAlacSession = { adamId: nextAdamId, sess };
        console.log(`[Adam Gapless] session ready ${sess.sessionId} dur=${(sess.durationMs/1000).toFixed(1)}s in ${elapsed}s — kicking off disk cache download`);
        fetch(`${ENGINE}/api/v1/playback/${sess.sessionId}/precache`, { method: 'POST' })
            .then(_prewarmHandlePrecache)
            .catch(() => console.warn('[Adam Gapless] precache request failed — VLC will download on first play'));
    } catch (e) {
        _prewarmScheduleRetry(`pre-warm error: ${e?.message}`);
    }
}

// _fetchAudioAnalysis fetches crossfade/loudness timing for adamId from the
// engine audio-analysis endpoint and stores it in _audioAnalysis.
// Called non-blocking after session open; does not throw.
export async function _fetchAudioAnalysis(adamId, sf) {
    try {
        // No token in the URL: the engine uses the bearer token cached when the
        // playback session was opened.
        const params = new URLSearchParams({ sf: sf || 'us' });
        const r = await fetch(`${ENGINE}/api/v1/audioanalysis/${encodeURIComponent(adamId)}?${params}`);
        if (!r.ok || r.status === 204) return; // 204 = no analysis available
        const data = await r.json();
        // Only store if the session hasn't changed since the fetch started.
        if (shared._currentAssetId === adamId) {
            shared._audioAnalysis = data;
            console.log(`[Adam AA] ${adamId} fadeOut=${data.fadeOut?.startMs}–${data.fadeOut?.endMs}ms bpm=${data.bpm || '?'}`);
        }
    } catch { /* non-critical — silence errors */ }
}

export async function _prewarmNextAac() {
    const mk = _mkInstance;
    if (!mk) return;
    const items = mk.queue?.items;
    const pos   = mk.queue?.position ?? -1;
    if (!items || pos < 0 || pos + 1 >= items.length) return;
    const nextItem   = items[pos + 1];
    const nextAdamId = _extractItemId(nextItem);
    if (!nextAdamId) return;
    if (nextItem?.type === 'music-videos' || nextItem?.type === 'musicVideo' ||
        nextItem?.type === 'library-music-videos') return;
    // If lossless is active, _prewarmNextAlac handles gapless — skip here.
    if (shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality') return;

    const nextName = nextItem?.attributes?.name ?? nextAdamId;
    console.log(`[Adam Gapless AAC] opening session for "${nextName}" (${nextAdamId})`);
    const t0 = performance.now();
    try {
        const sf = mk.storefrontId ?? 'us';
        const sessResp = await fetch(`${ENGINE}/api/v1/playback`, {
            method:  'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                assetId:    nextAdamId,
                storefront: sf,
                capabilities: { lossless: false, atmos: _atmosOn, video: false },
                token:          mk.developerToken ?? '',
                mediaUserToken: getMUT(),
            }),
        });
        if (!sessResp.ok) return;
        const sess = await sessResp.json();
        const elapsed = ((performance.now() - t0) / 1000).toFixed(2);
        if (_superseded(mk, nextAdamId, sess)) return;
        shared._nextAacSession = { adamId: nextAdamId, sess };
        console.log(`[Adam Gapless AAC] session ready ${sess.sessionId} codec=${sess.codec} dur=${(sess.durationMs/1000).toFixed(1)}s in ${elapsed}s`);
    } catch (e) {
        console.warn(`[Adam Gapless AAC] pre-warm error: ${e?.message}`);
    }
}

export async function _prewarmNextMv() {
    const mk = _mkInstance;
    if (!mk) return;
    const items = mk.queue?.items;
    const pos   = mk.queue?.position ?? -1;
    if (!items || pos < 0 || pos + 1 >= items.length) return;
    const nextItem = items[pos + 1];
    if (!_isVideoType(nextItem?.type)) return;
    const nextAdamId = _extractItemId(nextItem);
    if (!nextAdamId) return;

    const nextName = nextItem?.attributes?.name ?? nextAdamId;
    console.log(`[Adam Gapless MV] opening session for "${nextName}" (${nextAdamId})`);
    const t0 = performance.now();
    try {
        const sf = mk.storefrontId ?? 'us';
        const sessResp = await fetch(`${ENGINE}/api/v1/playback`, {
            method:  'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                assetId:    nextAdamId,
                storefront: sf,
                capabilities: { lossless: false, atmos: false, video: true },
                mvMaxHeight:    shared._mvMaxHeight,
                token:          mk.developerToken ?? '',
                mediaUserToken: getMUT(),
            }),
        });
        if (!sessResp.ok) return;
        const sess = await sessResp.json();
        const elapsed = ((performance.now() - t0) / 1000).toFixed(2);
        if (_superseded(mk, nextAdamId, sess)) return;
        shared._nextMvSession = { adamId: nextAdamId, sess };
        console.log(`[Adam Gapless MV] session ready ${sess.sessionId} dur=${(sess.durationMs/1000).toFixed(1)}s in ${elapsed}s`);
    } catch (e) {
        console.warn(`[Adam Gapless MV] pre-warm error: ${e?.message}`);
    }
}

// Aborts and clears any pre-opened next-track audio stream. Safe to call twice.
let _nextAacPrefetch = null; // { sessionId, ctrl } while the pre-open is still connecting

export function _discardNextAacStream() {
    if (_nextAacPrefetch) { try { _nextAacPrefetch.ctrl.abort(); } catch (_) {} _nextAacPrefetch = null; }
    if (!shared._nextAacStreamResp) return;
    try { shared._nextAacStreamResp.ctrl.abort(); } catch (_) {}
    try { shared._nextAacStreamResp.resp?.body?.cancel(); } catch (_) {}
    shared._nextAacStreamResp = null;
}

// Opens the next track's audio stream fetch during the current track's tail so
// its connect+TTFB is already paid when _setupMSEPath runs on auto-advance.
// Only fires once per pre-warmed session; a no-op if none is pending.
export function _prefetchNextAacStream() {
    if (!shared._nextAacSession || shared._nextAacStreamResp) return;
    const sess = shared._nextAacSession.sess;
    if (!sess?.sessionId || sess.codec !== 'aac') return;
    const audioPath  = sess.streams?.audio ?? `/api/v1/playback/${sess.sessionId}/audio`;
    const streamBase = `${ENGINE}${audioPath}?raw=1`;
    if (_nextAacPrefetch?.sessionId === sess.sessionId) return;
    const ctrl = new AbortController();
    _nextAacPrefetch = { sessionId: sess.sessionId, ctrl };
    fetch(streamBase, { signal: ctrl.signal }).then(resp => {
        if (_nextAacPrefetch?.ctrl === ctrl) _nextAacPrefetch = null;
        if (!resp.ok) { resp.body?.cancel(); return; }
        if (ctrl.signal.aborted) { resp.body?.cancel(); return; }
        shared._nextAacStreamResp = { sessionId: sess.sessionId, resp, ctrl };
        console.log(`[Adam Gapless AAC] stream pre-opened for ${sess.sessionId} — TTFB paid`);
    }).catch(() => { if (_nextAacPrefetch?.ctrl === ctrl) _nextAacPrefetch = null; }); // fall back to a fresh fetch
}
