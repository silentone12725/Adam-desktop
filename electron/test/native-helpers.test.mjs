// composition-backdrop.mjs (the Windows DLL calls, with koffi and electron replaced), eslint config and the graph script.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { spawnSync } from 'node:child_process';
import { writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const calls = [];
const fake = globalThis.__backdrop = { status: 0, dark: true, loaded: [], packaged: false };
const sources = {
    'fake:electron': `export const app = { get isPackaged() { return globalThis.__backdrop.packaged; } };
        export const nativeTheme = { get shouldUseDarkColors() { return globalThis.__backdrop.dark; } };`,
    'fake:koffi': `module.exports = { load(p) { globalThis.__backdrop.loaded.push(p); return { func(sig) {
        const name = sig.match(/Adam\\w+/)[0];
        return (...a) => { globalThis.__backdrop.calls.push([name, ...a]); if (globalThis.__backdrop.fail === name) throw new Error('boom'); return globalThis.__backdrop.status; }; } }; } };`,
};
fake.calls = calls;
registerHooks({
    resolve(spec, context, next) {
        if (spec === 'electron' || spec === 'koffi') return { url: `fake:${spec}`, format: spec === 'koffi' ? 'commonjs' : 'module', shortCircuit: true };
        return next(spec, context);
    },
    load(url, context, next) {
        if (sources[url]) return { format: url === 'fake:koffi' ? 'commonjs' : 'module', source: sources[url], shortCircuit: true };
        return next(url, context);
    },
});

const win = (destroyed = false) => ({
    isDestroyed: () => destroyed,
    getNativeWindowHandle() { const b = Buffer.alloc(8); b.writeBigUInt64LE(4242n); return b; },
});
const settings = (over) => ({ blurRadius: 0.5, saturation: 1.2, tintColor: '#102030', tintOpacity: 0.3, lumOpacity: 0.4, theme: 'dark', ...over });
const { setCompositionBackdrop, setNativeCaptionDrag, removeCompositionBackdrop } = await import('../composition-backdrop.mjs');

test('the backdrop passes the window handle, colours and theme luminosity to the DLL', () => {
    const softness = setCompositionBackdrop(win(), settings());
    const [name, hwnd, radius, sat, tint, tintOp, lum, lumOp] = calls.at(-1);
    assert.equal(name, 'AdamCompositionSetBackdrop');
    assert.deepEqual([hwnd, sat, tint, tintOp, lum, lumOp], [4242, 1.2, 0x102030, 0.3, 0x202020, 0.4]);
    assert.equal(radius, 30 * Math.pow(0.5, 1.25));
    assert.equal(softness, 1 - Math.exp(-radius / 4));
    assert.match(fake.loaded[0], /native[\\/]composition-backdrop\.dll$/);
    assert.equal(setCompositionBackdrop(win(), settings({ blurRadius: 0, theme: 'light' })), 0);
    assert.equal(calls.at(-1)[6], 0xf3f3f3);
    fake.dark = false;
    setCompositionBackdrop(win(), settings({ theme: 'system' }));
    assert.equal(calls.at(-1)[6], 0xf3f3f3);
    assert.equal(fake.loaded.length, 1, 'the DLL is loaded once');
});

test('a DLL failure status is an error', () => {
    fake.status = 7;
    assert.throws(() => setCompositionBackdrop(win(), settings()), /failed: 7/);
    assert.throws(() => setNativeCaptionDrag(win()), /failed: 7/);
    fake.status = 0;
    setNativeCaptionDrag(win());
    assert.equal(calls.at(-1)[0], 'AdamCompositionSetCaptionDrag');
});

test('removing the backdrop skips dead windows and never throws', (t) => {
    const before = calls.length;
    removeCompositionBackdrop(null);
    removeCompositionBackdrop(win(true));
    assert.equal(calls.length, before);
    removeCompositionBackdrop(win());
    assert.equal(calls.at(-1)[0], 'AdamCompositionRemoveBackdrop');
    const warn = t.mock.method(console, 'warn', () => {});
    fake.fail = 'AdamCompositionRemoveBackdrop';
    removeCompositionBackdrop(win());
    assert.equal(warn.mock.callCount(), 1);
});

test('the lint config is a flat config list with rules for this project', async () => {
    const { default: config } = await import('../eslint.config.mjs');
    assert.ok(Array.isArray(config) && config.length > 1);
    assert.ok(config.some((c) => c.ignores || c.files));
});

test('the graph script reports sections, spans and references of a file', () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-graph-'));
    try {
        const file = path.join(dir, 'in.js');
        writeFileSync(file, `// ── One ──\nconst a = 1;\nfunction b() { return a; }\n// ── Two ──\nclass C { m() { return b(); } }\nlet d = a + 1;\n`);
        const script = fileURLToPath(new URL('../scripts/analyze-js-graph.mjs', import.meta.url));
        const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: 'utf8' });
        const text = run(file);
        assert.equal(text.status, 0, text.stderr);
        assert.match(text.stdout, /One/);
        assert.match(text.stdout, /\bb\b/);
        const json = JSON.parse(run(file, '--json').stdout);
        assert.deepEqual(json.entities.map((e) => e.name).sort(), ['C', 'a', 'b', 'd']);
        assert.match(run(file, '--section', 'two').stdout, /\bC\b/);
        assert.notEqual(run().status, 0, 'no file is an error');
    } finally { rmSync(dir, { recursive: true, force: true }); }
});
