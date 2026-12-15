import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('../../scripts/fetch-fairplay-libs.sh', import.meta.url));

test('the shell downloader parses and verifies libraries independently of the desktop locale', { skip: process.platform === 'win32' }, async t => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-fairplay-locale-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const bin = path.join(dir, 'bin');
    const stubs = path.join(dir, 'stubs');
    const dest = path.join(dir, 'libraries');
    mkdirSync(bin);
    mkdirSync(stubs);
    const payload = Buffer.from('test library');
    const hash = createHash('sha256').update(payload).digest('hex');
    writeFileSync(path.join(dir, 'payload'), payload);
    writeFileSync(path.join(dir, 'lock'), `source https://libraries.invalid/pinned\n${hash}  libCoreFP.so\n${hash}  libc++_shared.so\n`);
    for (const name of ['libandroid.so', 'libOpenSLES.so', 'libdl.so']) writeFileSync(path.join(stubs, name), 'stub');
    writeFileSync(path.join(bin, 'curl'), `#!/bin/sh
[ "$LC_ALL" = C ] || exit 1
while [ "$#" -gt 0 ]; do
    if [ "$1" = -o ]; then
        shift
        cp "$ADAM_TEST_PAYLOAD" "$1"
        printf '%s\\n' "$LC_ALL" >> "$ADAM_TEST_DOWNLOADS"
        exit "$ADAM_TEST_CURL_STATUS"
    fi
    shift
done
exit 1
`, { mode: 0o755 });
    const args = [script, '--lock', path.join(dir, 'lock'), '--dest', dest, '--stubs', stubs];
    const env = {
        ...process.env,
        PATH: bin + path.delimiter + process.env.PATH,
        LANG: 'tr_TR.UTF-8', LC_ALL: 'tr_TR.UTF-8',
        ADAM_TEST_CURL_STATUS: '0',
        ADAM_TEST_PAYLOAD: path.join(dir, 'payload'),
        ADAM_TEST_DOWNLOADS: path.join(dir, 'downloads'),
    };
    const first = spawnSync('sh', args, { env, encoding: 'utf8' });
    assert.equal(first.status, 0, first.stderr);
    for (const name of ['libCoreFP.so', 'libc++_shared.so']) assert.deepEqual(readFileSync(path.join(dest, name)), payload);
    assert.equal(readFileSync(env.ADAM_TEST_DOWNLOADS, 'utf8'), 'C\nC\n');
    const second = spawnSync('sh', args, { env, encoding: 'utf8' });
    assert.equal(second.status, 0, second.stderr);
    assert.equal(readFileSync(env.ADAM_TEST_DOWNLOADS, 'utf8'), 'C\nC\n', 'verified libraries are reused');
    assert.equal(readdirSync(dest).some(name => name.endsWith('.part')), false);
    for (const [failure, status] of [['checksum mismatch', '0'], ['partial transfer', '18']]) {
        await t.test(failure, () => {
            const failedDest = path.join(dir, failure);
            writeFileSync(env.ADAM_TEST_PAYLOAD, 'truncated');
            const result = spawnSync('sh', [...args, '--dest', failedDest], {
                env: { ...env, ADAM_TEST_CURL_STATUS: status }, encoding: 'utf8',
            });
            assert.equal(result.status, 1, result.stderr);
            assert.match(result.stderr, /missing: libCoreFP.so libc\+\+_shared.so/);
            assert.deepEqual(readdirSync(failedDest).sort(), readdirSync(stubs).sort(),
                'only the local stubs survive a failed transfer');
        });
    }
});
