// scripts/bundle-vlc.sh: a run that fails must not leave a bundle that the next run takes as complete.
//   node --test electron/test/installer-bundle-vlc.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, copyFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

test('a bundle that failed its checks is removed, so a rerun fails too instead of shipping it', () => {
    const dir = mkdtempSync(path.join(tmpdir(), 'adam-vlc-'));
    try {
        const script = path.join(dir, 'scripts/bundle-vlc.sh');
        const lib = path.join(dir, 'syslib');
        mkdirSync(path.dirname(script)); mkdirSync(path.join(lib, 'vlc/plugins'), { recursive: true });
        copyFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '../../scripts/bundle-vlc.sh'), script);
        writeFileSync(path.join(lib, 'libvlc.so.5.6.1'), ''); writeFileSync(path.join(lib, 'libvlccore.so.9.0.1'), '');
        const run = () => spawnSync('bash', [script], { encoding: 'utf8', env: { PATH: process.env.PATH, HOME: dir, ADAM_VLC_LIBDIR: lib } });
        for (const attempt of ['first', 'second']) {
            const r = run();
            assert.equal(r.status, 1, `${attempt}: ${r.stdout}`);
            assert.match(r.stderr, /required VLC plugin/, attempt);
        }
        assert.equal(existsSync(path.join(dir, 'electron/dist/resources/vlc')), false);
    } finally { rmSync(dir, { recursive: true, force: true }); }
});
