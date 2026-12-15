import test from 'node:test';
import assert from 'node:assert/strict';
import { canEnableAtOnce, atmosWanted, LICENCE_POINTS, CAVERN_LICENCE_URL } from '../../src/engine/atmos-settings.js';

test('the toggle enables at once only after the terms were accepted and while Cavern is installed', () => {
    assert.equal(canEnableAtOnce({ installed: true }, { 'atmos-cavern-ok': true }), true);
    assert.equal(canEnableAtOnce({ installed: true }, {}), false, 'terms not accepted yet');
    assert.equal(canEnableAtOnce({ installed: false }, { 'atmos-cavern-ok': true }), false, 'the renderer was removed');
    assert.equal(canEnableAtOnce(null, { 'atmos-cavern-ok': true }), false);
});

test('Atmos is requested only when it is on and the engine has a renderer', () => {
    assert.equal(atmosWanted({ 'atmos-enabled': true }, { mode: 'speakers-7.1.4' }), true);
    assert.equal(atmosWanted({ 'atmos-enabled': true }, { mode: null }), false);
    assert.equal(atmosWanted({ 'atmos-enabled': false }, { mode: 'binaural' }), false);
    assert.equal(atmosWanted({}, null), false);
});

test('the popup states the licence terms and links the licence', () => {
    const t = LICENCE_POINTS.join(' ');
    for (const w of ['warranty', 'Selling', 'permission', 'builds it on this computer']) assert.ok(t.includes(w), w);
    assert.match(CAVERN_LICENCE_URL, /LICENSE\.md$/);
});
