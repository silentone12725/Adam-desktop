// Discord Rich Presence IPC: frame encoding, the READY handshake, activity shaping and the reconnect timer.
// net.createConnection is replaced by a scripted socket; timers are mocked, nothing touches a real socket.
import { test, mock, beforeEach, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import net from 'node:net';
import { EventEmitter } from 'node:events';
import { fake } from './helpers/electron-stub.mjs';

const CLIENT_ID = '1545304879441121320';
const httpsHost = (u) => { try { const x = new URL(u); return x.protocol === 'https:' ? x.hostname : null; } catch { return null; } };

class FakeSocket extends EventEmitter {
    constructor(target) { super(); this.target = target; this.writes = []; this.destroyed = false; }
    write(buf) { this.writes.push(buf); return true; }
    destroy() { this.destroyed = true; }
}

const decode = (buf) => ({ op: buf.readInt32LE(0), len: buf.readInt32LE(4), json: JSON.parse(buf.subarray(8).toString('utf8')) });
const frame = (op, payload) => {
    const body = Buffer.from(JSON.stringify(payload));
    const head = Buffer.alloc(8);
    head.writeInt32LE(op, 0);
    head.writeInt32LE(body.length, 4);
    return Buffer.concat([head, body]);
};

let sockets, mod;
async function fresh() {
    fake.ipc.reset();
    // One module instance (a ?run= copy per test would be dropped from the coverage report); shutdown resets it.
    mod = await import('../ipc-discord.mjs');
    mod.discordShutdown();
    mod.registerDiscordIpc({ httpsHost });
}
const last = () => sockets.at(-1);
function connectAndReady() {
    last().emit('connect');
    last().emit('data', frame(1, { evt: 'READY' }));
}

beforeEach(async () => {
    sockets = [];
    mock.method(net, 'createConnection', (target) => { const s = new FakeSocket(target); sockets.push(s); return s; });
    await fresh();
});
afterEach(() => { mod.discordShutdown(); mock.restoreAll(); mock.timers.reset(); });

test('registers the three discord channels', () => {
    assert.deepEqual(fake.ipc.channels(), ['discord:clear', 'discord:disable', 'discord:update']);
});

test('discord:update ignores a missing or non-object payload and opens no connection', () => {
    for (const bad of [undefined, null, 'text', 42, true]) fake.ipc.call('discord:update', bad);
    assert.equal(sockets.length, 0);
});

test('the first update connects and sends the handshake frame (op 0) with the client id', () => {
    fake.ipc.call('discord:update', { name: 'Song', artist: 'Artist' });
    assert.equal(sockets.length, 1);
    assert.match(sockets[0].target, /discord-ipc-0$|pipe.discord-ipc-0$/);
    sockets[0].emit('connect');
    const hello = decode(sockets[0].writes[0]);
    assert.equal(hello.op, 0);
    assert.equal(hello.len, Buffer.byteLength(JSON.stringify(hello.json)));
    assert.deepEqual(hello.json, { v: 1, client_id: CLIENT_ID });
});

test('a failed connect moves on to the next path, and a later update retries once every path failed', () => {
    fake.ipc.call('discord:update', { name: 'S' });
    const first = sockets[0].target;
    sockets[0].emit('error', new Error('ENOENT'));
    assert.equal(sockets.length, 2);
    assert.notEqual(sockets[1].target, first);
    assert.ok(sockets[0].destroyed);
    // Fail every remaining path.
    for (let guard = 0; guard < 500 && last(); guard++) {
        const before = sockets.length;
        last().emit('error', new Error('ENOENT'));
        if (sockets.length === before) break;
    }
    const exhausted = sockets.length;
    fake.ipc.call('discord:update', { name: 'S2' });
    assert.equal(sockets.length, exhausted + 1, 'connecting restarts after the paths ran out');
});

test('a second update while still connecting does not open another socket', () => {
    fake.ipc.call('discord:update', { name: 'A' });
    fake.ipc.call('discord:update', { name: 'B' });
    assert.equal(sockets.length, 1);
});

test('READY sends the pending activity as SET_ACTIVITY (op 1) with this process id', () => {
    fake.ipc.call('discord:update', { name: 'Song', artist: 'Artist', album: 'Album', artworkUrl: 'https://img/x.jpg', playing: true, startedAtMs: 10_500, endsAtMs: 200_400 });
    connectAndReady();
    const msg = decode(sockets[0].writes.at(-1));
    assert.equal(msg.op, 1);
    assert.equal(msg.json.cmd, 'SET_ACTIVITY');
    assert.equal(msg.json.args.pid, process.pid);
    assert.match(msg.json.nonce, /^\d+-[a-z0-9]+$/);
    const a = msg.json.args.activity;
    assert.deepEqual([a.type, a.details, a.state], [2, 'Song', 'Artist']);
    assert.deepEqual(a.assets, { large_image: 'https://img/x.jpg', large_text: 'Album', small_image: 'play', small_text: 'Playing' });
    assert.deepEqual(a.timestamps, { start: 11, end: 200 });
});

test('activity fields are stringified and capped at 128 characters; non-strings never throw', () => {
    fake.ipc.call('discord:update', { name: 'x'.repeat(500), artist: { toString() { return 'obj'; } } });
    connectAndReady();
    const a = decode(sockets[0].writes.at(-1)).json.args.activity;
    assert.equal(a.details.length, 128);
    assert.equal(a.state, 'obj');
    fake.ipc.call('discord:update', { name: null, artist: undefined });
    const b = decode(sockets[0].writes.at(-1)).json.args.activity;
    assert.equal(b.details, undefined);
    assert.equal(b.state, undefined);
});

test('paused tracks send explicit null timestamps so Discord stops the timer', () => {
    fake.ipc.call('discord:update', { name: 'S', playing: false, startedAtMs: 5000, artworkUrl: 'https://img/y.jpg' });
    connectAndReady();
    const a = decode(sockets[0].writes.at(-1)).json.args.activity;
    assert.equal(a.timestamps, null);
    assert.equal(a.assets.small_image, 'pause');
});

test('the Apple Music button appears only for https music.apple.com links', () => {
    const buttons = (data) => {
        fake.ipc.call('discord:update', { name: 'S', ...data });
        return decode(sockets[0].writes.at(-1)).json.args.activity.buttons;
    };
    fake.ipc.call('discord:update', { name: 'S' });
    connectAndReady();
    assert.deepEqual(buttons({ appleUrl: 'https://music.apple.com/us/song/1' }), [{ label: 'Open in Apple Music', url: 'https://music.apple.com/us/song/1' }]);
    assert.equal(buttons({ appleUrl: 'https://music.apple.com/x', isVideo: true })[0].label, 'Open Music Video');
    for (const url of ['http://music.apple.com/x', 'https://music.apple.com.evil.test/x', 'https://evil.test/?u=music.apple.com', 'javascript:alert(1)', 5, null]) {
        assert.equal(buttons({ appleUrl: url }), undefined, String(url));
    }
});

test('frames split across chunks and several frames in one chunk are both parsed', () => {
    fake.ipc.call('discord:update', { name: 'S' });
    last().emit('connect');
    const ready = frame(1, { evt: 'READY' });
    last().emit('data', ready.subarray(0, 5));
    assert.equal(sockets[0].writes.length, 1, 'half a header sends nothing yet');
    last().emit('data', ready.subarray(5));
    assert.equal(sockets[0].writes.length, 2, 'READY completed: the pending activity went out');
    const extra = Buffer.concat([frame(1, { evt: 'OTHER' }), frame(1, { evt: 'READY' })]);
    last().emit('data', extra);
    assert.equal(sockets[0].writes.length, 3, 'a second READY in the same chunk is handled');
});

test('a hostile length field resets the buffer instead of desyncing or throwing', () => {
    fake.ipc.call('discord:update', { name: 'S' });
    last().emit('connect');
    const bad = Buffer.alloc(8);
    bad.writeInt32LE(1, 0);
    bad.writeInt32LE(-5, 4);
    assert.doesNotThrow(() => last().emit('data', bad));
    const huge = Buffer.alloc(8);
    huge.writeInt32LE(1, 0);
    huge.writeInt32LE(1 << 25, 4);
    assert.doesNotThrow(() => last().emit('data', huge));
    last().emit('data', Buffer.from('not a frame at all'));
    last().emit('data', frame(1, { evt: 'READY' }));
    assert.equal(decode(sockets[0].writes.at(-1)).json.cmd, 'SET_ACTIVITY', 'parsing recovered');
});

test('non-JSON payloads in a well-formed frame are ignored', () => {
    fake.ipc.call('discord:update', { name: 'S' });
    last().emit('connect');
    const garbage = Buffer.from('}{');
    const head = Buffer.alloc(8);
    head.writeInt32LE(1, 0);
    head.writeInt32LE(garbage.length, 4);
    assert.doesNotThrow(() => last().emit('data', Buffer.concat([head, garbage])));
});

test('a lost connection reconnects after 5 s, and close+error together schedule only one timer', () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    fake.ipc.call('discord:update', { name: 'S' });
    connectAndReady();
    last().emit('error', new Error('reset'));
    last().emit('close');
    last().emit('close');
    assert.equal(sockets.length, 1);
    mock.timers.tick(4999);
    assert.equal(sockets.length, 1);
    mock.timers.tick(1);
    assert.equal(sockets.length, 2, 'exactly one reconnect');
    mock.timers.tick(60_000);
    assert.equal(sockets.length, 2, 'no stacked timers fired later');
});

