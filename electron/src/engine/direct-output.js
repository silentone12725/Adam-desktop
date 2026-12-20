// Settings → Audio Quality → "Direct audio output": play lossless straight to the sound device instead of through VLC.
//
// The engine decides everything that matters: whether the platform has a device layer at all, whether a track may use it
// (lossless only; EQ, Atmos and binaural stay on VLC), whether the device accepts the file's exact format, and the fall back
// to VLC for one track with a reason. This module keeps the saved preference, tells the engine, and shows what the engine
// says. It is off by default, and with it off nothing about playback changes.
//
// GET/PUT /api/v1/audio/output: { supported, enabled, active, backend, negotiated, label, volume, dsp_bypassed, fallback_reason }.
import { makeRow, _adamIOSToggle } from './settings-ui-primitives.js';

export const PREF = 'direct-audio-output';

export const TEXT = {
    title: 'Direct audio output',
    unavailable: 'Not available: the engine did not answer',
    unsupported: 'Not available in this build',
    off: "Plays lossless audio straight to your sound device at the file's own sample rate, with no mixing or resampling. Off: VLC plays it.",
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
export async function setEngineEnabled(engine, enabled, fetchFn = fetch) {
    try {
        const r = await fetchFn(`${engine}/api/v1/audio/output`, {
            method: 'PUT',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ enabled: !!enabled }),
        });
        return r.ok ? await r.json() : null;
    } catch {
        return null;
    }
}

/** At start-up: the saved choice reaches the engine (it forgets it on every start). Does nothing while the choice is off. */
export async function syncToEngine(engine, prefs, fetchFn = fetch) {
    if (prefs?.[PREF] !== true) return null;
    return setEngineEnabled(engine, true, fetchFn);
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
    const toggle = _adamIOSToggle(prefs?.[PREF] === true, async (on) => {
        bridge?.setTweak?.(PREF, on);
        const s = await setEngineEnabled(engine, on, fetchFn);
        if (s) {
            current = s;
            paint();
        } else if (on) {
            // The engine would not switch it on: the toggle goes back, the saved choice with it.
            toggle._cb.checked = false;
            bridge?.setTweak?.(PREF, false);
        }
    });
    const row = makeRow(TEXT.title, toggle, TEXT.off, false);
    // makeRow puts the label's title first and its subtitle second.
    const subtitleEl = () => row.firstChild?.children?.[1] ?? null;
    function paint() {
        const d = describe(current);
        toggle.style.opacity = d.usable ? '' : '0.4';
        toggle.style.pointerEvents = d.usable ? '' : 'none';
        toggle.title = d.usable ? '' : d.subtitle;
        const el = subtitleEl();
        if (el) el.textContent = d.subtitle;
    }
    fetchStatus(engine, fetchFn).then((s) => {
        current = s;
        if (s && !s.enabled && prefs?.[PREF] === true) toggle._cb.checked = false;
        paint();
    });
    row.refresh = async () => {
        current = await fetchStatus(engine, fetchFn);
        paint();
    };
    return row;
}
