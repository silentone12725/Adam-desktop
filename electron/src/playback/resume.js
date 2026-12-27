// Resume playback: session persistence.
import { extractItemId as _extractItemId } from '../engine/catalog.js';
import { getMKAudio } from '../engine/mk-dom.js';
import { _histArtUrl, _histEscape } from '../engine/queue-history-view.js';
import { _mkInstance } from './mk-session.js';
import { _svgPlaySm, _svgClose } from './quality-badge.js';
import { _SESSION_KEEPALIVE_MS, _touchSession } from './vlc-poll.js';
import { shared } from './shared.js';

// ── Resume playback (full-session persistence) ────────────────────────────────
// Native music apps continue where you left off. Like pear-desktop (which
// persists the last URL so YouTube Music rehydrates the queue from it), we
// persist the ENTIRE session — the full queue (all containers of song ids),
// the current index, playback modes (shuffle/repeat), and the current track's
// position — to the encrypted store. Apple Music web won't rebuild a play queue
// from a URL, so on launch we rebuild it via MusicKit setQueue({songs}) +
// changeToMediaAtIndex and seek to the saved position. A non-intrusive "Resume"
// chip lets the user opt in rather than auto-playing on launch.
const _RESUME_KEY = 'adam_resume_state';

const _RESUME_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000; // ignore snapshots older than a week

let _resumeState       = null;  // in-memory snapshot, flushed on a timer

let _resumeDirty       = false;

let _resumeFlushTimer  = null;

export function _resumeCurrentPositionSec() {
    if (shared._vlcMode) return shared._vlcPosMs / 1000;
    if (shared._activeMvControls) return shared._activeMvControls.currentTime;
    const a = getMKAudio();
    return a && Number.isFinite(a.currentTime) ? a.currentTime : 0;
}

// Capture the full session into memory (cheap — no IPC). Flushed by the timer.
export function _resumeMark() {
    if (!shared._resumeEnabled) return;
    const item = _mkInstance?.nowPlayingItem;
    if (!item || !shared._currentAssetId) return;
    const a = item.attributes ?? {};
    _resumeState = {
        v:            2,
        // Full queue snapshot: every container's song-id list, plus position.
        containers:   shared._sessionContainers.map(c => ({ ...c, items: c.items.slice(), sourceItems: c.sourceItems?.slice() })),
        containerIdx: shared._sessionContainerIdx,
        itemIdx:      shared._sessionItemIdx,
        shuffle:      _mkInstance?.shuffleMode === 1,
        repeat:       _mkInstance?.repeatMode ?? 0,
        adamId:       shared._currentAssetId,
        name:         a.name || '',
        artist:       a.artistName || '',
        artworkUrl:   _histArtUrl(a.artwork, 128),
        positionSec:  Math.max(0, Math.round(_resumeCurrentPositionSec())),
        durationSec:  Math.round(shared._durationSec || (a.durationInMillis || 0) / 1000),
        savedAt:      Date.now(),
    };
    _resumeDirty = true;
}

export async function _resumeFlush() {
    if (!_resumeDirty || !_resumeState) return;
    _resumeDirty = false;
    try { await window.adamBridge?.storeWrite(_RESUME_KEY, JSON.stringify(_resumeState)); } catch (_) {}
}

export function _resumeClear() {
    _resumeState = null; _resumeDirty = false;
    window.adamBridge?.storeDelete(_RESUME_KEY).catch(() => {});
}

