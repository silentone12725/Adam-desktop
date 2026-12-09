// The file dialogs for exporting and importing a device identity: what is accepted, that a bad or oversize file never
// reaches the engine, that nothing but the bytes crosses, and that an export is written private.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, readFileSync, statSync, rmSync, mkdirSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fake } from './helpers/electron-stub.mjs';

const { registerIdentityIpc, exportFileName, MAX_BUNDLE_BYTES } = await import('../ipc-identity.mjs');

const zip = (n = 64) => { const b = new Uint8Array(n); b[0] = 0x50; b[1] = 0x4b; return b; };
let dir, shown;
function setup(over = {}) {
    shown = [];
    registerIdentityIpc({
        getWin: () => null,
        downloadsDir: () => dir,
        showSave: async (w, o) => { shown.push(['save', o]); return { canceled: false, filePath: path.join(dir, 'chosen.zip') }; },
        showOpen: async (w, o) => { shown.push(['open', o]); return { canceled: false, filePaths: [path.join(dir, 'in.zip')] }; },
        ...over,
    });
}
beforeEach(() => { fake.ipc.reset(); dir = mkdtempSync(path.join(os.tmpdir(), 'adam-id-')); });

test('export file names are plain and never a path', () => {
    assert.equal(exportFileName('Work laptop'), 'Work laptop.adamid.zip');
    for (const bad of ['../../etc/passwd', '/etc/x', 'a\\b', '..', '.', '', null, undefined, '\u202eevil', 'x'.repeat(200)]) {
        const n = exportFileName(bad);
        assert.match(n, /^[A-Za-z0-9 ._-]{1,50}\.adamid\.zip$/, String(bad));
        assert.ok(!n.includes('/') && !n.includes('\\') && !n.startsWith('..'), n);
    }
    assert.equal(exportFileName('..'), 'identity.adamid.zip');
});

test('saving writes exactly the bytes, to the chosen path, private', async () => {
    setup();
    const bytes = zip(200); bytes[100] = 7;
    const res = await fake.ipc.call('identity:save-file', 'Work laptop', bytes);
    assert.deepEqual(res, { ok: true, name: 'chosen.zip' });
    const out = path.join(dir, 'chosen.zip');
    assert.deepEqual(new Uint8Array(readFileSync(out)), bytes);
    if (process.platform !== 'win32') assert.equal(statSync(out).mode & 0o777, 0o600);
    assert.equal(shown[0][1].defaultPath, path.join(dir, 'Work laptop.adamid.zip'));
    assert.deepEqual(shown[0][1].filters[0].extensions, ['zip']);
});

test('an ArrayBuffer is accepted as well as a Uint8Array', async () => {
    setup();
    assert.equal((await fake.ipc.call('identity:save-file', 'x', zip(80).buffer)).ok, true);
});

test('saving refuses anything that is not a small zip, before any dialog', async () => {
    setup();
    const cases = [null, undefined, 'PK....', 42, {}, [0x50, 0x4b], new Uint8Array(0), new Uint8Array(100), zip(10), zip(MAX_BUNDLE_BYTES + 1)];
    for (const c of cases) assert.deepEqual(await fake.ipc.call('identity:save-file', 'x', c), { ok: false, error: 'invalid' });
    assert.deepEqual(shown, []);
});

test('cancelling the save dialog writes nothing', async () => {
    setup({ showSave: async () => ({ canceled: true }) });
    assert.deepEqual(await fake.ipc.call('identity:save-file', 'x', zip()), { ok: false, canceled: true });
    assert.deepEqual(await fake.ipc.call('identity:save-file', 'x', zip()), { ok: false, canceled: true });
});

test('a failed write is reported without detail', async () => {
    setup({ write: async () => { throw new Error('EACCES: /secret/path'); } });
    assert.deepEqual(await fake.ipc.call('identity:save-file', 'x', zip()), { ok: false, error: 'write' });
});

test('opening returns the bytes of a small zip and nothing else', async () => {
    setup();
    const b = zip(300); b[150] = 9;
    writeFileSync(path.join(dir, 'in.zip'), b);
    const res = await fake.ipc.call('identity:open-file');
    assert.equal(res.ok, true);
    assert.deepEqual(Object.keys(res).sort(), ['bytes', 'ok']);
    assert.deepEqual(new Uint8Array(res.bytes), b);
    assert.equal(shown[0][1].properties.join(), 'openFile');
});

test('opening refuses a file that is too large, not a zip, missing or a folder', async () => {
    setup();
    writeFileSync(path.join(dir, 'in.zip'), zip(MAX_BUNDLE_BYTES + 1));
    assert.deepEqual(await fake.ipc.call('identity:open-file'), { ok: false, error: 'too-large' });
    writeFileSync(path.join(dir, 'in.zip'), Buffer.from('hello world, this is not a zip file at all'));
    assert.deepEqual(await fake.ipc.call('identity:open-file'), { ok: false, error: 'invalid' });
    writeFileSync(path.join(dir, 'in.zip'), zip(MAX_BUNDLE_BYTES));
    assert.equal((await fake.ipc.call('identity:open-file')).ok, true, 'exactly the limit is accepted');
    rmSync(path.join(dir, 'in.zip'));
    assert.deepEqual(await fake.ipc.call('identity:open-file'), { ok: false, error: 'read' });
    mkdirSync(path.join(dir, 'in.zip'));
    assert.equal((await fake.ipc.call('identity:open-file')).ok, false);
});

test('a file that grows after the size check is still refused', async () => {
    const big = path.join(dir, 'in.zip');
    writeFileSync(big, zip(1000));
    setup({
        openFile: async (p, f) => {
            const real = await (await import('node:fs/promises')).open(p, f);
            const stat = real.stat.bind(real);
            real.stat = async () => { const s = await stat(); return Object.assign(Object.create(Object.getPrototypeOf(s)), s, { size: 1000, isFile: () => true }); };
            writeFileSync(big, zip(MAX_BUNDLE_BYTES + 500)); // it grew meanwhile
            return real;
        },
    });
    assert.deepEqual(await fake.ipc.call('identity:open-file'), { ok: false, error: 'changed' });
});

test('cancelling the open dialog reads nothing', async () => {
    setup({ showOpen: async () => ({ canceled: true, filePaths: [] }) });
    assert.deepEqual(await fake.ipc.call('identity:open-file'), { ok: false, canceled: true });
    setup({ showOpen: async () => ({ canceled: false, filePaths: [] }) });
    assert.deepEqual(await fake.ipc.call('identity:open-file'), { ok: false, canceled: true });
});

test('opening follows no path from the page: the channel takes no arguments that name a file', async () => {
    let opened;
    setup({ openFile: async (p) => { opened = p; throw new Error('stop'); } });
    await fake.ipc.call('identity:open-file', '/etc/passwd', { filePath: '/etc/shadow' });
    assert.equal(opened, path.join(dir, 'in.zip'));
});
