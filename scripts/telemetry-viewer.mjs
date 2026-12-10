#!/usr/bin/env node
// Local web UI for the telemetry database. Run: node scripts/telemetry-viewer.mjs [--port 8787]
// Reads TELEMETRY_URL and STATS_KEY from the environment or signing/telemetry-secrets.env (gitignored). The key stays in
// this process: the page talks only to 127.0.0.1 and this server adds the key when it calls the Worker, so the Worker
// keeps refusing browser traffic and the key never reaches a browser.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFile } from 'node:child_process';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
if (!process.env.STATS_KEY || !process.env.TELEMETRY_URL) {
    try {
        for (const line of fs.readFileSync(path.join(root, 'signing/telemetry-secrets.env'), 'utf8').split('\n')) {
            const m = /^\s*(?:export\s+)?([A-Z_]+)=(.*)$/.exec(line);
            if (m && !(m[1] in process.env)) process.env[m[1]] = m[2].replace(/^(['"])(.*)\1$/, '$2');
        }
    } catch { /* fall through to the check below */ }
}
const { TELEMETRY_URL, STATS_KEY } = process.env;
if (!TELEMETRY_URL || !STATS_KEY) { console.error('set TELEMETRY_URL and STATS_KEY, or create signing/telemetry-secrets.env'); process.exit(1); }
const portArg = process.argv.indexOf('--port');
const port = portArg > 0 ? Number(process.argv[portArg + 1]) : 8787;
const page = fs.readFileSync(path.join(root, 'scripts/telemetry-viewer/index.html'));

const upstream = async (pathAndQuery) => {
    const r = await fetch(new URL(pathAndQuery, TELEMETRY_URL), { headers: { authorization: `Bearer ${STATS_KEY}` } });
    return { status: r.status, body: await r.text() };
};

// A Worker deployed before /v1/devices existed answers 404. The rows are then read straight from the Worker's own D1 database
// with wrangler (your Cloudflare login, read-only SELECT, no Worker change). One call returns every row.
let d1Cache;
const readD1 = () => new Promise((resolve, reject) => {
    if (d1Cache && Date.now() - d1Cache.at < 30_000) return resolve(d1Cache.rows);
    execFile('npx', ['wrangler', 'd1', 'execute', 'adam-telemetry', '--remote', '--json',
        '--command', 'SELECT device_id, first_seen, last_seen, payload FROM devices ORDER BY last_seen DESC'],
    { cwd: path.join(root, 'telemetry-worker'), maxBuffer: 64 * 1024 * 1024, timeout: 120_000 }, (err, out) => {
        if (err) return reject(new Error(`wrangler could not read the database (${err.message.split('\n')[0]}). Run "npx wrangler login" in telemetry-worker/ or deploy the Worker.`));
        try {
            const rows = JSON.parse(out)[0].results.map((r) => {
                let payload = null; try { payload = JSON.parse(r.payload); } catch { /* keep the row */ }
                return { id: String(r.device_id).slice(0, 12), firstSeen: r.first_seen, lastSeen: r.last_seen, payload };
            });
            d1Cache = { at: Date.now(), rows };
            resolve(rows);
        } catch { reject(new Error('unexpected wrangler output')); }
    });
});

http.createServer(async (req, res) => {
    // Only this machine's own page may call this server: a web page elsewhere cannot (Host check stops DNS rebinding).
    const host = (req.headers.host ?? '').replace(/:\d+$/, '');
    if (!['127.0.0.1', 'localhost'].includes(host) || req.headers.origin || req.method !== 'GET') { res.writeHead(403).end('forbidden'); return; }
    const url = new URL(req.url, 'http://127.0.0.1');
    const send = (status, type, body) => res.writeHead(status, { 'content-type': type, 'cache-control': 'no-store', 'x-content-type-options': 'nosniff', 'content-security-policy': "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'" }).end(body);
    try {
        if (url.pathname === '/') return send(200, 'text/html; charset=utf-8', page);
        if (url.pathname === '/api/stats') { const u = await upstream('/v1/stats'); return send(u.status, 'application/json', u.body); }
        if (url.pathname === '/api/devices') {
            const q = new URLSearchParams();
            for (const k of ['limit', 'offset']) if (/^\d{1,7}$/.test(url.searchParams.get(k) ?? '')) q.set(k, url.searchParams.get(k));
            const u = await upstream(`/v1/devices?${q}`);
            if (u.status !== 404) return send(u.status, 'application/json', u.body);
            const all = await readD1();
            const off = Number(q.get('offset') ?? 0), lim = Number(q.get('limit') ?? 500);
            return send(200, 'application/json', JSON.stringify({ total: all.length, rows: all.slice(off, off + lim), source: 'd1' }));
        }
        send(404, 'text/plain', 'not found');
    } catch (e) { send(502, 'application/json', JSON.stringify({ error: `collector unreachable: ${e.message}` })); }
}).listen(port, '127.0.0.1', () => console.log(`Telemetry viewer: http://127.0.0.1:${port}  (Ctrl+C to stop)`));
