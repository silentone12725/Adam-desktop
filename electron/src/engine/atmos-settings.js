// Dolby Atmos rendering needs Cavern (https://github.com/VoidXH/Cavern), which Adam cannot ship: its licence forbids selling
// any part of it and asks for the author's permission for public use. So it is built on the user's machine, from the pinned
// source, after the user has read the terms here. Accepting records the `atmos-cavern-ok` preference; after that the toggle
// switches Atmos on and off without asking again.

export const CAVERN_REPO_URL = 'https://github.com/VoidXH/Cavern';
export const CAVERN_LICENCE_URL = 'https://github.com/VoidXH/Cavern/blob/master/LICENSE.md';

// The toggle enables at once only when the terms were accepted before and the renderer is still installed.
export function canEnableAtOnce(status, prefs) {
    return !!(prefs && prefs['atmos-cavern-ok'] && status && status.installed);
}

// Whether Atmos goes to the engine on a session request: the user wants it and the engine has a renderer for it.
export function atmosWanted(prefs, spatial) {
    return !!(prefs && prefs['atmos-enabled'] && spatial && spatial.mode);
}

export const LICENCE_POINTS = [
    'Cavern is free to use, with no warranty. Its author is not responsible for damage from using it.',
    'You may modify it and share changes for free, linking its repository. Selling any part of it, or showing advertisements in it, is not allowed.',
    'Using it in public (for example a screening) or commercially (for example as an API in another product) needs the author’s permission and a credit with a link to the author.',
    'Because of these terms, Adam does not include Cavern. It downloads the source from the author’s repository and builds it on this computer, for your own use.',
];

function el(tag, css, text) {
    const e = document.createElement(tag);
    if (css) e.style.cssText = css;
    if (text != null) e.textContent = text;
    return e;
}

// Shows the licence popup. Resolves true when Cavern is installed and the terms were accepted, false when the user cancelled
// or the install failed (the failure is shown first).
export function showAtmosPopup({ ENGINE, status, openUrl, fetchFn = fetch }) {
    return new Promise(resolve => {
        const FF = 'font-family:-apple-system,SF Pro Text,system-ui,sans-serif;';
        // A modal <dialog>: Settings is one too, and the top layer ignores z-index, so only a later showModal() draws above it.
        const back = el('dialog', 'position:fixed;inset:0;width:100%;height:100%;max-width:none;max-height:none;margin:0;padding:0;border:0;' +
            'background:rgba(0,0,0,0.55);z-index:2147483000;display:flex;align-items:center;justify-content:center;overflow:hidden;');
        back.addEventListener('cancel', e => e.preventDefault());
        const box = el('div', FF + 'width:440px;max-width:90vw;background:rgb(var(--adam-surface,36 36 38));color:rgb(var(--adam-ink,255 255 255));border-radius:14px;padding:22px 24px;box-shadow:0 20px 60px rgba(0,0,0,0.6);');
        box.appendChild(el('div', 'font-size:16px;font-weight:600;margin-bottom:10px;', 'Spatial Audio needs Cavern'));
        box.appendChild(el('div', 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.7);margin-bottom:10px;line-height:1.45;',
            'Atmos tracks are rendered with Cavern, a separate open-source program under its own licence:'));
        const ul = el('ul', 'margin:0 0 12px 18px;padding:0;font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.85);line-height:1.5;');
        for (const t of LICENCE_POINTS) ul.appendChild(el('li', 'margin-bottom:6px;', t));
        box.appendChild(ul);
        const links = el('div', 'font-size:12px;margin-bottom:12px;');
        for (const [label, url] of [['Read the licence', CAVERN_LICENCE_URL], ['Cavern on GitHub', CAVERN_REPO_URL]]) {
            const a = el('a', 'color:#fc3c44;cursor:pointer;margin-right:14px;text-decoration:none;', label);
            a.onclick = () => openUrl(url);
            links.appendChild(a);
        }
        box.appendChild(links);
        const needs = [];
        if (status && status.supported === false) needs.push('Cavern rendering is not available on this system.');
        else if (!status?.installed) {
            if (!status?.git) needs.push('git is needed and was not found.');
            if (!status?.dotnet) needs.push('The .NET SDK 8.0 is needed and was not found (install the dotnet-sdk package).');
        }
        const msg = el('div', 'font-size:12px;min-height:16px;margin-bottom:12px;color:' + (needs.length ? '#ff9f0a' : 'rgb(var(--adam-ink,255 255 255) / 0.6)') + ';', needs.join(' '));
        box.appendChild(msg);
        const row = el('div', 'display:flex;justify-content:flex-end;gap:10px;');
        const cancel = el('button', FF + 'padding:7px 16px;border-radius:8px;border:0;background:rgb(var(--adam-ink,255 255 255) / 0.12);color:rgb(var(--adam-ink,255 255 255));font-size:12px;cursor:pointer;', 'Cancel');
        const ok = el('button', FF + 'padding:7px 16px;border-radius:8px;border:0;background:#fc3c44;color:#fff;font-size:12px;font-weight:600;cursor:pointer;',
            status?.installed ? 'I agree' : 'Agree and download');
        if (needs.length) { ok.disabled = true; ok.style.opacity = '0.4'; ok.style.cursor = 'default'; }
        row.append(cancel, ok);
        box.appendChild(row);
        back.appendChild(box);
        document.body.appendChild(back);
        if (typeof back.showModal === 'function') { try { back.showModal(); } catch (_) { back.setAttribute('open', ''); } }
        const done = v => { back.remove(); resolve(v); };
        cancel.onclick = () => done(false);
        ok.onclick = async () => {
            ok.disabled = cancel.disabled = true; ok.style.opacity = '0.5';
            if (status?.installed) return done(true);
            try {
                const r = await fetchFn(`${ENGINE}/api/v1/cavern/install`, { method: 'POST' });
                if (!r.ok && r.status !== 409) throw new Error(await r.text());
                for (;;) {
                    await new Promise(res => setTimeout(res, 2000));
                    const s = await fetchFn(`${ENGINE}/api/v1/cavern`).then(x => x.json());
                    const ph = s.install?.phase;
                    if (ph === 'running') { msg.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.6)'; msg.textContent = (s.install.message || 'working') + '…'; continue; }
                    if (ph === 'done' && s.installed) return done(true);
                    throw new Error(s.install?.message || 'the install did not finish');
                }
            } catch (e) {
                msg.style.color = '#ff6b6b';
                msg.textContent = 'Install failed: ' + (e && e.message ? e.message : e);
                cancel.disabled = false; cancel.textContent = 'Close';
            }
        };
    });
}
