// The system summary that can go into a bug report. Strict allowlist: every field is picked by name from the
// inputs and validated by shape; nothing is copied through. No account or email, media URL, local path,
// environment variable, prefs file or auth state beyond "ready"/"absent". The caller hands in plain values
// (and the engine's /api/v1/diagnostics body); this module never reads the environment or the filesystem
// except readBuildInfo, which reads one JSON file.

import { readFileSync } from 'node:fs';
import path from 'node:path';

export const FORMAT_VERSION = 1;
export const CHANNELS = ['nightly', 'release', 'dev', 'unknown'];
export const INSTALL_KINDS = ['appimage', 'flatpak', 'run-installer', 'system-package', 'windows-installer', 'portable', 'dev', 'unknown'];

const str = (max, re) => (v) => (typeof v === 'string' && v.length > 0 && v.length <= max && (!re || re.test(v)) ? v : undefined);
const bool = (v) => (typeof v === 'boolean' ? v : undefined);
const int = (v) => (Number.isSafeInteger(v) && v >= 0 ? v : undefined);
const oneOf = (list) => (v) => (list.includes(v) ? v : undefined);
// Versions and identifiers: letters, digits and a few separators. A path or URL never passes.
const IDENT = /^[A-Za-z0-9][A-Za-z0-9._+~ -]*$/;
const ident = (max = 64) => str(max, IDENT);

function pick(src, spec) {
    const out = {};
    if (!src || typeof src !== 'object') return out;
    for (const [key, check] of Object.entries(spec)) {
        const v = check(src[key]);
        if (v !== undefined) out[key] = v;
    }
    return out;
}

const SPEC = {
    build: { version: ident(32), channel: oneOf(CHANNELS), commit: str(40, /^[0-9a-f]{7,40}$/), dirty: bool },
    system: { platform: oneOf(['linux', 'win32', 'darwin']), arch: ident(16), kernel: ident(48), desktop: ident(48), sessionType: oneOf(['x11', 'wayland', 'tty', 'unspecified']) },
    versions: { electron: ident(24), chromium: ident(24), node: ident(24) },
    gpu: { vendor: ident(48), driver: ident(64) },
    playbackPrefs: { audioQuality: ident(16), crossfade: bool, gapless: bool, normalizeVolume: bool, cacheEnabled: bool, cacheLimitMB: int },
};

const ENGINE_CAPS = ['musicVideo', 'downloads', 'lyrics', 'drm', 'vlc', 'lossless', 'hiRes', 'atmos'];

function pickEngine(engine) {
    if (!engine || typeof engine !== 'object' || engine.schemaVersion !== 1) return undefined;
    const out = { schemaVersion: 1 };
    out.runtime = pick(engine.runtime, { goVersion: ident(24), os: ident(16), arch: ident(16) });
    const caps = {};
    for (const k of ENGINE_CAPS) if (typeof engine.capabilities?.[k] === 'boolean') caps[k] = engine.capabilities[k];
    out.capabilities = caps;
    if (engine.drm) out.drm = pick(engine.drm, { process: ident(24), fairplay: ident(24), session: ident(24) });
    if (engine.cache) out.cache = pick(engine.cache, { bytes: int, count: int, limitBytes: int, ttlDays: int });
    if (engine.ffmpeg) {
        const enc = {};
        for (const k of ['aac', 'flac', 'libx264']) if (typeof engine.ffmpeg.encoders?.[k] === 'boolean') enc[k] = engine.ffmpeg.encoders[k];
        out.ffmpeg = { ...pick(engine.ffmpeg, { version: ident(32) }), encoders: enc };
    }
    return out;
}

/** @returns {object} an allowlisted, JSON-safe summary. */
export function collectDiagnostics(input = {}) {
    const d = { formatVersion: FORMAT_VERSION };
    d.build = pick(input.build, SPEC.build);
    d.system = pick(input.system, SPEC.system);
    d.versions = pick(input.versions, SPEC.versions);
    d.gpu = pick(input.gpu, SPEC.gpu);
    d.installKind = oneOf(INSTALL_KINDS)(input.installKind) ?? 'unknown';
    d.session = input.session === 'ready' ? 'ready' : 'absent';
    d.playbackPrefs = pick(input.playbackPrefs, SPEC.playbackPrefs);
    const engine = pickEngine(input.engine);
    d.engine = engine ?? { available: false };
    return d;
}

function flatten(prefix, value, out) {
    if (value && typeof value === 'object') {
        for (const [k, v] of Object.entries(value)) flatten(prefix ? `${prefix}.${k}` : k, v, out);
    } else out.push(`${prefix}: ${value}`);
}

/** The text block pasted into the GitHub form. Starts with the marker the tracker looks for. */
export function formatDiagnostics(d) {
    const lines = [];
    flatten('', d, lines);
    // formatVersion first, the headline keys next, the rest in a stable order.
    const head = ['formatVersion', 'build.version', 'build.channel', 'system.platform', 'system.arch', 'installKind'];
    const rank = (l) => { const i = head.findIndex((h) => l.startsWith(h + ':')); return i < 0 ? head.length : i; };
    lines.sort((a, b) => rank(a) - rank(b));
    return ['Adam diagnostics v1', ...lines].join('\n') + '\n';
}

/** Enum only: which way Adam was installed. Reads the hints it is given, reports none of them. */
export function installKind({ platform, packaged, env = {}, execPath = '' }) {
    if (!packaged) return 'dev';
    if (platform === 'win32') return env.PORTABLE_EXECUTABLE_DIR ? 'portable' : 'windows-installer';
    if (env.FLATPAK_ID) return 'flatpak';
    if (env.APPIMAGE) return 'appimage';
    if (/^\/(usr|opt)\//.test(execPath)) return 'system-package';
    if (/\.run(\/|$)/.test(execPath) || /\/\.?adam(\/|$)/.test(execPath)) return 'run-installer';
    return 'unknown';
}

/**
 * Reads build-info.json (written by scripts/stamp-build.sh). `dev` when not packaged; `unknown` when the
 * file is absent or malformed. The commit is the HEAD at build time: source provenance, not a claim about
 * the binary.
 */
export function readBuildInfo(dir, { packaged, version } = {}) {
    const info = { version, channel: packaged ? 'unknown' : 'dev', commit: undefined, dirty: undefined };
    let raw;
    try { raw = JSON.parse(readFileSync(path.join(dir, 'build-info.json'), 'utf8')); } catch { return info; }
    if (!raw || raw.schema !== 1) return info;
    if (typeof raw.version === 'string') info.version = raw.version;
    if (packaged && CHANNELS.includes(raw.channel) && raw.channel !== 'dev') info.channel = raw.channel;
    if (typeof raw.commit === 'string' && /^[0-9a-f]{7,40}$/.test(raw.commit)) info.commit = raw.commit;
    if (typeof raw.dirty === 'boolean') info.dirty = raw.dirty;
    return info;
}
