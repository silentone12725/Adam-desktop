// The parts that start other programs or read the system: audio outputs, engine orphan recovery and a few small modules.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import childProcess, { spawn } from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { EventEmitter, once } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { listOutputs, currentOutput, watchOutput } from '../audio-outputs.mjs';
import { isOwnedOrphan, recoverOrphanEngine } from '../engine-lifecycle.mjs';

const tick = () => new Promise((r) => setImmediate(r));
const flush = async () => { for (let i = 0; i < 8; i++) await tick(); };

function fakePrograms(t, answers) {
    const spawned = [];
    t.mock.method(childProcess, 'execFile', (cmd, args, opts, cb) => {
        const out = answers(cmd, args);
        queueMicrotask(() => cb(out === null ? new Error('missing') : null, out ?? ''));
    });
    t.mock.method(childProcess, 'spawn', (cmd, args) => {
        const child = Object.assign(new EventEmitter(), { cmd, args, stdout: new EventEmitter(), killed: false, kill() { this.killed = true; } });
        spawned.push(child);
        return child;
    });
    syncBuiltinESMExports();
    t.after(() => { t.mock.restoreAll(); syncBuiltinESMExports(); });
    return spawned;
}
const sinks = JSON.stringify([{ name: 'one', description: 'One', properties: {} }, { name: 'two', description: 'Two', properties: {} }]);

test('Linux outputs come from pactl, with the default marked; a missing or broken pactl gives none', async (t) => {
    let listing = sinks;
    fakePrograms(t, (cmd, args) => (args.includes('list') ? listing : 'two\n'));
    assert.deepEqual((await listOutputs('linux')).map((o) => [o.name, o.isDefault]), [['One', false], ['Two', true]]);
    assert.equal((await currentOutput('linux')).key, 'node:two');
    listing = 'not json';
    assert.deepEqual(await listOutputs('linux'), []);
    listing = null;
    assert.deepEqual(await listOutputs('linux'), []);
    assert.equal(await currentOutput('linux'), null);
    assert.deepEqual(await listOutputs('darwin'), []);
});

test('Windows outputs come from the last line PowerShell prints', async (t) => {
    let out = 'WARNING: x\r\n[{"id":"a","name":"Spk","isDefault":true}]\r\n';
    fakePrograms(t, () => out);
    assert.deepEqual((await listOutputs('win32')).map((o) => o.key), ['win:a']);
    out = 'garbage';
    assert.deepEqual(await listOutputs('win32'), []);
});

test('watching on Linux reports each change of default once, restarts pactl and stops', async (t) => {
    mock.timers.enable({ apis: ['setTimeout'] });
    t.after(() => mock.timers.reset());
    let def = 'one';
    const spawned = fakePrograms(t, (cmd, args) => (args.includes('list') ? sinks : def));
    const seen = [];
    const stop = watchOutput((o) => seen.push(o.name), 'linux');
    await flush();
    assert.deepEqual(seen, ['One']);
    def = 'two';
    spawned[0].stdout.emit('data', "Event 'change' on sink #1");
    spawned[0].stdout.emit('data', "Event 'change' on client #1");
    mock.timers.tick(300); await flush();
    spawned[0].stdout.emit('data', 'on server');
    mock.timers.tick(300); await flush();
    assert.deepEqual(seen, ['One', 'Two']);
    spawned[0].emit('error', new Error('x'));
    spawned[0].emit('exit');
    mock.timers.tick(5000);
    assert.equal(spawned.length, 2);
    spawned[1].emit('error', new Error('x'));
    def = 'one';
    spawned[1].stdout.emit('data', 'on sink');
    mock.timers.tick(300); await flush();
    assert.equal(seen.at(-1), 'One');
    stop();
    assert.equal(spawned[1].killed, true);
    assert.equal(typeof watchOutput(() => {}, 'darwin'), 'function');
});

test('watching on Windows reads whole lines from one PowerShell and restarts it if it dies', (t) => {
    mock.timers.enable({ apis: ['setTimeout'] });
    t.after(() => mock.timers.reset());
    const spawned = fakePrograms(t, () => '');
    const seen = [];
    const stop = watchOutput((o) => seen.push(o.name), 'win32');
    const ps = spawned[0];
    assert.equal(ps.cmd, 'powershell.exe');
    ps.stdout.emit('data', 'null\n\n{"id":"a","na');
    ps.stdout.emit('data', 'me":"Spk"}\nnot json\n');
    assert.deepEqual(seen, ['Spk']);
    ps.emit('error', new Error('x'));
    ps.emit('exit');
    mock.timers.tick(5000);
    assert.equal(spawned.length, 2);
    stop();
    spawned[1].emit('exit');
    mock.timers.tick(5000);
    assert.equal(spawned.length, 2);
});

const linux = process.platform === 'linux';
test('an engine orphan is recognised only by parent, user, binary, directory and port together', { skip: !linux }, () => {
    const files = { status: 'PPid:\t1\nUid:\t' + process.getuid() + '\t0\n', cmdline: 'engine\0--api\0' + '20025\0' };
    let inode = () => 1;
    const fs = { readFileSync: (p) => files[p.split('/').pop()], statSync: (p) => ({ dev: 1, ino: inode(p) }) };
    const ask = (port = 20025) => isOwnedOrphan(4321, '/bin/engine', '/data', port, fs);
    assert.equal(ask(), true);
    assert.equal(ask(1), false);
    inode = (p) => (p.endsWith('/exe') ? 2 : 1); assert.equal(ask(), false);
    inode = (p) => (p.endsWith('/cwd') ? 2 : 1); assert.equal(ask(), false);
    inode = () => 1;
    files.status = 'PPid:\t1\nUid:\t999999\n'; assert.equal(ask(), false);
    files.status = 'PPid:\t55\n'; assert.equal(ask(), false);
    assert.equal(isOwnedOrphan(1, 'b', 'd', 1, fs), false);
});

test('recovering an orphan terminates it, and escalates only if it stays', async (t) => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-orphan-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const lockPath = path.join(dir, 'lock');
    const logs = [];
    const run = (over) => recoverOrphanEngine({ lockPath, binary: '/b', dataDir: dir, port: 1234, log: (m) => logs.push(m), ...over });
    await run({});                                              // no lock file
    writeFileSync(lockPath, 'nonsense'); await run({});
    writeFileSync(lockPath, '4242');
    await run({ alive: () => false });
    assert.equal(logs.length, 0);

    // A process of our own stands in for the orphan; the ownership answer is scripted.
    const child = spawn(process.execPath, ['-e', "process.on('SIGTERM',()=>{});console.log('up');setInterval(()=>{},1000)"], { stdio: ['ignore', 'pipe', 'ignore'] });
    t.after(() => child.kill('SIGKILL'));
    await once(child.stdout, 'data');
    writeFileSync(lockPath, String(child.pid));
    const query = async () => ({ exe: '/b', cmdline: 'b --api 1234' });
    const exited = once(child, 'exit');
    await run({ plat: 'win32', query });
    const [, signal] = await exited;
    assert.equal(signal, 'SIGKILL', 'it ignored SIGTERM');
    assert.match(logs[0], new RegExp(`pid ${child.pid}`));
});
