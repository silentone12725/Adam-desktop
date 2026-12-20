// Telemetry IPC and scheduler: the consent state, the exact payload shown in Settings, and the daily ping.
// All decisions live in telemetry.mjs; this file only gathers the plain inputs from Electron and the OS.
import { ipcMain, app, screen } from 'electron/main';
import os from 'os';
import { readFileSync } from 'fs';
import { execFileSync } from 'child_process';
import { createTelemetry, readMachineId, ramBucket, detectWm, windowsVersion, gpuSummary, configSummary } from './telemetry.mjs';
import { installKind } from './diagnostics.mjs';

// The collector's base URL (the Worker in telemetry-worker/). Empty until it is deployed: with no
// endpoint the consent prompt never appears and nothing is ever sent.
const TELEMETRY_URL = 'https://adam-telemetry.technicalguy0725.workers.dev';

const GPU_VENDORS = { 0x10de: 'NVIDIA', 0x1002: 'AMD', 0x8086: 'Intel', 0x106b: 'Apple', 0x1414: 'Microsoft' };

function osDistro() {
    if (process.platform === 'win32') return windowsVersion(os.release());
    if (process.platform !== 'linux') return undefined;
    try {
        const kv = Object.fromEntries(readFileSync('/etc/os-release', 'utf8').split('\n')
            .map((l) => /^([A-Z_]+)=("?)(.*)\2$/.exec(l)).filter(Boolean).map((m) => [m[1], m[3]]));
        return [kv.ID, kv.VERSION_ID].filter(Boolean).join(' ') || undefined;
    } catch { return undefined; }
}

async function gpuVendor() {
    try {
        const info = await app.getGPUInfo('basic');
        const id = info?.gpuDevice?.find((g) => g.active)?.vendorId ?? info?.gpuDevice?.[0]?.vendorId;
        return id ? (GPU_VENDORS[id] ?? 'Other') : undefined;
    } catch { return undefined; }
}

export function registerTelemetryIpc({ loadPrefs, savePrefs, buildInfo, engineRequest, blurInputs = () => undefined, storeLoad }) {
    const endpoint = process.env.ADAM_TELEMETRY_URL || (app.isPackaged ? TELEMETRY_URL : '');

    // Only whether each is on or connected; the store also holds credentials and history, none of which is read here.
    const storeFlags = async () => {
        try {
            const s = (await storeLoad?.()) ?? {};
            const on = (v) => v === true || v === 'true';
            return { discord: on(s.discordEnabled), history: on(s.historyEnabled), hotkeys: on(s.hotkeysEnabled), resume: on(s.resumeEnabled),
                soundCheck: on(s.soundCheckEnabled), lastfm: !!s.lastfm_sk, listenbrainz: !!s.lb_token };
        } catch { return {}; }
    };

    const collect = async () => {
        const cpus = os.cpus();
        const displays = screen.getAllDisplays();
        const primary = screen.getPrimaryDisplay();
        const diag = (await engineRequest('GET', '/api/v1/diagnostics'))?.json;
        const caps = diag?.capabilities;
        const sessionType = process.env.XDG_SESSION_TYPE;
        return {
            app: {
                version: buildInfo.version, channel: buildInfo.channel,
                installKind: installKind({ platform: process.platform, packaged: app.isPackaged, env: process.env, execPath: process.execPath }),
            },
            os: {
                platform: process.platform, release: os.release(), arch: process.arch, distro: osDistro(),
                // Windows has no XDG variables: its shell is Explorer, its compositor the Desktop Window Manager.
                desktop: process.platform === 'win32' ? 'Explorer' : process.env.XDG_CURRENT_DESKTOP,
                wm: detectWm(process.env, process.platform) ?? (process.platform === 'win32' ? 'DWM' : undefined),
                // Windows has no X11/Wayland; its display server is reported as "windows" (other non-Linux systems send none).
                sessionType: process.platform === 'win32' ? 'windows' : process.platform !== 'linux' ? undefined
                    : ['x11', 'wayland', 'tty'].includes(sessionType) ? sessionType : (process.env.WAYLAND_DISPLAY ? 'wayland' : 'unspecified'),
            },
            cpu: { model: cpus[0]?.model?.replace(/\s+/g, ' ').trim(), cores: cpus.length },
            memory: { ramGB: ramBucket(os.totalmem()) },
            // The engine reads the adapters from the OS (Electron sees only the one Chromium picked, none in software mode).
            gpu: gpuSummary(diag?.hardware?.gpus) ?? { vendor: await gpuVendor() },
            display: { count: displays.length, width: primary.size.width, height: primary.size.height, scale: primary.scaleFactor },
            runtime: { electron: process.versions.electron, chromium: process.versions.chrome },
            engine: { mode: !caps ? 'unavailable' : caps.lossless ? 'lossless' : 'aac' },
            config: configSummary(loadPrefs(), process.platform, blurInputs(), await storeFlags()),
            locale: { language: app.getLocale() },
        };
    };

    const telemetry = createTelemetry({
        loadPrefs, savePrefs, collect, endpoint, fetch,
        userAgent: `Adam/${buildInfo.version ?? 'unknown'} telemetry`,
        identity: () => ({
            machineId: readMachineId({ platform: process.platform, readFileSync, execFileSync }),
            // userInfo() throws when the account has no passwd entry (some containers); the ids then rest on the machine id.
            username: (() => { try { return os.userInfo().username; } catch { return ''; } })(),
        }),
        log: (...a) => console.warn(...a),
    });

    ipcMain.handle('telemetry:describe', () => telemetry.describe());
    ipcMain.handle('telemetry:set-consent', async (_e, choice) => {
        if (typeof choice !== 'boolean' && choice !== 'standard' && choice !== 'minimal') return false;
        if (!(await telemetry.setConsent(choice))) return false;
        if (choice !== false) void telemetry.maybePing();
        return true;
    });

    if (telemetry.available) {
        // Wait out start-up (the window, the engine and the displays have to exist), then check a few times a day;
        // the daily limit itself is enforced by the persisted last-ping time.
        setTimeout(() => void telemetry.maybePing(), 60_000).unref?.();
        setInterval(() => void telemetry.maybePing(), 6 * 60 * 60 * 1000).unref?.();
    }

    // For "Delete all Adam data": the server keeps no row for a device whose data was just erased. Best effort.
    return { forget: () => (telemetry.available ? telemetry.forget() : Promise.resolve()) };
}
