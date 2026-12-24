// Opt-in usage telemetry: one small ping per device per day, only after the user said yes.
//
// What makes it safe to review: every field is picked by name from the inputs and validated by shape (the same
// allowlist approach as diagnostics.mjs); nothing is copied through. No account, library, listening history,
// file path, IP address or raw machine identifier is ever part of a ping. The pure functions here take plain
// values; the only I/O is readMachineId (one OS file or registry value) and the injected fetch.

import crypto from 'node:crypto';

export const SCHEMA = 1;
// Bump when the set of fields changes: a decision recorded under an older version asks again.
export const CONSENT_VERSION = 2;
export const PING_INTERVAL_MS = 24 * 60 * 60 * 1000;
export const PROBE_INTERVAL_MS = 7 * 24 * 60 * 60 * 1000;
export const PROBE_BYTES = 512 * 1024;
const ID_SALT = 'adam-telemetry-v1';

// ── Identity ────────────────────────────────────────────────────────────────

const MACHINE_ID_RE = /^[0-9a-f]{32}$/i;
const GUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * The OS install's own random id: /etc/machine-id on Linux, the registry MachineGuid on Windows. It is
 * generated once when the OS is installed, so it is the same across any number of Adam reinstalls and
 * differs between machines. Returns undefined when it cannot be read or is a placeholder.
 */
export function readMachineId({ platform, readFileSync, execFileSync }) {
    try {
        if (platform === 'linux') {
            for (const f of ['/etc/machine-id', '/var/lib/dbus/machine-id']) {
                let v;
                try { v = String(readFileSync(f, 'utf8')).trim(); } catch { continue; }
                if (MACHINE_ID_RE.test(v) && !/^0+$/.test(v)) return v.toLowerCase();
            }
        } else if (platform === 'win32') {
            const out = String(execFileSync('reg', ['query', 'HKLM\\SOFTWARE\\Microsoft\\Cryptography', '/v', 'MachineGuid'],
                { encoding: 'utf8', windowsHide: true, timeout: 5000 }));
            const m = /MachineGuid\s+REG_SZ\s+(\S+)/.exec(out);
            if (m && GUID_RE.test(m[1])) return m[1].toLowerCase();
        }
    } catch { /* unreadable: the caller falls back to a random id */ }
    return undefined;
}

const hmac = (label) => crypto.createHmac('sha256', ID_SALT).update(label).digest('hex');

/**
 * deviceId counts devices: it is the same after a reinstall of Adam and after another OS user signs in.
 * userId counts OS users on that device. Both are one-way: the raw machine id and user name are not sent.
 * Without a readable machine id a random id kept in the config folder stands in (idSource "random"), which a
 * wiped config folder would reset.
 */
export function deriveIds({ machineId, username, fallbackId }) {
    const base = machineId ? `m:${machineId}` : `r:${fallbackId}`;
    return {
        deviceId: hmac(`device:${base}`),
        userId: hmac(`user:${base}:${String(username ?? '')}`),
        idSource: machineId ? 'machine' : 'random',
    };
}

// ── GPUs ─────────────────────────────────────────────────────────────────────

const GPU_KINDS = new Set(['integrated', 'discrete']);

/**
 * The gpu section from the engine's `hardware.gpus` ([{vendor, kind}]): one vendor per kind, and `vendor` for the GPU
 * doing the work (the discrete one when there is one), which is what that field always meant. Undefined when the engine
 * reported none, so the caller can fall back to what Electron can see.
 */
export function gpuSummary(gpus) {
    if (!Array.isArray(gpus)) return undefined;
    const pick = (kind) => gpus.find((g) => g && g.kind === kind && typeof g.vendor === 'string' && g.vendor)?.vendor;
    const igpu = pick('integrated'), dgpu = pick('discrete');
    const any = gpus.find((g) => g && typeof g.vendor === 'string' && g.vendor && !GPU_KINDS.has(g.kind))?.vendor;
    const vendor = dgpu ?? igpu ?? any;
    if (!vendor) return undefined;
    const out = { vendor };
    if (igpu) out.igpu = igpu;
    if (dgpu) out.dgpu = dgpu;
    return out;
}

// ── Windows version ──────────────────────────────────────────────────────────

/**
 * "windows 11 26100" from os.release() ("10.0.26100"): the product (builds from 22000 are Windows 11) and the build
 * number, which identifies the feature update. Undefined when the release is not a Windows NT version.
 */
