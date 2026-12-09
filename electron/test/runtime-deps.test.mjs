import test from 'node:test';
import assert from 'node:assert/strict';
import { parseMissing, describeMissing, missingEngineLibs } from '../runtime-deps.mjs';

const LDD = `\tlinux-vdso.so.1 (0x00007ffc)
\tlibdrm_client.so => /opt/adam/resources/libdrm_client.so (0x00007f)
\tlibssl.so.3 => not found
\tlibcrypto.so.3 => not found
\tlibcurl.so.4 => /usr/lib/libcurl.so.4 (0x00007f)
\tlibssl.so.3 => not found
`;

test('parseMissing lists each missing soname once', () => {
    assert.deepEqual(parseMissing(LDD), ['libssl.so.3', 'libcrypto.so.3']);
    assert.deepEqual(parseMissing('\tlibc.so.6 => /lib/libc.so.6 (0x1)\n'), []);
    assert.deepEqual(parseMissing(''), []);
});

test('describeMissing names the libraries and suggests packages for the distribution family', () => {
    const miss = ['libssl.so.3', 'libvlc.so.5'];
    assert.equal(describeMissing([], 'ID=ubuntu'), '');
    const deb = describeMissing(miss, 'ID=ubuntu\nID_LIKE=debian');
    assert.match(deb, /libssl\.so\.3, libvlc\.so\.5/);
    assert.match(deb, /OpenSSL 3, VLC/);
    assert.match(deb, /apt install libssl3t64/);
    assert.match(describeMissing(miss, 'ID=fedora'), /openssl3-libs/);
    assert.match(describeMissing(miss, 'ID=arch'), /OpenSSL 3 compatibility/);
    assert.match(describeMissing(miss, ''), /package manager/);
});

test('missingEngineLibs reads ldd output, and says nothing when ldd cannot run', () => {
    const seen = [];
    const ok = missingEngineLibs('/x/engine', { A: '1' }, (cmd, args, opts) => { seen.push([cmd, args, opts.env.A]); return { stdout: LDD }; });
    assert.deepEqual(ok, ['libssl.so.3', 'libcrypto.so.3']);
    assert.deepEqual(seen[0].slice(0, 2), ['ldd', ['/x/engine']]);
    assert.equal(seen[0][2], '1');
    assert.deepEqual(missingEngineLibs('/x', {}, () => ({ error: new Error('ENOENT') })), []);
    assert.deepEqual(missingEngineLibs('/x', {}, () => { throw new Error('boom'); }), []);
    assert.deepEqual(missingEngineLibs('/x', {}, () => ({ stdout: null })), []);
});

import { needsSslFallback, resolveEngineLibs } from '../runtime-deps.mjs';
import { engineLibEnv } from '../platform.mjs';

test('the shipped OpenSSL 3 is tried only when OpenSSL 3 is what is missing, and only kept when it helps', () => {
    assert.equal(needsSslFallback(['libssl.so.3']), true);
    assert.equal(needsSslFallback(['libcurl.so.4']), false);
    const calls = [];
    const envFor = d => ({ FALLBACK: d });
    // Nothing missing: no second look, no fallback.
    let r = resolveEngineLibs('/e', envFor, '/fb', (e, env) => { calls.push(env.FALLBACK); return []; });
    assert.deepEqual([r, calls], [{ missing: [], useFallback: false }, ['']]);
    // OpenSSL 3 missing and the fallback fixes it.
    calls.length = 0;
    r = resolveEngineLibs('/e', envFor, '/fb', (e, env) => { calls.push(env.FALLBACK); return env.FALLBACK ? [] : ['libssl.so.3', 'libcrypto.so.3']; });
    assert.deepEqual([r, calls], [{ missing: [], useFallback: true }, ['', '/fb']]);
    // The fallback does not help (libcurl is missing too): the report names what is still missing, without the fallback.
    r = resolveEngineLibs('/e', envFor, '/fb', (e, env) => env.FALLBACK ? ['libcurl.so.4'] : ['libssl.so.3', 'libcurl.so.4']);
    assert.deepEqual(r, { missing: ['libcurl.so.4'], useFallback: true });
    // No fallback shipped, or something other than OpenSSL 3 missing: a single look.
    calls.length = 0;
    r = resolveEngineLibs('/e', envFor, '', (_e, _env) => { calls.push(1); return ['libssl.so.3']; });
    assert.deepEqual([r, calls.length], [{ missing: ['libssl.so.3'], useFallback: false }, 1]);
    calls.length = 0;
    r = resolveEngineLibs('/e', envFor, '/fb', () => { calls.push(1); return ['libvlc.so.5']; });
    assert.deepEqual([r.useFallback, calls.length], [false, 1]);
});

test('engineLibEnv adds the OpenSSL fallback directory to the library path only when given, after the bundled VLC', () => {
    const base = { plat: 'linux', env: {}, vlcDir: '/r/vlc', ffDir: '/r/ffmpeg', resDir: '/r', hasVlc: true, hasFfmpeg: false };
    assert.equal(engineLibEnv(base).LD_LIBRARY_PATH, '/r/vlc:/r/ffmpeg/lib');
    assert.equal(engineLibEnv({ ...base, sslFallbackDir: '/r/openssl-fallback' }).LD_LIBRARY_PATH, '/r/vlc:/r/ffmpeg/lib:/r/openssl-fallback');
    // Without a bundled VLC the fallback still goes on the path, and VLC_PLUGIN_PATH is not set.
    const noVlc = engineLibEnv({ ...base, hasVlc: false, sslFallbackDir: '/r/openssl-fallback' });
    assert.deepEqual([noVlc.LD_LIBRARY_PATH, noVlc.VLC_PLUGIN_PATH], ['/r/openssl-fallback', undefined]);
    // Windows ignores it.
    assert.equal(engineLibEnv({ ...base, plat: 'win32', sslFallbackDir: '/x' }).LD_LIBRARY_PATH, undefined);
});
