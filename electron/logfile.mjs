// The always-on rolling diagnostic log.
//
// One logger per launch writes sanitized records to <dir>/adam.log (rotated to adam.1.log) from a bounded
// in-memory queue. Fatal events never touch that async file: they are written synchronously to crash.log
// (rotated to crash.1.log), so nothing depends on draining in-flight writes. Every record carries
// (sessionId, seq); that pair, never the timestamp, is the merge and de-duplication key.
//
// Nothing here may throw into the caller or log through console (the console tee would recurse).

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import util from 'node:util';
import { execFileSync } from 'node:child_process';
import { StringDecoder } from 'node:string_decoder';
import { sanitize } from './sanitize.mjs';

export const LIMITS = Object.freeze({
    FILE: 1024 * 1024,          // adam.log and adam.1.log
    QUEUE: 2 * 1024 * 1024,     // in-memory queue
    RECORD: 64 * 1024,          // one record, after redaction
    RECORD_PRE: 256 * 1024,     // longest message handed to the sanitizer
    CRASH_FILE: 256 * 1024,     // crash.log
    CRASH_HEADER: 1024,
    CRASH_TAIL: 128 * 1024,     // unwritten queue tail appended after the fatal record
    BATCH: 128 * 1024,
    FAILURES: 3,                // consecutive write failures before the logger disables itself
});

const SEVERE = new Set(['warn', 'error', 'fatal']);
const LEVEL_TAG = { debug: 'DEBUG', info: 'INFO', warn: 'WARN', error: 'ERROR', fatal: 'FATAL' };
const CHANNELS = new Set(['main', 'page', 'engine', 'electron']);
const IS_WIN = process.platform === 'win32';

const byteLength = (s) => Buffer.byteLength(s, 'utf8');

// ── Line assembler ──────────────────────────────────────────────────────────
// Child-process output arrives in arbitrary chunks. A line is emitted only once complete (no idle timer: a
// timer flush would be one more place to split a credential). A line over maxBytes is dropped whole, as a
// marker, and the rest of it skipped up to the next newline. flush() sends any partial line through the same
// emit callback, which sanitizes; it is never a raw write.
export function createLineAssembler(emit, { maxBytes = LIMITS.RECORD } = {}) {
    let buf = '';
    let bufBytes = 0;
    let skipping = false;
    let skipped = 0;
    const dropMarker = (n) => `[line dropped, ${n} bytes]`;
    const decoder = new StringDecoder('utf8'); // a character split between two chunks stays whole
    function push(chunk) {
        const text = typeof chunk === 'string' ? chunk : decoder.write(Buffer.from(chunk));
        let pos = 0;
        while (pos < text.length) {
            const nl = text.indexOf('\n', pos);
            const piece = nl < 0 ? text.slice(pos) : text.slice(pos, nl);
            const pieceBytes = byteLength(piece);
            if (skipping) {
                skipped += pieceBytes;
            } else if (bufBytes + pieceBytes > maxBytes) {
                skipping = true;
                skipped = bufBytes + pieceBytes;
                buf = ''; bufBytes = 0;
            } else {
                buf += piece; bufBytes += pieceBytes;
            }
            if (nl < 0) break;
            if (skipping) emit(dropMarker(skipped));
            else emit(buf.replace(/\r$/, ''));
            buf = ''; bufBytes = 0; skipping = false; skipped = 0;
            pos = nl + 1;
        }
    }
    function flush() {
        const rest = decoder.end();
        if (rest) push(rest);
        if (skipping) emit(dropMarker(skipped));
        else if (bufBytes) emit(buf.replace(/\r$/, ''));
        buf = ''; bufBytes = 0; skipping = false; skipped = 0;
    }
    return { push, flush };
}

// ── Record format ───────────────────────────────────────────────────────────
//   <iso> <sessionId>:<seq> <LEVEL> [<channel>] <message>
// A message's later lines are written with one leading space, so a record is the line that matches the
// header pattern plus the indented lines after it.
const HEADER_RE = /^(\d{4}-\d\d-\d\dT[\d:.]+Z) ([0-9a-f]{12}):(\d+) (DEBUG|INFO|WARN|ERROR|FATAL) \[([a-z]+)\] ?(.*)$/;

export function formatRecord({ ts, sessionId, seq, level, channel, message }) {
    const [first, ...rest] = String(message).split('\n');
    return [`${ts} ${sessionId}:${seq} ${LEVEL_TAG[level]} [${channel}] ${first}`, ...rest.map((l) => ' ' + l)].join('\n') + '\n';
}

