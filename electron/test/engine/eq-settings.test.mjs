import test from 'node:test';
import assert from 'node:assert/strict';
import { summarizeEq, bandLabel, targetNames } from '../../src/engine/eq-settings.js';

test('the stored EQ is described in one line', () => {
    assert.equal(summarizeEq(null), 'Off');
    assert.equal(summarizeEq({ preamp: -3, bands: [] }), 'Off');
    assert.equal(summarizeEq({ preamp: 0, bands: [{ enabled: false }] }), 'Off', 'a disabled band does not count');
    assert.equal(summarizeEq({ preamp: -4.2, bands: [{ enabled: true }, { enabled: true }] }), '2 bands, preamp -4.2 dB');
    assert.equal(summarizeEq({ preamp: 1.5, bands: [{ enabled: true }] }), '1 band, preamp +1.5 dB');
});

test('a band reads as type, frequency, gain and Q', () => {
    assert.equal(bandLabel({ type: 'PK', freq: 1000, gain: -3, q: 1.41 }), 'PK  1 kHz  -3.0 dB  Q 1.41');
    assert.equal(bandLabel({ type: 'LSC', freq: 105, gain: 4.25, q: 0.7 }), 'LSC  105 Hz  +4.3 dB  Q 0.70');
});

test('target lists come as names or objects', () => {
    assert.deepEqual(targetNames(['Harman', 'Flat']), ['Harman', 'Flat']);
    assert.deepEqual(targetNames([{ name: 'Harman' }, { label: 'Flat' }, {}]), ['Harman', 'Flat']);
    assert.deepEqual(targetNames({ targets: ['x'] }), ['x']);
    assert.deepEqual(targetNames(null), []);
});
