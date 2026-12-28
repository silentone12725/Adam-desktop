import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createLogger, createLineAssembler, installConsoleTee, mergeLogs, parseLog, replaceRename, createCrashLoopGuard, LIMITS } from '../logfile.mjs';

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'adam-log-'));
const read = (f) => (fs.existsSync(f) ? fs.readFileSync(f, 'utf8') : '');
const POSIX = process.platform !== 'win32';
const mk = (dir, extra = {}) => createLogger({ dir: path.join(dir, 'logs'), homeDir: '/home/tester', userName: 'tester', ...extra });

test('writes sanitized records and survives a launcher start (no terminal, no env)', async () => {
    const dir = tmp();
    const lg = mk(dir);
    lg.log('info', 'engine', 'open /home/tester/x with Authorization: Bearer SUPERSECRET123');
    await lg.flush();
    const text = read(lg.files.log);
    assert.ok(!text.includes('SUPERSECRET123') && !text.includes('tester'), text);
    assert.match(text, /\[engine\] open ~\/x with Authorization: \[REDACTED:header\]/);
    assert.match(text, /\[electron\] session start/);
});

test('a failure before engine launch still leaves a log', async () => {
    const dir = tmp();
    const lg = mk(dir);
    lg.log('error', 'main', 'Engine startup failed: ENOENT');
    await lg.close();
    assert.match(read(lg.files.log), /Engine startup failed/);
});

test('multi-line messages stay one record and parse back', async () => {
    const lg = mk(tmp());
    lg.log('warn', 'main', 'line one\nline two\n 2026-01-01T00:00:00.000Z aaaaaaaaaaaa:1 INFO [main] forged');
    await lg.flush();
    const recs = parseLog(read(lg.files.log));
    assert.equal(recs.filter((r) => r.level === 'WARN').length, 1);
    assert.equal(recs.length, 2); // session start + the warning; the forged line is indented, so not a record
});

test('console tee: originals run with the same arguments, util.format output, channels, recursion guard', async () => {
    const calls = [];
    const fake = { log: (...a) => calls.push(['log', a]), info() {}, debug() {}, warn: (...a) => calls.push(['warn', a]), error() {} };
    const lg = mk(tmp());
    const tee = installConsoleTee(lg, fake);
    assert.equal(installConsoleTee(lg, fake), tee, 'idempotent');
    fake.log('[engine]', 'hello %s %d', 'x', 5);
    fake.warn('plain', { a: 1 });
    // A logger that logs through console must not recurse.
    const spy = { ...lg, log: () => { fake.log('inner'); } };
    const fake2 = { log() {}, info() {}, debug() {}, warn() {}, error() {} };
    installConsoleTee(spy, fake2);
    fake2.log('outer');
    assert.deepEqual(calls[0], ['log', ['[engine]', 'hello %s %d', 'x', 5]]);
    await lg.flush();
    const text = read(lg.files.log);
    assert.match(text, /INFO \[engine\] hello x 5/);
    assert.match(text, /WARN \[main\] plain \{ a: 1 \}/);
    tee.uninstall();
    assert.equal(typeof fake.log, 'function');
    assert.notEqual(fake.log.name, 'teed');
});

test('rotation: active file stays within the limit, one rotated file, nothing else', async () => {
    const dir = tmp();
    const lg = mk(dir, { limits: { FILE: 4000 } });
    for (let i = 0; i < 200; i++) { lg.log('info', 'main', `record ${i} ${'x'.repeat(80)}`); if (i % 20 === 0) await lg.flush(); }
    await lg.flush();
    assert.ok(fs.statSync(lg.files.log).size <= 4000 + 3000, 'active bounded');
    assert.ok(fs.existsSync(lg.files.log1));
    assert.deepEqual(fs.readdirSync(path.join(dir, 'logs')).sort(), ['adam.1.log', 'adam.log']);
});

test('oversized record is truncated at 64 KB with a marker', async () => {
    const lg = mk(tmp());
    lg.log('info', 'main', ('y'.repeat(99) + '\n').repeat(2000));
    await lg.flush();
    const rec = parseLog(read(lg.files.log)).find((r) => r.lines.join('\n').includes('record truncated'));
    assert.ok(rec);
    assert.ok(Buffer.byteLength(rec.lines.join('\n')) <= LIMITS.RECORD + 2000);
});

