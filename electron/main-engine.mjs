// Engine launch setup: DRM directory, engine config, FairPlay libraries.
import { spawn } from 'child_process';
import { createEngineLifecycle, recoverOrphanEngine, isPortFree } from './engine-lifecycle.mjs';
import { createLineAssembler } from './logfile.mjs';
import { default as path } from 'path';
import { readFileSync, existsSync, readFileSync as readFile, unlinkSync, cpSync } from 'fs';
import { isatty } from 'tty';
import { IS_WIN, IS_LINUX, resolveEngineBin, engineBinCandidates, engineLibEnv, yamlStr } from './platform.mjs';
import { writeFileAtomicSync } from './atomic-write.mjs';
import { ensurePrivateDir } from './private-fs.mjs';
import { fetchFairPlayLibs, fairPlayLibsComplete } from './fairplay-fetch.mjs';
import { resolveEngineLibs, describeMissing } from './runtime-deps.mjs';
import { createLoopbackPin, readFingerprintFile, readPemFile, FINGERPRINT_FILE, PEM_FILE } from './loopback-pin.mjs';
import { app, dialog, __dirname, CONFIG_DIR } from './main-env.mjs';
import { _lastMprisStatus } from './main-mpris.mjs';
import { _released } from './main-lifecycle.mjs';
import { shared } from './main-shared.mjs';
import { ENGINE_TOKEN } from './engine-token.mjs';

let _engineBinArgs;

let ENGINE_BIN;

let _vlcPkgDir;

let _vlcDevDir;

let _vlcDir;

let _ffDir;

let ENGINE_DATA_DIR;

export let loopbackPin;

export let EXPORT_PICKED_FILE;

export const ENGINE_PORT = 20025;

export let DEBUG_OUTPUT;

// ── User DRM dir setup ────────────────────────────────────────────────────────
// DRM runs in-process (AdamplayBackend + libdrm_client.so).
// libdrm_client.so has no Android/hybris dependencies — only OpenSSL + libcurl.
// The only writable state it needs is drm/files/ (MUSIC_TOKEN, STOREFRONT_ID,
// mpl_db/) which lives in the user config dir for packaged builds.
function ensureUserDRM() {
    const userDir = path.join(CONFIG_DIR, 'drm');
    ensurePrivateDir(userDir);

    // Clean up stale artefacts from the old hybris-based DRM path.
    for (const stale of ['drm-rootless', 'drm-native', 'hybris-linker']) {
        try { unlinkSync(path.join(userDir, stale)); } catch {}
    }

    return path.join(userDir, 'files');
}

function ensureEngineConfig() {
    ensurePrivateDir(ENGINE_DATA_DIR);
    const cfgPath = path.join(ENGINE_DATA_DIR, 'config.yaml');

    let drmBase;
    if (app.isPackaged) {
        // Session tokens (MUSIC_TOKEN, STOREFRONT_ID, mpl_db/) must survive app updates
        // and live in the user config dir (the AppImage/bundle root may be read-only).
        drmBase = ensureUserDRM();
        const legacyBase = path.join(__dirname, '..', 'drm', 'files');
        if (!existsSync(drmBase) && existsSync(legacyBase)) {
            try { cpSync(legacyBase, drmBase, { recursive: true }); }
            catch (e) { console.error('[Adam] could not migrate the DRM session:', e.message); }
        }
        ensurePrivateDir(drmBase);
    } else {
        // Dev: use the repo's own drm/files/ directly.
        drmBase = path.join(__dirname, '..', 'drm', 'files');
    }

    if (!existsSync(cfgPath)) {
        const stub = [
            'storefront: us',
            'media-user-token: ""',
            'authorization-token: ""',
            'get-m3u8-from-device: true',
            'get-m3u8-mode: hires',
            'aac-type: aac-lc',
            'alac-max: 192000',
            `drm-base-dir: ${yamlStr(drmBase)}`,
        ].join('\n') + '\n';
        writeFileAtomicSync(cfgPath, stub);
        return;
    }

    // Patch existing config: add missing drm-base-dir or update a stale one.
    // Remove stale drm-binary-path lines left by older builds (no longer used).
    let content = readFile(cfgPath, 'utf8');
    content = content.replace(/^drm-binary-path:.*\n?/m, '');
    let changed = content !== readFile(cfgPath, 'utf8');
    for (const [key, val] of [['drm-base-dir', drmBase]]) {
        const line = `${key}: ${yamlStr(val)}`;
        if (!content.includes(`${key}:`)) {
            content += `${line}\n`;
            changed = true;
        } else if (!content.includes(line)) {
            content = content.replace(new RegExp(`${key}:.*`), () => line);
            changed = true;
        }
    }
    if (changed) writeFileAtomicSync(cfgPath, content);
}

