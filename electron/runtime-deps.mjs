// A missing system library (OpenSSL 3, libcurl, libvlc) makes the engine exit before it can say anything, and the page then
// only reports "Failed to fetch". The engine is checked with ldd before it is started, so the person is told which library
// is missing and what usually provides it.
import { spawnSync } from 'node:child_process';

// Sonames from the "name => not found" lines of ldd output.
export function parseMissing(lddOutput) {
    const out = [];
    for (const line of String(lddOutput).split('\n')) {
        const m = /^\s*(\S+)\s+=>\s+not found\s*$/.exec(line);
        if (m && !out.includes(m[1])) out.push(m[1]);
    }
    return out;
}

const WHAT = [
    [/^lib(ssl|crypto)\.so\.3$/, 'OpenSSL 3'],
    [/^lib(ssl|crypto)\.so\./, 'OpenSSL'],
    [/^libcurl\.so/, 'libcurl'],
    [/^libvlc(core)?\.so/, 'VLC (libvlc)'],
];

// The text shown to the person: what is missing and how to get it, by the distribution family in /etc/os-release.
export function describeMissing(missing, osRelease = '') {
    if (!missing.length) return '';
    const names = [...new Set(missing.map(s => (WHAT.find(([re]) => re.test(s)) || [null, s])[1]))];
    const id = (/^ID=(.*)$/m.exec(osRelease)?.[1] || '').replace(/"/g, '');
    const like = (/^ID_LIKE=(.*)$/m.exec(osRelease)?.[1] || '').replace(/"/g, '');
    const family = `${id} ${like}`;
    let how = 'Install the packages that provide them with your package manager.';
    if (/debian|ubuntu/.test(family)) how = 'On Debian and Ubuntu: sudo apt install libssl3t64 libcurl4t64 libvlc5 (libssl3 and libcurl4 before Ubuntu 24.04).';
    else if (/fedora|rhel|centos/.test(family)) how = 'On Fedora: sudo dnf install openssl-libs libcurl vlc-libs. If your release has moved to OpenSSL 4, also install its OpenSSL 3 compatibility package (openssl3-libs).';
    else if (/arch/.test(family)) how = 'On Arch: install vlc and curl; if your OpenSSL is version 4, also an OpenSSL 3 compatibility package.';
    return `Adam cannot start its playback engine because these system libraries are missing: ${missing.join(', ')} (${names.join(', ')}).\n\n${how}`;
}

// Runs ldd on the engine with the environment it will start with. [] when everything resolves, or when ldd is not usable.
export function missingEngineLibs(enginePath, env = process.env, run = spawnSync) {
    try {
        const r = run('ldd', [enginePath], { env, encoding: 'utf8', timeout: 8000 });
        if (r.error || typeof r.stdout !== 'string') return [];
        return parseMissing(r.stdout);
    } catch { return []; }
}

// Whether the missing libraries are OpenSSL 3 (which the shipped fallback can stand in for).
export const needsSslFallback = (missing) => missing.some(s => /^lib(ssl|crypto)\.so\.3$/.test(s));

// Without a fallback: [] = nothing missing. With one the engine is checked twice: as it is, and, when only OpenSSL 3 is
// missing, with the shipped OpenSSL 3 on the library path. { missing, useFallback }: the libraries still missing after the
// best attempt, and whether the fallback directory has to be on the path to get there.
export function resolveEngineLibs(enginePath, makeEnv, fallbackDir, check = missingEngineLibs) {
    const first = check(enginePath, makeEnv(''));
    if (!first.length || !fallbackDir || !needsSslFallback(first)) return { missing: first, useFallback: false };
    const second = check(enginePath, makeEnv(fallbackDir));
    return second.length < first.length ? { missing: second, useFallback: true } : { missing: first, useFallback: false };
}
