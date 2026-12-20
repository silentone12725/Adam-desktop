// Settings → Your data: "Delete all Adam data…" with an inline confirmation (prompt() and confirm() do not work in
// this renderer). The deletion itself is done by the main process, which decides the folders; the page only
// confirms with a fixed word.
import { FF, makeSection, makeRow, makeBtn } from './settings-ui-primitives.js';

const WHAT_IS_DELETED = [
    'Your Adam settings and the Apple Music sign-in, including the saved session and device identity',
    'Cached and pre-downloaded audio, other caches and logs',
];
const AFTER = 'Adam closes when this is done and starts fresh, signed out, the next time you open it.';
const WHAT_STAYS = 'Music you exported or downloaded to your own folders is not touched, and nothing in your Apple Music account changes. Launch at login and link associations are not removed: turn those off in Settings first if you want them gone.';

function confirmButton(text, danger) {
    const b = document.createElement('button');
    b.textContent = text;
    b.style.cssText = FF + 'padding:7px 14px;border-radius:8px;font-size:13px;font-weight:600;cursor:pointer;border:0.5px solid ' +
        (danger ? '#ff453a;background:#ff453a;color:#fff;' : 'rgb(var(--adam-ink,255 255 255) / 0.18);background:rgb(var(--adam-ink,255 255 255) / 0.08);color:rgb(var(--adam-ink,255 255 255) / 0.88);');
    return b;
}

export function buildDataSection() {
    const { wrap, body } = makeSection('Your data');

    const open = makeBtn('Delete all Adam data…');
    body.appendChild(makeRow('Delete all Adam data', open,
        'Removes Adam\'s settings, sign-in, caches and logs from this computer. Do this before uninstalling if you want your data gone.', true));

    const panel = document.createElement('div');
    panel.style.cssText = 'display:none;padding:4px 0 14px;';
    const intro = document.createElement('div');
    intro.textContent = 'This permanently deletes:';
    intro.style.cssText = FF + 'font-size:12.5px;color:rgb(var(--adam-ink,255 255 255) / 0.85);margin-bottom:6px;';
    const list = document.createElement('ul');
    list.style.cssText = FF + 'margin:0 0 8px;padding-left:18px;font-size:12px;line-height:1.55;color:rgb(var(--adam-ink,255 255 255) / 0.7);';
    for (const t of WHAT_IS_DELETED) { const li = document.createElement('li'); li.textContent = t; list.appendChild(li); }
    const stays = document.createElement('div');
    stays.textContent = AFTER + ' ' + WHAT_STAYS;
    stays.style.cssText = FF + 'font-size:11.5px;line-height:1.5;color:rgb(var(--adam-ink,255 255 255) / 0.5);margin-bottom:12px;';
    const status = document.createElement('div');
    status.setAttribute('role', 'status');
    status.style.cssText = FF + 'font-size:12px;min-height:16px;color:#ff453a;margin-bottom:8px;';
    const row = document.createElement('div');
    row.style.cssText = 'display:flex;gap:10px;';
    const cancel = confirmButton('Cancel', false);
    const go = confirmButton('Delete and quit', true);
    row.append(cancel, go);
    panel.append(intro, list, stays, status, row);
    body.appendChild(panel);

    const close = () => { panel.style.display = 'none'; open.style.display = ''; status.textContent = ''; };
    open.onclick = () => { panel.style.display = 'block'; open.style.display = 'none'; cancel.focus(); };
    cancel.onclick = close;
    go.onclick = async () => {
        go.disabled = cancel.disabled = true;
        status.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.7)';
        status.textContent = 'Deleting… Adam will close.';
        let res = null;
        try { res = await window.adamBridge.deleteAllData('DELETE'); } catch { res = null; }
        if (res?.ok) return; // the app is closing
        go.disabled = cancel.disabled = false;
        status.style.color = '#ff453a';
        status.textContent = res?.error === 'no data found' ? 'There is no Adam data on this computer.' : 'Nothing was deleted: ' + (res?.error || 'the request failed') + '.';
    };
    return wrap;
}
