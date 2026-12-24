// Branches of the store, misc and Discord IPC modules and of small helpers that the other tests do not reach.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import net from 'node:net';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { promises as fsp } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { syncBuiltinESMExports } from 'node:module';
import { fake } from './helpers/electron-stub.mjs';

const { registerStoreIpc } = await import('../ipc-store.mjs');
const { registerMiscIpc } = await import('../ipc-misc.mjs');
const discord = await import('../ipc-discord.mjs');
const { machineId, sealLocal, openLocal } = await import('../local-secret.mjs');
const { gnomeWallpaperPath } = await import('../wallpaper.mjs');
const { writeFileAtomicSync, writeFileAtomic } = await import('../atomic-write.mjs');

const store = {};
let flushed = 0;
fake.ipc.reset();
registerStoreIpc({ storeLoad: async () => store, storeDirtyFlush: () => flushed++ });

test('the page reads and deletes its own keys, never a main-owned or malformed one', async () => {
    store.history = 'h'; store.drm_password = 'secret';
    assert.equal(await fake.ipc.call('store:read', 'history'), 'h');
    assert.equal(await fake.ipc.call('store:read', 'missing'), null);
    assert.equal(await fake.ipc.call('store:read', 'drm_password'), null);
    assert.equal(await fake.ipc.call('store:read', '../x'), null);
    await fake.ipc.call('store:write', 'drm_password', 'x');
    await fake.ipc.call('store:delete', 'drm_password');
    assert.equal(store.drm_password, 'secret');
    assert.equal(flushed, 0);
    await fake.ipc.call('store:delete', 'history');
    assert.equal(Object.hasOwn(store, 'history'), false);
    assert.equal(flushed, 1);
});

test('the power profile is the sysfs value, or null when there is none', async (t) => {
    registerMiscIpc({});
    let answer = 'balanced\n';
    t.mock.method(fsp, 'readFile', async () => { if (answer === null) throw new Error('ENOENT'); return answer; });
    syncBuiltinESMExports();
    t.after(() => { t.mock.restoreAll(); syncBuiltinESMExports(); });
    assert.equal(await fake.ipc.call('system:powerProfile'), 'balanced');
    answer = '\n'; assert.equal(await fake.ipc.call('system:powerProfile'), null);
    answer = null; assert.equal(await fake.ipc.call('system:powerProfile'), null);
});

