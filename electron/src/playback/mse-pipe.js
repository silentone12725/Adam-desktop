// MSE pipe and seek (AAC path).
import { lengthDiffers } from '../engine/track-end.js';
import { _sbWaitUpdate, _throttleForward } from '../engine/mse-buffer.js';
import { _mkInstance, bridgeDuration } from './mk-session.js';
import { shared } from './shared.js';

// ── MSE pipe + seek (AAC path) ────────────────────────────────────────────────

async function _sbRemove(ms, sb, start, end) {
    if (ms.readyState !== 'open' || end <= start) return;
    await _sbWaitUpdate(sb, 0);
    if (ms.readyState !== 'open') return;
    await new Promise((res, rej) => {
        sb.addEventListener('updateend', res, { once: true });
        sb.addEventListener('error',     rej, { once: true });
        sb.remove(start, end);
    });
}

async function _sbEvictPlayed(ms, sb, audio, aggressiveSecs) {
    if (ms.readyState !== 'open' || sb.buffered.length === 0) return;
    const evictEnd = Math.max(0, audio.currentTime - aggressiveSecs);
    if (evictEnd > sb.buffered.start(0) + 1) await _sbRemove(ms, sb, sb.buffered.start(0), evictEnd);
}

function _cacheAudioChunk(localSessionId, value) {
    if (!shared._chunkCache || shared._chunkCache.sessionId !== localSessionId || shared._chunkCache.byteSize >= 80 * 1024 * 1024) return;
    const copy = new Uint8Array(value.byteLength);
    copy.set(value);
    shared._chunkCache.chunks.push(copy);
    shared._chunkCache.byteSize += value.byteLength;
}

async function _appendWithRetry(sb, value, ms, audio, signal, BACKWARD_SECS, chunks) {
    try {
        sb.appendBuffer(value);
    } catch (e) {
        if (e.name === 'InvalidStateError') {
            // Browser triggered an internal buffer op between our waitUpdate() check and
            // appendBuffer() — typically happens when video playback starts mid-pipe.
            await _sbWaitUpdate(sb, chunks);
            if (signal.aborted) throw new Error('aborted');
            sb.appendBuffer(value);
        } else if (e.name === 'QuotaExceededError') {
            let appended = false;
            for (let attempt = 0; !appended; attempt++) {
                await new Promise(r => setTimeout(r, 300));
                if (signal.aborted) throw new Error('aborted');
                await _sbEvictPlayed(ms, sb, audio, attempt >= 2 ? 30 : BACKWARD_SECS);
                await _sbWaitUpdate(sb, chunks);
                try { sb.appendBuffer(value); appended = true; }
                catch (e2) { if (e2.name !== 'QuotaExceededError') throw e2; }
            }
        } else { throw e; }
    }
}

