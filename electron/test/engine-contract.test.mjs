// Spawn / lifecycle contract between Electron and the engine binary, written against the real binary so
// any engine (the Go one today, the Rust one later) can be held to it:
//
//   ADAM_TEST_ENGINE=/path/to/engine node --test test/engine-contract.test.mjs
//
// Every engine runs in a scratch sandbox (HOME, XDG_*, TMPDIR, cwd, the loopback cert dir and the DRM base
// dir are all fresh temp directories), never against the real profile. Tests are skipped when
// ADAM_TEST_ENGINE is unset. Rows that depend on the build (the session lock only exists in an engine with a
// DRM backend) skip themselves with the reason.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, mkdirSync, writeFileSync, readFileSync, readdirSync, statSync, rmSync } from 'node:fs';
import crypto from 'node:crypto';
import http from 'node:http';
import http2 from 'node:http2';
import https from 'node:https';
import net from 'node:net';
import tls from 'node:tls';
import os from 'node:os';
import path from 'node:path';
import { createEngineLifecycle } from '../engine-lifecycle.mjs';

const IS_WIN = process.platform === 'win32';
const BIN = process.env.ADAM_TEST_ENGINE;
const skip = !BIN ? 'set ADAM_TEST_ENGINE to an engine binary to run the engine contract tests'
    : existsSync(BIN) ? false : `no engine binary at ${BIN}`;

const wait = ms => new Promise(r => setTimeout(r, ms));
async function until(cond, ms, step = 25) {
    const end = Date.now() + ms;
    while (Date.now() < end) { if (await cond()) return true; await wait(step); }
    return false;
}
const freePort = () => new Promise(res => {
    const s = net.createServer();
    s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); });
});

// One TLS handshake against the engine; resolves with the socket, or null when it is not up yet.
const handshake = (port, opts = {}) => new Promise(res => {
    const s = tls.connect({ host: '127.0.0.1', port, rejectUnauthorized: false, ...opts });
    s.once('secureConnect', () => res(s));
    s.once('error', () => res(null));
});
async function tlsReady(port, ms = 20000) {
    return until(async () => { const s = await handshake(port); if (s) s.destroy(); return !!s; }, ms);
}

// A scratch profile. `cwd` plays the part of Electron's `engine-data` directory.
function sandbox({ config = true, extraConfig = '' } = {}) {
    const home = mkdtempSync(path.join(os.tmpdir(), 'adam-contract-'));
    const dir = n => { const p = path.join(home, n); mkdirSync(p, { recursive: true }); return p; };
    const sb = {
        home, cwd: dir('engine-data'), tmp: dir('tmp'), drm: path.join(home, 'drm', 'files'),
        cache: dir('cache'), config: dir('config'), data: dir('data'),
    };
    mkdirSync(sb.drm, { recursive: true });
    sb.env = {
        PATH: process.env.PATH || '',
        HOME: home, USERPROFILE: home, XDG_CONFIG_HOME: sb.config, XDG_CACHE_HOME: sb.cache, XDG_DATA_HOME: sb.data,
        APPDATA: dir('appdata'), LOCALAPPDATA: dir('localappdata'), TMPDIR: sb.tmp, TEMP: sb.tmp, TMP: sb.tmp,
        ADAM_LOOPBACK_CERT_DIR: sb.cwd,
    };
    if (IS_WIN && process.env.SystemRoot) sb.env.SystemRoot = process.env.SystemRoot;
    if (config) {
        writeFileSync(path.join(sb.cwd, 'config.yaml'),
            `storefront: us\ndrm-base-dir: ${JSON.stringify(sb.drm)}\n${extraConfig}`);
    }
    sb.done = () => rmSync(home, { recursive: true, force: true });
    return sb;
}