export function windowsVersion(release) {
    const m = /^10\.0\.(\d{4,6})$/.exec(String(release ?? ''));
    if (!m) return undefined;
    const build = Number(m[1]);
    return `windows ${build >= 22000 ? '11' : '10'} ${build}`;
}

// ── Window manager ───────────────────────────────────────────────────────────

const WM_BY_SOCKET = [['HYPRLAND_INSTANCE_SIGNATURE', 'Hyprland'], ['SWAYSOCK', 'sway'], ['NIRI_SOCKET', 'niri'], ['I3SOCK', 'i3']];
const WM_BY_DESKTOP = [['gnome', 'Mutter'], ['kde', 'KWin'], ['plasma', 'KWin'], ['xfce', 'Xfwm4'], ['cinnamon', 'Muffin'],
    ['mate', 'Marco'], ['budgie', 'Mutter'], ['cosmic', 'cosmic-comp'], ['lxqt', 'Openbox'], ['pantheon', 'Gala'], ['deepin', 'KWin']];

/**
 * Best-effort window manager / compositor name from the environment alone (nothing is executed or read from disk):
 * a compositor-specific socket variable first, then the one the desktop environment ships, then DESKTOP_SESSION.
 * Linux only; undefined when nothing identifies it.
 */
export function detectWm(env = {}, platform = 'linux') {
    if (platform !== 'linux') return undefined;
    for (const [key, name] of WM_BY_SOCKET) if (env[key]) return name;
    const desktop = String(env.XDG_CURRENT_DESKTOP ?? '').toLowerCase();
    const hit = WM_BY_DESKTOP.find(([d]) => desktop.includes(d));
    if (hit) return hit[1];
    const session = String(env.DESKTOP_SESSION ?? '').trim();
    return /^[A-Za-z0-9][A-Za-z0-9._+~ :-]{0,47}$/.test(session) ? session : undefined;
}

// ── Blur path ────────────────────────────────────────────────────────────────

/** Which window-blur implementation is in effect. Same order of precedence as the window setup in main.mjs. */
export function blurPath({ platform, hyprland, kde, wayland, desktop = '', softBlur, acrylicKind } = {}) {
    if (hyprland) return 'hyprland-wallpaper';
    if (acrylicKind) return acrylicKind === 'composition' ? 'acrylic-system' : 'acrylic-accent';
    if (platform === 'linux') {
        if (String(desktop).toLowerCase().includes('gnome')) return 'gnome-wallpaper';
        if (softBlur) return 'screenshot';
        if (kde) return wayland ? 'kde-wayland' : 'kde-native';
    }
    return 'none';
}

// ── Settings in use ──────────────────────────────────────────────────────────

const onOff = (v) => (typeof v === 'boolean' ? (v ? 'on' : 'off') : undefined);
const word = (v) => (typeof v === 'string' && /^[A-Za-z0-9][A-Za-z0-9._-]{0,23}$/.test(v) ? v : undefined);

/**
 * The few settings that tell us what to optimize, reduced to on/off, a named choice or a coarse bucket. Only settings
 * the person made in Adam's own Settings; no paths, names, templates or numbers that could identify them.
 */
export function configSummary(prefs = {}, platform = 'linux', blurInputs = undefined, flags = {}) {
    const p = prefs ?? {};
    const level = (n, lo, hi) => (typeof n !== 'number' || !Number.isFinite(n) ? undefined : n <= lo ? 'low' : n <= hi ? 'mid' : 'high');
    const blur = typeof p.bgBlur === 'number' && Number.isFinite(p.bgBlur) ? (p.bgBlur <= 0 ? 'off' : level(p.bgBlur, 10, 25)) : undefined;
    const op = typeof p.glassOpacity === 'number' ? (p.glassOpacity > 1 ? p.glassOpacity / 100 : p.glassOpacity) : undefined;
    const zoom = typeof p.zoomFactor === 'number' ? (p.zoomFactor < 100 ? 'smaller' : p.zoomFactor > 100 ? 'larger' : 'default') : undefined;
    const out = {
        blur, glassOpacity: level(op, 0.33, 0.66), zoom,
        crossfadeLength: level(p['crossfade-sec'], 4, 8), cacheSize: level(p.persistLimitMB, 1024, 8192), cacheTtl: level(p.persistTTLDays, 7, 30),
        acrylic: platform === 'win32' ? word(p.winAcrylic?.material) : undefined,
        blurPath: blurInputs ? blurPath({ platform, ...blurInputs }) : undefined,
    };
    for (const [k, pref] of Object.entries(CONFIG_BOOLS)) out[k] = onOff(p[pref]);
    for (const [k, pref] of Object.entries(CONFIG_WORDS)) out[k] = word(typeof p[pref] === 'number' ? String(p[pref]) : p[pref]);
    for (const k of CONFIG_FLAGS) out[k] = onOff(flags?.[k]);
    return out;
}

