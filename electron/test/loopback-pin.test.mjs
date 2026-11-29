import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createLoopbackPin, fingerprintOfPem, readFingerprintFile, readPemFile, FINGERPRINT_FILE, PEM_FILE } from '../loopback-pin.mjs';

function makeCert() {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-pin-'));
    try {
        execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-days', '2',
            '-subj', '/CN=test', '-keyout', path.join(dir, 'k.pem'), '-out', path.join(dir, 'c.pem')], { stdio: 'ignore' });
        const pem = execFileSync('cat', [path.join(dir, 'c.pem')], { encoding: 'utf8' });
        const fp = execFileSync('openssl', ['x509', '-in', path.join(dir, 'c.pem'), '-noout', '-fingerprint', '-sha256'], { encoding: 'utf8' })
            .split('=')[1].trim().replace(/:/g, '').toLowerCase();
        return { pem, fp };
    } finally { rmSync(dir, { recursive: true, force: true }); }
}

const A = makeCert();
const B = makeCert();
const noWait = async () => {};

test('the fingerprint of a PEM is the lowercase hex SHA-256 of its DER, as the engine writes it', () => {
    assert.equal(fingerprintOfPem(A.pem), A.fp);
    assert.notEqual(A.fp, B.fp);
    assert.equal(fingerprintOfPem('not a certificate'), null);
    assert.equal(fingerprintOfPem(undefined), null);
});

test('only the pinned certificate is accepted', async () => {
    const pin = createLoopbackPin({ readFingerprint: () => A.fp, readPem: () => A.pem, wait: noWait });
    assert.equal(await pin.accepts(A.pem), true);
    assert.equal(await pin.accepts(B.pem), false, 'another certificate on the loopback interface');
    assert.equal(await pin.accepts('garbage'), false);
    assert.equal(await pin.accepts(undefined), false);
});

test('after an engine restart the new fingerprint is picked up with one re-read', async () => {
    let published = A.fp;
    let reads = 0;
    const pin = createLoopbackPin({ readFingerprint: () => { reads++; return published; }, readPem: () => A.pem, wait: noWait });
    assert.equal(await pin.accepts(A.pem), true);
    published = B.fp;
    assert.equal(await pin.accepts(B.pem), true);
    assert.equal(await pin.accepts(A.pem), false, 'the old certificate is no longer the engine\'s');
    assert.ok(reads <= 4);
});

test('with nothing published yet it waits briefly, then accepts the certificate once it appears', async () => {
    let calls = 0;
    const pin = createLoopbackPin({ readFingerprint: () => (++calls > 3 ? A.fp : null), readPem: () => null, wait: noWait });
    assert.equal(await pin.accepts(A.pem), true);
    assert.equal(calls, 4);
});

test('with nothing ever published, the certificate is refused, never trusted by default', async () => {
    let waited = 0;
    const pin = createLoopbackPin({ readFingerprint: () => null, readPem: () => null, retries: 5, delayMs: 7, wait: async (ms) => { waited += ms; } });
    assert.equal(await pin.accepts(A.pem), false);
    assert.equal(waited, 5 * 7);
    assert.equal(await pin.pem(), null);
});

test('the PEM is read fresh on every call', async () => {
    let pem = A.pem;
    const pin = createLoopbackPin({ readFingerprint: () => A.fp, readPem: () => pem, wait: noWait });
    assert.equal(await pin.pem(), A.pem);
    pem = B.pem;
    assert.equal(await pin.pem(), B.pem);
});

test('the files the engine writes are read, and malformed ones are ignored', () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'adam-pin-files-'));
    try {
        assert.equal(readFingerprintFile(dir), null);
        assert.equal(readPemFile(dir), null);
        writeFileSync(path.join(dir, FINGERPRINT_FILE), A.fp + '\n');
        writeFileSync(path.join(dir, PEM_FILE), A.pem);
        assert.equal(readFingerprintFile(dir), A.fp);
        assert.equal(readPemFile(dir), A.pem);
        writeFileSync(path.join(dir, FINGERPRINT_FILE), 'zz');
        writeFileSync(path.join(dir, PEM_FILE), 'zz');
        assert.equal(readFingerprintFile(dir), null);
        assert.equal(readPemFile(dir), null);
    } finally { rmSync(dir, { recursive: true, force: true }); }
});
