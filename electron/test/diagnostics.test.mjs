import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { collectDiagnostics, formatDiagnostics, installKind, readBuildInfo } from '../diagnostics.mjs';

const GOOD = {
    build: { version: '1.5.0', channel: 'nightly', commit: 'ec8be9fac1e09d9c11b46552e1c3a7ca1886802f', dirty: false },
    system: { platform: 'linux', arch: 'x64', kernel: '7.3.3-1-cachyos', desktop: 'Hyprland', sessionType: 'wayland' },
    versions: { electron: '43.1.0', chromium: '150.0.1', node: '24.1.0' },
    gpu: { vendor: 'AMD', driver: 'radeonsi' },
    installKind: 'appimage',
    session: 'ready',
    playbackPrefs: { audioQuality: 'lossless', crossfade: false, cacheLimitMB: 512 },
    engine: {
        schemaVersion: 1, runtime: { goVersion: 'go1.24', os: 'linux', arch: 'amd64' },
        capabilities: { drm: true, vlc: true, lossless: false }, drm: { process: 'running', fairplay: 'ready', session: 'ready' },
        cache: { bytes: 1000, count: 3, limitBytes: 5000, ttlDays: 7 }, ffmpeg: { version: '7.1', encoders: { aac: true, libx264: false } },
    },
};

test('a normal input is carried through', () => {
    const d = collectDiagnostics(GOOD);
    assert.equal(d.build.channel, 'nightly');
    assert.equal(d.engine.cache.count, 3);
    assert.equal(d.engine.ffmpeg.encoders.aac, true);
    assert.equal(d.session, 'ready');
});

test('allowlist: hostile extra fields never appear', () => {
    const hostile = structuredClone(GOOD);
    Object.assign(hostile, { env: { HOME: '/home/secret', TOKEN: 'x' }, account: 'me@example.com', prefs: { signedIn: true }, cwd: '/home/secret/proj' });
    hostile.build.path = '/home/secret/adam';
    hostile.engine.path = '/home/secret/engine';
    hostile.engine.ffmpeg.path = '/home/secret/ffmpeg';
    hostile.playbackPrefs.mediaUrl = 'https://x/y';
    hostile.system.hostname = 'secret-host';
    const text = JSON.stringify(collectDiagnostics(hostile)) + formatDiagnostics(collectDiagnostics(hostile));
    for (const bad of ['/home/secret', 'me@example.com', 'secret-host', 'https://x/y', 'TOKEN', 'signedIn']) assert.ok(!text.includes(bad), bad);
});

test('allowlist: values of the wrong shape are dropped, not coerced', () => {
    const d = collectDiagnostics({
        build: { version: '/home/me/adam', channel: 'weird', commit: 'not-a-sha', dirty: 'yes' },
        system: { platform: 'plan9', kernel: 'C:\\Users\\me', desktop: 'a'.repeat(500) },
        installKind: '/usr/bin/adam', session: { token: 'x' },
        engine: { schemaVersion: 2 },
    });
    assert.deepEqual(d.build, {});
    assert.deepEqual(d.system, {});
    assert.equal(d.installKind, 'unknown');
    assert.equal(d.session, 'absent');
    assert.deepEqual(d.engine, { available: false });
});

test('no local path or URL can pass an identifier field', () => {
    for (const v of ['/etc/passwd', 'C:\\x', 'a/b', 'https://x', 'a:b', '~/x', '']) {
        assert.equal(collectDiagnostics({ gpu: { vendor: v } }).gpu.vendor, undefined, v);
    }
});

test('the text block starts with the marker and formatVersion, one key: value per line', () => {
    const text = formatDiagnostics(collectDiagnostics(GOOD));
    const lines = text.trimEnd().split('\n');
    assert.equal(lines[0], 'Adam diagnostics v1');
    assert.equal(lines[1], 'formatVersion: 1');
    assert.ok(lines.length - 2 >= 5, 'at least five recognised key: value lines');
    assert.ok(lines.slice(1).every((l) => /^[A-Za-z0-9.]+: .+$/.test(l)), text);
    assert.match(text, /^build\.channel: nightly$/m);
});

test('installKind returns only an enum', () => {
    assert.equal(installKind({ platform: 'linux', packaged: false }), 'dev');
    assert.equal(installKind({ platform: 'linux', packaged: true, env: { APPIMAGE: '/home/x/Adam.AppImage' } }), 'appimage');
    assert.equal(installKind({ platform: 'linux', packaged: true, env: { FLATPAK_ID: 'io.x' } }), 'flatpak');
    assert.equal(installKind({ platform: 'linux', packaged: true, execPath: '/usr/lib/adam/adam' }), 'system-package');
    assert.equal(installKind({ platform: 'linux', packaged: true, execPath: '/home/x/.local/share/adam/adam' }), 'run-installer');
    assert.equal(installKind({ platform: 'win32', packaged: true, env: {} }), 'windows-installer');
    assert.equal(installKind({ platform: 'win32', packaged: true, env: { PORTABLE_EXECUTABLE_DIR: 'D:\\x' } }), 'portable');
});

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'adam-bi-'));
const write = (dir, obj) => fs.writeFileSync(path.join(dir, 'build-info.json'), typeof obj === 'string' ? obj : JSON.stringify(obj));

test('readBuildInfo: dev when not packaged, unknown when the file is absent', () => {
    assert.equal(readBuildInfo(tmp(), { packaged: false }).channel, 'dev');
    assert.equal(readBuildInfo(tmp(), { packaged: true }).channel, 'unknown');
    const d = tmp();
    write(d, { schema: 1, version: '1.5.0', commit: 'ec8be9f', dirty: false, channel: 'nightly', builtAt: 'x' });
    assert.equal(readBuildInfo(d, { packaged: false }).channel, 'dev');
    assert.deepEqual(readBuildInfo(d, { packaged: true }), { version: '1.5.0', channel: 'nightly', commit: 'ec8be9f', dirty: false });
});

test('readBuildInfo: malformed or wrong-schema files are unknown, never an inferred channel', () => {
    for (const body of ['{not json', { schema: 2, channel: 'release' }, { schema: 1, channel: 'banana' }, { schema: 1, channel: 'dev' }, '[]']) {
        const d = tmp(); write(d, body);
        assert.equal(readBuildInfo(d, { packaged: true, version: '9' }).channel, 'unknown');
    }
});