// Spawns the engine the way Electron does (pipe stdio, cwd = engine-data) and tracks its output and exit.
function launch(sb, args, { env = {}, stdin = true } = {}) {
    const child = spawn(BIN, args, { cwd: sb.cwd, env: { ...sb.env, ...env }, stdio: [stdin ? 'pipe' : 'ignore', 'pipe', 'pipe'], windowsHide: true });
    const e = { child, out: '', exited: null };
    child.stdout.on('data', d => { e.out += d; });
    child.stderr.on('data', d => { e.out += d; });
    child.stdin?.on('error', () => {});
    e.exit = new Promise(res => child.once('exit', (code, signal) => { e.exited = { code, signal }; res(e.exited); }));
    return e;
}
const launchApi = (sb, port, opts) => launch(sb, ['--api', String(port)], opts);
const reap = e => { try { e.child.kill('SIGKILL'); } catch {} };
const sha256 = buf => crypto.createHash('sha256').update(buf).digest('hex');
const within = (p, ms) => Promise.race([p, wait(ms).then(() => 'timeout')]);

// Runs `body(sb, port, engine)` against a started engine and always tears everything down.
async function withEngine(opts, body) {
    const sb = sandbox(opts), port = await freePort();
    const e = launchApi(sb, port, opts);
    try {
        assert.ok(await tlsReady(port), `engine did not answer TLS handshakes:\n${e.out}`);
        await body(sb, port, e);
    } finally { reap(e); await e.exit; sb.done(); }
}

// ── CLI ──────────────────────────────────────────────────────────────────────────────────────────────────
// `--api <port>` is the only flag. These are the exact Go messages and exit codes; the usage message is the
// engine's own, flag-package errors (exit 2) are Go's `flag` wording and are matched on their stable part.
async function runCli(args) {
    const sb = sandbox();
    const e = launch(sb, args, { stdin: false });
    try {
        const r = await within(e.exit, 10000);
        assert.notEqual(r, 'timeout', `engine did not exit for ${JSON.stringify(args)}:\n${e.out}`);
        return { ...r, out: e.out };
    } finally { reap(e); sb.done(); }
}

test('cli: no arguments prints "Usage: engine --api <port>" and exits 1', { skip }, async () => {
    const r = await runCli([]);
    assert.equal(r.code, 1);
    assert.match(r.out, /Usage: engine --api <port>/);
});

test('cli: --api 0 and a negative port print the usage message and exit 1', { skip }, async () => {
    for (const p of ['0', '-5']) {
        const r = await runCli(['--api', p]);
        assert.equal(r.code, 1, `--api ${p}`);
        assert.match(r.out, /Usage: engine --api <port>/, `--api ${p}`);
    }
});

test('cli: --api without a value is a flag error, exit 2', { skip }, async () => {
    const r = await runCli(['--api']);
    assert.equal(r.code, 2);
    assert.match(r.out, /flag needs an argument: -api/);
});

test('cli: a non-numeric or fractional port is a flag parse error, exit 2', { skip }, async () => {
    for (const p of ['abc', '1.5']) {
        const r = await runCli(['--api', p]);
        assert.equal(r.code, 2, `--api ${p}`);
        assert.ok(r.out.includes(`invalid value "${p}" for flag -api: parse error`), `--api ${p}:\n${r.out}`);
    }
});

test('cli: a port beyond the integer range is "value out of range", exit 2', { skip }, async () => {
    const r = await runCli(['--api', '99999999999999999999']);
    assert.equal(r.code, 2);
    assert.ok(r.out.includes('invalid value "99999999999999999999" for flag -api: value out of range'), r.out);
});

test('cli: a port above 65535 fails to start with "invalid port", exit 1', { skip }, async () => {
    const r = await runCli(['--api', '70000']);
    assert.equal(r.code, 1);
    assert.match(r.out, /invalid port/);
});

test('cli: an unknown flag is rejected, exit 2', { skip }, async () => {
    const r = await runCli(['--bogus']);
    assert.equal(r.code, 2);
    assert.match(r.out, /flag provided but not defined: -bogus/);
});

