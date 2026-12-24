import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { playbackSource } from '../helpers/playback-source.mjs';

// 'engine-playback.js' stands for the whole page playback code (the entry and src/playback/).
const read = f => (f === 'engine-playback.js' ? playbackSource() : readFileSync(new URL(`../../src/${f}`, import.meta.url), 'utf8'));

test('Settings focus rings are neutral, not the accent', () => {
    for (const f of ['engine-playback.js', 'engine/telemetry-ui.js']) {
        for (const m of read(f).matchAll(/[^{}]*:focus-visible\s*\{[^}]*\}/g)) {
            if (/queue|history|hs-item/.test(m[0])) continue; // those panels are not Settings
            assert.doesNotMatch(m[0], /#fc3c44|--adam-settings-accent/, `${f}: ${m[0].trim().slice(0, 80)}`);
        }
    }
});

test('the dialog focus rule stays !important so inline outline:none cannot hide it', () => {
    const m = read('engine-playback.js').match(/#adam-settings-dialog :where\(input,button,select,textarea\):focus-visible\s*\{([^}]*)\}/);
    assert.ok(m, 'rule present');
    assert.match(m[1], /outline:1\.5px solid rgb\(var\(--adam-ink,255 255 255\) \/ 0\.45\) !important/);
});
