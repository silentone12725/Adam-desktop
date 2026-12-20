import { test } from 'node:test';
import assert from 'node:assert/strict';
import { resolveAppearance, paletteForAppearance, APPEARANCE_BASE, BUILTIN_PRESETS, defaultPalette } from '../theme-presets.mjs';

test('the saved choice wins, system follows the OS, no choice follows the palette', () => {
    assert.equal(resolveAppearance('light', true, {}), 'light');
    assert.equal(resolveAppearance('dark', false, {}), 'dark');
    assert.equal(resolveAppearance('system', true, {}), 'dark');
    assert.equal(resolveAppearance('system', false, {}), 'light');
    assert.equal(resolveAppearance(undefined, false, { appearance: 'light' }), 'light');
    assert.equal(resolveAppearance(undefined, false, {}), 'light'); // no saved choice and no palette preference: follow the system
    assert.equal(resolveAppearance(undefined, true, {}), 'dark');
    assert.equal(resolveAppearance('bogus', true, {}), 'dark');
});

test('changing appearance swaps the neutrals and keeps accent and tint', () => {
    const dark = defaultPalette();
    const light = paletteForAppearance(dark, 'light');
    assert.equal(light.appearance, 'light');
    assert.equal(light.bgColor, APPEARANCE_BASE.light.bgColor);
    assert.equal(light.accent, dark.accent);
    assert.equal(light.tint, dark.tint);
    assert.deepEqual(paletteForAppearance(dark, 'dark'), dark);
    const back = paletteForAppearance(BUILTIN_PRESETS['Apple Music Light'](), 'dark');
    assert.equal(back.navBg, APPEARANCE_BASE.dark.navBg);
});