test('cli: the single-dash spelling -api <port> is accepted (Go flag package)', { skip }, async () => {
    const sb = sandbox(), port = await freePort();
    const e = launch(sb, ['-api', String(port)]);
    try { assert.ok(await tlsReady(port), e.out); } finally { reap(e); await e.exit; sb.done(); }
});

// ── Working directory ────────────────────────────────────────────────────────────────────────────────────
test('cwd: starts in an engine-data dir with no config.yaml (defaults, no crash)', { skip }, async () => {
    await withEngine({ config: false }, async (sb, port, e) => {
        assert.equal(e.exited, null, 'engine must keep running on defaults');
        assert.ok(!existsSync(path.join(sb.cwd, 'config.yaml')), 'the engine must not write its own config.yaml');
    });
});

test('cwd: starts with a config.yaml holding a few keys', { skip }, async () => {
    await withEngine({ extraConfig: 'language: en-GB\naac-type: aac-lc\nalac-max: 192000\n' }, async (sb, port, e) => {
        assert.equal(e.exited, null);
    });
});

test('cwd: an unparseable config.yaml falls back to defaults instead of crashing', { skip }, async () => {
    const sb = sandbox({ config: false }), port = await freePort();
    writeFileSync(path.join(sb.cwd, 'config.yaml'), 'storefront: [unclosed\n  : :\n');
    const e = launchApi(sb, port);
    try { assert.ok(await tlsReady(port), e.out); assert.equal(e.exited, null); } finally { reap(e); await e.exit; sb.done(); }
});

// ── Loopback certificate ─────────────────────────────────────────────────────────────────────────────────
const CERT = 'loopback-cert.pem', FP = 'loopback-cert.sha256';
// DER encoding of the nameConstraints extension OID 2.5.29.30
const NAME_CONSTRAINTS_OID = Buffer.from([0x06, 0x03, 0x55, 0x1d, 0x1e]);

test('cert: both files exist before the first TLS handshake can succeed', { skip }, async () => {
    const sb = sandbox(), port = await freePort();
    let e, seen = null;
    try {
        e = launchApi(sb, port);
        const ok = await until(async () => {
            const s = await handshake(port);
            if (!s) return false;
            // The instant a handshake works, the files must already be there.
            seen = { pem: existsSync(path.join(sb.cwd, CERT)), fp: existsSync(path.join(sb.cwd, FP)) };
            s.destroy();
            return true;
        }, 20000, 5);
        assert.ok(ok, e.out);
        assert.deepEqual(seen, { pem: true, fp: true });
    } finally { if (e) { reap(e); await e.exit; } sb.done(); }
});

test('cert: fingerprint file is 64 lowercase hex plus newline, equal to the SHA-256 of the served DER', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        const fp = readFileSync(path.join(sb.cwd, FP), 'utf8');
        assert.match(fp, /^[0-9a-f]{64}\n$/);
        const s = await handshake(port);
        const served = s.getPeerCertificate().raw;
        s.destroy();
        assert.equal(fp.trim(), sha256(served));
        const pem = new crypto.X509Certificate(readFileSync(path.join(sb.cwd, CERT)));
        assert.equal(sha256(pem.raw), fp.trim(), 'the PEM must be the same certificate');
    });
});

test('cert: files are mode 0600', { skip: skip || (IS_WIN && 'POSIX modes') }, async () => {
    await withEngine({}, async sb => {
        for (const f of [CERT, FP]) {
            assert.equal(statSync(path.join(sb.cwd, f)).mode & 0o777, 0o600, f);
        }
    });
});

test('cert: SANs cover localhost, 127.0.0.1 and ::1, and it carries name constraints', { skip }, async () => {
    await withEngine({}, async sb => {
        const x = new crypto.X509Certificate(readFileSync(path.join(sb.cwd, CERT)));
        const san = x.subjectAltName || '';
        assert.match(san, /DNS:localhost/);
        assert.match(san, /IP Address:127\.0\.0\.1/);
        assert.match(san, /IP Address:(::1|0:0:0:0:0:0:0:1)/);
        assert.ok(x.raw.includes(NAME_CONSTRAINTS_OID), 'certificate must carry the nameConstraints extension');
        assert.ok(x.ca, 'certificate is a CA so Electron can use it as the trust anchor');
        assert.ok(x.checkHost('localhost'));
        assert.ok(x.checkIP('127.0.0.1'));
    });
});