export async function pipeToSourceBuffer(sb, audio, streamUrlOrResp, signal, ms, durationSec, t0) {
    const localSessionId = shared._sessionId;
    // AAC MSE buffer window. Capped well below the old 900s/900s: a normal song
    // ends before either bound is reached, so this only bounds long tracks
    // (mixes, podcasts) — holding ~8 MB instead of ~30 MB and re-buffering far
    // less after a decode error. 240s forward still rides out any network blip;
    // 120s back keeps short backward seeks in-buffer. AAC/MSE path only — ALAC
    // plays through VLC and never touches these.
    const FORWARD_SECS  = 240;
    const BACKWARD_SECS = 120;
    let resp;
    if (typeof streamUrlOrResp === 'string') {
        resp = await fetch(streamUrlOrResp, { signal });
        if (!resp.ok) throw new Error(`Engine stream ${resp.status}`);
        console.log(`[Adam Engine] Stream open +${((performance.now()-t0)/1000).toFixed(2)}s`);
    } else {
        resp = streamUrlOrResp;
        console.log(`[Adam Engine] Stream open (seek) +${((performance.now()-t0)/1000).toFixed(2)}s`);
    }

    const reader = resp.body.getReader();
    let chunks = 0;
    try {

    while (true) {
        if (signal.aborted) throw new Error('aborted');
        const { done, value } = await reader.read();
        if (done) {
            console.log(`[Adam Engine] Stream done (${chunks} chunks) +${((performance.now()-t0)/1000).toFixed(2)}s`);
            break;
        }
        chunks++;

        if (ms.readyState === 'closed' || audio.error) throw new Error(`MediaSource closed or audio error: ms=${ms.readyState} err=${audio.error?.code}`);

        _cacheAudioChunk(localSessionId, value);

        if (sb.buffered.length > 0 && audio.currentTime > sb.buffered.start(0) + BACKWARD_SECS + 1) {
            await _sbEvictPlayed(ms, sb, audio, BACKWARD_SECS);
        }

        await _throttleForward(ms, sb, audio, signal, FORWARD_SECS);

        await _sbWaitUpdate(sb, chunks);
        if (signal.aborted) throw new Error('aborted');
        if (ms.readyState === 'closed' || audio.error) throw new Error(`MediaSource closed or audio error [post-wait]: ms=${ms.readyState} err=${audio.error?.code}`);
        await _appendWithRetry(sb, value, ms, audio, signal, BACKWARD_SECS, chunks);
    }

    await _sbWaitUpdate(sb, chunks);
    if (!signal.aborted && ms.readyState === 'open') {
        if (durationSec > 0) { try { ms.duration = durationSec; } catch (_) {} }
        ms.endOfStream();
        shared._streamComplete = true;
        console.log(`[Adam Engine] Stream complete +${((performance.now()-t0)/1000).toFixed(2)}s`);
        // endOfStream() snaps the element's duration to where the audio really ends. That, not the reported length,
        // is the track's length: shorter audio must not wait for the missing seconds, longer audio must not be cut.
        if (lengthDiffers(audio.duration, shared._durationSec)) {
            console.log(`[Adam Engine] the audio is ${audio.duration.toFixed(1)}s, not the reported ${shared._durationSec.toFixed(1)}s: using the audio's length`);
            shared._durationSec = audio.duration;
            if (_mkInstance) bridgeDuration(_mkInstance, shared._durationSec);
        }
        // Restore native audio.load() so MK can advance the queue when the
        // audio element fires 'ended'. Without this, MK's queue-advance call
        // to audio.load() hits our no-op shadow and hangs indefinitely —
        // nowPlayingItemDidChange never fires and the next track never starts.
        try { delete audio.load; } catch (_) {}
    }
    } finally {
        reader.cancel().catch(() => {});
    }
}

async function _mseFinalizeCacheInject(ms, sb, audio, pipeCtrl, mySC, wasStreamComplete, seekSec) {
    if (pipeCtrl.signal.aborted || shared._seekFetchCtrl !== mySC) return;
    await _sbWaitUpdate(sb, 0);
    if (wasStreamComplete) {
        if (ms.readyState === 'open') {
            if (shared._durationSec > 0) { try { ms.duration = shared._durationSec; } catch (_) {} }
            ms.endOfStream(); shared._streamComplete = true;
        }
    } else if (shared._seekable && shared._activeStreamBase) {
        const bufEnd = sb.buffered.length > 0 ? sb.buffered.end(sb.buffered.length - 1) : seekSec;
        let resumeResp;
        try { resumeResp = await fetch(`${shared._activeStreamBase}&t=${bufEnd.toFixed(3)}`, { signal: pipeCtrl.signal }); }
        catch (_) { return; }
        if (!resumeResp.ok || pipeCtrl.signal.aborted || shared._seekFetchCtrl !== mySC) { resumeResp?.body?.cancel(); return; }
        await pipeToSourceBuffer(sb, audio, resumeResp, pipeCtrl.signal, ms, shared._durationSec, performance.now());
    }
}

async function _mseCacheReInjectBody(sb, ms, audio, cacheSnap, pipeCtrl, mySC, wasStreamComplete, seekSec) {
    const waitIdle = () => new Promise((res, rej) => {
        if (!sb.updating) return res();
        const done = () => { sb.removeEventListener('updateend', done); sb.removeEventListener('error', fail); res(); };
        const fail = () => { sb.removeEventListener('updateend', done); sb.removeEventListener('error', fail); rej(new Error('SB error during cache re-inject')); };
        sb.addEventListener('updateend', done, { once: true });
        sb.addEventListener('error',     fail, { once: true });
    });
    try {
        await waitIdle();
        if (pipeCtrl.signal.aborted || ms.readyState !== 'open') return;
        try { sb.abort(); } catch (_) {}
        if (sb.buffered.length > 0) sb.remove(0, Infinity);
        await waitIdle();
        // Discard decoded frames before seekSec so playback starts sample-
        // accurately at the target without MDCT warmup artifacts.
        // Reset to 0 in the canplay handler after the seek resolves.
        try { sb.appendWindowStart = seekSec; } catch (_) {}
        for (const chunk of cacheSnap.chunks) {
            if (pipeCtrl.signal.aborted) return;
            await waitIdle();
            if (pipeCtrl.signal.aborted || ms.readyState !== 'open') return;
            try { sb.appendBuffer(chunk); }
            catch (e) { if (e.name === 'QuotaExceededError') console.warn('[Adam MSE] cache re-inject quota exceeded'); return; }
        }
        await _mseFinalizeCacheInject(ms, sb, audio, pipeCtrl, mySC, wasStreamComplete, seekSec);
    } catch (e) {
        if (!pipeCtrl.signal.aborted) console.error('[Adam MSE] cache re-inject error:', e.message);
    }
}

