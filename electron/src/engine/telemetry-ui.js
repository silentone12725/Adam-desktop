// Telemetry UI: the first-use consent popup and the Settings → Privacy section. Both only talk to the main
// process through adamBridge (getTelemetry / setTelemetryConsent); the payload they show is the exact object
// the main process would send, so what the user reviews is what is transmitted.
import { FF, makeSection, makeRow, makeBtn } from './settings-ui-primitives.js';

const MINIMAL_LINE = 'App version and channel, OS and distro, desktop, CPU, memory, graphics vendor, screen, Electron and Chromium versions, whether lossless is available, and a one-way device id. Leaves out: user id, connection speed, language and install type.';
const FULL_LINE = 'Everything in Minimal, plus a one-way OS-user id, your connection-speed range (such as 25-100 Mbps), your interface language and how Adam was installed.';
const NEVER_LINE = 'Never sent: your Apple account, library, playlists, listening history, file names, IP address (it is not stored), or any raw machine id or user name.';
const FOCUS_CSS = '.adam-tel-focus:focus-visible{outline:1.5px solid rgb(var(--adam-ink,255 255 255) / 0.45);outline-offset:1px;border-radius:6px}';

function ensureFocusStyle() {
    if (document.getElementById('adam-telemetry-style')) return;
    const st = document.createElement('style');
    st.id = 'adam-telemetry-style';
    st.textContent = FOCUS_CSS;
    document.head.appendChild(st);
}

function payloadBlock(payload, label) {
    const wrap = document.createElement('div');
    wrap.style.cssText = 'display:none;';
    if (label) {
        const l = document.createElement('div');
        l.textContent = label;
        l.style.cssText = FF + 'font-size:11px;font-weight:600;color:rgb(var(--adam-ink,255 255 255) / 0.55);margin-top:8px;';
        wrap.appendChild(l);
    }
    const pre = document.createElement('pre');
    pre.textContent = typeof payload === 'string' ? payload : JSON.stringify(payload, null, 2);
    pre.style.cssText = FF + 'font-family:ui-monospace,monospace;font-size:10.5px;line-height:1.45;color:rgb(var(--adam-ink,255 255 255) / 0.7);' +
        'background:rgba(0,0,0,0.3);border-radius:8px;padding:10px;margin:4px 0 0;max-height:220px;overflow:auto;white-space:pre-wrap;word-break:break-all;';
    wrap.appendChild(pre);
    wrap.pre = pre;
    return wrap;
}

const payloadsOf = (d) => d?.payloads ?? { standard: d?.payload ?? {}, minimal: d?.payload ?? {} };

function viewDataLink(blocks) {
    const a = document.createElement('button');
    a.textContent = 'Show the exact data';
    a.style.cssText = FF + 'background:none;border:none;padding:0;margin-top:10px;color:#fc3c44;font-size:11.5px;cursor:pointer;text-align:left;';
    const open = () => blocks.standard.style.display !== 'none';
    a.onclick = async () => {
        if (!open()) {
            const d = await window.adamBridge.getTelemetry().catch(() => null);
            const p = payloadsOf(d);
            if (d) { blocks.minimal.pre.textContent = JSON.stringify(p.minimal, null, 2); blocks.standard.pre.textContent = JSON.stringify(p.standard, null, 2); }
            blocks.minimal.style.display = blocks.standard.style.display = 'block';
            a.textContent = 'Hide the exact data';
        } else {
            blocks.minimal.style.display = blocks.standard.style.display = 'none';
            a.textContent = 'Show the exact data';
        }
    };
    return a;
}

function optionColumn({ primary, label, caption, captionId, tag }) {
    const col = document.createElement('div');
    col.style.cssText = 'flex:1 1 210px;min-width:0;display:flex;flex-direction:column;gap:6px;';
    const tagRow = document.createElement('div');
    tagRow.setAttribute('aria-hidden', 'true');
    tagRow.style.cssText = 'height:18px;display:flex;align-items:center;';
    if (tag) {
        const t = document.createElement('span');
        t.textContent = tag;
        t.style.cssText = FF + 'font-size:10px;font-weight:600;letter-spacing:0.02em;color:#fc3c44;background:rgba(252,60,68,0.14);padding:2px 8px;border-radius:20px;';
        tagRow.appendChild(t);
    }
    const btn = document.createElement('button');
    btn.className = 'adam-tel-focus';
    btn.textContent = label;
    btn.setAttribute('aria-describedby', captionId);
    btn.style.cssText = FF + 'width:100%;padding:12px 10px;border-radius:10px;font-size:13.5px;font-weight:600;cursor:pointer;' +
        (primary ? 'border:0.5px solid #fc3c44;background:#fc3c44;color:#fff;'
            : 'border:1px solid rgb(var(--adam-ink,255 255 255) / 0.4);background:transparent;color:rgb(var(--adam-ink,255 255 255) / 0.92);');
    const cap = document.createElement('div');
    cap.id = captionId;
    cap.textContent = caption;
    cap.style.cssText = FF + 'font-size:11px;line-height:1.45;color:rgb(var(--adam-ink,255 255 255) / 0.58);';
    col.append(tagRow, btn, cap);
    return { col, btn };
}

