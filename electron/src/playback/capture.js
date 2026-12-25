// Debug audio capture and console noise filter.
import { mp4ParseBoxes as _mp4ParseBoxes } from '../engine/mp4parse.js';

// Load-time statements, run by engine-playback.js in their original order.
export function initCapture() {
    // mp4 box parsing (_mp4ParseBoxes) is imported from ./engine/mp4parse.js above.

    // ── Raw audio capture module ──────────────────────────────────────────────────
    // Stores raw chunk bytes + deep MP4 parse for every audio append so the
    // external debug_app.py inspector can retrieve and analyse them.
    // Capped at 64 MB total to avoid OOM.  Gated: set window._adamDebug=true to enable.
    if (window._adamDebug) (function installAudioCapture() {
        const CAP_LIMIT = 64 * 1024 * 1024;

        window.__adamCapture = {
            chunks: [],   // {n, path, size, b64, boxes, bufBefore, bufAfter, grew, t}
            totalBytes: 0,
            enabled: true,
        };

        window.__adamParseMp4 = _mp4ParseBoxes;

        // Capture one chunk — called from runAudioPipe and pipeToSourceBuffer hooks.
        // Only encodes the first 8 KB as base64 to avoid blocking the JS thread.
        // Full box structure is parsed from that prefix (sufficient for all headers).
        window.__adamCaptureChunk = function(path, n, value, bufBefore, bufAfter, grew) {
            if (!window.__adamCapture.enabled) return;
            const bytes = value instanceof Uint8Array ? value : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
            const HEADER = 8192; // first 8 KB — covers ftyp+moov or moof+mdat header
            const slice  = bytes.slice(0, HEADER);
            // hex-encode only (no btoa binary-string loop — that blocks for large chunks)
            const hex = Array.from(slice).map(b => b.toString(16).padStart(2,'0')).join('');
            const boxes = window.__adamParseMp4(bytes);
            window.__adamCapture.chunks.push({
                n, path,
                size: value.byteLength,
                capturedBytes: slice.length,
                hex,          // first 8 KB as hex string
                boxes,
                bufBefore, bufAfter, grew,
                t: Date.now()
            });
            window.__adamCapture.totalBytes += value.byteLength;
            // Enforce the cap on what is held: drop the oldest chunks first.
            window.__adamCapture.heldBytes = (window.__adamCapture.heldBytes || 0) + hex.length;
            const held = window.__adamCapture.chunks;
            while (window.__adamCapture.heldBytes > CAP_LIMIT && held.length > 1) {
                window.__adamCapture.heldBytes -= held.shift().hex.length;
            }
        };

        // Python inspector calls this to drain all captured chunks.
        window.__adamDrainCapture = function() {
            const out = window.__adamCapture.chunks.slice();
            window.__adamCapture.chunks = [];
            window.__adamCapture.heldBytes = 0;
            return out;
        };
    })();

    // Suppress MusicKit's high-frequency event-queue overflow spam so it doesn't
    // drown useful [Adam *] diagnostic messages in the renderer console.
    (() => {
        const _suppress = s => typeof s === 'string' && s.includes('eventQueue overflow');
        for (const method of ['log', 'warn', 'error', 'info']) {
            const _orig = console[method];
            console[method] = (...args) => { if (!_suppress(args[0])) _orig.apply(console, args); };
        }
    })();
}
