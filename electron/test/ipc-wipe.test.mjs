// "Delete all Adam data" in the main process: the confirmation word, the order of steps, a refused or failed start,
// and the helper hand-off. Uses fakes only; no real folders are ever listed or removed.
import { test, mock, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fake } from './helpers/electron-stub.mjs';

const { registerWipeIpc, startHelper, CONFIRM_TOKEN } = await import('../ipc-wipe.mjs');

let steps, exits, started;
function setup(over = {}) {
    steps = []; exits = 0; started = [];
    registerWipeIpc({
        configDir: '/home/dev/.config/adam',
        engineRequest: async (m, u) => { steps.push(`${m} ${u}`); return { status: 200 }; },
        stopEngine: async () => { steps.push('stop'); },
        releaseResources: () => { steps.push('release'); },
        markQuitting: () => { steps.push('quitting'); },
        exitApp: () => { exits++; },
        pid: 4242,
        plan: () => ({ targets: ['/home/dev/.config/adam', '/home/dev/.cache/adam'], refused: [] }),
        start: (o) => { steps.push('start'); started.push(o); return '/tmp/x'; },
        ...over,
    });
}
beforeEach(() => { fake.ipc.reset(); mock.timers.reset(); });

test('nothing happens without the exact confirmation word, whatever else is sent', async () => {
    setup();
    for (const v of [undefined, null, '', 'delete', 'DELETE ', true, 1, {}, ['DELETE']]) {
        assert.deepEqual(await fake.ipc.call('app:delete-all-data', v), { ok: false, error: 'not confirmed' });
    }
    assert.deepEqual(steps, []);
    assert.equal(exits, 0);
});

test('the channel is a handle registered once, and the page cannot supply paths', async () => {
    setup();
    assert.equal(fake.ipc.kind('app:delete-all-data'), 'handle');
    mock.timers.enable({ apis: ['setTimeout'] });
    await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN, ['/etc', '/']);
    assert.deepEqual(started[0].targets, ['/home/dev/.config/adam', '/home/dev/.cache/adam'], 'targets come from the plan only');
});

test('signs out, stops the engine, releases resources, starts the helper, then exits shortly after answering', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    setup();
    const res = await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN);
    assert.deepEqual(res, { ok: true, count: 2 });
    assert.deepEqual(steps, ['POST /api/v1/drm/logout', 'stop', 'quitting', 'release', 'start']);
    assert.equal(started[0].pid, 4242);
    assert.equal(exits, 0, 'the answer is delivered before the app exits');
    mock.timers.tick(300);
    assert.equal(exits, 1);
});

test('a second request while one is running is refused', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    setup();
    await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN);
    assert.deepEqual(await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN), { ok: false, error: 'already running' });
    assert.equal(started.length, 1);
});

test('an engine that is down or throws does not stop the deletion', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    setup({ engineRequest: async () => { throw new Error('down'); }, stopEngine: async () => { throw new Error('x'); } });
    const res = await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN);
    assert.equal(res.ok, true);
    assert.equal(started.length, 1);
});

test('nothing safe to delete: an error comes back and the app is not touched', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    setup({ plan: () => ({ targets: [], refused: [{ path: '/x', reason: 'symbolic link' }] }) });
    assert.deepEqual(await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN), { ok: false, error: 'nothing could be safely deleted' });
    assert.deepEqual(steps, []);
    mock.timers.tick(1000);
    assert.equal(exits, 0);
    fake.ipc.reset();
    setup({ plan: () => ({ targets: [], refused: [] }) });
    assert.deepEqual(await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN), { ok: false, error: 'no data found' });
});

test('if the helper cannot be started the app keeps running and the request can be retried', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    let fail = true;
    setup({ start: () => { if (fail) throw new Error('EACCES'); return '/tmp/x'; } });
    assert.deepEqual(await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN), { ok: false, error: 'could not start the removal' });
    mock.timers.tick(1000);
    assert.equal(exits, 0);
    fail = false;
    assert.equal((await fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN)).ok, true);
});

test('a hung engine does not block forever', async () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    setup({ engineRequest: () => new Promise(() => {}), stopEngine: () => new Promise(() => {}) });
    const p = fake.ipc.call('app:delete-all-data', CONFIRM_TOKEN);
    for (let i = 0; i < 20; i++) { await Promise.resolve(); mock.timers.tick(1000); }
    assert.equal((await p).ok, true);
});

test('startHelper copies the helper and the job to a private folder and starts it detached in node mode', () => {
    const tmp = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-ipc-'));
    try {
        let call;
        const dir = startHelper({
            targets: ['/home/dev/.config/adam'], pid: 77, execPath: '/usr/bin/electron', tmpdir: tmp,
            readSource: () => '// helper source',
            spawnFn: (cmd, args, opts) => { call = { cmd, args, opts }; return { unref() { call.unref = true; }, on() {} }; },
        });
        assert.equal(path.dirname(dir), tmp);
        assert.equal(readFileSync(path.join(dir, 'wipe-helper.cjs'), 'utf8'), '// helper source');
        assert.deepEqual(JSON.parse(readFileSync(path.join(dir, 'job.json'), 'utf8')), { pid: 77, targets: ['/home/dev/.config/adam'] });
        assert.equal(call.cmd, '/usr/bin/electron');
        assert.deepEqual(call.args, [path.join(dir, 'wipe-helper.cjs'), path.join(dir, 'job.json')]);
        assert.equal(call.opts.detached, true);
        assert.equal(call.opts.stdio, 'ignore');
        assert.equal(call.opts.env.ELECTRON_RUN_AS_NODE, '1');
        assert.equal(call.unref, true);
        if (process.platform !== 'win32') {
            assert.equal(statSync(dir).mode & 0o077, 0, 'the folder is private');
            assert.equal(statSync(path.join(dir, 'job.json')).mode & 0o077, 0);
        }
    } finally { rmSync(tmp, { recursive: true, force: true }); }
});

test('startHelper removes its folder again when starting fails', () => {
    const tmp = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-ipc-'));
    try {
        assert.throws(() => startHelper({ targets: [], pid: 1, tmpdir: tmp, readSource: () => 'x', spawnFn: () => { throw new Error('boom'); } }), /boom/);
        assert.deepEqual(readdirSync(tmp), [], 'no leftover folder');
    } finally { rmSync(tmp, { recursive: true, force: true }); }
});