// ── Coarse buckets ───────────────────────────────────────────────────────────

const RAM_BUCKETS = [4, 8, 16, 32, 64];
export function ramBucket(bytes) {
    if (!Number.isFinite(bytes) || bytes <= 0) return undefined;
    const gb = bytes / 2 ** 30;
    const hit = RAM_BUCKETS.find((b) => gb <= b + 0.5);
    return hit ? String(hit) : '64+';
}

export function bandwidthBucket(mbps) {
    if (!Number.isFinite(mbps) || mbps <= 0) return undefined;
    if (mbps < 5) return '<5';
    if (mbps < 25) return '5-25';
    if (mbps < 100) return '25-100';
    if (mbps < 500) return '100-500';
    return '500+';
}

// ── Proof of work ────────────────────────────────────────────────────────────
// The collector hands out a stateless challenge and asks for a small hashcash-style proof before it writes anything:
// SHA-256(challenge ":" deviceId ":" counter) must start with `bits` zero bits. The device id is part of the hash, so the
// work is per device. 18 bits is about a quarter of a million hashes (a fraction of a second); the collector can raise it.
export const POW_MIN_BITS = 8;
export const POW_MAX_BITS = 24;           // the app refuses a collector that asks for more than this
const POW_CHALLENGE_RE = /^\d{9,12}\.\d{1,2}\.[0-9a-f]{32}\.[0-9a-f]{64}$/;

export function leadingZeroBits(bytes) {
    let bits = 0;
    for (const b of bytes) {
        if (b === 0) { bits += 8; continue; }
        bits += Math.clz32(b) - 24;
        break;
    }
    return bits;
}

/**
 * Finds a counter that meets `bits`. Works in short slices and yields between them, so the Electron main process is
 * never blocked for more than a few milliseconds at a time. Returns null when the budget runs out.
 */
export async function solvePow({ challenge, deviceId, bits, maxMs = 60_000, slice = 250, now = () => Date.now(), yieldTurn = () => new Promise((r) => setImmediate(r)) }) {
    if (!Number.isInteger(bits) || bits < POW_MIN_BITS || bits > POW_MAX_BITS) return null;
    const started = now();
    for (let counter = 0; ; counter += slice) {
        for (let i = 0; i < slice; i++) {
            const digest = crypto.createHash('sha256').update(`${challenge}:${deviceId}:${counter + i}`).digest();
            if (leadingZeroBits(digest) >= bits) return counter + i;
        }
        if (now() - started > maxMs) return null;
        await yieldTurn();
    }
}

/** Accepts only a challenge of the expected shape with a sane difficulty; anything else is treated as no challenge. */
export function parseChallenge(body) {
    if (!body || typeof body !== 'object') return null;
    const { challenge, bits } = body;
    if (typeof challenge !== 'string' || !POW_CHALLENGE_RE.test(challenge)) return null;
    if (!Number.isInteger(bits) || bits < POW_MIN_BITS || bits > POW_MAX_BITS) return null;
    return { challenge, bits };
}

// ── Ping ─────────────────────────────────────────────────────────────────────

const str = (max, re) => (v) => (typeof v === 'string' && v.length > 0 && v.length <= max && (!re || re.test(v)) ? v : undefined);
const oneOf = (list) => (v) => (list.includes(v) ? v : undefined);
const int = (max) => (v) => (Number.isSafeInteger(v) && v >= 0 && v <= max ? v : undefined);
const num = (min, max) => (v) => (typeof v === 'number' && Number.isFinite(v) && v >= min && v <= max ? Math.round(v * 100) / 100 : undefined);
const IDENT = /^[A-Za-z0-9][A-Za-z0-9._+~ -]*$/;
const ident = (max = 64) => str(max, IDENT);
const hex64 = str(64, /^[0-9a-f]{64}$/);
const printable = (max) => str(max, /^[\x20-\x7E]+$/);

