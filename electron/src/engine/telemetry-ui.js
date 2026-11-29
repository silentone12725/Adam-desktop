// Telemetry UI: the first-use consent popup and the Settings → Privacy section. Both only talk to the main
// process through adamBridge (getTelemetry / setTelemetryConsent); the payload they show is the exact object
// the main process would send, so what the user reviews is what is transmitted.
import { FF, makeSection, makeRow, makeBtn, _adamIOSToggle } from './settings-ui-primitives.js';

const FIELD_LINES = [
    'App version, release channel and how it was installed',
    'Operating system, version, CPU model and core count, memory size (rounded to a bucket)',
    'Graphics vendor, screen count, size and scale',
    'Desktop environment, display server, interface language',
    'Whether lossless playback is available, and your typical download speed (a range such as 25-100 Mbps)',
    'Two one-way hashes: one identifies this device (so a reinstall is not counted twice), one this OS user',
];
const NEVER_LINE = 'Never sent: your Apple account, library, playlists, listening history, file names, IP address (it is not stored), or any raw machine or user name.';

function payloadBlock(payload) {
    const pre = document.createElement('pre');
    pre.textContent = JSON.stringify(payload, null, 2);
    pre.style.cssText = FF + 'font-family:ui-monospace,monospace;font-size:10.5px;line-height:1.45;color:rgba(255,255,255,0.7);' +
        'background:rgba(0,0,0,0.3);border-radius:8px;padding:10px;margin:8px 0 0;max-height:220px;overflow:auto;white-space:pre-wrap;word-break:break-all;display:none;';
    return pre;
}

function viewDataLink(getPayload, pre) {
    const a = document.createElement('button');
    a.textContent = 'Show the exact data';
    a.style.cssText = FF + 'background:none;border:none;padding:0;margin-top:8px;color:#fc3c44;font-size:11.5px;cursor:pointer;text-align:left;';
    a.onclick = async () => {
        if (pre.style.display === 'none') {
            const d = await window.adamBridge.getTelemetry().catch(() => null);
            pre.textContent = JSON.stringify(d?.payload ?? getPayload?.() ?? {}, null, 2);
            pre.style.display = 'block';
            a.textContent = 'Hide the exact data';
        } else {
            pre.style.display = 'none';
            a.textContent = 'Show the exact data';
        }
    };
    return a;
}

function choiceBtn(text, primary) {
    const b = document.createElement('button');
    b.textContent = text;
    b.style.cssText = FF + 'flex:1;padding:9px 14px;border-radius:9px;font-size:13px;font-weight:600;cursor:pointer;border:0.5px solid ' +
        (primary ? '#fc3c44;background:#fc3c44;color:#fff;' : 'rgba(255,255,255,0.18);background:rgba(255,255,255,0.08);color:rgba(255,255,255,0.88);');
    return b;
}

