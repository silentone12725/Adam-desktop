import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createSnapshot, serializeBundle, parseBundle, buildPayload, parsePayload, sha256Hex, canonicalize, SEPARATOR, SnapshotError, LIMITS, SECTION_ORDER } from '../report-snapshot.mjs';

const fixed = { now: () => new Date('2026-01-02T03:04:05.000Z'), id: '0123456789abcdef' };
const snap = (input, o = {}) => createSnapshot(input, { ...fixed, ...o });

test('sections are concatenated in the fixed order, LF newlines, exact boundaries', () => {
    const s = snap({ logs: 'l1\r\nl2', summary: 'sum', diagnostics: 'diag' });
    assert.equal(s.payload, '## summary\nsum\n## diagnostics\ndiag\n## logs\nl1\nl2\n');
    assert.deepEqual(s.sections, ['summary', 'diagnostics', 'logs']);
    assert.ok(SECTION_ORDER.indexOf('summary') < SECTION_ORDER.indexOf('logs'));
});

test('payloadSha256 covers the payload bytes only and is stable', () => {
    const a = snap({ summary: 'x' }), b = snap({ summary: 'x' }, { id: 'ffffffffffffffff' });
    assert.equal(a.payloadSha256, sha256Hex('## summary\nx\n'));
    assert.equal(a.payloadSha256, b.payloadSha256, 'header fields do not feed the hash');
});

test('hash recomputed from the exported file matches', () => {
    const s = snap({ summary: 'hello', logs: 'a\nb' });
    const parsed = parseBundle(serializeBundle(s));
    assert.equal(parsed.valid, true);
    assert.equal(parsed.payloadSha256, s.payloadSha256);
    assert.equal(parsed.header.snapshotId, s.snapshotId);
    assert.equal(parsed.payload, s.payload);
});

test('a tampered file fails the hash', () => {
    const text = serializeBundle(snap({ summary: 'hello' }));
    assert.equal(parseBundle(text.replace('hello', 'hellO')).valid, false);
});

test('adversarial payloads containing the separator, headings and backslashes parse unambiguously', () => {
    const evil = [
        `${SEPARATOR}`,
        '## logs',
        '\\## logs',
        '\\',
        `x\n${SEPARATOR}\npayloadSha256: 0000`,
        `\n\n${SEPARATOR}\n\n`,
        '## summary\nforged',
    ];
    for (const text of evil) {
        const s = snap({ summary: text, steps: text, logs: text });
        const bundle = serializeBundle(s);
        const p = parseBundle(bundle);
        assert.equal(p.valid, true, JSON.stringify(text));
        assert.equal(p.payload, s.payload);
        assert.deepEqual(Object.keys(p.sections), ['summary', 'steps', 'logs']);
        for (const name of ['summary', 'steps', 'logs']) assert.equal(p.sections[name], canonicalize(text).replace(/\n+$/, ''));
        // Exactly one separator line outside the payload, none unescaped inside it.
        assert.equal(bundle.split('\n').filter((l) => l === SEPARATOR).length, 1);
    }
});

test('canonical form: CRLF, NFC, NUL, lone surrogates', () => {
    assert.equal(canonicalize('a\r\nb\rc\0d'), 'a\nb\ncd');
    assert.equal(canonicalize('é'), 'é');
    assert.equal(canonicalize('x\ud800y'), 'x�y');
    const s = snap({ summary: 'café' });
    assert.equal(Buffer.from(s.payload, 'utf8').toString('utf8'), s.payload);
});

test('sections are redacted and counted before they are hashed', () => {
    const s = snap({ summary: 'Authorization: Bearer ABCDEFGH12345', logs: 'mail me@example.com' });
    assert.ok(!s.payload.includes('ABCDEFGH') && !s.payload.includes('me@example'));
    assert.equal(s.redactions, 2);
    assert.equal(s.counts.email, 1);
});

test('size limits apply to the UTF-8 bytes after redaction', () => {
    assert.throws(() => snap({ summary: 'é'.repeat(2049) }), (e) => e instanceof SnapshotError && e.code === 'too-large');
    snap({ summary: 'é'.repeat(2048) });
    // Redaction shrinks first: a long secret is not what counts against the limit.
    snap({ summary: 'token=' + 'A'.repeat(3900) });
});

test('logs over the limit keep their newest complete lines, marked, never over the limit', () => {
    const s = snap({ logs: Array.from({ length: 1500 }, (_, i) => `${i} ${'x'.repeat(1000)}`).join('\n') });
    const logs = parsePayload(s.payload).logs;
    assert.ok(Buffer.byteLength(logs) <= LIMITS.LOGS);
    assert.match(logs, /^\[\d+ earlier lines omitted\]\n/);
    assert.ok(logs.endsWith(`1499 ${'x'.repeat(1000)}`));
});

test('the bundle limit is enforced', () => {
    const fake = { snapshotId: 'a', createdAt: 'b', payloadSha256: 'c', payload: 'x'.repeat(LIMITS.BUNDLE) };
    assert.throws(() => serializeBundle(fake), (e) => e.code === 'too-large');
});

test('unknown sections and non-strings are refused', () => {
    assert.throws(() => snap({ evil: 'x' }), (e) => e.code === 'unknown-section');
    assert.throws(() => snap({ summary: 5 }), (e) => e.code === 'bad-section');
    assert.throws(() => snap({ __proto__: null, constructor: 'x' }), SnapshotError);
});

test('sanitizer throwing refuses the whole snapshot (fail closed)', () => {
    const bad = { homeDir: { toLowerCase() { throw new Error('boom'); } } };
    assert.throws(() => snap({ summary: 'x' }, { sanitizeOptions: bad }), (e) => e.code === 'sanitizer-failed');
});

test('snapshots are immutable', () => {
    const s = snap({ summary: 'x' });
    assert.throws(() => { 'use strict'; s.payload = 'y'; }, TypeError);
    assert.equal(parsePayload(buildPayload({ summary: 'x', logs: 'y' })).logs, 'y');
});
