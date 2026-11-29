import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.join(here, '..', '..');
const SCRIPT = path.join(repoRoot, 'scripts', 'stamp-build.sh');
const sh = process.platform === 'win32' ? test.skip : test;

// A throwaway checkout laid out like the repo (the script finds electron/package.json relative to itself).
function fixture(branch = 'nightly') {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'adam-stamp-'));
    fs.mkdirSync(path.join(root, 'scripts')); fs.mkdirSync(path.join(root, 'electron'));
    fs.copyFileSync(SCRIPT, path.join(root, 'scripts', 'stamp-build.sh'));
    fs.writeFileSync(path.join(root, 'electron', 'package.json'), '{\n  "version": "1.2.3"\n}\n');
    const git = (...a) => execFileSync('git', ['-C', root, ...a], { encoding: 'utf8', env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null' } });
    git('init', '-q', '-b', branch);
    git('-c', 'user.name=t', '-c', 'user.email=t@t', 'add', '-A');
    git('-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'init');
    return { root, git };
}

function stamp(root, args = [], env = {}) {
    const clean = { ...process.env, ...env };
    for (const k of ['GITHUB_REF_NAME', 'ADAM_CHANNEL', 'ADAM_BUILD_INFO']) if (!(k in env)) delete clean[k];
    const r = spawnSync('sh', [path.join(root, 'scripts', 'stamp-build.sh'), ...args], { env: clean, encoding: 'utf8' });
    const file = path.join(root, 'electron', 'build-info.json');
    return { status: r.status, stderr: r.stderr, info: fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : null };
}

sh('schema: every field present with the right type', () => {
    const { root, git } = fixture('nightly');
    const { info, status } = stamp(root);
    assert.equal(status, 0);
    assert.deepEqual(Object.keys(info), ['schema', 'version', 'commit', 'dirty', 'channel', 'builtAt']);
    assert.equal(info.schema, 1);
    assert.equal(info.version, '1.2.3');
    assert.equal(info.commit, git('rev-parse', 'HEAD').trim());
    assert.equal(info.dirty, false);
    assert.match(info.builtAt, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/);
});

sh('channel: attached nightly branch -> nightly; main -> release; other branch -> unknown', () => {
    assert.equal(stamp(fixture('nightly').root).info.channel, 'nightly');
    assert.equal(stamp(fixture('main').root).info.channel, 'release');
    assert.equal(stamp(fixture('feature/x').root).info.channel, 'unknown');
});

sh('channel: a detached checkout is unknown, never release', () => {
    const { root, git } = fixture('main');
    git('checkout', '-q', '--detach');
    assert.equal(stamp(root).info.channel, 'unknown');
});

sh('channel precedence: --channel > CI ref > attached branch', () => {
    const { root } = fixture('main');
    assert.equal(stamp(root, ['--channel', 'nightly'], { GITHUB_REF_NAME: 'main' }).info.channel, 'nightly');
    assert.equal(stamp(root, [], { GITHUB_REF_NAME: 'nightly' }).info.channel, 'nightly');
    assert.equal(stamp(root, [], { GITHUB_REF_NAME: 'v1.5.0' }).info.channel, 'release');
    assert.equal(stamp(root, [], { GITHUB_REF_NAME: 'refs-weird' }).info.channel, 'unknown');
    assert.equal(stamp(root, [], { GITHUB_REF_NAME: '' }).info.channel, 'release', 'empty CI ref falls through to the branch');
});

sh('detached CI checkout with the ref name set still gets the right channel', () => {
    const { root, git } = fixture('main');
    git('checkout', '-q', '--detach');
    assert.equal(stamp(root, [], { GITHUB_REF_NAME: 'nightly' }).info.channel, 'nightly');
});

sh('an unknown --channel value is refused and writes nothing', () => {
    const { root } = fixture();
    const r = stamp(root, ['--channel', 'stable']);
    assert.equal(r.status, 2);
    assert.equal(r.info, null);
});

sh('dirty tree is flagged (tracked changes only)', () => {
    const { root } = fixture();
    fs.writeFileSync(path.join(root, 'electron', 'package.json'), '{\n  "version": "1.2.4"\n}\n');
    assert.equal(stamp(root).info.dirty, true);
});

test('packaging config: the stamp is gitignored, not excluded from the app, and the dist script stamps first', () => {
    const gitignore = fs.readFileSync(path.join(repoRoot, '.gitignore'), 'utf8').split('\n');
    assert.ok(gitignore.includes('electron/build-info.json'));
    const pkg = JSON.parse(fs.readFileSync(path.join(repoRoot, 'electron', 'package.json'), 'utf8'));
    const files = pkg.build.files;
    assert.ok(files.includes('**/*'));
    assert.ok(!files.some((f) => /^!.*(build-info|\*\.json)/.test(f)), 'no pattern excludes build-info.json');
    assert.ok(pkg.build.win?.files === undefined || !pkg.build.win.files.some((f) => /^!.*build-info/.test(f)));
    assert.match(pkg.scripts.dist, /^bash \.\.\/scripts\/stamp-build\.sh && /);
    assert.match(fs.readFileSync(path.join(repoRoot, 'scripts', 'build-installer.sh'), 'utf8'), /stamp-build\.sh/);
    assert.match(fs.readFileSync(path.join(repoRoot, 'scripts', 'build-windows.ps1'), 'utf8'), /stamp-build\.sh/);
});