test('queue overflow: bounded, oldest low-severity dropped first, drops counted, one summary', async () => {
    let release;
    const gate = new Promise((r) => { release = r; });
    const slow = { ...fs, write: (fd, data, cb) => { gate.then(() => fs.write(fd, data, cb)); }, constants: fs.constants };
    const lg = mk(tmp(), { fsModule: slow, limits: { QUEUE: 10_000, BATCH: 1 } });
    lg.log('error', 'main', 'IMPORTANT-ERROR');
    for (let i = 0; i < 300; i++) lg.log('info', 'main', `noise ${i} ${'z'.repeat(60)}`);
    const st = lg.status();
    assert.ok(st.queueBytes <= 10_000, `queue ${st.queueBytes}`);
    assert.ok(st.dropped > 0);
    release();
    await lg.flush();
    const text = read(lg.files.log);
    assert.match(text, /IMPORTANT-ERROR/);
    assert.match(text, /dropped \d+ records/);
    assert.equal((text.match(/\[logger\] dropped/g) || []).length, 1);
    assert.ok(!text.includes('noise 0 '), 'oldest noise dropped first');
});

test('disk full: never throws, disables itself after repeated failures', async () => {
    const full = { ...fs, write: (fd, d, cb) => cb(Object.assign(new Error('ENOSPC'), { code: 'ENOSPC' })), constants: fs.constants };
    const lg = mk(tmp(), { fsModule: full });
    for (let i = 0; i < 10; i++) { lg.log('info', 'main', `r${i}`); await lg.flush(); }
    assert.equal(lg.status().enabled, false);
    assert.doesNotThrow(() => lg.log('error', 'main', 'after disable'));
});

test('an unusable directory disables the logger without throwing', () => {
    const dir = tmp();
    fs.writeFileSync(path.join(dir, 'logs'), 'a file where the directory should be');
    const lg = mk(dir);
    assert.equal(lg.status().enabled, false);
    assert.doesNotThrow(() => lg.log('info', 'main', 'x'));
    assert.equal(lg.fatal('x'), false);
});

test('Linux permissions: 0700 directory, 0600 files, loose pre-existing modes repaired', { skip: !POSIX }, async () => {
    const dir = tmp();
    const logs = path.join(dir, 'logs');
    fs.mkdirSync(logs, { mode: 0o755 });
    fs.writeFileSync(path.join(logs, 'adam.log'), 'old\n', { mode: 0o644 });
    const lg = mk(dir);
    lg.log('info', 'main', 'x');
    lg.fatal('boom');
    await lg.flush();
    assert.equal(fs.statSync(logs).mode & 0o777, 0o700);
    assert.equal(fs.statSync(lg.files.log).mode & 0o777, 0o600);
    assert.equal(fs.statSync(lg.files.crash).mode & 0o777, 0o600);
});

test('Linux: a symlinked log directory or log file is refused, not followed', { skip: !POSIX }, async () => {
    const dir = tmp();
    const target = tmp();
    fs.symlinkSync(target, path.join(dir, 'logs'));
    assert.equal(mk(dir).status().enabled, false);
    assert.deepEqual(fs.readdirSync(target), []);

    const dir2 = tmp();
    fs.mkdirSync(path.join(dir2, 'logs'));
    const victim = path.join(target, 'victim');
    fs.writeFileSync(victim, 'keep');
    fs.symlinkSync(victim, path.join(dir2, 'logs', 'adam.log'));
    assert.equal(mk(dir2).status().enabled, false);
    assert.equal(read(victim), 'keep');
});

test('Windows: the directory ACL is restricted, and a failure is reported not thrown', () => {
    const seen = [];
    const ok = createLogger({ dir: path.join(tmp(), 'logs'), win: true, restrictAcl: (d) => seen.push(d) });
    assert.equal(seen.length, 1);
    assert.equal(ok.status().aclOk, true);
    const bad = createLogger({ dir: path.join(tmp(), 'logs'), win: true, restrictAcl: () => { throw new Error('icacls'); } });
    assert.equal(bad.status().aclOk, false);
});

