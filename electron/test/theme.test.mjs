// Theme presets, migration and wallpaper lookup.
//   node --test electron/test/theme.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BUILTIN_PRESETS, DEFAULT_PRESET, defaultPalette, migrateThemePrefs, THEME_VERSION } from '../theme-presets.mjs';
import { parseGsettingsUri, gnomeWallpaperPath, imageMime } from '../wallpaper.mjs';

test('the built-in presets are fixed neutral palettes, the default with red as the accent', () => {
    assert.deepEqual(Object.keys(BUILTIN_PRESETS), ['Apple Music', 'New Blue', 'Apple Music Light']);
    assert.equal(BUILTIN_PRESETS['New Blue']().accent, '#5ac8f5');
    assert.equal(DEFAULT_PRESET, 'Apple Music');
    const p = defaultPalette();
    assert.equal(p.accent, '#fc3c44');
    assert.equal(p.bgColor, '#000000');
    assert.equal(p.navBg, '#303030');
    assert.equal(p.appearance, 'dark');
    assert.notEqual(defaultPalette(), p, 'every call returns a fresh object');
});

test('migrateThemePrefs drops the old generated palette once and keeps everything else', () => {
    const prefs = { themeMode: 'accent', themePalette: { accent: '#00ff00', navBg: 'hsla(120,80%,14%,0.72)' }, themeAppearance: 'dark', themePresets: [{ name: 'mine' }], zoomFactor: 1.1 };
    assert.equal(migrateThemePrefs(prefs), true);
    assert.equal(prefs.themePalette, undefined);
    assert.equal(prefs.themeAppearance, undefined);
    assert.equal(prefs.themeVersion, THEME_VERSION);
    assert.equal(prefs.themeMode, 'accent');
    assert.deepEqual(prefs.themePresets, [{ name: 'mine' }]);
    assert.equal(prefs.zoomFactor, 1.1);
    // a palette chosen after the migration is never touched again
    prefs.themePalette = { accent: '#123456' };
    assert.equal(migrateThemePrefs(prefs), false);
    assert.deepEqual(prefs.themePalette, { accent: '#123456' });
});

test('parseGsettingsUri accepts file URIs only', () => {
    assert.equal(parseGsettingsUri("'file:///home/a/Pictures/my%20wall.jpg'\n"), '/home/a/Pictures/my wall.jpg');
    assert.equal(parseGsettingsUri("'none'"), '');
    assert.equal(parseGsettingsUri("'https://example.com/x.jpg'"), '');
    assert.equal(parseGsettingsUri(''), '');
});

test('gnomeWallpaperPath prefers the dark variant and needs an existing file', async () => {
    const calls = [];
    const runner = async (_c, args) => { calls.push(args[2]); return args[2] === 'picture-uri-dark' ? "'file:///w/dark.png'" : "'file:///w/light.png'"; };
    assert.equal(await gnomeWallpaperPath(() => true, runner), '/w/dark.png');
    assert.equal(await gnomeWallpaperPath((p) => p === '/w/light.png', runner), '/w/light.png');
    assert.equal(await gnomeWallpaperPath(() => false, runner), '');
});

test('imageMime handles the extensionless Windows cache and jpg', () => {
    assert.equal(imageMime('C:\\x\\TranscodedWallpaper'), 'jpeg');
    assert.equal(imageMime('/a/b.JPG'), 'jpeg');
    assert.equal(imageMime('/a/b.png'), 'png');
    assert.equal(imageMime('/a/b.bmp'), 'bmp');
});

test('a palette value can only be a real colour: no url(), image-set() or other fetching functions', async () => {
    const { isSafeColor, sanitizePalette } = await import('../theme-presets.mjs');
    for (const v of ['url(//evil.example/x)', 'url(https://e/x)', 'URL ( //e )', 'image-set(a 1x)', '-webkit-image-set(a 1x)', 'element(#x)',
        'cross-fade(a, b)', 'expression(alert(1))', 'var(--x)', 'attr(x)', 'rgb(0,0,url(//e))', '', '   ', 'a;b', 'a{b}', 'x'.repeat(101), 5, null]) {
        assert.equal(isSafeColor(v), false, String(v));
    }
    for (const v of ['#fc3c44', 'red', 'rgba(255, 255, 255, 0.5)', 'hsla(358, 87%, 60%, 0.28)', 'hsl(10 20% 30% / 0.4)', 'oklch(0.7 0.1 30)', 'color-mix(in srgb, red 50%, blue)', 'RGB(0,0,0)']) {
        assert.equal(isSafeColor(v), true, v);
    }
    assert.deepEqual(sanitizePalette({ accent: '#fc3c44', tint: 'image-set(a 1x)', bgColor: 'url(//e/x)', navBg: 'rgb(0,0,0)' }), { accent: '#fc3c44', navBg: 'rgb(0,0,0)' });
    assert.equal(sanitizePalette({ accent: 'url(//e/x)' }), null);
});