// Settings in use. Each is reduced to on/off, a named choice or a coarse level, so nothing that identifies a person
// (paths, file-name templates, tokens, custom CSS) can be reported. `from` is the preference key, or a flag the caller
// derives from the encrypted store (only whether something is on or connected, never its value).
const CONFIG_BOOLS = {
    lossless: 'lossless-enabled', artTheme: 'artTheme', launchAtLogin: 'launchAtLogin', explicit: 'explicit-enabled', clean: 'clean-enabled',
    adm: 'adm-enabled', sing: 'sing-enabled', convertFlac: 'convert-to-flac', dlFfmpeg: 'dl-ffmpeg-enabled', dlMotionArt: 'dl-motion-art',
    dlEmbedArt: 'dl-embed-art', dlLyrics: 'dl-lyrics', dlTimedLyrics: 'dl-timed-lyrics', hideRadio: 'hideRadio', hideUpsell: 'hideUpsell',
    hidePreviewBadge: 'hidePreviewBadge', reduceMotion: 'reduceMotion', retryOnFail: 'retry-on-fail', preserveGapless: 'xf-preserve-gapless',
    crossfadeStation: 'xf-station', songinfoPlaylist: 'use-songinfo-for-playlist', signedIn: 'signedIn',
};
const CONFIG_WORDS = { quality: 'streaming-quality', crossfade: 'crossfade-mode', theme: 'themeMode', dlQuality: 'dl-quality', dlMvQuality: 'dl-mv-quality', lyricsType: 'lyrics-type', dlArtSize: 'dl-artwork-size' };
// Flags read from the encrypted store by the caller, already reduced to booleans.
export const CONFIG_FLAGS = ['discord', 'history', 'hotkeys', 'resume', 'soundCheck', 'lastfm', 'listenbrainz'];
const BLUR_PATHS = ['hyprland-wallpaper', 'acrylic-system', 'acrylic-accent', 'gnome-wallpaper', 'screenshot', 'kde-native', 'kde-wayland', 'none'];
const CONFIG_SPEC = {
    ...Object.fromEntries([...Object.keys(CONFIG_BOOLS), ...CONFIG_FLAGS].map((k) => [k, oneOf(['on', 'off'])])),
    ...Object.fromEntries(Object.keys(CONFIG_WORDS).map((k) => [k, ident(24)])),
    blur: oneOf(['off', 'low', 'mid', 'high']), glassOpacity: oneOf(['low', 'mid', 'high']), zoom: oneOf(['smaller', 'default', 'larger']),
    crossfadeLength: oneOf(['low', 'mid', 'high']), cacheSize: oneOf(['low', 'mid', 'high']), cacheTtl: oneOf(['low', 'mid', 'high']),
    acrylic: ident(24), blurPath: oneOf(BLUR_PATHS),
};

const SPEC = {
    app: { version: ident(32), channel: oneOf(['nightly', 'release', 'dev', 'unknown']), installKind: ident(24) },
    os: { platform: oneOf(['linux', 'win32', 'darwin']), release: ident(48), arch: ident(16), distro: ident(48), desktop: str(48, /^[A-Za-z0-9][A-Za-z0-9._+~ :-]*$/), sessionType: oneOf(['x11', 'wayland', 'tty', 'windows', 'unspecified']), wm: str(48, /^[A-Za-z0-9][A-Za-z0-9._+~ :-]*$/) },
    cpu: { model: printable(64), cores: int(1024) },
    memory: { ramGB: oneOf(['4', '8', '16', '32', '64', '64+']) },
    gpu: { vendor: ident(48), igpu: ident(48), dgpu: ident(48) },
    display: { count: int(32), width: int(16384), height: int(16384), scale: num(0.25, 8) },
    runtime: { electron: ident(24), chromium: ident(24) },
    engine: { mode: oneOf(['lossless', 'aac', 'unavailable']) },
    network: { downMbps: oneOf(['<5', '5-25', '25-100', '100-500', '500+']) },
    config: CONFIG_SPEC,
    locale: { language: str(16, /^[A-Za-z]{2,3}([-_][A-Za-z0-9]{2,8})?$/) },
};

function pick(src, spec) {
    const out = {};
    if (!src || typeof src !== 'object') return out;
    for (const [key, check] of Object.entries(spec)) {
        const v = check(src[key]);
        if (v !== undefined) out[key] = v;
    }
    return out;
}

export const LEVELS = Object.freeze(['standard', 'minimal']);

// Minimal is Standard without anything about the person: no user id, no connection speed (so no probe), no
// language and no install type. The hardware and OS fields stay.
const MINIMAL_DROPPED_SECTIONS = new Set(['network', 'locale']);
const MINIMAL_APP_KEYS = ['version', 'channel'];