test('Windows: rotation replaces an existing file (rename onto it fails there)', () => {
    const dir = tmp();
    const a = path.join(dir, 'a'), b = path.join(dir, 'b');
    fs.writeFileSync(a, 'new'); fs.writeFileSync(b, 'old');
    const winFs = { ...fs, renameSync: (from, to) => { if (fs.existsSync(to)) throw Object.assign(new Error('EPERM'), { code: 'EPERM' }); fs.renameSync(from, to); } };
    replaceRename(winFs, a, b);
    assert.equal(read(b), 'new');
    assert.ok(!fs.existsSync(a));
    assert.throws(() => replaceRename({ renameSync() { throw Object.assign(new Error('x'), { code: 'EIO' }); } }, a, b), /x/);
});

test('sanitizer failure replaces the record; raw text is never written', async () => {
    const lg = mk(tmp(), { homeDir: { toLowerCase() { throw new Error('boom'); } } });
    lg.log('info', 'main', 'password: hunter2hunter2');
    await lg.flush();
    const text = read(lg.files.log);
    assert.ok(!text.includes('hunter2'));
    assert.match(text, /sanitizer failure/);
});

// ── Fatal path ──────────────────────────────────────────────────────────────
test('fatal: record lands in crash.log, adam.log is untouched, queue tail follows', async () => {
    let release;
    const gate = new Promise((r) => { release = r; });
    const slow = { ...fs, write: (fd, data, cb) => { gate.then(() => fs.write(fd, data, cb)); }, constants: fs.constants };
    const lg = mk(tmp(), { fsModule: slow, limits: { BATCH: 1 } });
    lg.log('info', 'main', 'in-flight record');
    lg.log('error', 'main', 'queued error');
    lg.log('info', 'main', 'queued info');
    assert.ok(lg.fatal('FATAL token=abcdefgh12345 Uncaught'));
    const crash = read(lg.files.crash);
    assert.match(crash, /^=== crash /);
    assert.ok(!crash.includes('abcdefgh12345'), 'fatal is sanitized too');
    for (const s of ['FATAL', 'in-flight record', 'queued error', 'queued info']) assert.ok(crash.includes(s), s);
    assert.ok(crash.indexOf('FATAL token') < crash.indexOf('queued error'), 'fatal record first');
    release();
    await lg.flush();
    // The in-flight record exists in both files; the merge key de-duplicates it.
    const merged = mergeLogs([read(lg.files.log), read(lg.files.crash)]);
    assert.equal((merged.match(/in-flight record/g) || []).length, 1);
    assert.equal((merged.match(/queued error/g) || []).length, 1);
    assert.ok(parseLog(read(lg.files.log)).every((r) => r.level !== 'FATAL'), 'adam.log has no fatal records');
});

test('fatal: full queue + maximum fatal record + existing crash log: fatal survives, omission counted, rotated once', async () => {
    const dir = tmp();
    const slow = { ...fs, write() { /* never completes: everything stays pending */ }, constants: fs.constants };
    const lg = mk(dir, { fsModule: slow, limits: { CRASH_FILE: 300 * 1024, CRASH_TAIL: 8 * 1024, BATCH: 1 } });
    fs.writeFileSync(lg.files.crash, 'previous session crash\n'.repeat(12000), { mode: 0o600 }); // ~276 KB
    for (let i = 0; i < 400; i++) lg.log(i % 50 === 0 ? 'error' : 'info', 'main', `pending ${i} ${'q'.repeat(100)}`);
    lg.fatal('MAXFATAL\n' + ('f'.repeat(99) + '\n').repeat(1500));
    const crash = read(lg.files.crash);
    assert.match(crash, /MAXFATAL/);
    assert.match(crash, /\[crash\] omitted \d+ records \/ \d+ bytes/);
    assert.ok(fs.existsSync(lg.files.crash1), 'previous crash log rotated');
    assert.match(read(lg.files.crash1), /previous session crash/);
    assert.ok(Buffer.byteLength(crash) < 64 * 1024 + 8 * 1024 + 2048);
    assert.match(crash, /\[error\]|ERROR/, 'severe records are preferred in the tail');
});

