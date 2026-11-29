import test from 'node:test';
import assert from 'node:assert/strict';
import { createSizeTracker, valueBytes, VALUE_MAX, KEYS_MAX, TOTAL_MAX } from '../store-limits.mjs';

const big = (bytes) => 'x'.repeat(bytes - 2); // a JSON string of exactly `bytes` bytes with its quotes

test('valueBytes counts UTF-8 bytes, not UTF-16 units, and rejects what cannot be serialised', () => {
    assert.equal(valueBytes('a'), 3);
    assert.equal(valueBytes('€'), 5);
    assert.equal(valueBytes(undefined), -1);
    const cyclic = {}; cyclic.self = cyclic;
    assert.equal(valueBytes(cyclic), -1);
});

test('a single value over the per-value cap is refused', () => {
    const t = createSizeTracker();
    assert.equal(t.check({}, 'k', big(VALUE_MAX)), 'ok');
    assert.equal(t.check({}, 'k', big(VALUE_MAX + 1)), 'value-too-large');
});

test('the key-count cap still applies to new keys but not to overwrites', () => {
    const t = createSizeTracker();
    const store = {};
    for (let i = 0; i < KEYS_MAX; i++) store['k' + i] = 1;
    assert.equal(t.check(store, 'one-more', 1), 'too-many-keys');
    assert.equal(t.check(store, 'k5', 2), 'ok');
});

test('the whole store is capped at 8 MB, counting every value and key', () => {
    const t = createSizeTracker();
    const store = {};
    let i = 0;
    for (; ; i++) {
        const r = t.check(store, 'k' + i, big(VALUE_MAX));
        if (r !== 'ok') { assert.equal(r, 'store-too-large'); break; }
        t.set(store, 'k' + i, big(VALUE_MAX));
    }
    assert.ok(i >= 30 && i <= 32, `expected about ${TOTAL_MAX / VALUE_MAX} values to fit, got ${i}`);
    assert.ok(t.total(store) <= TOTAL_MAX);
    // a small write that still fits is accepted; one that does not is not
    assert.equal(t.check(store, 'tiny', 1), 'ok');
});

test('overwriting a key counts its replacement, not both versions', () => {
    const t = createSizeTracker();
    const store = {};
    for (let i = 0; i < 31; i++) t.set(store, 'k' + i, big(VALUE_MAX));
    assert.equal(t.check(store, 'k0', big(VALUE_MAX)), 'ok', 'replacing a full-size value with a full-size value fits');
    t.set(store, 'k0', 1);
    assert.equal(t.check(store, 'k0', big(VALUE_MAX)), 'ok');
});

test('deleting frees the space', () => {
    const t = createSizeTracker();
    const store = {};
    let n = 0;
    while (t.check(store, 'k' + n, big(VALUE_MAX)) === 'ok') { t.set(store, 'k' + n, big(VALUE_MAX)); n++; }
    assert.equal(t.check(store, 'again', big(VALUE_MAX)), 'store-too-large');
    t.remove(store, 'k0');
    assert.equal(Object.hasOwn(store, 'k0'), false);
    assert.equal(t.check(store, 'again', big(VALUE_MAX)), 'ok');
});

test('values the main process put into the store directly are counted, and its removals are forgotten', () => {
    const t = createSizeTracker();
    const store = { drm_email: 'a@b.c' };
    const before = t.total(store);
    store.history = big(VALUE_MAX);
    assert.ok(t.total(store) > before + VALUE_MAX - 10);
    delete store.history;
    assert.equal(t.total(store), before);
});

test('a refused write leaves the store untouched', () => {
    const t = createSizeTracker();
    const store = { a: 1 };
    assert.notEqual(t.check(store, 'b', big(VALUE_MAX + 5)), 'ok');
    assert.deepEqual(store, { a: 1 });
});