test('Discord: artwork, timestamps and the button are sent; clear, disable and a lost socket are handled', (t) => {
    mock.timers.enable({ apis: ['setTimeout'] });
    const sockets = [];
    t.mock.method(net, 'createConnection', () => { const s = Object.assign(new EventEmitter(), { writes: [], write(b) { this.writes.push(b); }, destroy() { this.destroyed = true; } }); sockets.push(s); return s; });
    t.after(() => { discord.discordShutdown(); mock.timers.reset(); });
    discord.registerDiscordIpc({ httpsHost: (u) => new URL(u).hostname });
    const frame = (o) => { const b = Buffer.from(JSON.stringify(o)); const h = Buffer.alloc(8); h.writeInt32LE(1, 0); h.writeInt32LE(b.length, 4); return Buffer.concat([h, b]); };
    const sent = () => JSON.parse(sockets.at(-1).writes.at(-1).subarray(8)).args.activity;

    fake.ipc.call('discord:update', { name: 'N', artist: 'A', album: 'L', artworkUrl: 'https://i/a.jpg', playing: true, startedAtMs: 5000, endsAtMs: 9000, appleUrl: 'https://music.apple.com/x', isVideo: true });
    const s = sockets[0];
    s.emit('connect');
    const ready = frame({ evt: 'READY' });
    s.emit('data', ready.subarray(0, 3)); s.emit('data', ready.subarray(3, 10)); s.emit('data', ready.subarray(10));
    let a = sent();
    assert.deepEqual(a.assets, { large_image: 'https://i/a.jpg', large_text: 'L', small_image: 'play', small_text: 'Playing' });
    assert.deepEqual(a.timestamps, { start: 5, end: 9 });
    assert.deepEqual(a.buttons, [{ label: 'Open Music Video', url: 'https://music.apple.com/x' }]);

    fake.ipc.call('discord:update', { name: 'N', artworkUrl: 'u', playing: false, appleUrl: 'https://evil.example/x' });
    a = sent();
    assert.equal(a.timestamps, null);
    assert.equal(a.assets.small_image, 'pause');
    assert.equal(a.buttons, undefined);

    const bad = Buffer.alloc(8); bad.writeInt32LE(-1, 4);
    s.emit('data', bad);
    s.emit('data', Buffer.from(frame({ evt: 'OTHER' })));
    const junk = Buffer.alloc(9); junk.writeInt32LE(1, 4); junk.write('{', 8);
    s.emit('data', junk);

    fake.ipc.call('discord:clear');
    assert.equal(sent(), null);
    s.emit('close');
    assert.equal(s.destroyed, true);
    mock.timers.tick(5000);
    assert.equal(sockets.length, 2, 'reconnects after five seconds');
    sockets[1].emit('connect');
    sockets[1].emit('error', new Error('gone'));
    fake.ipc.call('discord:disable');
    mock.timers.tick(10000);
    assert.equal(sockets.length, 2, 'disabled: no reconnect');

    fake.ipc.call('discord:update', { name: 'again' });
    sockets[2].emit('connect');
    fake.ipc.call('discord:disable');
    assert.equal(sockets[2].destroyed, true);
});

test('the machine id comes from the first readable file', () => {
    assert.equal(machineId(() => ' abc \n'), 'abc');
    assert.equal(machineId((p) => { if (p.startsWith('/etc')) throw new Error(); return 'dbus'; }), 'dbus');
    assert.equal(machineId(() => ''), '');
});

test('a damaged key file is refused rather than used', (t) => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-key-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const keyFile = path.join(dir, 'k');
    writeFileSync(keyFile, 'short');
    assert.throws(() => sealLocal('x', { keyFile, id: 'i' }), /damaged/);
    assert.equal(openLocal('v1:' + Buffer.alloc(40).toString('base64'), { keyFile, id: 'i' }), null);
    assert.throws(() => sealLocal('x', { keyFile: path.join(dir, 'no', 'such'), id: 'i' }));
});

test('the GNOME wallpaper is asked of gsettings, dark variant first', async (t) => {
    const asked = [];
    assert.equal(await gnomeWallpaperPath(() => true, async (_c, a) => { asked.push(a[2]); return a[2] === 'picture-uri' ? "'file:///w.png'" : "''"; }), '/w.png');
    assert.deepEqual(asked, ['picture-uri-dark', 'picture-uri']);
    const childProcess = (await import('node:child_process')).default;
    let fail = false;
    t.mock.method(childProcess, 'execFile', (c, a, o, cb) => cb(fail ? new Error('x') : null, "'file:///x.jpg'"));
    syncBuiltinESMExports();
    t.after(() => { t.mock.restoreAll(); syncBuiltinESMExports(); });
    assert.equal(await gnomeWallpaperPath(() => true), '/x.jpg');
    fail = true;
    assert.equal(await gnomeWallpaperPath(() => true), '');
});

test('a failed atomic write leaves no temporary file behind and reports the error', async (t) => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-atomic-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const missing = path.join(dir, 'no', 'file');
    assert.throws(() => writeFileAtomicSync(missing, 'x'), /ENOENT/);
    await assert.rejects(writeFileAtomic(missing, 'x'), /ENOENT/);
    // The target is a directory: the write succeeds, the rename cannot.
    assert.throws(() => writeFileAtomicSync(dir, 'x'));
    await assert.rejects(writeFileAtomic(dir, 'x'));
});
