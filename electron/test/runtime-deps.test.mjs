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
