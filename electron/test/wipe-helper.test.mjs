// The rules for what "Delete all Adam data" may remove, and the removal itself, on temp folders only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, existsSync, symlinkSync, rmSync, chmodSync, copyFileSync, readFileSync } from 'node:fs';
import { spawn } from 'node:child_process';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const helperPath = path.join(import.meta.dirname, '..', 'wipe-helper.cjs');
const { isSafeTarget, removeTargets, waitForExit, runJob } = require(helperPath);

const ok = (t, o) => assert.equal(isSafeTarget(t, o).ok, true, `${t} should be allowed: ${JSON.stringify(isSafeTarget(t, o))}`);
const no = (t, o, why) => {
    const r = isSafeTarget(t, o);
    assert.equal(r.ok, false, `${t} should be refused`);
    if (why) assert.match(r.reason, why);
};
const linux = { platform: 'linux', home: '/home/dev' };
const win = { platform: 'win32', home: 'C:\\Users\\dev' };

test('Linux: Adam folders at a normal depth are allowed', () => {
    ok('/home/dev/.config/adam', linux);
    ok('/home/dev/.cache/adam', linux);
    ok('/home/dev/.config/apple-music-linux', linux);
    ok('/home/dev/.config/aml', linux);
    ok('/home/dev/.cache/adam-updater', linux);
    ok('C:\\Users\\dev\\AppData\\Local\\adam-updater', win);
    no('/home/dev/.cache/adam-updater-evil', linux, /not an Adam folder name/);
    ok('/home/dev/.var/app/io.github.silentone12725.Adam/config/adam', linux);
    ok('/tmp/x/adam', linux);
});

test('Windows-style paths are judged with Windows rules, from any host OS', () => {
    ok('C:\\Users\\dev\\AppData\\Roaming\\adam', win);
    ok('C:\\Users\\dev\\AppData\\Local\\adam', win);
    ok('c:\\users\\dev\\appdata\\roaming\\ADAM', win);
    no('C:\\', win, /trailing|root/);
    no('C:\\adam', win, /shallow/);
    no('\\Users\\dev\\AppData\\Roaming\\adam', win, /drive/);
    no('C:\\Users\\dev\\AppData\\Roaming\\..\\adam', win, /dot/);
    no('C:\\Users\\dev', win, /name/);
    no('C:\\Users\\dev\\AppData\\Roaming\\adam\\', win, /trailing/);
    no('C:\\Users\\dev\\AppData\\Roaming\\musickit-sdk-linux', win, /name/);
});

test('refuses roots, the home folder, parents of it and other names', () => {
    no('/', linux);
    no('', linux, /not a path/);
    no(undefined, linux, /not a path/);
    no(42, linux, /not a path/);
    no('/adam', linux, /shallow/);
    no('/home/adam', { platform: 'linux', home: '/home/adam' }, /home folder|shallow/);
    no('/home/dev', linux, /name/);
    no('/home/dev/.config', linux, /name/);
    no('/home/dev/.config/musickit-sdk-linux', linux, /name/);
    no('/home/dev/.cache/musickit-sdk-linux', linux, /name/);
    no('/home/dev/.config/adam-other', linux, /name/);
    no('/home/dev/.config/Adam', linux, /name/); // case matters on Linux
    no('/home/aml/adam/aml', { platform: 'linux', home: '/home/aml/adam/aml' }, /home/);
    no('/home/aml/adam', { platform: 'linux', home: '/home/aml/adam/aml' }, /contains the home/);
});

test('refuses relative paths, dot segments, unnormalized and trailing-separator paths and NUL', () => {
    no('adam', linux, /absolute/);
    no('.config/adam', linux, /absolute/);
    no('./adam', linux, /absolute/);
    no('/home/dev/.config/../.config/adam', linux, /dot/);
    no('/home/dev/./.config/adam', linux, /dot/);
    no('/home/dev/.config//adam', linux, /normalized/);
    no('/home/dev/.config/adam/', linux, /trailing/);
    no('/home/dev/.config/adam\0/x', linux, /NUL/);
    no('/home/dev/' + 'a/'.repeat(600) + 'adam', linux, /not a path/);
});