test('cert: a client that trusts only the published PEM completes a verified handshake', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        const pem = readFileSync(path.join(sb.cwd, CERT), 'utf8');
        const s = await handshake(port, { rejectUnauthorized: true, ca: pem, servername: 'localhost' });
        assert.ok(s, 'verified handshake against the published certificate failed');
        s.destroy();
    });
});

test('cert: files survive a clean shutdown, and the next start rewrites them with a different cert', { skip }, async () => {
    const sb = sandbox();
    try {
        sb.env.ADAM_EXIT_ON_STDIN_EOF = '1';
        const run = async () => {
            const port = await freePort();
            const e = launchApi(sb, port);
            assert.ok(await tlsReady(port), e.out);
            return { e, fp: readFileSync(path.join(sb.cwd, FP), 'utf8') };
        };
        const first = await run();
        first.e.child.stdin.end();
        assert.deepEqual(await within(first.e.exit, 5000), { code: 0, signal: null });
        assert.ok(existsSync(path.join(sb.cwd, FP)) && existsSync(path.join(sb.cwd, CERT)), 'files must stay after a clean stop');
        assert.equal(readFileSync(path.join(sb.cwd, FP), 'utf8'), first.fp);
        const second = await run();
        try {
            assert.notEqual(second.fp, first.fp, 'a new start must publish a new certificate');
            assert.match(second.fp, /^[0-9a-f]{64}\n$/);
        } finally { reap(second.e); await second.e.exit; }
    } finally { sb.done(); }
});

test('cert: no files are published when ADAM_LOOPBACK_CERT_DIR is unset', { skip }, async () => {
    const sb = sandbox(), port = await freePort();
    delete sb.env.ADAM_LOOPBACK_CERT_DIR;
    const e = launchApi(sb, port);
    try {
        assert.ok(await tlsReady(port), e.out);
        assert.ok(!existsSync(path.join(sb.cwd, FP)) && !existsSync(path.join(sb.cwd, CERT)));
    } finally { reap(e); await e.exit; sb.done(); }
});

// ── Protocol ─────────────────────────────────────────────────────────────────────────────────────────────
test('protocol: HTTPS on 127.0.0.1 only (plain HTTP and other interfaces get nothing)', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        // plain HTTP on the TLS port never yields a 2xx page
        const status = await new Promise(res => {
            const r = http.get({ host: '127.0.0.1', port, path: '/', timeout: 3000 }, resp => { resp.resume(); res(resp.statusCode); });
            r.on('error', () => res('error')); r.on('timeout', () => { r.destroy(); res('timeout'); });
        });
        assert.ok(!(typeof status === 'number' && status >= 200 && status < 300), `plain HTTP answered ${status}`);
        // the listener is bound to 127.0.0.1, not to ::1 or any LAN address
        const tryConnect = (host) => new Promise(res => {
            const c = net.connect({ host, port, timeout: 1500 });
            c.once('connect', () => { c.destroy(); res(true); });
            c.once('error', () => res(false)); c.once('timeout', () => { c.destroy(); res(false); });
        });
        assert.equal(await tryConnect('127.0.0.1'), true);
        assert.equal(await tryConnect('::1'), false, 'must not listen on ::1');
        const lan = Object.values(os.networkInterfaces()).flat().filter(i => i && !i.internal && i.family === 'IPv4');
        for (const i of lan) assert.equal(await tryConnect(i.address), false, `must not listen on ${i.address}`);
    });
});

test('protocol: ALPN offers h2 and http/1.1', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        const both = await handshake(port, { ALPNProtocols: ['h2', 'http/1.1'] });
        assert.equal(both.alpnProtocol, 'h2');
        both.destroy();
        const h1 = await handshake(port, { ALPNProtocols: ['http/1.1'] });
        assert.equal(h1.alpnProtocol, 'http/1.1');
        h1.destroy();
    });
});

