import test from 'node:test';
import assert from 'node:assert/strict';
import { createSilenceWatch, SILENT_AFTER_MS } from '../../src/engine/silent-playback.js';

// Polls every 250 ms. `at(t)` is the wall clock, `pos` follows it unless a test says otherwise.
const play = (watch, from, to, { played, pos0 = 10000 }) => {
    let verdict = false;
    for (let t = from; t <= to; t += 250) {
        const p = typeof played === 'function' ? played(t) : played;
        if (watch.observe({ state: 'playing', posMs: pos0 + t, played: p, now: t })) verdict = true;
    }
    return verdict;
};

test('healthy playback never trips: buffers keep being played', () => {
    const w = createSilenceWatch();
    assert.equal(play(w, 0, 60000, { played: (t) => Math.floor(t / 90) }), false);
});

test('a stalled counter while the clock runs is silence after three seconds', () => {
    const w = createSilenceWatch();
    assert.equal(play(w, 0, SILENT_AFTER_MS - 250, { played: 128 }), false);
    assert.equal(play(w, SILENT_AFTER_MS, SILENT_AFTER_MS, { played: 128 }), true);
});

test('the reported case: fine for fifteen seconds, then silent', () => {
    const w = createSilenceWatch();
    const played = (t) => Math.min(Math.floor(t / 90), 166);
    assert.equal(play(w, 0, 15000, { played }), false);
    assert.equal(play(w, 15250, 22000, { played }), true);
});

test('a seek forward is not silence even if the counter has not moved yet', () => {
    const w = createSilenceWatch();
    w.observe({ state: 'playing', posMs: 10000, played: 100, now: 0 });
    assert.equal(w.observe({ state: 'playing', posMs: 90000, played: 100, now: 250 }), false);
    assert.equal(w.observe({ state: 'playing', posMs: 90250, played: 101, now: 500 }), false);
});

test('pausing resets the window', () => {
    const w = createSilenceWatch();
    play(w, 0, 2500, { played: 5 });
    assert.equal(w.observe({ state: 'paused', posMs: 12500, played: 5, now: 2750 }), false);
    assert.equal(w.observe({ state: 'playing', posMs: 12500, played: 5, now: 3000 }), false);
    assert.equal(w.observe({ state: 'playing', posMs: 15400, played: 5, now: 5900 }), false);
});

test('an engine that reports no counter is never judged', () => {
    const w = createSilenceWatch();
    for (let t = 0; t <= 20000; t += 250) {
        assert.equal(w.observe({ state: 'playing', posMs: 10000 + t, played: undefined, now: t }), false);
    }
});

test('a counter that resets on a new track starts a new window', () => {
    const w = createSilenceWatch();
    play(w, 0, 2500, { played: 500 });
    assert.equal(w.observe({ state: 'playing', posMs: 500, played: 3, now: 2750 }), false);
});

test('after a verdict the next one needs a fresh window', () => {
    const w = createSilenceWatch();
    assert.equal(play(w, 0, SILENT_AFTER_MS, { played: 9 }), true);
    assert.equal(w.observe({ state: 'playing', posMs: 13250, played: 9, now: 3250 }), false);
});