test('removeTargets deletes a tree, ignores a missing one and reports what it did', async () => {
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const a = path.join(base, 'adam'); mkdirSync(path.join(a, 'drm', 'files'), { recursive: true });
        writeFileSync(path.join(a, 'drm', 'files', 'MUSIC_TOKEN'), 'x');
        const keep = path.join(base, 'musickit-sdk-linux'); mkdirSync(keep); writeFileSync(path.join(keep, 'keep.txt'), 'y');
        const res = await removeTargets([a, path.join(base, 'aml')], { retryMs: 5 });
        assert.deepEqual(res.map((r) => r.status), ['removed', 'missing']);
        assert.equal(existsSync(a), false);
        assert.equal(readFileSync(path.join(keep, 'keep.txt'), 'utf8'), 'y');
    } finally { rmSync(base, { recursive: true, force: true }); }
});

test('removeTargets never follows a link inside the tree, and skips a link that is itself the target', async () => {
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const outside = path.join(base, 'outside'); mkdirSync(outside); writeFileSync(path.join(outside, 'precious'), 'p');
        const a = path.join(base, 'adam'); mkdirSync(a); symlinkSync(outside, path.join(a, 'link'));
        const linked = path.join(base, 'cache'); mkdirSync(linked);
        symlinkSync(outside, path.join(linked, 'adam'));
        const res = await removeTargets([a, path.join(linked, 'adam')], { retryMs: 5 });
        assert.deepEqual(res.map((r) => r.status), ['removed', 'skipped-symlink']);
        assert.equal(existsSync(a), false);
        assert.equal(readFileSync(path.join(outside, 'precious'), 'utf8'), 'p', 'the link target is untouched');
        assert.equal(existsSync(path.join(linked, 'adam')), true, 'the link itself is left alone');
    } finally { rmSync(base, { recursive: true, force: true }); }
});

test('removeTargets refuses an unsafe path even when asked directly', async () => {
    const res = await removeTargets([os.homedir(), '/', '/home/dev/.config/musickit-sdk-linux', 'adam'], { retryMs: 1 });
    assert.deepEqual(res.map((r) => r.status), ['refused', 'refused', 'refused', 'refused']);
});

test('a locked folder is retried, then removed', async () => {
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const a = path.join(base, 'adam'); mkdirSync(a);
        let calls = 0;
        const rm = async (p) => { if (++calls < 3) { const e = new Error('busy'); e.code = 'EBUSY'; throw e; } rmSync(p, { recursive: true, force: true }); };
        const res = await removeTargets([a], { retryMs: 2, timeoutMs: 2000, rm });
        assert.equal(res[0].status, 'removed');
        assert.equal(calls, 3);
    } finally { rmSync(base, { recursive: true, force: true }); }
});

test('a folder that stays locked is reported as failed after the timeout, and other codes are not retried', async () => {
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const a = path.join(base, 'adam'); mkdirSync(a);
        const busy = async () => { const e = new Error('busy'); e.code = 'EPERM'; throw e; };
        const t0 = Date.now();
        const res = await removeTargets([a], { retryMs: 5, timeoutMs: 60, rm: busy });
        assert.deepEqual([res[0].status, res[0].code], ['failed', 'EPERM']);
        assert.ok(Date.now() - t0 < 1500);
        let calls = 0;
        const other = async () => { calls++; const e = new Error('x'); e.code = 'EIO'; throw e; };
        const r2 = await removeTargets([a], { retryMs: 5, timeoutMs: 2000, rm: other });
        assert.deepEqual([r2[0].status, r2[0].code, calls], ['failed', 'EIO', 1]);
        assert.equal(existsSync(a), true);
    } finally { rmSync(base, { recursive: true, force: true }); }
});