function _mseCacheSeek(sb, audio, ms, seekSec) {
    if (Math.abs(shared._seekTarget - seekSec) < 0.5) {
        console.log(`[Adam MSE] Seek ${seekSec.toFixed(2)}s → cache guard`);
        return;
    }
    shared._seekTarget = seekSec;
    const wasPlaying = !audio.paused;
    const cacheSnap = shared._chunkCache;
    const wasStreamComplete = shared._streamComplete;
    shared._streamComplete = false;

    if (shared._seekFetchCtrl) { shared._seekFetchCtrl.abort(); }
    shared._seekFetchCtrl = new AbortController();
    const mySC = shared._seekFetchCtrl;

    if (shared._pipeCtrl) { shared._pipeCtrl.abort(); shared._pipeCtrl = null; }
    shared._pipeCtrl = new AbortController();
    const pipeCtrl = shared._pipeCtrl;

    console.log(`[Adam MSE] Seek ${seekSec.toFixed(2)}s → cache re-inject (${(cacheSnap.byteSize / 1e6).toFixed(1)} MB)`);
    _mseCacheReInjectBody(sb, ms, audio, cacheSnap, pipeCtrl, mySC, wasStreamComplete, seekSec).catch(() => {});

    // Set currentTime before re-inject so the browser positions itself once
    // the buffer covers seekSec (appendWindowStart filters earlier frames).
    try { shared._nativeCTSet.call(audio, seekSec); } catch (_) {}

    audio.addEventListener('canplay', () => {
        if (pipeCtrl.signal.aborted) return;
        try { sb.appendWindowStart = 0; } catch (_) {}
        shared._seekTarget = -Infinity;
        if (wasPlaying) shared._nativePlay().catch(() => {});
    }, { once: true });
}

