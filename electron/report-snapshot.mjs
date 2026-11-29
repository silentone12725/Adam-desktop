// The immutable, reviewed payload of a bug report: what the user sees on the Review screen is exactly what is
// exported. Pure apart from the random id and clock, which are injectable.
//
// payload      = the sections in a fixed order, canonical UTF-8, LF newlines, each as "## <name>\n<text>\n"
// payloadSha256 = SHA-256 of the payload bytes only (the header is outside the hash, so it is not circular)
// bundle file  = header + a fixed separator line + payload
//
// A payload line that equals the separator, starts with "## " or starts with a backslash is escaped with a
// leading backslash, so neither a section heading nor the separator can occur inside a section's text and
// the boundaries are unambiguous. unescapeLine reverses it.

import crypto from 'node:crypto';
import { sanitize } from './sanitize.mjs';

export const FORMAT_VERSION = 1;
export const SEPARATOR = '-----BEGIN ADAM REPORT PAYLOAD-----';
export const SECTION_ORDER = Object.freeze(['summary', 'steps', 'expected', 'actual', 'diagnostics', 'logs']);
export const LIMITS = Object.freeze({
    FIELD: 4 * 1024,            // each description field, UTF-8 bytes after redaction
    DIAGNOSTICS: 64 * 1024,
    LOGS: 1024 * 1024,
    BUNDLE: 2 * 1024 * 1024,
});
const LIMIT_OF = { summary: LIMITS.FIELD, steps: LIMITS.FIELD, expected: LIMITS.FIELD, actual: LIMITS.FIELD, diagnostics: LIMITS.DIAGNOSTICS, logs: LIMITS.LOGS };

export const PUBLIC_WARNING = 'This file may be attached to a public GitHub issue. Review it first: sanitizing is best-effort and does not guarantee anonymity.';

export class SnapshotError extends Error {
    constructor(code, message) {
        super(message);
        this.name = 'SnapshotError';
        this.code = code;
    }
}

const byteLength = (s) => Buffer.byteLength(s, 'utf8');

/** Canonical text: well-formed UTF-16, NFC, LF newlines, no NUL, no trailing newline run. */
export function canonicalize(text) {
    return String(text).toWellFormed().normalize('NFC').replace(/\r\n?/g, '\n').replace(/\0/g, '').replace(/\n+$/, '');
}

const needsEscape = (line) => line === SEPARATOR || line.startsWith('## ') || line.startsWith('\\');
export const escapeLine = (line) => (needsEscape(line) ? '\\' + line : line);
export const unescapeLine = (line) => (line.startsWith('\\') ? line.slice(1) : line);

export function buildPayload(sections) {
    let out = '';
    for (const name of SECTION_ORDER) {
        if (!Object.hasOwn(sections, name)) continue;
        const body = canonicalize(sections[name]);
        out += `## ${name}\n`;
        if (body !== '') out += body.split('\n').map(escapeLine).join('\n') + '\n';
    }
    return out;
}

/** Splits a payload back into sections (the inverse of buildPayload for canonical input). */
export function parsePayload(payload) {
    const sections = {};
    let cur = null;
    for (const line of payload.split('\n').slice(0, -1)) {
        if (line.startsWith('## ')) {
            cur = line.slice(3);
            sections[cur] = [];
        } else if (cur) sections[cur].push(unescapeLine(line));
    }
    return Object.fromEntries(Object.entries(sections).map(([k, v]) => [k, v.join('\n')]));
}

export const sha256Hex = (payload) => crypto.createHash('sha256').update(payload, 'utf8').digest('hex');

/**
 * Sanitizes every section and freezes the result.
 * @param {Record<string, string>} input only names in SECTION_ORDER; anything else is refused
 * @param {{sanitizeOptions?: object, now?: () => Date, id?: string}} [opts]
 * @throws {SnapshotError} unknown section, field/bundle too large, or the sanitizer failed (fail closed)
 */
export function createSnapshot(input, { sanitizeOptions = {}, now = () => new Date(), id = crypto.randomBytes(8).toString('hex') } = {}) {
    for (const name of Object.keys(input)) {
        if (!SECTION_ORDER.includes(name)) throw new SnapshotError('unknown-section', `unknown section "${name}"`);
        if (typeof input[name] !== 'string') throw new SnapshotError('bad-section', `section "${name}" must be a string`);
    }
    const clean = {};
    const counts = {};
    let redactions = 0;
    for (const name of SECTION_ORDER) {
        if (!Object.hasOwn(input, name)) continue;
        let result;
        try {
            result = sanitize(canonicalize(input[name]), sanitizeOptions);
        } catch (e) {
            throw new SnapshotError('sanitizer-failed', `sanitizer failed on "${name}"; nothing was exported: ${e.message}`);
        }
        const text = canonicalize(result.text);
        if (byteLength(text) > LIMIT_OF[name]) throw new SnapshotError('too-large', `section "${name}" is over ${LIMIT_OF[name]} bytes`);
        clean[name] = text;
        redactions += result.redactions;
        for (const [k, v] of Object.entries(result.counts)) if (k !== 'droppedLines') counts[k] = (counts[k] || 0) + v;
    }
    const payload = buildPayload(clean);
    const snapshot = Object.freeze({
        snapshotId: id,
        createdAt: now().toISOString(),
        sections: Object.freeze(Object.keys(clean)),
        payload,
        payloadSha256: sha256Hex(payload),
        redactions,
        counts: Object.freeze(counts),
    });
    serializeBundle(snapshot); // enforces the bundle size limit now, not at export time
    return snapshot;
}

export function serializeBundle(snapshot) {
    const header = [
        'Adam bug report bundle',
        `formatVersion: ${FORMAT_VERSION}`,
        `snapshotId: ${snapshot.snapshotId}`,
        `createdAt: ${snapshot.createdAt}`,
        `payloadSha256: ${snapshot.payloadSha256}`,
        `WARNING: ${PUBLIC_WARNING}`,
        SEPARATOR,
    ].join('\n') + '\n';
    const bundle = header + snapshot.payload;
    if (byteLength(bundle) > LIMITS.BUNDLE) throw new SnapshotError('too-large', `bundle is over ${LIMITS.BUNDLE} bytes`);
    return bundle;
}

/** Reads an exported file back: the first separator line starts the payload; the hash is recomputed. */
export function parseBundle(text) {
    const marker = `\n${SEPARATOR}\n`;
    const at = text.indexOf(marker);
    if (at < 0) throw new SnapshotError('bad-bundle', 'no payload separator');
    const header = {};
    for (const line of text.slice(0, at).split('\n').slice(1)) {
        const m = /^([A-Za-z0-9]+): (.*)$/.exec(line);
        if (m) header[m[1]] = m[2];
    }
    const payload = text.slice(at + marker.length);
    const actual = sha256Hex(payload);
    return { header, payload, sections: parsePayload(payload), payloadSha256: actual, valid: header.payloadSha256 === actual };
}
