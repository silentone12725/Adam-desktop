// main.mjs started on other desktops and in a packaged build. Each scenario needs its own module instances, so each
// one is a child process of this file (coverage is collected from children too).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

for (const name of ['kde-x11', 'gnome-wayland', 'hyprland', 'x11-packaged', 'second-instance', 'purge', 'windows']) {
    test(`main.mjs: ${name}`, () => {
        const r = spawnSync(process.execPath, [fileURLToPath(new URL('./helpers/main-scenario.mjs', import.meta.url)), name],
            { encoding: 'utf8', timeout: 90_000 });
        assert.equal(r.status, 0, `${name} failed:\n${r.stdout.slice(-3000)}\n${r.stderr.slice(-3000)}`);
    });
}
