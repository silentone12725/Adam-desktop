import test from 'node:test';
import assert from 'node:assert/strict';
import { buildBackup, parseBackup, cleanPrefs } from '../settings-backup.mjs';

test('secrets, bad keys and oversized values never enter a backup', () => {
    const p = cleanPrefs({ theme: 'dark', lastfmSessionKey: 'x', lbToken: 'y', 'bad key': 1, big: 'x'.repeat(30000), n: 3, skipme: 1 }, new Set(['skipme']));
    assert.deepEqual(p, { theme: 'dark', n: 3 });
});

test('a backup round-trips and keeps the EQ untouched', () => {
    const eq = { manual: { preamp: -1, bands: [] }, devices: { enabled: true, devices: {} } };
    const b = buildBackup({ prefs: { a: 1 }, eq, now: new Date('2026-12-15T00:00:00Z') });
    assert.equal(b.created, '2026-12-15T00:00:00.000Z');
    const r = parseBackup(JSON.stringify(b));
    assert.deepEqual(r, { prefs: { a: 1 }, eq });
});

test('foreign, newer and damaged files are refused with a clear message', () => {
    assert.throws(() => parseBackup('nope'), /not an Adam backup/);
    assert.throws(() => parseBackup('{"app":"other","version":1}'), /not an Adam backup/);
    assert.throws(() => parseBackup('{"app":"adam","version":99}'), /newer version/);
    assert.throws(() => parseBackup('{"app":"adam","version":1,"prefs":[1]}'), /damaged/);
});

test('prototype-polluting keys are dropped, even from a hand-edited file', () => {
    const r = parseBackup('{"app":"adam","version":1,"prefs":{"__proto__":{"x":1},"constructor":2,"ok":3}}');
    assert.deepEqual(r.prefs, { ok: 3 });
    assert.equal({}.x, undefined);
});