/** The exact object that is sent, and shown to the user in Settings. */
export function buildPing(input = {}, level = 'standard') {
    const minimal = level === 'minimal';
    const ping = { schema: SCHEMA, consentVersion: CONSENT_VERSION, level: minimal ? 'minimal' : 'standard' };
    ping.deviceId = hex64(input.deviceId);
    if (!minimal) ping.userId = hex64(input.userId);
    ping.idSource = oneOf(['machine', 'random'])(input.idSource);
    for (const [section, spec] of Object.entries(SPEC)) {
        if (minimal && MINIMAL_DROPPED_SECTIONS.has(section)) continue;
        const picked = pick(input[section], spec);
        if (minimal && section === 'app') {
            ping.app = Object.fromEntries(MINIMAL_APP_KEYS.filter((k) => picked[k] !== undefined).map((k) => [k, picked[k]]));
        } else ping[section] = picked;
    }
    return ping;
}

export const pingIsSendable = (ping) => !!(ping.deviceId && ping.idSource && (ping.level === 'minimal' || ping.userId));

// ── Consent and schedule (persisted in prefs.telemetry) ──────────────────────

export const isGranted = (t) => t?.consent?.decision === 'granted' && t.consent.version === CONSENT_VERSION;
/** The granted level; a decision stored before levels existed was the full payload. */
export const levelOf = (t) => (isGranted(t) ? (t.consent.level === 'minimal' ? 'minimal' : 'standard') : undefined);
export const needsPrompt = (t) => !t?.consent || t.consent.version !== CONSENT_VERSION;
export const isDue = (last, interval, now) => !Number.isFinite(last) || now - last >= interval || now < last;

/**
 * @param {object} d
 * @param {() => object} d.loadPrefs
 * @param {(p: object) => void} d.savePrefs
 * @param {() => Promise<object>} d.collect  plain inputs for buildPing (without ids)
 * @param {() => {machineId?: string, username?: string}} d.identity
 * @param {typeof fetch} d.fetch
 * @param {string} d.endpoint  base URL; empty means telemetry is not available in this build
 * @param {() => number} [d.now]
 * @param {(...a: any[]) => void} [d.log]
 */
