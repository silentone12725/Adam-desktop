// The system's audio outputs, as the Equalizer's device presets need them: a stable key per physical output (never a runtime id
// and never a profile), a friendly name, and whether it is Bluetooth. Linux reads PulseAudio/PipeWire sinks through `pactl`.
// Windows (Core Audio) is not implemented yet: it reports no outputs and the feature stays off there.

import { execFile, spawn } from 'node:child_process';

// sinks: `pactl --format=json list sinks`; defaultName: `pactl get-default-sink`. Returns [{key, name, bluetooth, wired, isDefault}].
export function parseSinks(sinks, defaultName) {
    const perDevice = new Map();
    for (const s of sinks) {
        const dev = s.properties?.['device.name'];
        if (dev) perDevice.set(dev, (perDevice.get(dev) || 0) + 1);
    }
    return sinks.map(s => {
        const p = s.properties || {};
        const bt = p['api.bluez5.address'] || (String(s.name).startsWith('bluez_') ? String(s.name).split('.')[1] : '');
        let key;
        if (bt) key = `bt:${bt.replace(/_/g, ':').toUpperCase()}`;
        else if (p['device.serial']) key = `dev:${p['device.serial']}`;
        else if (p['device.name']) {
            key = `dev:${p['device.name']}`;
            // one device with several outputs (HDMI 1, HDMI 2, speaker): the sink's own suffix tells them apart
            if (perDevice.get(p['device.name']) > 1) key += `#${String(s.name).split('.').pop()}`;
        } else key = `node:${s.name}`;
        return { key, name: s.description || s.name, bluetooth: !!bt, wired: !bt, isDefault: s.name === defaultName };
    });
}

function run(cmd, args) {
    return new Promise(resolve => execFile(cmd, args, { timeout: 5000, maxBuffer: 4 << 20 }, (err, out) => resolve(err ? null : out)));
}

export async function listOutputs(platform = process.platform) {
    if (platform !== 'linux') return [];
    const [raw, def] = await Promise.all([run('pactl', ['--format=json', 'list', 'sinks']), run('pactl', ['get-default-sink'])]);
    if (!raw) return [];
    try { return parseSinks(JSON.parse(raw), (def || '').trim()); } catch { return []; }
}

export async function currentOutput(platform = process.platform) {
    return (await listOutputs(platform)).find(o => o.isDefault) || null;
}

// Calls onChange(output) at start and whenever the default output changes. Returns stop().
export function watchOutput(onChange, platform = process.platform) {
    if (platform !== 'linux') return () => {};
    let last = null, timer = null, child = null, stopped = false;
    const check = async () => {
        const o = await currentOutput(platform);
        if (o && (!last || last.key !== o.key)) { last = o; onChange(o); }
    };
    const schedule = () => { clearTimeout(timer); timer = setTimeout(check, 300); };
    check();
    try {
        child = spawn('pactl', ['subscribe'], { stdio: ['ignore', 'pipe', 'ignore'] });
        child.stdout.on('data', d => { if (/on (server|sink)/.test(String(d))) schedule(); });
        child.on('error', () => {});
        child.on('exit', () => { child = null; if (!stopped) setTimeout(() => !stopped && watchRestart(), 5000); });
    } catch { /* no pactl: the periodic check below still catches changes */ }
    const watchRestart = () => {
        try {
            child = spawn('pactl', ['subscribe'], { stdio: ['ignore', 'pipe', 'ignore'] });
            child.stdout.on('data', d => { if (/on (server|sink)/.test(String(d))) schedule(); });
            child.on('error', () => {});
        } catch { /* ignore */ }
    };
    return () => { stopped = true; clearTimeout(timer); try { child?.kill(); } catch { /* ignore */ } };
}