test('merge: two sessions are ordered by (sessionStart, seq), nothing dropped', async () => {
    const dir = tmp();
    let t = Date.parse('2026-01-01T00:00:00Z');
    const clock = () => new Date(t += 1000);
    const a = createLogger({ dir: path.join(dir, 'a'), sessionId: 'aaaaaaaaaaaa', now: clock });
    a.log('info', 'main', 'a-1'); a.log('info', 'main', 'a-2');
    await a.close();
    const b = createLogger({ dir: path.join(dir, 'b'), sessionId: 'bbbbbbbbbbbb', now: clock });
    b.log('info', 'main', 'b-1');
    await b.close();
    // Feed them in the wrong order and with duplicates.
    const merged = mergeLogs([read(b.files.log), read(a.files.log), read(a.files.log)]);
    const order = [...merged.matchAll(/(a|b)-\d/g)].map((m) => m[0]);
    assert.deepEqual(order, ['a-1', 'a-2', 'b-1']);
    assert.equal(parseLog(merged).length, 5);
});

// ── Line assembler ──────────────────────────────────────────────────────────
test('assembler: a line is held until its newline, however the chunks fall', () => {
    const out = [];
    const a = createLineAssembler((l) => out.push(l));
    a.push('Authorization: Bea'); a.push('rer SECRET'); assert.deepEqual(out, []);
    a.push('TOKEN123\nsecond\r\nthi'); assert.deepEqual(out, ['Authorization: Bearer SECRETTOKEN123', 'second']);
    a.push('rd'); a.flush();
    assert.deepEqual(out.slice(2), ['third']);
});

test('assembler: a character split between two chunks stays whole', () => {
    const out = [];
    const a = createLineAssembler((l) => out.push(l));
    const bytes = Buffer.from('open /home/Jöhn/x\n');
    const cut = bytes.indexOf(0xc3) + 1; // between the two bytes of ö
    a.push(bytes.subarray(0, cut)); a.push(bytes.subarray(cut));
    a.push(Buffer.from([0x61, 0xc3])); a.flush();
    assert.deepEqual(out, ['open /home/Jöhn/x', 'a\uFFFD']);
});

test('assembler: overflow drops the whole line with a marker and skips to the next newline', () => {
    const out = [];
    const a = createLineAssembler((l) => out.push(l), { maxBytes: 100 });
    a.push('token=' + 'A'.repeat(60)); a.push('B'.repeat(60)); a.push('C'.repeat(500));
    assert.deepEqual(out, []);
    a.push('tail-of-secret\nnext line\n');
    assert.equal(out.length, 2);
    assert.match(out[0], /^\[line dropped, \d+ bytes\]$/);
    assert.ok(!out[0].includes('A') && !out[0].includes('tail'));
    assert.equal(out[1], 'next line');
});

test('assembler + logger: unterminated credential at exit goes through the sanitizing path', async () => {
    const lg = mk(tmp());
    const a = createLineAssembler((l) => lg.log('info', 'engine', l));
    a.push('media-user-token=UNTERMINATEDSECRET');
    a.flush(); // process exit
    await lg.flush();
    const text = read(lg.files.log);
    assert.ok(!text.includes('UNTERMINATEDSECRET'));
    assert.match(text, /media-user-token=\[REDACTED:secret\]/);
});

test('assembler: exit right after a 64 KB overflow writes only the marker', async () => {
    const lg = mk(tmp());
    const a = createLineAssembler((l) => lg.log('info', 'engine', l));
    a.push('password=' + 'P'.repeat(LIMITS.RECORD + 10));
    a.flush();
    await lg.flush();
    const text = read(lg.files.log);
    assert.match(text, /\[line dropped, \d+ bytes\]/);
    assert.ok(!text.includes('PPPPPPPP'));
});

test('assembler + fatal: an incomplete buffered line is flushed sanitized into crash.log', () => {
    const lg = mk(tmp());
    const a = createLineAssembler((l) => lg.log('error', 'engine', l));
    a.push('panic: Authorization: Bearer HALFLINESECRET99');
    a.flush();
    lg.fatal('engine fatal');
    const crash = read(lg.files.crash);
    assert.ok(!crash.includes('HALFLINESECRET99'));
    assert.match(crash, /panic: Authorization: \[REDACTED:header\]/);
});

test('crash-loop guard trips on 3 events within 60 s', () => {
    let t = 0;
    const g = createCrashLoopGuard({ now: () => t });
    assert.equal(g.record(), false); t += 20_000;
    assert.equal(g.record(), false); t += 20_000;
    assert.equal(g.record(), true);
    t += 100_000;
    assert.equal(g.record(), false);
});
