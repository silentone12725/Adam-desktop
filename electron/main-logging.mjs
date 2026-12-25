// Page log capture and crash-loop guard.
import { createCrashLoopGuard, CRASH_REASONS } from './logfile.mjs';
import { default as path } from 'path';
import { unlinkSync, readdirSync } from 'fs';
import { CONFIG_DIR, logger } from './main-env.mjs';
import { DEBUG_OUTPUT } from './main-engine.mjs';

// The per-launch debug-*.log files this replaced held unsanitized text; remove what is left of them.
function removeLegacyDebugLogs(logsDir) {
    try {
        for (const f of readdirSync(logsDir)) if (/^debug-.*\.log$/.test(f)) { try { unlinkSync(path.join(logsDir, f)); } catch {} }
    } catch {}
}

// The page logs a lot (playback positions, MusicKit state). Warnings and errors always reach the log; the
// rest only when debug output is on, where it also reaches the terminal (with ADAM_DEBUG=1 for all of it).
const PAGE_LEVELS = ['verbose', 'info', 'warning', 'error'];

function pageLogLevel(event) {
    const l = event.level;
    return typeof l === 'number' ? PAGE_LEVELS[l] ?? 'info' : l || 'info';
}

let renderCrashLoop;

export function setupDebugLogging(win) {
    removeLegacyDebugLogs(path.join(CONFIG_DIR, 'logs'));
    // A DevTools window is only opened on request (ADAM_DEVTOOLS); debug output alone must not
    // pop up a window every time the app is started from a terminal.
    if (process.env.ADAM_DEVTOOLS) win.webContents.openDevTools({ mode: 'detach' });
    const verbosePage = process.env.ADAM_DEBUG === '1';
    win.webContents.on('console-message', (event) => {
        const msg = event.message ?? event;
        if (typeof msg !== 'string') return;
        const level = pageLogLevel(event);
        if (level === 'error') logger.log('error', 'page', msg);
        else if (level === 'warning') logger.log('warn', 'page', msg);
        else if (DEBUG_OUTPUT) logger.log(level === 'verbose' ? 'debug' : 'info', 'page', msg);
        // The terminal copy is separate from the log record: the tee only sees console.* calls.
        if (!DEBUG_OUTPUT && !process.env.ADAM_DEVTOOLS) return;
        if (verbosePage) process.stdout.write(`[renderer] ${msg}\n`);
        else if (level === 'error') process.stderr.write(`[renderer] ${msg}\n`);
        else if (level === 'warning') process.stderr.write(`[renderer] ${msg}\n`);
    });
    win.webContents.on('render-process-gone', (_e, details) => {
        const reason = details?.reason;
        if (!CRASH_REASONS.has(reason)) {
            logger.log('info', 'electron', `render process gone (${reason}, exit ${details?.exitCode})`);
            return;
        }
        logger.log('error', 'electron', `render process gone (${reason}, exit ${details?.exitCode})`);
        if (renderCrashLoop.record()) logger.log('error', 'electron', 'render process crash loop: 3 crashes within 60 s');
    });
}

// Load-time statements, run by engine-playback.js in their original order.
export function initLogging() {
    renderCrashLoop = createCrashLoopGuard({ limit: 3, windowMs: 60_000 });
}