test('protocol: answers requests over HTTP/2 and over HTTP/1.1', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        const h2status = await new Promise((res, rej) => {
            const c = http2.connect(`https://127.0.0.1:${port}`, { rejectUnauthorized: false });
            c.on('error', rej);
            const rq = c.request({ ':path': '/' });
            rq.on('response', h => { res(h[':status']); rq.close(); c.close(); });
            rq.on('error', rej); rq.end();
        });
        assert.equal(typeof h2status, 'number');
        const h1 = await new Promise((res, rej) => {
            https.get({ host: '127.0.0.1', port, path: '/', rejectUnauthorized: false, ALPNProtocols: ['http/1.1'], agent: false },
                r => { r.resume(); res({ status: r.statusCode, httpVersion: r.httpVersion }); }).on('error', rej);
        });
        assert.equal(h1.httpVersion, '1.1');
        assert.equal(typeof h1.status, 'number');
    });
});

test('protocol: a header block over 64 KiB gets 431 (HTTP/1.1)', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        const status = await new Promise(res => {
            const r = https.request({ host: '127.0.0.1', port, path: '/', method: 'GET', rejectUnauthorized: false, agent: false,
                ALPNProtocols: ['http/1.1'], headers: { 'X-Big': 'a'.repeat(80 * 1024) } }, resp => { resp.resume(); res(resp.statusCode); });
            r.on('error', e => res(`error:${e.code}`));
            r.end();
        });
        assert.equal(status, 431);
    });
});

test('protocol: a header block over 64 KiB is refused over HTTP/2 (431 or a stream reset)', { skip }, async () => {
    await withEngine({}, async (sb, port) => {
        const outcome = await new Promise(res => {
            const c = http2.connect(`https://127.0.0.1:${port}`, { rejectUnauthorized: false, maxSendHeaderBlockLength: 1 << 20 });
            c.on('error', e => res(`error:${e.code}`));
            const rq = c.request({ ':path': '/', 'x-big': 'a'.repeat(80 * 1024) });
            rq.on('response', h => { res(h[':status']); rq.close(); c.close(); });
            rq.on('error', e => res(`error:${e.code}`));
            rq.on('close', () => res(`closed:${rq.rstCode}`));
            rq.end();
        });
        assert.ok(outcome === 431 || String(outcome).startsWith('error:') || String(outcome).startsWith('closed:'), String(outcome));
        assert.notEqual(typeof outcome === 'number' && outcome < 400, true, 'an oversize header block must never be served');
    });
});

// ── Shutdown ─────────────────────────────────────────────────────────────────────────────────────────────
function tmpFiles(root) {
    const found = [];
    const walk = d => {
        let ents = [];
        try { ents = readdirSync(d, { withFileTypes: true }); } catch { return; }
        for (const en of ents) {
            const p = path.join(d, en.name);
            if (en.isDirectory()) walk(p); else if (/\.tmp\d*$/.test(en.name) || /\.tmp[^/]*$/.test(en.name)) found.push(p);
        }
    };
    walk(root);
    return found;
}

test('shutdown: with ADAM_EXIT_ON_STDIN_EOF=1, closing stdin exits 0 within 3 s', { skip }, async () => {
    await withEngine({ env: { ADAM_EXIT_ON_STDIN_EOF: '1' } }, async (sb, port, e) => {
        const t0 = Date.now();
        e.child.stdin.end();
        assert.deepEqual(await within(e.exit, 3000), { code: 0, signal: null });
        assert.ok(Date.now() - t0 < 3000);
        assert.deepEqual(tmpFiles(sb.cache), [], 'no .tmp left in the cache dir');
    });
});

test('shutdown: without ADAM_EXIT_ON_STDIN_EOF a closed stdin does not stop the engine', { skip }, async () => {
    await withEngine({}, async (sb, port, e) => {
        e.child.stdin.end();
        assert.equal(await within(e.exit, 1500), 'timeout', 'engine must ignore stdin EOF unless asked');
    });
});