export function parseLog(text) {
    const records = [];
    let cur = null;
    for (const line of text.split('\n')) {
        const m = HEADER_RE.exec(line);
        if (m) {
            cur = { ts: m[1], sessionId: m[2], seq: Number(m[3]), level: m[4], channel: m[5], lines: [line] };
            records.push(cur);
        } else if (cur && line.startsWith(' ')) {
            cur.lines.push(line);
        } else if (line.startsWith('=== ') || line.startsWith('[crash]')) {
            cur = null; // crash.log framing lines are not records
        }
    }
    return records;
}

// Merges the texts of adam.1.log, adam.log, crash.1.log and crash.log. Sessions are ordered by their start
// (their earliest record), records within a session by seq; a record present in several files appears once.
export function mergeLogs(texts) {
    const sessions = new Map();
    for (const text of texts) {
        for (const r of parseLog(text)) {
            let s = sessions.get(r.sessionId);
            if (!s) sessions.set(r.sessionId, s = { id: r.sessionId, start: r.ts, bySeq: new Map() });
            if (r.ts < s.start) s.start = r.ts;
            if (!s.bySeq.has(r.seq)) s.bySeq.set(r.seq, r);
        }
    }
    const ordered = [...sessions.values()].sort((a, b) => (a.start < b.start ? -1 : a.start > b.start ? 1 : a.id < b.id ? -1 : 1));
    const out = [];
    for (const s of ordered) {
        for (const seq of [...s.bySeq.keys()].sort((a, b) => a - b)) out.push(...s.bySeq.get(seq).lines);
    }
    return out.length ? out.join('\n') + '\n' : '';
}

// ── Filesystem helpers (injectable for tests) ───────────────────────────────
function defaultRestrictAcl(dir) {
    const user = process.env.USERNAME;
    if (!user) throw new Error('no USERNAME');
    execFileSync('icacls', [dir, '/inheritance:r', '/grant:r', `${user}:(OI)(CI)F`, '*S-1-5-18:(OI)(CI)F'], { stdio: 'ignore', timeout: 10_000, windowsHide: true });
}

// Renames over an existing file. Windows refuses to rename onto one, so remove the target and retry.
export function replaceRename(fsm, from, to) {
    try {
        fsm.renameSync(from, to);
    } catch (e) {
        if (!['EEXIST', 'EPERM', 'EACCES', 'ENOTEMPTY'].includes(e.code)) throw e;
        try { fsm.unlinkSync(to); } catch (u) { if (u.code !== 'ENOENT') throw u; }
        fsm.renameSync(from, to);
    }
}

function prepareDir(fsm, dir, { win, restrictAcl }) {
    fsm.mkdirSync(dir, { recursive: true, mode: 0o700 });
    const st = fsm.lstatSync(dir);
    if (st.isSymbolicLink() || !st.isDirectory()) throw new Error('log directory is not a plain directory');
    if (!win) {
        if (typeof process.getuid === 'function' && st.uid !== process.getuid()) throw new Error('log directory belongs to another user');
        fsm.chmodSync(dir, 0o700);
        return true;
    }
    try { restrictAcl(dir); return true; } catch { return false; }
}

function openAppend(fsm, file, win) {
    try {
        const st = fsm.lstatSync(file);
        if (st.isSymbolicLink() || !st.isFile()) throw new Error('log file is not a regular file');
    } catch (e) { if (e.code !== 'ENOENT') throw e; }
    const nofollow = win ? 0 : (fsm.constants?.O_NOFOLLOW ?? 0);
    const fd = fsm.openSync(file, fsm.constants.O_WRONLY | fsm.constants.O_APPEND | fsm.constants.O_CREAT | nofollow, 0o600);
    if (!win) fsm.fchmodSync(fd, 0o600);
    return { fd, size: fsm.fstatSync(fd).size };
}

