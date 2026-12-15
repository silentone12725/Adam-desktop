// The .run installer's launcher keeps Chromium's sandbox on, and passes --no-sandbox only when it cannot work.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, mkdtempSync, writeFileSync, mkdirSync, chmodSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const header = readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '../../scripts/installer-header.sh'), 'utf8');

const heredoc = (marker) => {
    const start = header.indexOf(marker);
    assert.ok(start >= 0, `${marker} not found`);
    const body = header.slice(header.indexOf('\n', start) + 1);
    return body.slice(0, body.indexOf('\nEOF'));
};

// Renders the launcher the way the installer's heredoc does, then runs it with a stub `unshare` and a stub app.
function runLauncher({ userns, setuidSandbox = false }) {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-launcher-'));
    const install = path.join(dir, 'lib/adam'); mkdirSync(install, { recursive: true });
    const stubs = path.join(dir, 'stubs'); mkdirSync(stubs);
    writeFileSync(path.join(install, 'adam'), '#!/bin/sh\necho "args:$*"\n'); chmodSync(path.join(install, 'adam'), 0o755);
    writeFileSync(path.join(stubs, 'unshare'), `#!/bin/sh\nexit ${userns ? 0 : 1}\n`); chmodSync(path.join(stubs, 'unshare'), 0o755);
    if (setuidSandbox) {
        writeFileSync(path.join(stubs, 'stat'), '#!/bin/sh\necho 0\n'); chmodSync(path.join(stubs, 'stat'), 0o755);
        writeFileSync(path.join(install, 'chrome-sandbox'), ''); chmodSync(path.join(install, 'chrome-sandbox'), 0o4755);
    }
    const render = spawnSync('sh', ['-c', `INSTALL_DIR='${install}'; cat <<EOF\n${heredoc('cat > "$BIN_DIR/adam" <<EOF')}\nEOF`], { encoding: 'utf8' });
    assert.equal(render.status, 0, render.stderr);
    const launcher = path.join(dir, 'adam'); writeFileSync(launcher, render.stdout); chmodSync(launcher, 0o755);
    const r = spawnSync('sh', [launcher, 'x', 'y'], { encoding: 'utf8', env: { PATH: `${stubs}:/usr/bin:/bin` } });
    rmSync(dir, { recursive: true, force: true });
    return r.stdout.trim();
}

test('the launcher no longer passes --no-sandbox unconditionally', () => {
    const launcher = heredoc('cat > "$BIN_DIR/adam" <<EOF');
    assert.match(launcher, /unshare -Ur true/);
    assert.match(launcher, /flag="--no-sandbox"/);
    assert.doesNotMatch(launcher, /exec [^\n]*adam" --no-sandbox/);
});

test('the desktop entry starts the launcher, so it makes the same decision', () => {
    assert.match(header, /^Exec="\$BIN_DIR\/adam" %u$/m); // quoted: the path can hold a space
});

test('the sandbox stays on when user namespaces work', () => {
    assert.equal(runLauncher({ userns: true }), 'args:x y');
});

test('--no-sandbox is added when neither user namespaces nor a setuid sandbox are available', () => {
    assert.equal(runLauncher({ userns: false }), 'args:--no-sandbox x y');
});

test('a setuid-root chrome-sandbox keeps the sandbox on even without user namespaces', () => {
    assert.equal(runLauncher({ userns: false, setuidSandbox: true }), 'args:x y');
});