// `keep` is set after a memory-maintenance reload (main.mjs): the page reloaded while nobody was
// looking, so the chip waits for the user instead of vanishing after 20 s.
function _resumeShowChip(mk, saved, keep = false) {
    if (document.getElementById('adam-resume-chip')) return;
    const FF = 'font-family:-apple-system,SF Pro Text,system-ui,sans-serif;';
    const chip = document.createElement('div');
    chip.id = 'adam-resume-chip';
    if (keep) chip.dataset.keep = '1';
    chip.style.cssText = 'position:fixed;bottom:110px;right:22px;z-index:99997;display:flex;align-items:center;gap:12px;' +
        // Apple-style material: translucent, so the blur (the same one the rest of the glass UI uses,
        // including its Settings value) shows what is behind; a hairline and a top highlight define the edge.
        'max-width:360px;padding:12px 14px;border-radius:16px;background:rgb(var(--adam-surface,48 48 52) / 0.5);' +
        'border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.16);' +
        'box-shadow:0 8px 32px rgba(0,0,0,0.38),inset 0 0.5px 0 rgb(var(--adam-ink,255 255 255) / 0.18);' +
        'backdrop-filter:blur(var(--adam-glass-blur,28px)) saturate(1.8);' +
        '-webkit-backdrop-filter:blur(var(--adam-glass-blur,28px)) saturate(1.8);' +
        'transform:translateY(20px);opacity:0;transition:transform 0.3s,opacity 0.3s;' + FF;
    if (saved.artworkUrl) {
        const art = document.createElement('img');
        art.src = saved.artworkUrl;
        art.style.cssText = 'width:44px;height:44px;border-radius:6px;flex-shrink:0;object-fit:cover;';
        chip.appendChild(art);
    }
    const txt = document.createElement('div');
    txt.style.cssText = 'flex:1;min-width:0;';
    const pos = `${Math.floor(saved.positionSec / 60)}:${String(saved.positionSec % 60).padStart(2, '0')}`;
    const queueLen = (saved.containers || []).reduce((n, c) => n + (c.items?.length || 0), 0);
    const label = queueLen > 1 ? `Resume from ${pos} · ${queueLen} tracks` : `Resume from ${pos}`;
    txt.innerHTML =
        `<div style="font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.45);margin-bottom:2px;">${label}</div>` +
        `<div style="font-size:13px;color:rgb(var(--adam-ink,255 255 255));font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${_histEscape(saved.name)}</div>` +
        `<div style="font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.55);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${_histEscape(saved.artist)}</div>`;
    chip.appendChild(txt);
    const playBtn = document.createElement('button');
    playBtn.innerHTML = _svgPlaySm;
    // A neutral glass button, not the brand red: the chip should not outshine what is being played.
    const _playBg = 'rgb(var(--adam-ink,255 255 255) / 0.16)', _playBgHover = 'rgb(var(--adam-ink,255 255 255) / 0.26)';
    playBtn.style.cssText = 'width:36px;height:36px;flex-shrink:0;border-radius:50%;border:none;cursor:pointer;' +
        `background:${_playBg};color:#fff;display:flex;align-items:center;justify-content:center;transition:background 0.15s;`;
    playBtn.onmouseenter = () => { playBtn.style.background = _playBgHover; };
    playBtn.onmouseleave = () => { playBtn.style.background = _playBg; };
    playBtn.setAttribute('aria-label', 'Resume playback');
    const dismiss = document.createElement('button');
    dismiss.innerHTML = _svgClose;
    dismiss.style.cssText = 'width:24px;height:24px;flex-shrink:0;border-radius:50%;border:none;cursor:pointer;' +
        'background:rgb(var(--adam-ink,255 255 255) / 0.08);color:rgb(var(--adam-ink,255 255 255) / 0.6);display:flex;align-items:center;justify-content:center;';
    dismiss.setAttribute('aria-label', 'Dismiss');
    const onPlayback = () => { if (mk.isPlaying) close(); };
    const close = () => {
        chip.style.opacity = '0'; chip.style.transform = 'translateY(20px)'; setTimeout(() => chip.remove(), 300);
        try { mk.removeEventListener('playbackStateDidChange', onPlayback); } catch (_) {}
        window.adamBridge?.storeDelete('adam_mem_reload').catch(() => {});
    };
    // Starting anything else makes the old session moot.
    if (keep) { try { mk.addEventListener('playbackStateDidChange', onPlayback); } catch (_) {} }
    dismiss.onclick = close;
    playBtn.onclick = () => { close(); _resumePlay(mk, saved); };
    chip.append(playBtn, dismiss);
    document.body.appendChild(chip);
    requestAnimationFrame(() => { chip.style.opacity = '1'; chip.style.transform = 'translateY(0)'; });
    // Auto-dismiss after 20s if untouched.
    if (!keep) setTimeout(() => { if (document.getElementById('adam-resume-chip')) close(); }, 20000);
}

// Seek to the saved position once the target track is actually playing —
// existing seek machinery routes to VLC SetTime or MSE network seek by codec.
export function _resumeSeekWhenReady(mk, saved) {
    if (!saved.positionSec) return;
    let tries = 0;
    const iv = setInterval(() => {
        tries++;
        const ready = shared._currentAssetId === saved.adamId && shared._durationSec > 0;
        // Seek inside the buffer when the download has reached the position (a native seek, no refetch);
        // seeking into data that is still arriving races the stream that is filling it.
        const sb = shared._activeSb;
        const buffered = !!sb && sb.buffered.length > 0 && sb.buffered.end(sb.buffered.length - 1) > saved.positionSec + 2;
        if (ready && (buffered || shared._streamComplete || tries > 120)) { // ~30s, then seek over the network
            clearInterval(iv);
            try { mk.seekToTime(Math.min(saved.positionSec, shared._durationSec - 1)); } catch (_) {}
        } else if (tries > 160) {
            clearInterval(iv);
        }
    }, 250);
}