export function createTelemetry(d) {
    const now = d.now ?? Date.now;
    const log = d.log ?? (() => {});
    const endpoint = String(d.endpoint ?? '').replace(/\/+$/, '');
    const available = /^https:\/\//.test(endpoint);
    let inFlight = null;
    // Cross-site browser requests cannot set these, which is how the collector tells the app from a web page.
    const baseHeaders = { 'x-adam-telemetry': '1', ...(d.userAgent ? { 'user-agent': d.userAgent } : {}) };
    const jsonHeaders = { ...baseHeaders, 'content-type': 'application/json' };

    const state = () => d.loadPrefs().telemetry ?? {};
    const update = (patch) => {
        const prefs = d.loadPrefs();
        d.savePrefs({ ...prefs, telemetry: { ...(prefs.telemetry ?? {}), ...patch } });
    };

    function ids() {
        let fallbackId = state().fallbackId;
        const { machineId, username } = d.identity();
        if (!machineId && !fallbackId) {
            fallbackId = crypto.randomBytes(16).toString('hex');
            update({ fallbackId });
        }
        return deriveIds({ machineId, username, fallbackId });
    }

    async function measure() {
        try {
            const t0 = performance.now();
            const res = await d.fetch(`${endpoint}/v1/probe`, { cache: 'no-store', headers: baseHeaders, signal: AbortSignal.timeout(15000) });
            if (!res.ok) return undefined;
            // The endpoint is remote: never buffer more than a little over the expected size.
            const cap = PROBE_BYTES * 2;
            let bytes = 0;
            if (res.body?.getReader) {
                const reader = res.body.getReader();
                for (;;) {
                    const { done, value } = await reader.read();
                    if (done) break;
                    bytes += value.byteLength;
                    if (bytes > cap) { await reader.cancel().catch(() => {}); return undefined; }
                }
            } else {
                bytes = (await res.arrayBuffer()).byteLength;
                if (bytes > cap) return undefined;
            }
            const seconds = (performance.now() - t0) / 1000;
            return bytes >= PROBE_BYTES / 2 && seconds > 0 ? (bytes * 8) / seconds / 1e6 : undefined;
        } catch { return undefined; }
    }

    async function getChallenge() {
        try {
            const res = await d.fetch(`${endpoint}/v1/challenge`, { cache: 'no-store', headers: baseHeaders, signal: AbortSignal.timeout(10000) });
            if (!res.ok) { res.body?.cancel?.().catch?.(() => {}); return null; }
            return parseChallenge(await res.json());
        } catch { return null; }
    }

    async function composeAll({ probe }) {
        const t = state();
        let bucket = t.lastBucket;
        if (probe && isDue(t.lastProbeAt, PROBE_INTERVAL_MS, now())) {
            const b = bandwidthBucket(await measure());
            if (b) { bucket = b; update({ lastProbeAt: now(), lastBucket: b }); }
        }
        const base = { ...(await d.collect()), ...ids() };
        return {
            standard: buildPing({ ...base, network: { downMbps: bucket } }, 'standard'),
            minimal: buildPing(base, 'minimal'),
        };
    }

    return {
        available,
        /** What Settings shows: the decision, the level and the exact payload that would be sent at each level. */
        async describe() {
            const t = state();
            const level = levelOf(t);
            const payloads = await composeAll({ probe: false });
            return {
                available,
                decision: t.consent?.decision ?? null,
                level: level ?? null,
                needsPrompt: available && needsPrompt(t),
                lastPingAt: t.lastPingAt ?? null,
                payload: payloads[level ?? 'standard'],
                payloads,
            };
        },
        /**
         * @param {boolean | 'standard' | 'minimal'} choice true means standard, false declines
         * @returns {Promise<boolean>} false for an invalid choice; otherwise true once a needed server delete is done
         */
        async setConsent(choice) {
            const level = choice === true ? 'standard' : LEVELS.includes(choice) ? choice : undefined;
            if (choice !== false && !level) return false;
            const before = levelOf(state());
            const consent = { decision: level ? 'granted' : 'declined', version: CONSENT_VERSION, decidedAt: now() };
            if (level) consent.level = level;
            update(before !== level ? { consent, lastPingAt: undefined } : { consent });
            // Leaving the full payload, or opting out, asks the server to delete what it holds; the delete finishes
            // before a minimal ping can recreate the device row.
            if (available && before && (!level || (before === 'standard' && level === 'minimal'))) await this.forget();
            return true;
        },
        /** Sends one ping if consent is on and one is due. Never throws; failure just waits for the next try. */
        maybePing() {
            if (!available || !isGranted(state()) || !isDue(state().lastPingAt, PING_INTERVAL_MS, now())) return Promise.resolve(false);
            inFlight ??= (async () => {
                try {
                    const level = levelOf(state());
                    const ping = (await composeAll({ probe: level === 'standard' }))[level];
                    if (!pingIsSendable(ping)) return false;
                    const challenge = await getChallenge();
                    if (!challenge) { log('[telemetry] no usable proof-of-work challenge'); return false; }
                    const counter = await solvePow({ challenge: challenge.challenge, deviceId: ping.deviceId, bits: challenge.bits, now });
                    if (counter === null) { log('[telemetry] proof of work not solved in time'); return false; }
                    // The probe and the proof of work take seconds: the user may have opted out or lowered the level
                    // meanwhile, and a ping sent now would recreate what forget() just deleted.
                    if (!isGranted(state()) || levelOf(state()) !== level) { log('[telemetry] consent changed while preparing; ping dropped'); return false; }
                    const res = await d.fetch(`${endpoint}/v1/ping`, {
                        method: 'POST', headers: jsonHeaders,
                        body: JSON.stringify({ ...ping, pow: { challenge: challenge.challenge, counter } }), signal: AbortSignal.timeout(10000),
                    });
                    res.body?.cancel?.().catch?.(() => {});
                    if (res.ok) {
                        // Opted out (or lowered the level) while the request was in flight: the row it just wrote has to go.
                        if (!isGranted(state()) || levelOf(state()) !== level) { await this.forget(); return false; }
                        update({ lastPingAt: now() });
                    } else log('[telemetry] ping rejected', res.status);
                    return res.ok;
                } catch (e) { log('[telemetry] ping failed:', e?.message); return false; }
                finally { inFlight = null; }
            })();
            return inFlight;
        },
        /** Best effort: ask the server to delete what it holds for this device after an opt-out. */
        async forget() {
            try {
                const { deviceId, userId } = ids();
                await d.fetch(`${endpoint}/v1/forget`, {
                    method: 'POST', headers: jsonHeaders,
                    body: JSON.stringify({ deviceId, userId }), signal: AbortSignal.timeout(10000),
                });
            } catch { /* the next opt-out or the retention window removes it */ }
        },
    };
}
