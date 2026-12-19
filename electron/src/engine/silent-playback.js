// Detects lossless playback that has gone silent while the clock keeps running.
//
// When libvlc cannot decode a packet it prints an error and carries on: the state stays "playing" and the position
// advances, but no audio reaches the output. Its counter of audio buffers actually played (`audioPlayed` from the
// engine's /vlc/time) stops while the position moves. Healthy playback adds about eleven buffers a second.
export const SILENT_AFTER_MS = 3000;

export function createSilenceWatch(minAdvanceMs = SILENT_AFTER_MS) {
    let anchor = null; // where, and when, the played counter last moved
    return {
        reset() { anchor = null; },
        // True once the position has run minAdvanceMs, in step with the wall clock, with no buffer played. Pauses, seeks,
        // a counter that moved or reset (a new track) and a missing counter (an engine without it) start the window again.
        observe({ state, posMs, played, now = Date.now() }) {
            if (state !== 'playing' || !Number.isFinite(posMs) || !Number.isFinite(played) || posMs <= 0) {
                anchor = null;
                return false;
            }
            if (!anchor || played !== anchor.played || posMs < anchor.posMs) {
                anchor = { posMs, played, at: now };
                return false;
            }
            const advanced = posMs - anchor.posMs;
            const elapsed = now - anchor.at;
            // A jump much larger than the time that passed is a seek, not the clock running.
            if (advanced > elapsed * 1.5 + 500) {
                anchor = { posMs, played, at: now };
                return false;
            }
            if (advanced >= minAdvanceMs && elapsed >= minAdvanceMs) {
                anchor = null; // the next verdict needs a fresh window
                return true;
            }
            return false;
        },
    };
}
