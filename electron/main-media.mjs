// Local media scheme, backup IPC and audio output watch.
import { statSync, createReadStream } from 'fs';
import { listOutputs, watchOutput } from './audio-outputs.mjs';
import { buildBackup, parseBackup } from './settings-backup.mjs';
import { parseByteRange } from './range.mjs';
import { app, ipcMain, protocol } from './main-env.mjs';
import { loadPrefs, savePrefs } from './main-store.mjs';
import { engineRequest } from './main-view.mjs';

// Resolved faststart cache path per video-dl pathname, so range requests skip the
// engine info round-trip. Capped where entries are added.
export const _mvPathCache = new Map();

// Serve a local media file with proper Range → 206 handling for <video>.
// Parses `bytes=a-b` / `bytes=a-` / `bytes=-n`, slices with createReadStream, and
// returns 206 + Content-Range + Accept-Ranges (200 for no Range, 416 unsatisfiable).
// This is the seekable-media contract Chrome's <video> requires; proxying ranges
// through electronNet.fetch does not satisfy it (→ MEDIA_ERR_SRC_NOT_SUPPORTED).
export function serveLocalMediaRange(filePath, rangeHeader, method = 'GET') {
    let size;
    try {
        size = statSync(filePath).size;
    } catch (e) {
        console.error(`[adam-video] serveLocal 404 path=${filePath} err=${e.message}`);
        return new Response('media not found', { status: 404 });
    }
    const base = { 'Accept-Ranges': 'bytes', 'Content-Type': 'video/mp4', 'Cache-Control': 'no-store' };
    const isHead = (method || 'GET').toUpperCase() === 'HEAD';

    // Single byte range only; multi-range and malformed headers fall back to a full 200 (RFC 7233).
    const parsed = parseByteRange(rangeHeader, size);
    if (parsed.kind === 'unsatisfiable') {
        console.warn(`[adam-video] serveLocal 416 unsatisfiable range=${rangeHeader} size=${size}`);
        return new Response(null, { status: 416, headers: { ...base, 'Content-Range': `bytes */${size}` } });
    }
    const start = parsed.kind === 'range' ? parsed.start : undefined;
    const end = parsed.kind === 'range' ? parsed.end : undefined;

    // Build a web ReadableStream from a bounded file read with explicit cancel
    // handling. Chrome aborts range requests constantly while seeking; if that
    // abort surfaces as an unhandled stream error the demuxer reports
    // PIPELINE_ERROR_READ (code=2). cancel() quietly destroys the fs stream, and
    // 'error' is logged rather than thrown.
    // Pull-based bridge: read the next chunk only when Chrome asks for more (paused
    // mode). Flowing-mode pause()/resume() wedges — the forward buffer stops
    // refilling past ~30s, the video underflows, audio races ahead, and the sync
    // logic forces a seek into unbuffered bytes → PIPELINE_ERROR_READ. Pull-based
    // backpressure tracks Chrome's demand exactly, so the buffer keeps refilling.
    const fileWebStream = (opts, tag) => {
        const ns = createReadStream(filePath, { highWaterMark: 1 << 20, ...opts });
        let ended = false, errored = null;
        ns.on('end', () => { ended = true; });
        ns.on('error', (err) => { errored = err; console.warn(`[adam-video] ${tag} read error: ${err.message}`); });
        return new ReadableStream({
            async pull(controller) {
                for (;;) {
                    if (errored) { controller.error(errored); return; }
                    const chunk = ns.read();
                    if (chunk) { controller.enqueue(new Uint8Array(chunk)); return; }
                    if (ended) { controller.close(); return; }
                    await new Promise((res) => {
                        const done = () => { ns.off('readable', done); ns.off('end', done); ns.off('error', done); res(); };
                        ns.once('readable', done);
                        ns.once('end', done);
                        ns.once('error', done);
                    });
                }
            },
            cancel(reason) {
                console.log(`[adam-video] ${tag} cancelled (client abort/seek): ${reason ?? ''}`);
                ns.destroy();
            },
        });
    };

    if (start === undefined) {
        // No usable Range → full file (200).
        const headers = { ...base, 'Content-Length': String(size) };
        console.log(`[adam-video] serveLocal 200 full method=${method} size=${size} rangeHdr=${rangeHeader || '(none)'}`);
        if (isHead || size === 0) return new Response(null, { status: 200, headers });
        return new Response(fileWebStream({}, '200'), { status: 200, headers });
    }

    const length = end - start + 1;
    const headers = { ...base, 'Content-Length': String(length), 'Content-Range': `bytes ${start}-${end}/${size}` };
    console.log(`[adam-video] serveLocal 206 method=${method} bytes ${start}-${end}/${size} len=${length}`);
    if (isHead) return new Response(null, { status: 206, headers });
    return new Response(fileWebStream({ start, end }, `206 ${start}-${end}`), { status: 206, headers });
}

// Device presets: the engine learns the system's default output at start and on every change, and again when it restarted and
// forgot it (it only re-derives when the key really changed, so the repeat is cheap).
export let _stopOutputWatch = null, _lastOutput = null;

async function reportOutput(o) {
    if (!o) return false;
    const r = await engineRequest('PUT', '/api/v1/eq/output', { key: o.key, name: o.name });
    return !!r && r.status === 200;
}

// Settings backup: preferences + the manual EQ + the output presets. Machine-specific keys (link registration, launch at login,
// the telemetry choice, a CSS file path) are neither saved nor restored.
const BACKUP_SKIP = new Set(['customCssPath', 'linkSchemes', 'linkSchemesApplied', 'signedIn', 'launchAtLogin', 'startMinimized', 'telemetry']);

function registerBackupIpc() {
    ipcMain.handle('settings:backup', async () => {
        const r = await engineRequest('GET', '/api/v1/eq/backup');
        return JSON.stringify(buildBackup({ prefs: loadPrefs(), eq: r?.status === 200 ? r.json : null, skip: BACKUP_SKIP }), null, 2);
    });
    ipcMain.handle('settings:restore', async (_e, text) => {
        if (typeof text !== 'string' || text.length > 8 << 20) return { ok: false, error: 'The file is too large.' };
        let b;
        try { b = parseBackup(text, BACKUP_SKIP); } catch (e) { return { ok: false, error: e.message }; }
        if (b.eq) {
            const r = await engineRequest('PUT', '/api/v1/eq/backup', b.eq);
            if (!r || r.status !== 200) return { ok: false, error: 'The engine refused the equalizer settings in this backup.' };
        }
        const p = loadPrefs();
        savePrefs({ ...p, ...b.prefs });
        setTimeout(() => { app.relaunch(); app.quit(); }, 600);
        return { ok: true, restart: true };
    });
}

export function startOutputWatch() {
    ipcMain.handle('audio:outputs', () => listOutputs());
    registerBackupIpc();
    _stopOutputWatch = watchOutput(o => { _lastOutput = o; reportOutput(o); });
    setInterval(() => { if (_lastOutput) reportOutput(_lastOutput); }, 20000).unref();
}

// Load-time statements, run by engine-playback.js in their original order.
export function initMedia() {
    // Register before app.ready — required by Electron's privileged scheme API.
    // adam-video:// proxies to the local engine over https://127.0.0.1:ENGINE_PORT,
    // bypassing Chrome's mixed-content auto-upgrade which blocks <video src="http://...">
    // on HTTPS pages even for loopback addresses.
    protocol.registerSchemesAsPrivileged([{
        scheme: 'adam-video',
        privileges: { secure: true, supportFetchAPI: true, stream: true, bypassCSP: true, corsEnabled: true },
    }]);
}
