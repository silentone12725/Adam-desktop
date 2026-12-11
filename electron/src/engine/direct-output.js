// Settings → Audio Quality → "Direct audio output": play lossless straight to the sound device instead of through VLC.
//
// The engine decides everything that matters: whether the platform has a device layer at all, whether a track may use it
// (lossless only; EQ, Atmos and binaural stay on VLC), whether the device accepts the file's exact format, and the fall back
// to VLC for one track with a reason. This module keeps the saved preference, tells the engine, and shows what the engine
// says. It is off by default, and with it off nothing about playback changes.
//
import { FF, makeRow, _adamIOSToggle } from './settings-ui-primitives.js';

export const PREF = 'direct-audio-output';
export const DEVICE_PREF = 'direct-audio-device';

export const TEXT = {
    title: 'Direct audio output',
    unavailable: 'Not available: the engine did not answer',
    unsupported: 'Not available in this build',
    off: "Plays lossless audio straight to your sound device at the file's own sample rate, with no mixing or resampling. Off: VLC plays it.",
    device: 'Direct output device',
    automatic: 'Automatic',
    deviceNext: 'Used from the next direct playback. The current track keeps its device.',
    deviceUnavailable: 'Selected device unavailable',
    deviceFailed: 'Could not change the direct output device.',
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
    const changes = device === undefined ? { enabled: !!enabled } : { enabled: !!enabled, device_id: device };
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

/** At start-up: the saved choice reaches the engine (it forgets it on every start). Does nothing while the choice is off. */
export async function syncToEngine(engine, prefs, fetchFn = fetch) {
    if (prefs?.[PREF] !== true) return null;
    return setEngineEnabled(engine, true, fetchFn, prefs[DEVICE_PREF] || undefined);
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
    let pending = false;
    let selectedDevice = prefs?.[DEVICE_PREF] || '';
    const select = document.createElement('select');
    select.setAttribute('aria-label', TEXT.device);
    select.style.cssText = FF + 'width:45%;color-scheme:dark;font-size:13px;';
    const deviceRow = makeRow(TEXT.device, select, TEXT.deviceNext, false);
    const deviceSubtitle = deviceRow.firstChild.children[1];
    const group = document.createElement('div');
    const toggle = _adamIOSToggle(prefs?.[PREF] === true, async (on) => {
        pending = true;
        paint();
        const status = await setEngineEnabled(engine, on, fetchFn, on ? selectedDevice : undefined);
        if (status) {
            current = status;
            bridge?.setTweak?.(PREF, on);
        }
        pending = false;
        paint();
    });
    select.addEventListener('change', async () => {
        const requested = select.value;
        pending = true;
        paint();
        const status = await updateEngine(engine, { device_id: requested }, fetchFn);
        pending = false;
        if (status) {
            current = status;
            selectedDevice = requested;
            bridge?.setTweak?.(DEVICE_PREF, selectedDevice);
        }
        paint();
        if (!status) deviceSubtitle.textContent = TEXT.deviceFailed;
    });
    const row = makeRow(TEXT.title, toggle, TEXT.off, false);
    group.append(row, deviceRow);
    // makeRow puts the label's title first and its subtitle second.
    const subtitleEl = () => row.firstChild?.children?.[1] ?? null;
    function paint() {
        const d = describe(current);
        toggle.style.opacity = d.usable ? '' : '0.4';
        toggle.style.pointerEvents = d.usable && !pending ? '' : 'none';
        toggle.title = d.usable ? '' : d.subtitle;
        toggle._cb.checked = current?.enabled === true;
        const el = subtitleEl();
        if (el) el.textContent = d.subtitle;

        deviceRow.style.display = Array.isArray(current?.devices) ? 'flex' : 'none';
        const devices = Array.isArray(current?.devices) ? current.devices : [];
        const options = [{ id: '', name: TEXT.automatic }, ...devices];
        const unavailable = !options.some(({ id }) => id === selectedDevice);
        if (unavailable) options.push({ id: selectedDevice, name: TEXT.deviceUnavailable });
        select.replaceChildren(...options.map(({ id, name }) => {
            const option = document.createElement('option');
            option.value = id;
            option.textContent = name;
            return option;
        }));
        select.value = selectedDevice;
        select.disabled = !d.usable || pending;
        deviceSubtitle.textContent = TEXT.deviceNext;
    }
    group.refresh = async () => {
        if (pending) return;
        current = await fetchStatus(engine, fetchFn);
        paint();
    };
    paint();
    void group.refresh();
    return group;
}