export async function maybeShowTelemetryConsent() {
    if (window._adamTelemetryConsentShown || !window.adamBridge?.getTelemetry) return;
    // Claimed before the await, so two overlapping calls cannot both open a popup. It is released again when no popup
    // follows (a failed lookup, or nothing to decide), so a later call asks the main process afresh.
    window._adamTelemetryConsentShown = true;
    const info = await window.adamBridge.getTelemetry().catch(() => null);
    if (!info?.needsPrompt) { window._adamTelemetryConsentShown = false; return; }

    const overlay = document.createElement('div');
    overlay.style.cssText = 'position:fixed;inset:0;z-index:2147483600;background:rgba(0,0,0,0.55);display:flex;align-items:center;justify-content:center;';
    const card = document.createElement('div');
    card.setAttribute('role', 'dialog');
    card.setAttribute('aria-modal', 'true');
    card.style.cssText = FF + 'width:min(460px,92vw);max-height:90vh;overflow:auto;background:#1c1c1e;border:0.5px solid rgba(255,255,255,0.14);' +
        'border-radius:16px;padding:22px;color:rgba(255,255,255,0.9);box-shadow:0 20px 60px rgba(0,0,0,0.6);';

    const h = document.createElement('div');
    h.textContent = 'Help improve Adam?';
    h.style.cssText = 'font-size:17px;font-weight:700;margin-bottom:8px;';
    const intro = document.createElement('div');
    intro.textContent = 'Share anonymous statistics once a day so we can count how many people use Adam and what hardware to optimise for. It is off until you choose.';
    intro.style.cssText = 'font-size:12.5px;line-height:1.5;color:rgba(255,255,255,0.65);margin-bottom:12px;';
    const list = document.createElement('ul');
    list.style.cssText = 'margin:0 0 10px;padding-left:18px;font-size:12px;line-height:1.55;color:rgba(255,255,255,0.78);';
    for (const t of FIELD_LINES) { const li = document.createElement('li'); li.textContent = t; list.appendChild(li); }
    const never = document.createElement('div');
    never.textContent = NEVER_LINE;
    never.style.cssText = 'font-size:11.5px;line-height:1.5;color:rgba(255,255,255,0.5);';
    const pre = payloadBlock(info.payload);
    const link = viewDataLink(() => info.payload, pre);
    const foot = document.createElement('div');
    foot.textContent = 'You can change this any time in Settings → Privacy. Turning it off also asks the server to delete what it holds for this device.';
    foot.style.cssText = 'font-size:11px;line-height:1.5;color:rgba(255,255,255,0.4);margin-top:12px;';

    const row = document.createElement('div');
    row.style.cssText = 'display:flex;gap:10px;margin-top:16px;';
    const no = choiceBtn('No thanks', false);
    const yes = choiceBtn('Share anonymous stats', true);
    const decide = async (granted) => {
        no.disabled = yes.disabled = true;
        await window.adamBridge.setTelemetryConsent(granted).catch(() => {});
        overlay.remove();
    };
    no.onclick = () => decide(false);
    yes.onclick = () => decide(true);
    row.append(no, yes);

    card.append(h, intro, list, never, link, pre, foot, row);
    overlay.appendChild(card);
    document.body.appendChild(overlay);
    no.focus();
}

export async function buildTelemetrySection() {
    const { wrap, body } = makeSection('Privacy');
    const info = await window.adamBridge.getTelemetry().catch(() => null);

    if (!info?.available) {
        const note = document.createElement('div');
        note.textContent = 'Off';
        note.style.cssText = FF + 'font-size:13px;color:rgba(255,255,255,0.5);';
        body.appendChild(makeRow('Anonymous usage statistics', note, 'This build has no statistics server configured, so nothing is ever sent.', true));
        return wrap;
    }

    const toggle = _adamIOSToggle(info.decision === 'granted', async (on) => {
        await window.adamBridge.setTelemetryConsent(on).catch(() => {});
        if (pre.style.display !== 'none') refresh();
    });
    body.appendChild(makeRow('Share anonymous usage statistics', toggle,
        'Once a day: app version, OS, hardware, screen and download-speed range, and a one-way device id so reinstalls are not counted twice. Turning it off asks the server to delete what it holds for this device.', false));

    const pre = payloadBlock(info.payload);
    const refresh = async () => {
        const d = await window.adamBridge.getTelemetry().catch(() => null);
        if (d) pre.textContent = JSON.stringify(d.payload, null, 2);
    };
    const view = makeBtn('Show data');
    view.onclick = async () => {
        if (pre.style.display === 'none') { await refresh(); pre.style.display = 'block'; view.textContent = 'Hide data'; }
        else { pre.style.display = 'none'; view.textContent = 'Show data'; }
    };
    const row = makeRow('What would be sent', view, info.lastPingAt ? `Last sent ${new Date(info.lastPingAt).toLocaleString()}` : 'Nothing has been sent yet', true);
    body.appendChild(row);
    body.appendChild(pre);
    return wrap;
}

setTimeout(() => { maybeShowTelemetryConsent().catch(() => {}); }, 6000);