async function _mseNetworkSeek(sb, audio, ms, seekSec) {
    const wasStreamComplete = shared._streamComplete;
    if (shared._streamComplete) { shared._seekTarget = -Infinity; shared._streamComplete = false; }

    if (Math.abs(shared._seekTarget - seekSec) < 0.5) { console.log(`[Adam MSE] Seek ${seekSec.toFixed(2)}s → guard`); return; }
    shared._seekTarget = seekSec;

    const wasPlaying = !audio.paused;

    if (shared._seekFetchCtrl) { shared._seekFetchCtrl.abort(); }
    shared._seekFetchCtrl = new AbortController();
    const mySeekCtrl = shared._seekFetchCtrl;

    // A seek that got no stream changed nothing: forget its target, or the guard above swallows the next try.
    const giveUp = () => {
        if (shared._seekFetchCtrl !== mySeekCtrl) return; // a newer seek owns the state
        shared._seekTarget = -Infinity;
        shared._streamComplete = wasStreamComplete;
    };

    const seekUrl = `${shared._activeStreamBase}&t=${seekSec.toFixed(3)}`;
    let resp;
    try {
        resp = await fetch(seekUrl, { signal: AbortSignal.any([mySeekCtrl.signal, shared._abortCtrl?.signal].filter(Boolean)) });
    } catch (e) {
        if (e.name !== 'AbortError') console.warn('[Adam MSE] Seek fetch error:', e.message);
        giveUp();
        return;
    }
    if (!resp.ok) { console.warn(`[Adam MSE] Seek ${resp.status} — not seekable`); giveUp(); return; }
    if (shared._abortCtrl?.signal.aborted || shared._seekFetchCtrl !== mySeekCtrl) { resp.body?.cancel(); return; }

    const actualStart = parseFloat(resp.headers.get('X-Actual-Start') ?? seekSec);
    console.log(`[Adam MSE] Seek → ${seekSec.toFixed(2)}s (actual=${actualStart.toFixed(2)}s)`);

    if (shared._pipeCtrl) { shared._pipeCtrl.abort(); shared._pipeCtrl = null; }

    const waitSBIdle = () => new Promise((res, rej) => {
        if (!sb.updating) return res();
        const done = () => { sb.removeEventListener('updateend', done); sb.removeEventListener('error', fail); res(); };
        const fail = () => { sb.removeEventListener('updateend', done); sb.removeEventListener('error', fail); rej(new Error('SB error during seek')); };
        sb.addEventListener('updateend', done, { once: true });
        sb.addEventListener('error',     fail, { once: true });
    });

    try { await waitSBIdle(); if (ms.readyState === 'open') { sb.abort(); sb.remove(0, Infinity); } await waitSBIdle(); } catch (_) {}

    // Strip decoded frames before seekSec — the engine's sub-segment trimming
    // (PassthroughStreaming) already drops fMP4 fragments ending before seekSec,
    // so appendWindowStart handles the sub-frame boundary and MDCT pre-roll.
    // Reset to 0 in canplay after the seek resolves.
    try { sb.appendWindowStart = seekSec; } catch (_) {}

    // Tell the browser where we want to resume BEFORE the pipe starts filling.
    // It waits for the buffer to cover seekSec, then resolves the seek naturally.
    // onSeeking ignores this (_ourSeekPending=false) so no seek loop.
    try { shared._nativeCTSet.call(audio, seekSec); } catch (_) {}

    shared._pipeCtrl = new AbortController();
    const pipeCtrl = shared._pipeCtrl;

    pipeToSourceBuffer(sb, audio, resp, pipeCtrl.signal, ms, shared._durationSec, performance.now()).catch(e => {
        if (!pipeCtrl.signal.aborted) console.error('[Adam MSE] Seek pipe error:', e.message);
    });

    audio.addEventListener('canplay', () => {
        if (pipeCtrl.signal.aborted) return;
        try { sb.appendWindowStart = 0; } catch (_) {}
        shared._seekTarget = -Infinity;
        console.log(`[Adam MSE] Seek ready — req=${seekSec.toFixed(2)}s actual=${actualStart.toFixed(2)}s ct=${audio.currentTime.toFixed(2)}s`);
        if (wasPlaying) shared._nativePlay().catch(e => console.warn('[Adam MSE] seek play():', e));
    }, { once: true });
}

export async function mseSeekToTime(seekSec, audio, sb, ms) {
    if (ms.readyState === 'closed') return;
    const bufferedRanges = Array.from({length: sb.buffered.length}, (_, i) =>
        `[${sb.buffered.start(i).toFixed(1)},${sb.buffered.end(i).toFixed(1)}]`).join(' ');
    console.log(`[Adam MSE] seekToTime(${seekSec.toFixed(2)}) ct=${audio.currentTime.toFixed(2)} buffered=${bufferedRanges||'(empty)'} seekable=${shared._seekable}`);

    // Already buffered — let the browser handle it natively.
    for (let i = 0; i < sb.buffered.length; i++) {
        if (seekSec >= sb.buffered.start(i) - 1.0 && seekSec < sb.buffered.end(i) + 1.0) {
            console.log(`[Adam MSE] Seek ${seekSec.toFixed(2)}s → native (buffered)`);
            shared._seekTarget = -Infinity;
            const wasPlaying = !audio.paused;
            audio.addEventListener('seeked', () => {
                if (wasPlaying && audio.paused) shared._nativePlay().catch(() => {});
            }, { once: true });
            return;
        }
    }

    // Cache re-inject path: only for backward seeks, which the cache (a prefix of the stream) covers.
    // A seek past the buffered end (resume while the track is still downloading) needs the network.
    const bufEnd = sb.buffered.length > 0 ? sb.buffered.end(sb.buffered.length - 1) : 0;
    if (seekSec < bufEnd && shared._chunkCache && shared._chunkCache.sessionId === shared._sessionId && shared._chunkCache.chunks.length > 0) {
        _mseCacheSeek(sb, audio, ms, seekSec);
        return;
    }

    if (!shared._seekable) { console.log(`[Adam MSE] Seek ${seekSec.toFixed(2)}s → not seekable`); return; }

    await _mseNetworkSeek(sb, audio, ms, seekSec);
}
