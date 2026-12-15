import test from 'node:test';
import assert from 'node:assert/strict';
import { responseDb, isOff, logFreqs } from '../../src/engine/eq-curve.js';

const pk = (freq, gain, q = 1, enabled = true) => ({ type: 'PK', freq, gain, q, enabled });
const near = (a, b, tol, msg) => assert.ok(Math.abs(a - b) <= tol, `${msg}: ${a} vs ${b}`);

test('a peaking band reaches its gain at its centre and is flat far away', () => {
    const [c, far] = responseDb({ preamp: 0, bands: [pk(1000, 6)] }, [1000, 20], 48000);
    near(c, 6, 0.01, 'centre');
    near(far, 0, 0.1, 'far');
});

test('shelves reach their gain on the shelf side', () => {
    const lo = responseDb({ bands: [{ type: 'LSC', freq: 200, gain: 5, q: 0.7, enabled: true }] }, [20, 8000], 48000);
    near(lo[0], 5, 0.2, 'low shelf bass'); near(lo[1], 0, 0.2, 'low shelf treble');
    const hi = responseDb({ bands: [{ type: 'HSC', freq: 4000, gain: -4, q: 0.7, enabled: true }] }, [20, 18000], 48000);
    near(hi[0], 0, 0.2, 'high shelf bass'); near(hi[1], -4, 0.3, 'high shelf treble');
});

test('the preamp shifts the curve, disabled bands add nothing, and Off is flat whatever the preamp', () => {
    near(responseDb({ preamp: -3, bands: [pk(1000, 6)] }, [1000])[0], 3, 0.01, 'preamp');
    near(responseDb({ preamp: 0, bands: [pk(1000, 6), pk(1000, 6, 1, false)] }, [1000])[0], 6, 0.01, 'disabled band');
    assert.deepEqual(responseDb({ preamp: -5, bands: [pk(1000, 6, 1, false)] }, [100, 1000]), [0, 0]);
    assert.equal(isOff({ preamp: -5, bands: [] }), true);
    assert.equal(isOff({ bands: [pk(1000, 1)] }), false);
});

test('log frequencies span 20 Hz to 20 kHz', () => {
    const f = logFreqs(5);
    near(f[0], 20, 1e-9, 'lo'); near(f[4], 20000, 1e-6, 'hi');
});
