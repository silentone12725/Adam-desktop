'use strict';
// "Delete all Adam data": the rules for what may be deleted, and the removal itself. Self-contained (Node built-ins
// only) because main copies this file to a private temp folder and runs it detached, with ELECTRON_RUN_AS_NODE=1,
// after Adam has exited: a file inside app.asar cannot be run that way. The main process loads the same file for
// planning, so the rules exist once.
//
// Only a folder named exactly after Adam (or one of its earlier names) at a sane depth is ever removed; never a
// filesystem root, the home folder or a parent of it, and never through a symbolic link.

const fs = require('fs');
const path = require('path');
const os = require('os');

const ALLOWED_NAMES = ['adam', 'adam-updater', 'apple-music-linux', 'aml'];
const WAIT_FOR_EXIT_MS = 60_000;
const REMOVE_TIMEOUT_MS = 8_000;
const RETRY_CODES = new Set(['EBUSY', 'EPERM', 'ENOTEMPTY', 'EACCES', 'EMFILE']);

const flavour = (platform) => (platform === 'win32' ? path.win32 : path.posix);

/** @returns {{ok: true} | {ok: false, reason: string}} */
function isSafeTarget(target, { platform = process.platform, home = os.homedir() } = {}) {
    if (typeof target !== 'string' || target.length === 0 || target.length > 1024) return { ok: false, reason: 'not a path' };
    if (target.includes('\0')) return { ok: false, reason: 'NUL in path' };
    const p = flavour(platform);
    const win = platform === 'win32';
    if (!p.isAbsolute(target)) return { ok: false, reason: 'not absolute' };
    if (win && !/^([A-Za-z]:[\\/]|\\\\[^\\/])/.test(target)) return { ok: false, reason: 'no drive letter' };
    if (target.split(/[\\/]/).some((seg) => seg === '..' || seg === '.')) return { ok: false, reason: 'dot segment' };
    if (p.normalize(target) !== target) return { ok: false, reason: 'not normalized' };
    if (/[\\/]$/.test(target)) return { ok: false, reason: 'trailing separator' };

    const base = p.basename(target);
    if (!ALLOWED_NAMES.includes(win ? base.toLowerCase() : base)) return { ok: false, reason: 'not an Adam folder name' };

    const { root } = p.parse(target);
    if (target === root) return { ok: false, reason: 'filesystem root' };
    const depth = target.slice(root.length).split(/[\\/]/).filter(Boolean).length;
    if (depth < 3) return { ok: false, reason: 'too shallow' };

    if (typeof home === 'string' && home) {
        const eq = (a, b) => (win ? a.toLowerCase() === b.toLowerCase() : a === b);
        const homeN = p.normalize(home).replace(/[\\/]+$/, '');
        const targetN = target;
        if (eq(targetN, homeN)) return { ok: false, reason: 'the home folder' };
        const prefix = (win ? targetN.toLowerCase() : targetN) + p.sep;
        const homeCmp = (win ? homeN.toLowerCase() : homeN) + p.sep;
        if (homeCmp.startsWith(prefix)) return { ok: false, reason: 'contains the home folder' };
    }
    return { ok: true };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Resolves once `pid` is gone (EPERM means it exists but is not ours: still alive). false on timeout. */
async function waitForExit(pid, { timeoutMs = WAIT_FOR_EXIT_MS, pollMs = 150, kill = process.kill.bind(process) } = {}) {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
        try { kill(pid, 0); } catch (e) { if (e && e.code === 'ESRCH') return true; }
        if (Date.now() >= deadline) return false;
        await sleep(pollMs);
    }
}

/**
 * Removes each target. Re-validates every path itself, skips a target that is a symbolic link (the link is left
 * alone and nothing behind it is touched), treats a missing folder as done, and retries file-lock errors for a few
 * seconds. rm never follows links inside the tree.
 * @returns {Promise<Array<{target: string, status: 'removed'|'missing'|'skipped-symlink'|'refused'|'failed', code?: string}>>}
 */
async function removeTargets(targets, opts = {}) {
    const {
        platform = process.platform, home = os.homedir(), timeoutMs = REMOVE_TIMEOUT_MS, retryMs = 250,
        rm = (p) => fs.promises.rm(p, { recursive: true, force: true, maxRetries: 0 }),
        lstat = (p) => fs.promises.lstat(p),
    } = opts;
    const results = [];
    for (const target of targets) {
        const safe = isSafeTarget(target, { platform, home });
        if (!safe.ok) { results.push({ target, status: 'refused', code: safe.reason }); continue; }
        let st;
        try { st = await lstat(target); } catch (e) {
            results.push(e && e.code === 'ENOENT' ? { target, status: 'missing' } : { target, status: 'failed', code: e && e.code });
            continue;
        }
        if (st.isSymbolicLink()) { results.push({ target, status: 'skipped-symlink' }); continue; }
        const deadline = Date.now() + timeoutMs;
        for (;;) {
            try { await rm(target); results.push({ target, status: 'removed' }); break; } catch (e) {
                const code = e && e.code;
                if (!RETRY_CODES.has(code) || Date.now() >= deadline) { results.push({ target, status: 'failed', code }); break; }
                await sleep(retryMs);
            }
        }
    }
    return results;
}

/** The detached run: job.json holds {pid, targets}; the job file, this script and its folder are removed at the end. */
async function runJob(jobPath, opts = {}) {
    let job;
    try { job = JSON.parse(fs.readFileSync(jobPath, 'utf8')); } catch { return 2; }
    const targets = Array.isArray(job.targets) ? job.targets.filter((t) => typeof t === 'string') : [];
    let code = 0;
    if (Number.isSafeInteger(job.pid) && job.pid > 0) {
        if (!(await waitForExit(job.pid, opts))) code = 3; // the app is still running: delete nothing
    }
    if (code === 0) {
        const results = await removeTargets(targets, opts);
        if (results.some((r) => r.status === 'failed' || r.status === 'refused')) code = 1;
    }
    if (opts.cleanup !== false) {
        try { fs.rmSync(jobPath, { force: true }); } catch { /* best effort */ }
        try { fs.rmSync(__filename, { force: true }); } catch { /* best effort */ }
        try { fs.rmdirSync(path.dirname(jobPath)); } catch { /* not empty or gone */ }
    }
    return code;
}

module.exports = { ALLOWED_NAMES, isSafeTarget, waitForExit, removeTargets, runJob };

if (require.main === module) {
    runJob(process.argv[2]).then((code) => process.exit(code), () => process.exit(1));
}
