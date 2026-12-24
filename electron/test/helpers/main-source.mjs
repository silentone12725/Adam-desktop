// The main process code as one text, in start-up order, for tests that lift functions out of it or check what it says.
// `shared.` and `export ` are removed so that a lifted piece is a plain script over plain variables.
import { readFileSync } from 'node:fs';

const MODULES = ['env', 'store', 'flags', 'links', 'engine', 'compositor', 'theme-apply', 'logging', 'window', 'view', 'ipc',
    'mpris', 'secrets', 'mini', 'media', 'lifecycle', 'shared'];

// A value computed at start-up is `let x;` in its module and `    x = …` in the module's init function: it is shown as
// the `const x = …` it was in one file.
function asDeclarations(text) {
    const names = [...text.matchAll(/^let ([\w, ]+);$/gm)].flatMap((m) => m[1].split(', '));
    for (const n of names) text = text.replace(new RegExp(`^    ${n} = `, 'm'), `const ${n} = `);
    return text.replace(/^let [\w, ]+;$/gm, '');
}

export const mainSource = () => ['main.mjs', ...MODULES.map((m) => `main-${m}.mjs`)]
    .map((f) => asDeclarations(readFileSync(new URL(`../../${f}`, import.meta.url), 'utf8').replace(/^export /gm, ''))).join('\n')
    .replace(/\bshared\./g, '');