// The engine's Apple session directory (session files, device trust, session lock).
export function drmFilesDirPath() {
    return app.isPackaged
        ? path.join(CONFIG_DIR, 'drm', 'files')
        : path.join(__dirname, '..', 'drm', 'files');
}

let engineOut;

let engineErr;

export let engineLifecycle;

let _sslFallbackShipped;

let _sslFallbackDir = '';

let _missingLibsShown = false;

const _linuxEngineEnv = (sslFallbackDir) => ({ ...process.env, ...engineLibEnv({
    vlcDir: _vlcDir, ffDir: _ffDir, resDir: path.dirname(ENGINE_BIN),
    hasVlc: existsSync(_vlcDir), hasFfmpeg: existsSync(path.join(_ffDir, 'bin', 'ffmpeg')), sslFallbackDir,
}) });

function checkEngineLibs() {
    if (!IS_LINUX || !existsSync(ENGINE_BIN)) return;
    const fallback = existsSync(path.join(_sslFallbackShipped, 'libssl.so.3')) && existsSync(path.join(_sslFallbackShipped, 'libcrypto.so.3'))
        ? _sslFallbackShipped : '';
    const { missing, useFallback } = resolveEngineLibs(ENGINE_BIN, _linuxEngineEnv, fallback);
    _sslFallbackDir = useFallback ? fallback : '';
    if (useFallback) console.warn('[Adam] this system has no OpenSSL 3; using the copy shipped with Adam');
    if (!missing.length || _missingLibsShown) return;
    _missingLibsShown = true;
    let osRelease = '';
    try { osRelease = readFileSync('/etc/os-release', 'utf8'); } catch { /* unknown distribution */ }
    const text = describeMissing(missing, osRelease);
    console.error(`[Adam] ${text}`);
    if (!shared.isQuitting) dialog.showErrorBox('Adam is missing system libraries', text);
}

export function startEngine() { return engineLifecycle.start(); }

export function stopEngine() { return engineLifecycle.stop(); }

export let FAIRPLAY_LIB64;

export let _fairplayFetch = null; // the library download child (Linux), so a quit can stop it

export function ensureFairPlayLibs() {
    if (!app.isPackaged) return;
    if (IS_WIN) return ensureFairPlayLibsWindows();
    if (!IS_LINUX) return;
    if (fairPlayLibsComplete(path.join(process.resourcesPath, 'fairplay-libs.lock'), FAIRPLAY_LIB64)) return;
    const script = path.join(process.resourcesPath, 'fetch-fairplay-libs.sh');
    if (!existsSync(script)) return;
    console.log('[Adam] Downloading the FairPlay libraries for lossless playback...');
    const proc = _fairplayFetch = spawn('sh', [script, '--dest', FAIRPLAY_LIB64, '--quiet'], { stdio: ['ignore', 'ignore', 'pipe'] });
    proc.stderr.on('data', d => console.error('[Adam] fairplay:', String(d).trim()));
    proc.on('error', e => console.error('[Adam] FairPlay download could not start:', e.message));
    proc.on('close', code => {
        if (_fairplayFetch === proc) _fairplayFetch = null;
        if (_released) return; // quitting: nothing to reload
        if (code !== 0) return console.error('[Adam] FairPlay libraries unavailable; lossless stays off');
        console.log('[Adam] FairPlay libraries ready; enabling lossless');
        if (_lastMprisStatus === 'Playing') shared._reloadEngineOnPause = true;
        else engineLifecycle.reload();
    });
}