// ── Logger ──────────────────────────────────────────────────────────────────
export function createLogger({
    dir,
    sessionId = crypto.randomBytes(6).toString('hex'),
    now = () => new Date(),
    fsModule = fs,
    win = IS_WIN,
    restrictAcl = defaultRestrictAcl,
    homeDir = safe(() => os.homedir(), ''),
    userName = safe(() => os.userInfo().username, ''),
    meta = {},
    limits = {},
} = {}) {
    const L = { ...LIMITS, ...limits };
    const files = {
        log: path.join(dir, 'adam.log'), log1: path.join(dir, 'adam.1.log'),
        crash: path.join(dir, 'crash.log'), crash1: path.join(dir, 'crash.1.log'),
    };
    const state = {
        enabled: false, seq: 0, writtenSeq: 0, queue: [], queueBytes: 0, inflight: [],
        dropped: 0, droppedBytes: 0, failures: 0, writing: false, waiters: [], fd: null, size: 0, aclOk: null,
    };
    const sanitizeOpts = { homeDir, userName };

    try {
        state.aclOk = prepareDir(fsModule, dir, { win, restrictAcl });
        const o = openAppend(fsModule, files.log, win);
        state.fd = o.fd; state.size = o.size;
        state.enabled = true;
    } catch { state.enabled = false; }

    const fail = () => {
        if (++state.failures >= L.FAILURES) disable();
    };
    function disable() {
        state.enabled = false;
        state.queue = []; state.queueBytes = 0;
        if (state.fd != null) { try { fsModule.closeSync(state.fd); } catch { /* ignore */ } state.fd = null; }
    }

    // Redacts and size-limits a message. A sanitizer failure replaces the record; raw text is never kept.
    function prepare(message) {
        let text = String(message);
        if (text.length > L.RECORD_PRE) text = text.slice(0, L.RECORD_PRE);
        try {
            text = sanitize(text, sanitizeOpts).text;
        } catch { return '[record dropped: sanitizer failure]'; }
        const bytes = byteLength(text);
        if (bytes > L.RECORD) {
            // Cut after redaction. Back off to a character boundary.
            let cut = Buffer.from(text, 'utf8').subarray(0, L.RECORD - 64).toString('utf8').replace(/�$/, '');
            text = `${cut}\n[record truncated, ${bytes} bytes]`;
        }
        return text;
    }

    function makeRecord(level, channel, message) {
        const lvl = LEVEL_TAG[level] ? level : 'info';
        const ch = CHANNELS.has(channel) ? channel : 'main';
        const rec = { seq: ++state.seq, level: lvl, severe: SEVERE.has(lvl) };
        rec.line = formatRecord({ ts: now().toISOString(), sessionId, seq: rec.seq, level: lvl, channel: ch, message: prepare(message) });
        rec.bytes = byteLength(rec.line);
        return rec;
    }

    function enforceQueueCap() {
        if (state.queueBytes <= L.QUEUE) return;
        const drop = new Set();
        let freed = 0;
        const need = state.queueBytes - L.QUEUE;
        for (const pass of [false, true]) { // low severity first, then oldest of the rest
            for (let i = 0; i < state.queue.length && freed < need; i++) {
                const r = state.queue[i];
                if (drop.has(r) || (!pass && r.severe)) continue;
                drop.add(r); freed += r.bytes;
            }
        }
        state.queue = state.queue.filter((r) => !drop.has(r));
        state.queueBytes -= freed;
        state.dropped += drop.size;
        state.droppedBytes += freed;
    }

    function log(level, channel, message) {
        try {
            if (!state.enabled) return;
            const rec = makeRecord(level, channel, message);
            state.queue.push(rec);
            state.queueBytes += rec.bytes;
            enforceQueueCap();
            schedule();
        } catch { /* a logger error never enqueues another */ }
    }

    function rotate() {
        try { fsModule.closeSync(state.fd); } catch { /* ignore */ }
        state.fd = null;
        try { replaceRename(fsModule, files.log, files.log1); } catch { /* keep appending to the old file */ }
        const o = openAppend(fsModule, files.log, win);
        state.fd = o.fd; state.size = o.size;
    }

    const writeFd = (fd, data) => new Promise((resolve, reject) => {
        fsModule.write(fd, data, (err, n) => (err ? reject(err) : resolve(n)));
    });

    function schedule() {
        if (state.writing || !state.enabled) return;
        state.writing = true;
        queueMicrotask(drain);
    }

    async function drain() {
        try {
            while (state.queue.length && state.enabled) {
                const batch = [];
                let bytes = 0;
                if (state.dropped) {
                    const summary = makeRecord('warn', 'electron', `[logger] dropped ${state.dropped} records / ${state.droppedBytes} bytes (queue full)`);
                    state.dropped = 0; state.droppedBytes = 0;
                    batch.push(summary); bytes += summary.bytes;
                }
                while (state.queue.length && bytes < L.BATCH) {
                    const r = state.queue.shift();
                    state.queueBytes -= r.bytes;
                    batch.push(r); bytes += r.bytes;
                }
                state.inflight = batch;
                const data = batch.map((r) => r.line).join('');
                try {
                    if (state.size > 0 && state.size + bytes > L.FILE) rotate();
                    await writeFd(state.fd, data);
                    state.size += bytes;
                    state.writtenSeq = Math.max(state.writtenSeq, ...batch.map((r) => r.seq));
                    state.failures = 0;
                } catch { fail(); }
                state.inflight = [];
            }
        } finally {
            state.writing = false;
            if (!state.queue.length || !state.enabled) {
                const w = state.waiters; state.waiters = [];
                for (const f of w) f();
            } else schedule();
        }
    }

    function flush() {
        if (!state.enabled || (!state.writing && !state.queue.length)) return Promise.resolve();
        return new Promise((resolve) => { state.waiters.push(resolve); schedule(); });
    }

    // Synchronous, independent of the async file: fatal record first, then what the queue had not written.
    function fatal(message, { channel = 'electron' } = {}) {
        try {
            const rec = makeRecord('fatal', channel, message);
            const pending = [...state.inflight, ...state.queue].filter((r) => r.seq > state.writtenSeq);
            // Newest first, severe before the rest, within the tail budget.
            const ranked = [...pending].sort((a, b) => (a.severe === b.severe ? b.seq - a.seq : a.severe ? -1 : 1));
            const chosen = [];
            let used = 0;
            for (const r of ranked) {
                if (used + r.bytes > L.CRASH_TAIL) continue;
                chosen.push(r); used += r.bytes;
            }
            chosen.sort((a, b) => a.seq - b.seq);
            const omitted = pending.length - chosen.length;
            const omittedBytes = pending.reduce((n, r) => n + r.bytes, 0) - used;
            let header = `=== crash ${now().toISOString()} session=${sessionId} pid=${process.pid} v=${String(meta.version ?? '?')} channel=${String(meta.channel ?? '?')} ===\n`;
            if (byteLength(header) > L.CRASH_HEADER) header = header.slice(0, L.CRASH_HEADER - 5) + ' ===\n';
            const body = header + rec.line + chosen.map((r) => r.line).join('') +
                (omitted ? `[crash] omitted ${omitted} records / ${omittedBytes} bytes\n` : '');
            writeCrash(body);
            return true;
        } catch { return false; }
    }

    function writeCrash(body) {
        const o = openAppend(fsModule, files.crash, win);
        let fd = o.fd;
        try {
            if (o.size > 0 && o.size + byteLength(body) > L.CRASH_FILE) {
                fsModule.closeSync(fd);
                replaceRename(fsModule, files.crash, files.crash1);
                fd = openAppend(fsModule, files.crash, win).fd;
            }
            fsModule.writeSync(fd, body);
        } finally { try { fsModule.closeSync(fd); } catch { /* ignore */ } }
    }

    function close() {
        const done = flush();
        return done.then(() => {
            if (state.fd != null) { try { fsModule.closeSync(state.fd); } catch { /* ignore */ } state.fd = null; }
            state.enabled = false;
        });
    }

    const api = {
        sessionId, files, log, fatal, flush, close,
        status: () => ({ enabled: state.enabled, aclOk: state.aclOk, seq: state.seq, writtenSeq: state.writtenSeq, queued: state.queue.length, queueBytes: state.queueBytes, dropped: state.dropped }),
    };
    log('info', 'electron', `session start v=${String(meta.version ?? '?')} channel=${String(meta.channel ?? '?')} platform=${process.platform}/${process.arch} electron=${process.versions.electron ?? 'none'} node=${process.versions.node}`);
    return api;
}

