import test from 'node:test';
import assert from 'node:assert/strict';

// eq-settings.js touches `document` only when a section is built, so the pure parts load in plain node.
globalThis.window = globalThis.window || {};
const { registerEqEvents, eqEditor } = await import('../../src/engine/eq-settings.js');

test('the eq event re-syncs playback and notifies open sections, and is wired once', () => {
    const handlers = [];
    const engine = { on: (t, f) => handlers.push([t, f]) };
    let syncs = 0, seen = [], quick = 0;
    window._adamEqQuick = { refresh: () => quick++ };
    eqEditor.subs.add(why => seen.push(why));
    registerEqEvents(undefined, () => syncs++);          // no engine yet: nothing wired, can retry
    assert.equal(handlers.length, 0);
    registerEqEvents(engine, () => syncs++);
    registerEqEvents(engine, () => syncs++);              // second call is ignored
    assert.deepEqual(handlers.map(h => h[0]), ['eq']);
    handlers[0][1]({});
    assert.equal(syncs, 1);
    assert.equal(quick, 1, 'the nav-bar EQ button refreshes on every eq event');
    assert.deepEqual(seen, ['event']);
    eqEditor.set('bt:AA');
    assert.equal(eqEditor.target, 'bt:AA');
    eqEditor.set('');
    assert.equal(eqEditor.target, 'manual');
});