// Windows: the same download, done in-process (no shell). Only builds that ship the DRM runtime
// (libdrm_client.dll) fetch anything; the AAC-only build has no use for the libraries.
function ensureFairPlayLibsWindows() {
    const res = process.resourcesPath;
    if (!existsSync(path.join(res, 'libdrm_client.dll'))) return;
    if (fairPlayLibsComplete(path.join(res, 'fairplay-libs.lock'), FAIRPLAY_LIB64)) return;
    console.log('[Adam] Downloading the FairPlay libraries for lossless playback...');
    fetchFairPlayLibs({
        lockPath: path.join(res, 'fairplay-libs.lock'), stubsDir: path.join(res, 'android-stubs'),
        dest: FAIRPLAY_LIB64, log: m => console.error('[Adam] fairplay:', m),
    }).then(r => {
        if (!r.ok) return console.error('[Adam] FairPlay libraries unavailable; lossless stays off:', r.failed.join(', '));
        console.log('[Adam] FairPlay libraries ready; enabling lossless');
        if (_lastMprisStatus === 'Playing') shared._reloadEngineOnPause = true;
        else engineLifecycle.reload();
    }).catch(e => console.error('[Adam] FairPlay download failed:', e.message));
}

// Load-time statements, run by engine-playback.js in their original order.
export function initEngine() {
    // ── Engine API server ─────────────────────────────────────────────────────────
    // The engine binary decrypts Apple Music streams and exposes them as plain
    // AAC/H.264 fMP4 over HTTP so the renderer can pipe them into a MediaSource.
    //
    // Binary resolution order:
    //  1. ADAM_ENGINE_BIN environment variable (manual override / CI)
    //  2. <resources>/engine  (packaged Electron — app.isPackaged)
    //  3. dist/resources/engine  (dev: electron . from electron/ dir)
    //  ADAM_ENGINE_IMPL=rust picks engine-rs[.exe] in the same two places (below ADAM_ENGINE_BIN in precedence).
    _engineBinArgs = { packaged: app.isPackaged, resourcesPath: process.resourcesPath, devDir: path.join(__dirname, 'dist', 'resources'), exists: existsSync };

    ENGINE_BIN = resolveEngineBin(_engineBinArgs);

    // Bundled VLC libs shipped alongside the engine binary so a system VLC
    // upgrade/removal can't break audio playback.
    _vlcPkgDir = path.join(process.resourcesPath, 'vlc');

    _vlcDevDir = path.join(__dirname, 'dist', 'resources', 'vlc');

    _vlcDir = app.isPackaged ? _vlcPkgDir : (existsSync(_vlcDevDir) ? _vlcDevDir : _vlcPkgDir);

    // Prebuilt minimal FFmpeg (third_party/ffmpeg on Linux, third_party/ffmpeg-win on Windows): its binary does
    // the engine's music-video remux and export work (the engine finds "ffmpeg" on PATH), and on Linux its
    // libraries are the ones VLC's libavcodec plugin loads. Bundled so no package depends on the host's FFmpeg.
    _ffDir = app.isPackaged ? path.join(process.resourcesPath, 'ffmpeg')
                                  : path.join(__dirname, '..', 'third_party', IS_WIN ? 'ffmpeg-win' : 'ffmpeg');

    ENGINE_DATA_DIR = path.join(CONFIG_DIR, 'engine-data');

    loopbackPin = createLoopbackPin({
        readFingerprint: () => readFingerprintFile(ENGINE_DATA_DIR),
        readPem: () => readPemFile(ENGINE_DATA_DIR),
    });

    EXPORT_PICKED_FILE = path.join(CONFIG_DIR, 'export-folders.txt');

    // Debug output (verbose renderer logging in the terminal and in the log) is on whenever the app was
    // started from a terminal, where someone can read it, or with ADAM_DEBUG=1. The log file itself is
    // always on (see logger above); this only decides how chatty the page is. There is no setting for it.
    DEBUG_OUTPUT = process.env.ADAM_DEBUG === '1' || [0, 1, 2].some((fd) => { try { return isatty(fd); } catch { return false; } });

    engineOut = createLineAssembler((line) => console.log('[engine]', line));

    engineErr = createLineAssembler((line) => console.error('[engine]', line));

    engineLifecycle = createEngineLifecycle({
        isQuitting: () => shared.isQuitting,
        prepare: async () => {
            if (!existsSync(ENGINE_BIN)) {
                throw new Error(`Engine binary not found at ${ENGINE_BIN}`);
            }
            const drmFilesDir = drmFilesDirPath();
            // Only an orphan of this exact engine (binary, data directory, port) is recovered, and
            // the session lock file is never deleted: a replacement inode would let two engines
            // own the session at once.
            // Either implementation may have left an orphan, so switching ADAM_ENGINE_IMPL never ends in "port in use".
            for (const binary of new Set([ENGINE_BIN, ...engineBinCandidates(_engineBinArgs)])) {
                await recoverOrphanEngine({
                    lockPath: path.join(drmFilesDir, 'engine-session.lock'),
                    binary, dataDir: ENGINE_DATA_DIR, port: ENGINE_PORT,
                });
            }
            let portFree = false;
            for (let i = 0; i < 20 && !shared.isQuitting; i++) {
                if (await isPortFree(ENGINE_PORT)) { portFree = true; break; }
                await new Promise(resolve => setTimeout(resolve, 100));
            }
            if (shared.isQuitting) return;
            if (!portFree) {
                throw new Error(`Engine port ${ENGINE_PORT} is already in use. Close the other player or service and restart Adam.`);
            }
            for (const f of [FINGERPRINT_FILE, PEM_FILE]) { try { unlinkSync(path.join(ENGINE_DATA_DIR, f)); } catch {} }
            ensureEngineConfig();
            checkEngineLibs();
        },
        spawn: () => {
            const libEnv = engineLibEnv({
                vlcDir: _vlcDir, ffDir: _ffDir, resDir: path.dirname(ENGINE_BIN),
                hasVlc: existsSync(_vlcDir),
                hasFfmpeg: existsSync(path.join(_ffDir, 'bin', IS_WIN ? 'ffmpeg.exe' : 'ffmpeg')),
                sslFallbackDir: _sslFallbackDir,
            });
            // Windows env names are case-insensitive: spreading process.env keeps "Path", so drop it
            // before adding our PATH or the child would see two competing entries.
            const baseEnv = { ...process.env };
            if (IS_WIN && libEnv.PATH) delete baseEnv.Path;
            const child = spawn(ENGINE_BIN, ['--api', String(ENGINE_PORT)], {
                cwd: ENGINE_DATA_DIR,
                // stdin stays open for as long as this process lives: the engine stops itself, cleanly, when it
                // closes, however Adam went away (quit, signal, crash or kill). See ADAM_EXIT_ON_STDIN_EOF.
                stdio: ['pipe', 'pipe', 'pipe'],
                windowsHide: true,
                // Force Go's pure-Go DNS resolver to avoid CGO getaddrinfo SIGSEGV
                // when the engine makes HTTP requests to Apple's API servers.
                env: { ...baseEnv, GODEBUG: 'netdns=go', ADAM_EXPORT_PICKED: EXPORT_PICKED_FILE, ADAM_EXIT_ON_STDIN_EOF: '1', ADAM_LOOPBACK_CERT_DIR: ENGINE_DATA_DIR, ADAM_API_TOKEN: ENGINE_TOKEN, ...libEnv },
            });
            child.stdin.on('error', () => {}); // a closed pipe (EPIPE) is the engine having already gone
            return child;
        },
        killDelay: 3000, // allow normal VLC teardown before forced termination
        // Output arrives in arbitrary chunks; a line is logged only once complete, so a credential is never
        // split across two records. Partial lines are flushed through the same path when the process closes.
        onOutput: data => engineOut.push(data),
        onStderr: data => engineErr.push(data),
        onExit: () => { engineOut.flush(); engineErr.flush(); },
        onError: error => {
            console.error('[Adam] Engine startup failed:', error.message);
            // A missing binary is not fatal: the renderer falls back to the Apple CDN without the engine.
            if (!shared.isQuitting && existsSync(ENGINE_BIN)) dialog.showErrorBox('Playback engine could not start', error.message);
        },
    });

    // A system library the engine links against (OpenSSL 3, libcurl, libvlc) that is not installed ends the engine at once and
    // silently; the page then only says "Failed to fetch". OpenSSL 3 alone is covered by the copy shipped in
    // resources/openssl-fallback, used only when the system has none; anything else is named, once per run, with the package
    // that provides it.
    _sslFallbackShipped = path.join(path.dirname(ENGINE_BIN), 'openssl-fallback');

    // Apple's FairPlay libraries cannot ship with Adam. The .run installer fetches them; this
    // covers the AppImage and system-wide installs (pinned + checksummed, fairplay-libs.lock).
    // The engine only loads them at startup, so it is reloaded once they arrive — right away
    // when nothing is playing, otherwise at the next pause so playback is never cut.
    FAIRPLAY_LIB64 = path.join(CONFIG_DIR, 'drm', 'rootfs', 'system', 'lib64');
}