export async function maybeShowTelemetryConsent() {
    if (window._adamTelemetryConsentShown || !window.adamBridge?.getTelemetry) return;
    // Claimed before the await, so two overlapping calls cannot both open a popup. It is released again when no popup
    // follows (a failed lookup, or nothing to decide), so a later call asks the main process afresh.
    window._adamTelemetryConsentShown = true;
    const info = await window.adamBridge.getTelemetry().catch(() => null);
    if (!info?.needsPrompt) { window._adamTelemetryConsentShown = false; return; }
    ensureFocusStyle();

    const overlay = document.createElement('div');
    overlay.style.cssText = 'position:fixed;inset:0;z-index:2147483600;background:rgba(0,0,0,0.55);display:flex;align-items:center;justify-content:center;';
    const card = document.createElement('div');
    card.setAttribute('role', 'dialog');
    card.setAttribute('aria-modal', 'true');
    card.setAttribute('aria-labelledby', 'adam-tel-title');
    card.setAttribute('aria-describedby', 'adam-tel-intro');
    card.setAttribute('tabindex', '-1');
    card.style.cssText = FF + 'width:min(540px,92vw);max-height:90vh;overflow:auto;background:rgb(var(--adam-surface,28 28 30));border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.14);' +
        'border-radius:16px;padding:24px;color:rgb(var(--adam-ink,255 255 255) / 0.9);box-shadow:0 20px 60px rgba(0,0,0,0.6);outline:none;';

    const h = document.createElement('div');
    h.id = 'adam-tel-title';
    h.textContent = 'Help improve Adam?';
    h.style.cssText = 'font-size:18px;font-weight:700;margin-bottom:8px;';
    const intro = document.createElement('div');
    intro.id = 'adam-tel-intro';
    intro.textContent = 'Share statistics once a day so we can count how many devices use Adam and what hardware to optimise for. They are tied to a one-way device id, not to your name or account. Nothing is sent until you choose: pick one of the two options below, or say no thanks.';
    intro.style.cssText = 'font-size:12.5px;line-height:1.5;color:rgb(var(--adam-ink,255 255 255) / 0.68);margin-bottom:14px;';

    const row = document.createElement('div');
    row.style.cssText = 'display:flex;flex-wrap:wrap;gap:12px;align-items:stretch;';
    const full = optionColumn({ primary: true, label: 'Share full stats', caption: FULL_LINE, captionId: 'adam-tel-full-cap', tag: 'Recommended' });
    const minimal = optionColumn({ primary: false, label: 'Share minimal stats', caption: MINIMAL_LINE, captionId: 'adam-tel-min-cap' });
    row.append(full.col, minimal.col);

    const no = document.createElement('button');
    no.className = 'adam-tel-focus';
    no.setAttribute('role', 'button');
    no.textContent = 'No thanks';
    no.style.cssText = FF + 'display:block;margin:14px auto 0;background:none;border:none;padding:4px 6px;font-size:12px;' +
        'text-decoration:underline;color:rgb(var(--adam-ink,255 255 255) / 0.72);cursor:pointer;';

    const ps = payloadsOf(info);
    const blocks = { minimal: payloadBlock(ps.minimal, 'Minimal'), standard: payloadBlock(ps.standard, 'Full') };
    const link = viewDataLink(blocks);
    link.className = 'adam-tel-focus';
    const linkRow = document.createElement('div');
    linkRow.style.cssText = 'text-align:center;';
    linkRow.appendChild(link);
    const never = document.createElement('div');
    never.textContent = NEVER_LINE;
    never.style.cssText = 'font-size:11.5px;line-height:1.5;color:rgb(var(--adam-ink,255 255 255) / 0.5);margin-top:14px;';
    const foot = document.createElement('div');
    foot.textContent = 'You can change this any time in Settings → Privacy. Turning it off also asks the server to delete what it holds for this device.';
    foot.style.cssText = 'font-size:11px;line-height:1.5;color:rgb(var(--adam-ink,255 255 255) / 0.42);margin-top:10px;';

    const controls = [full.btn, minimal.btn, no];
    const decide = async (choice) => {
        for (const c of controls) c.disabled = true;
        await window.adamBridge.setTelemetryConsent(choice).catch(() => {});
        overlay.remove();
    };
    full.btn.onclick = () => decide('standard');
    minimal.btn.onclick = () => decide('minimal');
    no.onclick = () => decide(false);

    // Tab stays inside the dialog, in reading order; nothing else (Escape, a click outside) decides anything.
    overlay.addEventListener('keydown', (e) => {
        if (e.key !== 'Tab') return;
        const order = [full.btn, minimal.btn, no, link].filter((c) => !c.disabled);
        const i = order.indexOf(document.activeElement);
        const next = e.shiftKey ? (i <= 0 ? order[order.length - 1] : order[i - 1]) : (i < 0 || i === order.length - 1 ? order[0] : order[i + 1]);
        if (next) { e.preventDefault?.(); next.focus(); }
    });

    card.append(h, intro, row, no, linkRow, blocks.minimal, blocks.standard, never, foot);
    overlay.appendChild(card);
    document.body.appendChild(overlay);
    card.focus();
}

