// main.mjs cannot be imported in a test (it needs Electron), so its logging contract is checked on the source.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const src = fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'main.mjs'), 'utf8');

test('the logger is created and the console tee installed before the engine or window exist', () => {
    const at = (needle) => { const i = src.indexOf(needle); assert.ok(i >= 0, needle); return i; };
    const logger = at('const logger = createLogger(');
    assert.ok(logger < at('installConsoleTee(logger)'));
    assert.ok(logger < at('const engineLifecycle = createEngineLifecycle('));
    assert.ok(logger < at('function createWindow('));
    assert.ok(logger < at('function ensureUserDRM('));
});

test('setupDebugLogging uses the shared tee: it does not wrap console or open its own file', () => {
    const body = src.slice(src.indexOf('function setupDebugLogging'), src.indexOf("ipcMain.on('app:restart'"));
    assert.ok(!/console\.(log|warn|error)\s*=/.test(body));
    assert.ok(!/createWriteStream/.test(src));
});

test('engine output goes through line assemblers that are flushed on exit', () => {
    assert.match(src, /onOutput: data => engineOut\.push\(data\)/);
    assert.match(src, /onStderr: data => engineErr\.push\(data\)/);
    assert.match(src, /onExit: \(\) => \{ engineOut\.flush\(\); engineErr\.flush\(\); \}/);
});

test('fatal paths: uncaughtException writes crash.log then exits; rejections and render crashes are logged', () => {
    const handler = src.slice(src.indexOf("process.on('uncaughtException'"), src.indexOf("process.on('unhandledRejection'"));
    assert.match(handler, /logger\.fatal\(/);
    assert.match(handler, /app\.exit\(1\)/);
    assert.match(src, /process\.on\('unhandledRejection'/);
    assert.match(src, /'render-process-gone'/);
    assert.match(src, /CRASH_REASONS\.has\(reason\)/);
});