function safe(fn, fallback) { try { return fn(); } catch { return fallback; } }

// ── Console tee ─────────────────────────────────────────────────────────────
// Wraps console.* so everything the app prints also reaches the logger. The originals run first with the
// untouched arguments; the record is util.format's rendering of the same arguments. Idempotent per console.
const TAG_CHANNEL = { '[engine]': 'engine', '[page]': 'page', '[renderer]': 'page', '[electron]': 'electron' };
const TEE = Symbol.for('adam.consoleTee');

export function installConsoleTee(logger, targetConsole = console) {
    if (targetConsole[TEE]) return targetConsole[TEE];
    const original = {};
    let inTee = false;
    const methods = { log: 'info', info: 'info', debug: 'debug', warn: 'warn', error: 'error' };
    for (const [name, level] of Object.entries(methods)) {
        original[name] = targetConsole[name];
        targetConsole[name] = function teed(...args) {
            const result = original[name].apply(this, args);
            if (!inTee) {
                inTee = true;
                try {
                    const channel = typeof args[0] === 'string' ? (TAG_CHANNEL[args[0]] ?? 'main') : 'main';
                    // The channel carries the tag, so the message does not repeat it.
                    logger.log(level, channel, util.format(...(channel === 'main' ? args : args.slice(1))));
                } catch { /* never break console */ } finally { inTee = false; }
            }
            return result;
        };
    }
    const handle = {
        uninstall() {
            for (const name of Object.keys(methods)) targetConsole[name] = original[name];
            delete targetConsole[TEE];
        },
    };
    Object.defineProperty(targetConsole, TEE, { value: handle, configurable: true, enumerable: false });
    return handle;
}

// ── Crash loop ──────────────────────────────────────────────────────────────
// record() returns true once `limit` events fall within `windowMs`.
export function createCrashLoopGuard({ limit = 3, windowMs = 60_000, now = Date.now } = {}) {
    let times = [];
    return {
        record() {
            const t = now();
            times = times.filter((x) => t - x < windowMs);
            times.push(t);
            return times.length >= limit;
        },
    };
}

// render-process-gone reasons that count as a crash (a clean exit or a kill by the user does not).
export const CRASH_REASONS = new Set(['crashed', 'oom', 'launch-failed', 'integrity-failure']);