export async function buildTelemetrySection() {
    const { wrap, body } = makeSection('Privacy');
    const info = await window.adamBridge.getTelemetry().catch(() => null);

    if (!info?.available) {
        const note = document.createElement('div');
        note.textContent = 'Off';
        note.style.cssText = FF + 'font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.5);';
        body.appendChild(makeRow('Anonymous usage statistics', note, 'This build has no statistics server configured, so nothing is ever sent.', true));
        return wrap;
    }

    const choices = [['off', 'Off'], ['minimal', 'Minimal'], ['standard', 'Full']];
    let current = info.decision === 'granted' ? (info.level === 'minimal' ? 'minimal' : 'standard') : 'off';
    const seg = document.createElement('div');
    seg.style.cssText = 'display:flex;border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.18);border-radius:8px;overflow:hidden;flex-shrink:0;';
    const segButtons = {};
    const paint = () => {
        for (const [k] of choices) {
            const on = k === current;
            segButtons[k].style.cssText = FF + 'padding:5px 12px;font-size:12px;border:none;cursor:pointer;' +
                (on ? 'background:#fc3c44;color:#fff;font-weight:600;' : 'background:rgb(var(--adam-ink,255 255 255) / 0.06);color:rgb(var(--adam-ink,255 255 255) / 0.7);');
            segButtons[k].setAttribute('aria-pressed', on ? 'true' : 'false');
        }
    };
    const pre = payloadBlock('', '');
    const refresh = async () => {
        const d = await window.adamBridge.getTelemetry().catch(() => null);
        if (!d) return;
        const level = d.level ?? null;
        pre.pre.textContent = level ? JSON.stringify(payloadsOf(d)[level], null, 2) : 'Nothing is sent while statistics are off.';
    };
    for (const [k, label] of choices) {
        const b = document.createElement('button');
        b.textContent = label;
        b.onclick = async () => {
            if (k === current) return;
            current = k;
            paint();
            await window.adamBridge.setTelemetryConsent(k === 'off' ? false : k).catch(() => {});
            if (pre.style.display !== 'none') refresh();
        };
        segButtons[k] = b;
        seg.appendChild(b);
    }
    paint();
    body.appendChild(makeRow('Share anonymous usage statistics', seg,
        'Off sends nothing. Minimal sends app, OS, hardware and screen details and a one-way device id, but nothing about you personally: no user id, connection speed, language or install type. Full adds those four. Going down a level, or off, asks the server to delete what it holds.', false));

    pre.pre.textContent = current === 'off' ? 'Nothing is sent while statistics are off.' : JSON.stringify(payloadsOf(info)[current], null, 2);
    const view = makeBtn('Show data');
    view.onclick = async () => {
        if (pre.style.display === 'none') { await refresh(); pre.style.display = 'block'; view.textContent = 'Hide data'; }
        else { pre.style.display = 'none'; view.textContent = 'Show data'; }
    };
    const row = makeRow('What would be sent', view, info.lastPingAt ? `Last sent ${new Date(info.lastPingAt).toLocaleString()}` : 'Nothing sent yet at this setting', true);
    body.appendChild(row);
    body.appendChild(pre);
    return wrap;
}

setTimeout(() => { maybeShowTelemetryConsent().catch(() => {}); }, 6000);