async function _resumePlay(mk, saved) {
    // Each MusicKit queue represents a single container. Keep the others for cross-list Previous/Next.
    const containers = Array.isArray(saved.containers) ? saved.containers : [];
    shared._sessionContainers = containers.map(c => ({ ...c, items: Array.isArray(c?.items) ? c.items.slice() : [],
        sourceItems: Array.isArray(c?.sourceItems) ? c.sourceItems.slice() : undefined, queueNeedsReset: false, queueMirrored: false }));
    let ci = saved.containerIdx ?? 0;
    if (!shared._sessionContainers[ci]?.items.includes(saved.adamId)) {
        ci = shared._sessionContainers.findIndex(c => c.items.includes(saved.adamId));
    }
    const container = shared._sessionContainers[ci];
    const ids = container?.items ?? [];
    const ii = ids[saved.itemIdx] === saved.adamId ? saved.itemIdx : ids.indexOf(saved.adamId);
    shared._sessionContainerIdx = ci;
    shared._sessionItemIdx = ii;
    try {
        if (typeof saved.shuffle === 'boolean') mk.shuffleMode = saved.shuffle ? 1 : 0;
        if (Number.isFinite(saved.repeat)) mk.repeatMode = saved.repeat;
        if (ii >= 0) {
            await mk.setQueue({ songs: ids });
            if (typeof saved.shuffle === 'boolean') mk.shuffleMode = saved.shuffle ? 1 : 0;
            // Without updateItems (or if MusicKit ignores it) a shuffled queue keeps MusicKit's fresh order: only the
            // saved song and occurrence are restored. That is the intended fallback.
            if (typeof mk.queue?.updateItems === 'function') {
                const itemsById = new Map();
                for (const item of mk.queue.items) {
                    const id = _extractItemId(item);
                    if (!itemsById.has(id)) itemsById.set(id, []);
                    itemsById.get(id).push(item);
                }
                const ordered = ids.map(id => itemsById.get(id)?.shift());
                if (ordered.every(Boolean)) await mk.queue.updateItems(ordered);
            }
            // Read back the actual order. The SDK may skip unavailable items, deduplicate or ignore updateItems.
            const liveIds = (mk.queue?.items ?? []).map(_extractItemId);
            const matches = [];
            for (let i = 0; i < liveIds.length; i++) {
                if (liveIds[i] === saved.adamId) matches.push(i);
            }
            if (matches.length && liveIds.every(Boolean)) {
                const occurrence = ids.slice(0, ii).filter(id => id === saved.adamId).length;
                const liveIndex = matches[Math.min(occurrence, matches.length - 1)];
                container.items = liveIds;
                container.queueMirrored = true;
                shared._sessionItemIdx = liveIndex;
                await mk.changeToMediaAtIndex(liveIndex);
                _resumeSeekWhenReady(mk, saved);
                return;
            }
        }
    } catch (error) {
        console.warn('[Adam Resume] Could not restore queue:', error?.message);
    }
    // The saved song was missing or the snapshot predates queue persistence.
    try {
        const single = { items: [saved.adamId] };
        if (ci >= 0) shared._sessionContainers[ci] = single;
        else { shared._sessionContainers.push(single); shared._sessionContainerIdx = shared._sessionContainers.length - 1; }
        shared._sessionItemIdx = 0;
        await mk.setQueue({ song: saved.adamId });
        await mk.play();
        _resumeSeekWhenReady(mk, saved);
    } catch (error) { console.warn('[Adam Resume] Could not play saved track:', error?.message); }
}

export async function _resumeSetup(mk) {
    try {
        const raw = await window.adamBridge?.storeRead('resumeEnabled');
        if (raw === 'false' || raw === false) shared._resumeEnabled = false;
    } catch (_) {}
    // Save hooks are always installed; _resumeMark no-ops when disabled.
    if (!_resumeFlushTimer) _resumeFlushTimer = setInterval(_resumeFlush, 15000);
    if (!window._adamSessionKeepalive) window._adamSessionKeepalive = setInterval(_touchSession, _SESSION_KEEPALIVE_MS);
    window.addEventListener('pagehide', _resumeFlush);
    document.addEventListener('visibilitychange', () => { if (document.hidden) _resumeFlush(); });
    // Main process sends this just before quitting — flush immediately so the
    // 300ms window in before-quit is enough for the IPC write to land in _storeCache.
    window.adamBridge?.onFlushAndQuit?.(() => { _resumeMark(); _resumeFlush(); });
    const audio = getMKAudio();
    if (audio) {
        audio.addEventListener('timeupdate', _resumeMark);       // in-memory only
        audio.addEventListener('pause', () => { _resumeMark(); _resumeFlush(); });
    }
    if (!shared._resumeEnabled) return;
    let saved = null;
    try { const raw = await window.adamBridge?.storeRead(_RESUME_KEY); if (raw) saved = JSON.parse(raw); } catch (_) {}
    if (!saved?.adamId) return;
    if (Date.now() - (saved.savedAt || 0) > _RESUME_MAX_AGE_MS) { _resumeClear(); return; }
    // Offer resume when there's a real queue to restore (>1 track) OR a
    // meaningful mid-track position. Skip only the trivial case: a single track
    // barely started, where "resume" adds nothing.
    const queueLen = (saved.containers || []).reduce((n, c) => n + (c.items?.length || 0), 0);
    const midTrack = saved.positionSec >= 5 && !(saved.durationSec && saved.positionSec > saved.durationSec - 5);
    if (queueLen <= 1 && !midTrack) { window.adamBridge?.storeDelete('adam_mem_reload').catch(() => {}); return; }
    let keep = false;
    try { const t = Number(await window.adamBridge?.storeRead('adam_mem_reload')); keep = t > 0 && Date.now() - t < 12 * 3600 * 1000; } catch (_) {}
    _resumeShowChip(mk, saved, keep);
}