test('a read-only file inside the tree does not stop the removal', async (t) => {
    if (process.platform === 'win32') return t.skip('permission bits differ on Windows');
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const a = path.join(base, 'adam'); mkdirSync(a); writeFileSync(path.join(a, 'ro'), 'x'); chmodSync(path.join(a, 'ro'), 0o400);
        assert.equal((await removeTargets([a]))[0].status, 'removed');
        assert.equal(existsSync(a), false);
    } finally { rmSync(base, { recursive: true, force: true }); }
});

test('waitForExit: returns when the process is gone, keeps waiting while it is alive, gives up on a timeout', async () => {
    const dead = () => { const e = new Error('no'); e.code = 'ESRCH'; throw e; };
    assert.equal(await waitForExit(1234, { kill: dead, pollMs: 1 }), true);
    let n = 0;
    const flaky = () => { if (++n < 4) return true; return dead(); };
    assert.equal(await waitForExit(1234, { kill: flaky, pollMs: 1, timeoutMs: 1000 }), true);
    const eperm = () => { const e = new Error('x'); e.code = 'EPERM'; throw e; };
    assert.equal(await waitForExit(1234, { kill: eperm, pollMs: 2, timeoutMs: 30 }), false, 'EPERM means it still exists');
    assert.equal(await waitForExit(1234, { kill: () => true, pollMs: 2, timeoutMs: 30 }), false);
});

test('runJob deletes nothing while the app is still running, and cleans up after a real run', async () => {
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const a = path.join(base, 'adam'); mkdirSync(a); writeFileSync(path.join(a, 'f'), 'x');
        const job = path.join(base, 'job.json');
        writeFileSync(job, JSON.stringify({ pid: process.pid, targets: [a] }));
        assert.equal(await runJob(job, { timeoutMs: 40, pollMs: 5, cleanup: false }), 3);
        assert.equal(existsSync(a), true, 'the app is alive (this process), so nothing may be deleted');
        writeFileSync(job, JSON.stringify({ pid: 2 ** 22 + 12345, targets: [a, '/'] }));
        assert.equal(await runJob(job, { cleanup: false, retryMs: 2 }), 1, 'a refused path makes the run report failure');
        assert.equal(existsSync(a), false, 'but the safe folder is still removed');
        assert.equal(await runJob(path.join(base, 'nope.json'), { cleanup: false }), 2);
    } finally { rmSync(base, { recursive: true, force: true }); }
});

test('end to end: the copied helper waits for its parent to exit, removes the folders, then removes itself', async () => {
    const base = mkdtempSync(path.join(os.tmpdir(), 'adam-wipe-test-'));
    try {
        const a = path.join(base, 'adam'); mkdirSync(path.join(a, 'sub'), { recursive: true }); writeFileSync(path.join(a, 'sub', 'f'), 'x');
        const work = path.join(base, 'job'); mkdirSync(work);
        const parent = spawn(process.execPath, ['-e', 'setTimeout(()=>{}, 400)'], { stdio: 'ignore' });
        copyFileSync(helperPath, path.join(work, 'wipe-helper.cjs'));
        writeFileSync(path.join(work, 'job.json'), JSON.stringify({ pid: parent.pid, targets: [a] }));
        const child = spawn(process.execPath, [path.join(work, 'wipe-helper.cjs'), path.join(work, 'job.json')], { stdio: 'ignore' });
        await new Promise((r) => setTimeout(r, 120));
        assert.equal(existsSync(a), true, 'still waiting for the parent');
        const code = await new Promise((r) => child.on('exit', r));
        assert.equal(code, 0);
        assert.equal(existsSync(a), false);
        assert.equal(existsSync(work), false, 'helper, job file and their folder are gone');
    } finally { rmSync(base, { recursive: true, force: true }); }
});
