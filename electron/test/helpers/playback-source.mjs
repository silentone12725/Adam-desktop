// The page playback code as one text, for tests that lift single functions out of it by name. `shared.` is removed so
// that a lifted function runs against plain stand-in variables, and `export ` so that a slice is a plain script.
import { readFileSync, readdirSync } from 'node:fs';

const read = (rel) => readFileSync(new URL(`../../src/${rel}`, import.meta.url), 'utf8');

export const playbackSource = () => ['engine-playback.js', ...readdirSync(new URL('../../src/playback/', import.meta.url)).sort().map((f) => `playback/${f}`)]
    .map(read).join('\n').replace(/\bshared\./g, '').replace(/^export /gm, '');
