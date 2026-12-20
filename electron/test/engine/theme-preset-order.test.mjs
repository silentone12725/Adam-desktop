import { test } from 'node:test';
import assert from 'node:assert/strict';
import { sortThemePresets } from '../../src/engine/settings-acrylic-palette.js';

const names = (l) => l.map(x => x.name);

test('built-ins stay first in their own order, the rest go A to Z', () => {
    const out = sortThemePresets([
        { name: 'zebra' }, { name: 'Apple Music', builtin: true }, { name: 'Alpha' },
        { name: 'Apple Music Light', builtin: true }, { name: 'mint' },
    ]);
    assert.deepEqual(names(out), ['Apple Music', 'Apple Music Light', 'Alpha', 'mint', 'zebra']);
});

test('case and accents are ignored and numbers sort naturally', () => {
    const out = sortThemePresets([{ name: 'Theme 10' }, { name: 'theme 2' }, { name: 'Écru' }, { name: 'dusk' }]);
    assert.deepEqual(names(out), ['dusk', 'Écru', 'theme 2', 'Theme 10']);
});

test('sorting does not change the input and is stable when repeated', () => {
    const input = [{ name: 'b' }, { name: 'a' }];
    const once = sortThemePresets(input);
    assert.deepEqual(names(input), ['b', 'a']);
    assert.deepEqual(names(sortThemePresets(once)), ['a', 'b']);
});