for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP']) {
    test(`shutdown: ${sig} exits cleanly (code 0, no .tmp left)`, { skip: skip || (IS_WIN && 'POSIX signals') }, async () => {
        await withEngine({}, async (sb, port, e) => {
            e.child.kill(sig);
            assert.deepEqual(await within(e.exit, 5000), { code: 0, signal: null });
            assert.deepEqual(tmpFiles(sb.cache), []);
            assert.deepEqual(tmpFiles(sb.cwd), []);
        });
    });
}

// ── Session lock ─────────────────────────────────────────────────────────────────────────────────────────
// Go takes an exclusive flock on <drm base dir>/engine-session.lock for the engine's whole life, but only
// when it has a DRM backend (the adamplay_backend build). A CGO-free engine has no lock to test.
test('session lock: a second engine on the same DRM base dir is refused; after SIGKILL of the first it succeeds', { skip: skip || (IS_WIN && 'POSIX flock semantics') }, async t => {
    const sb = sandbox();
    const lock = path.join(sb.drm, 'engine-session.lock');
    const portA = await freePort();
    const a = launchApi(sb, portA);
    let b, c;
    try {
        assert.ok(await tlsReady(portA), a.out);
        if (!existsSync(lock)) { t.skip('this engine has no DRM backend, so it takes no session lock'); return; }
        assert.equal(readFileSync(lock, 'utf8').trim(), String(a.child.pid), 'the lock file records the owner pid');
        assert.equal(statSync(lock).mode & 0o777, 0o600);

        const portB = await freePort();
        b = launchApi(sb, portB);
        const rb = await within(b.exit, 10000);
        assert.notEqual(rb, 'timeout', 'a second engine must refuse to run');
        assert.equal(rb.code, 1);
        assert.match(b.out, /session already owned by another engine instance \(held by pid \d+\)/);
        assert.ok(!(await handshake(portB)), 'the refused engine must not serve');
        assert.equal(readFileSync(lock, 'utf8').trim(), String(a.child.pid), 'a refused start must not rewrite the owner');

        a.child.kill('SIGKILL');
        await a.exit;
        const portC = await freePort();
        c = launchApi(sb, portC);
        assert.ok(await tlsReady(portC), `engine could not take the lock after the owner was killed:\n${c.out}`);
        assert.equal(readFileSync(lock, 'utf8').trim(), String(c.child.pid));
    } finally { for (const x of [a, b, c]) if (x) { reap(x); await x.exit; } sb.done(); }
});

// ── The lifecycle helper, run for real ───────────────────────────────────────────────────────────────────
// engine-lifecycle.mjs reads the global setTimeout and Date.now, so node's mock timers drive it. Child
// processes are real; their exits are awaited on the real event loop with setImmediate polling.
const spin = async (cond, ms = 5000) => {
    const end = process.hrtime.bigint() + BigInt(ms) * 1_000_000n;
    while (!cond()) {
        if (process.hrtime.bigint() > end) throw new Error('timed out waiting for the real child');
        await new Promise(r => setImmediate(r));
    }
};
const exitNow = () => spawn(process.execPath, ['-e', 'process.exit(1)'], { stdio: 'ignore' });
const lingering = () => spawn(process.execPath, ['-e', 'setInterval(()=>{},1000)'], { stdio: 'ignore' });

test('lifecycle: restart backoff doubles from 2x the base up to a 30 s cap', async t => {
    t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
    const delays = [];
    let spawns = 0;
    const lc = createEngineLifecycle({
        prepare: async () => {}, log: m => { const r = /Restarting engine in (\d+) ms/.exec(m); if (r) delays.push(Number(r[1])); },
        spawn: () => { spawns++; return exitNow(); },
    });
    t.after(async () => { t.mock.timers.reset(); await lc.stop(); });
    await lc.start();
    const want = [2000, 4000, 8000, 16000, 30000, 30000, 30000];
    for (let i = 0; i < want.length; i++) {
        await spin(() => delays.length > i);
        t.mock.timers.tick(delays[i]); // fires the pending restart timer
        await spin(() => spawns > i + 1);
    }
    assert.deepEqual(delays.slice(0, want.length), want);
});

