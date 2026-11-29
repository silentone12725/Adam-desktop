// Importing this file makes `import ... from 'electron/main'` resolve to helpers/electron-fake.mjs, so the
// ipc-*.mjs modules can be loaded and driven without Electron. A test must import the module under test
// dynamically AFTER this file: static imports are all resolved before any code runs.
import { registerHooks } from 'node:module';

const FAKE = new URL('./electron-fake.mjs', import.meta.url).href;
registerHooks({
    resolve(specifier, context, nextResolve) {
        if (specifier === 'electron/main') return { url: FAKE, format: 'module', shortCircuit: true };
        return nextResolve(specifier, context);
    },
});

export const fake = await import(FAKE);
