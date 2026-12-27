// Settings → Audio Quality → "Direct audio output": play lossless straight to the sound device instead of through VLC.
//
// The engine decides everything that matters: whether the platform has a device layer at all, whether a track may use it
// (lossless only; EQ, Atmos and binaural stay on VLC), whether the device accepts the file's exact format, and the fall back
// to VLC for one track with a reason. This module keeps the saved preference, tells the engine, and shows what the engine
// says. It is off by default, and with it off nothing about playback changes.
//
// GET/PUT /api/v1/audio/output: { supported, enabled, active, backend, negotiated, label, volume, dsp_bypassed, fallback_reason,
// device_id, devices }.
import { makeRow, _adamIOSToggle } from './settings-ui-primitives.js';
import { makeThemedSelect } from './themed-select.js';

export const PREF = 'direct-audio-output';
export const DEVICE_PREF = 'direct-audio-device';

export const TEXT = {
    title: 'Direct audio output',
    unavailable: 'Not available: the engine did not answer',
    unsupported: 'Not available in this build',
    off: "Plays lossless audio straight to your sound device at the file's own sample rate, with no mixing or resampling. Off: VLC plays it.",
    device: 'Direct output device',
    automatic: 'Automatic',
    deviceNext: 'Used from the next track. The current track keeps its device.',
    deviceUnavailable: 'Selected device unavailable',
    deviceFailed: 'Could not change the output device.',
    exclusive: 'While a track plays, other apps are silent on this device (exclusive mode).',
};

/** The engine's status, or null when it cannot be read. */
export async function fetchStatus(engine, fetchFn = fetch) {
    try {
        const r = await fetchFn(`${engine}/api/v1/audio/output`);
        return r.ok ? await r.json() : null;
    } catch {
        return null;
    }
}

/** Tells the engine to switch the direct player on or off; resolves to its new status, or null if it refused. */
export async function setEngineEnabled(engine, enabled, fetchFn = fetch, device) {
    const changes = device ? { enabled: !!enabled, device_id: device } : { enabled: !!enabled };
    return updateEngine(engine, changes, fetchFn);
}

async function updateEngine(engine, changes, fetchFn) {
    try {
        const r = await fetchFn(`${engine}/api/v1/audio/output`, {
            method: 'PUT',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(changes),
        });
        return r.ok ? await r.json() : null;
    } catch {
        return null;
    }
}

/**
 * At start-up: the saved choices reach the engine (it forgets them on every start). The switch is sent only when on; the
 * device also without it, as an engine can have direct output on by itself. Nothing saved, nothing sent.
 */
export async function syncToEngine(engine, prefs, fetchFn = fetch) {
    const device = prefs?.[DEVICE_PREF];
    if (prefs?.[PREF] !== true) return device ? updateEngine(engine, { device_id: device }, fetchFn) : null;
    return switchOn(engine, device, fetchFn);
}

/** Switches on with the chosen device. The engine refuses one that is not there now: then with the automatic choice. */
async function switchOn(engine, device, fetchFn) {
    const status = await setEngineEnabled(engine, true, fetchFn, device);
    return status || !device ? status : setEngineEnabled(engine, true, fetchFn);
}

/**
 * What to show for a status: `subtitle` under the toggle and whether the toggle can be used.
 * Every string is data for textContent, never markup.
 */
export function describe(status) {
    if (!status) return { subtitle: TEXT.unavailable, usable: false };
    if (!status.supported) return { subtitle: TEXT.unsupported, usable: false };
    if (!status.enabled) return { subtitle: TEXT.off, usable: true };
    const exclusive = status.negotiated?.exclusive || status.backend === 'wasapi';
    const note = exclusive ? ` ${TEXT.exclusive}` : '';
    if (status.active && status.label) {
        const n = status.negotiated;
        const where = n?.device ? ` on ${n.device}` : '';
        const fmt = n ? `${n.bits}-bit / ${n.rate / 1000} kHz` : '';
        return { subtitle: `Playing: ${status.label}${fmt ? ` (${fmt})` : ''}${where}.${note}`, usable: true };
    }
    if (status.fallback_reason) {
        return { subtitle: `VLC is playing this track: ${status.fallback_reason}.${note}`, usable: true };
    }
    return { subtitle: `On. Plays the next lossless track directly.${note}`, usable: true };
}

/** The row for the Audio Quality section. */
export function buildDirectOutputRow({ engine, bridge, prefs, fetchFn = fetch }) {
    let current = null;
    let selected = prefs?.[DEVICE_PREF] || '';
    let pending = false; // a change is on its way: no second one, and no older status over it
    const select = makeThemedSelect(document, { compact: true, minWidth: 180 });
    const deviceRow = makeRow(TEXT.device, select, TEXT.deviceNext, false);
    const deviceSubtitle = deviceRow.firstChild.children[1];
    const toggle = _adamIOSToggle(prefs?.[PREF] === true, async (on) => {
        busy(true);
        const s = on ? await switchOn(engine, selected, fetchFn) : await setEngineEnabled(engine, false, fetchFn);
        busy(false);
        if (s) {
            current = s;
            bridge?.setTweak?.(PREF, on);
        } else {
            // The engine did not take it: the toggle goes back, the saved choice stays as it was.
            toggle._cb.checked = !on;
        }
        paint();
    });
    const row = makeRow(TEXT.title, toggle, TEXT.off, false);
    // makeRow puts the label's title first and its subtitle second.
    const subtitleEl = () => row.firstChild?.children?.[1] ?? null;
    function busy(on) {
        pending = on;
        toggle.style.pointerEvents = on ? 'none' : '';
        select.disabled = on;
    }
    function paint() {
        if (pending) return;
        // The switch shows what the engine does, which can be on without a saved choice.
        if (current) toggle._cb.checked = current.enabled === true;
        const d = describe(current);
        toggle.style.opacity = d.usable ? '' : '0.4';
        toggle.style.pointerEvents = d.usable ? '' : 'none';
        toggle.title = d.usable ? '' : d.subtitle;
        const el = subtitleEl();
        if (el) el.textContent = d.subtitle;
        paintDevices(d.usable);
    }
    function paintDevices(usable) {
        // An engine without the device list (or without a device layer) has no row.
        const list = usable && Array.isArray(current?.devices) ? current.devices : null;
        deviceRow.style.display = list ? 'flex' : 'none';
        if (!list) return;
        select.clear();
        select.addOption('', TEXT.automatic);
        for (const { id, name } of list) select.addOption(id, name);
        if (selected && !list.some((d) => d.id === selected)) select.addOption(selected, TEXT.deviceUnavailable);
        select.value = selected;
        select.disabled = false;
    }
    select.onchange = async () => {
        const requested = select.value;
        busy(true);
        const status = await updateEngine(engine, { device_id: requested }, fetchFn);
        busy(false);
        if (status) {
            current = status;
            selected = requested;
            bridge?.setTweak?.(DEVICE_PREF, requested);
        }
        paint();
        deviceSubtitle.textContent = status ? TEXT.deviceNext : TEXT.deviceFailed;
    };
    const group = document.createElement('div');
    group.append(row, deviceRow);
    paintDevices(false);
    group.refresh = async () => {
        if (pending) return;
        const s = await fetchStatus(engine, fetchFn);
        if (pending) return;
        current = s;
        paint();
    };
    void group.refresh();
    return group;
}
