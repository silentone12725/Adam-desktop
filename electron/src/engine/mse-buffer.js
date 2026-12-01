// Low-level MediaSource/SourceBuffer helpers for the AAC MSE pipe. Pure functions over the
// SourceBuffer/MediaSource/audio element passed in — no shared state.

// _sbWaitUpdate — resolves once sb is done with its current append/remove, or rejects on an
// SourceBuffer error. chunks is only used to label the rejection for logging.
export function _sbWaitUpdate(sb, chunks) {
    return new Promise((res, rej) => {
        if (!sb.updating) return res();
        const done = () => { sb.removeEventListener('updateend', done); sb.removeEventListener('error', fail); res(); };
        const fail = () => { sb.removeEventListener('updateend', done); sb.removeEventListener('error', fail); rej(new Error(`SB error chunk ${chunks}`)); };
        sb.addEventListener('updateend', done, { once: true });
        sb.addEventListener('error',     fail, { once: true });
    });
}

// _throttleForward — pauses the fetch-and-append loop while the buffer is already FORWARD_SECS
// ahead of playback, so a fast network doesn't load the whole track far beyond what plays soon.
export async function _throttleForward(ms, sb, audio, signal, FORWARD_SECS) {
    while (ms.readyState === 'open' && sb.buffered.length > 0 &&
           (sb.buffered.end(sb.buffered.length - 1) - audio.currentTime) > FORWARD_SECS) {
        if (signal.aborted) throw new Error('aborted');
        await new Promise(r => setTimeout(r, 500));
    }
}

// _guardSourceBufferMethods — Chromium throws InvalidStateError from SourceBuffer.buffered and
// remove/abort/appendBuffer when the owning MediaSource was detached from under them (a track
// change mid-operation). Patch the prototype once so a stray call from an about-to-be-discarded
// pipe never surfaces as an uncaught exception; .buffered falls back to an always-empty element.
export function _guardSourceBufferMethods() {
    const sbDesc = Object.getOwnPropertyDescriptor(SourceBuffer.prototype, 'buffered');
    if (!sbDesc) return;
    const emptyEl = document.createElement('audio');
    Object.defineProperty(SourceBuffer.prototype, 'buffered', {
        configurable: true,
        get() {
            try { return sbDesc.get.call(this); }
            catch (e) {
                if (e instanceof DOMException && e.name === 'InvalidStateError')
                    return emptyEl.buffered;
                throw e;
            }
        }
    });
    for (const method of ['remove', 'abort', 'appendBuffer']) {
        const orig = SourceBuffer.prototype[method];
        if (orig) SourceBuffer.prototype[method] = function(...args) {
            try { return orig.apply(this, args); }
            catch (e) {
                if (e instanceof DOMException && e.name === 'InvalidStateError') return;
                throw e;
            }
        };
    }
}