test('lifecycle: backoff resets to the base delay after a run longer than 30 s', async t => {
    t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
    const delays = [];
    let spawns = 0, cur = null;
    const lc = createEngineLifecycle({
        prepare: async () => {}, log: m => { const r = /Restarting engine in (\d+) ms/.exec(m); if (r) delays.push(Number(r[1])); },
        spawn: () => { spawns++; cur = spawns === 3 ? lingering() : exitNow(); return cur; },
    });
    t.after(async () => { t.mock.timers.reset(); await lc.stop(); });
    await lc.start();
    await spin(() => delays.length >= 1); t.mock.timers.tick(delays[0]); await spin(() => spawns >= 2); // 2000
    await spin(() => delays.length >= 2); t.mock.timers.tick(delays[1]); await spin(() => spawns >= 3); // 4000
    t.mock.timers.tick(31_000);              // the third engine "runs" for 31 s
    cur.kill('SIGKILL');
    await spin(() => delays.length >= 3);
    assert.deepEqual(delays, [2000, 4000, 1000]);
});

test('lifecycle: a run of exactly 30 s or less does not reset the backoff', async t => {
    t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
    const delays = [];
    let spawns = 0, cur = null;
    const lc = createEngineLifecycle({
        prepare: async () => {}, log: m => { const r = /Restarting engine in (\d+) ms/.exec(m); if (r) delays.push(Number(r[1])); },
        spawn: () => { spawns++; cur = spawns === 2 ? lingering() : exitNow(); return cur; },
    });
    t.after(async () => { t.mock.timers.reset(); await lc.stop(); });
    await lc.start();
    await spin(() => delays.length >= 1); t.mock.timers.tick(delays[0]); await spin(() => spawns >= 2);
    t.mock.timers.tick(30_000);
    cur.kill('SIGKILL');
    await spin(() => delays.length >= 2);
    assert.deepEqual(delays, [2000, 4000]);
});

test('lifecycle: a binary that cannot be executed (ENOENT) is reported once and never retried', async t => {
    const errors = [], logs = [];
    let spawns = 0;
    const lc = createEngineLifecycle({
        prepare: async () => {}, log: m => logs.push(m), onError: e => errors.push(e),
        spawn: () => { spawns++; return spawn(path.join(os.tmpdir(), 'adam-contract-no-such-engine'), ['--api', '1'], { stdio: 'pipe' }); },
        restartDelay: 10,
    });
    t.after(() => lc.stop());
    await lc.start();
    assert.ok(await until(() => errors.length > 0, 3000), 'the spawn error must reach onError');
    await wait(400); // longer than any restart delay used here
    assert.equal(errors[0].code, 'ENOENT');
    assert.equal(spawns, 1, 'no retry after ENOENT');
    assert.ok(!logs.some(l => /Restarting engine/.test(l)));
});

test('lifecycle: with the real engine, stop() (SIGTERM) makes it exit 0 by itself, no forced kill', { skip }, async () => {
    const sb = sandbox(), port = await freePort();
    let engine, exit;
    const lc = createEngineLifecycle({
        prepare: async () => {}, log: () => {}, killDelay: 8000,
        spawn: () => {
            engine = launchApi(sb, port, { env: { ADAM_EXIT_ON_STDIN_EOF: '1' } });
            exit = engine.exit;
            return engine.child;
        },
    });
    try {
        await lc.start();
        assert.ok(await tlsReady(port), engine.out);
        // main.mjs stops via SIGTERM; the engine must then exit cleanly (code 0), never need SIGKILL.
        await lc.stop();
        assert.deepEqual(await within(exit, 5000), { code: 0, signal: null });
    } finally { if (engine) reap(engine); sb.done(); }
});