test('discord:disable cancels a pending reconnect and closes the socket', () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    fake.ipc.call('discord:update', { name: 'S' });
    connectAndReady();
    const s = last();
    s.emit('close');
    fake.ipc.call('discord:disable');
    mock.timers.tick(10_000);
    assert.equal(sockets.length, 1, 'a disabled presence never reconnects');
    fake.ipc.call('discord:update', { name: 'S' });
    s.emit('close');
    assert.ok(s.destroyed);
});

test('discordShutdown clears the presence, stops reconnecting and drops the socket', () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    fake.ipc.call('discord:update', { name: 'S' });
    connectAndReady();
    const s = last();
    mod.discordShutdown();
    const clear = decode(s.writes.at(-1));
    assert.equal(clear.json.args.activity, null);
    assert.ok(s.destroyed);
    mock.timers.tick(30_000);
    assert.equal(sockets.length, 1);
});

test('after discordShutdown a later presence update connects again', () => {
    mock.timers.enable({ apis: ['setTimeout'] });
    fake.ipc.call('discord:update', { name: 'S' });
    connectAndReady();
    mod.discordShutdown();
    assert.equal(sockets.length, 1);
    fake.ipc.call('discord:update', { name: 'S2' });
    assert.equal(sockets.length, 2, 'the ready/connecting flags were reset, so a new connection starts');
});

test('discord:clear sends a null activity once connected and does nothing before that', () => {
    fake.ipc.call('discord:clear');
    assert.equal(sockets.length, 0);
    fake.ipc.call('discord:update', { name: 'S' });
    last().emit('connect');
    const before = sockets[0].writes.length;
    fake.ipc.call('discord:clear');
    assert.equal(sockets[0].writes.length, before, 'not READY yet: nothing to clear');
    last().emit('data', frame(1, { evt: 'READY' }));
    fake.ipc.call('discord:clear');
    const msg = decode(sockets[0].writes.at(-1));
    assert.equal(msg.json.args.activity, null);
    assert.match(msg.json.nonce, /-clear$/);
});

test('updates after READY are written straight to the socket', () => {
    fake.ipc.call('discord:update', { name: 'First' });
    connectAndReady();
    const n = sockets[0].writes.length;
    fake.ipc.call('discord:update', { name: 'Second' });
    assert.equal(sockets[0].writes.length, n + 1);
    assert.equal(decode(sockets[0].writes.at(-1)).json.args.activity.details, 'Second');
});
