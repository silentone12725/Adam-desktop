// Pins the engine's loopback TLS certificate. The engine generates a fresh self-signed certificate on every
// start and publishes its SHA-256 fingerprint (and the PEM) into its data directory before it answers
// handshakes (engine/cmd/tlslocal.go). The main process accepts a certificate on 127.0.0.1 only when it is that
// one: another local process listening on a loopback port cannot present it, since it does not have the key.
import crypto from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';

export const FINGERPRINT_FILE = 'loopback-cert.sha256';
export const PEM_FILE = 'loopback-cert.pem';
const HEX64 = /^[0-9a-f]{64}$/;

/** Lowercase hex SHA-256 of the DER of a PEM certificate, or null if it is not one. */
export function fingerprintOfPem(pem) {
    try { return new crypto.X509Certificate(pem).fingerprint256.replace(/:/g, '').toLowerCase(); } catch { return null; }
}

/** The fingerprint file's content, or null when absent or malformed. */
export function readFingerprintFile(dir) {
    try {
        const v = readFileSync(path.join(dir, FINGERPRINT_FILE), 'utf8').trim();
        return HEX64.test(v) ? v : null;
    } catch { return null; }
}

/** The published PEM, or null. Read on every call: the engine may have restarted. */
export function readPemFile(dir) {
    try {
        const v = readFileSync(path.join(dir, PEM_FILE), 'utf8');
        return fingerprintOfPem(v) ? v : null;
    } catch { return null; }
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * @param {object} o
 * @param {() => string|null} o.readFingerprint
 * @param {() => string|null} o.readPem
 * @param {number} [o.retries]  how many times to look again when the file is not there yet
 * @param {number} [o.delayMs]
 * @param {(ms: number) => Promise<void>} [o.wait]
 *
 * Failure mode: while the engine has not published anything yet, a handshake waits (retries × delayMs, about
 * two seconds by default) for the file; the engine writes it before it answers, so this only covers a slow
 * file system. After that the certificate is refused. A mismatch is refused after re-reading the file once
 * (the engine may have restarted since the last read). A certificate is never accepted just for being on
 * the loopback interface.
 */
export function createLoopbackPin({ readFingerprint, readPem, retries = 10, delayMs = 200, wait = sleep }) {
    let cached = null;
    return {
        /** @param {string} certPem the certificate presented in the handshake */
        async accepts(certPem) {
            const presented = fingerprintOfPem(certPem);
            if (!presented) return false;
            if (cached && cached === presented) return true;
            for (let i = 0; i <= retries; i++) {
                const fresh = readFingerprint();
                if (fresh) { cached = fresh; return fresh === presented; }
                if (i < retries) await wait(delayMs);
            }
            return false;
        },
        /** The PEM to use as the trust anchor for a Node TLS request to the engine, waiting for it like accepts. */
        async pem() {
            for (let i = 0; i <= retries; i++) {
                const pem = readPem();
                if (pem) return pem;
                if (i < retries) await wait(delayMs);
            }
            return null;
        },
    };
}
