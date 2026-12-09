// Settings → Device identity: which Android device Apple sees when this computer signs in for lossless.
//
// The engine decides everything that matters (it refuses a change unless the account is signed out, checks every
// label and file, and does the erasing); this module only shows the state and asks. It uses inline panels, because
// prompt() and confirm() do not work in this renderer, and writes every piece of text with textContent.
//
// The state comes from GET /api/v1/drm/identity: { active, presets, saved, locked, lockReason, maxSaved,
// minPassphrase, token }. A change is a POST with that token in X-Adam-Identity-Token.
import { FF, makeSection, makeRow, makeBtn } from './settings-ui-primitives.js';

const ACCENT = '#fc3c44'; // Apple Music pink: every control in Settings uses it
const TOKEN_HEADER = 'X-Adam-Identity-Token';

export const TEXT = {
    locked: 'Sign out to change the device identity.',
    env: 'Set by the ADAM_DEVICE_PROFILE environment variable, so it cannot be changed here.',
    hint: 'The Android device Apple sees when you sign in for lossless. Only the default has been tested with Apple.',
    none: "You haven't signed in on this identity yet, so changing it has no consequences.",
    erase: 'This computer has signed in before. Changing the device identity erases the current identity (its Android ID ' +
        "and Apple's device records) and creates a new one. Apple will treat this computer as a new device, list it " +
        'among your devices and ask for a verification code at the next sign-in. Save the current identity first if ' +
        'you may want it back.',
    saved: 'The current identity is saved, so you can switch back to it later from the saved list.',
    same: 'This is the identity in use.',
    deleteWarning: "This can't be undone: the identity is removed from this computer. If you may want it back, export it first.",
    exportNote: 'Keep the passphrase: there is no way to recover it. Anyone with the file and the passphrase can use this identity.',
    importNote: 'Only import identities you exported yourself.',
};

/** "Google Pixel 8 (Android 14)". */
export function describe(info) {
    return info?.model ? `${info.model} (Android ${info.release})` : '';
}

/** The options of the dropdown: the built-in devices, then the saved identities. A hand-set model stays selectable. */
export function optionsFor(state) {
    const out = state.presets.map((p) => ({ value: 'preset:' + p.profile, label: describe(p) + (p.profile === 'samsung-s9' ? ' · default' : ''), group: 'Devices' }));
    if (state.active && !state.presets.some((p) => p.profile === state.active.profile)) {
        out.push({ value: 'custom', label: describe(state.active) + ' · set by hand', group: 'Devices' });
    }
    for (const s of state.saved) out.push({ value: 'saved:' + s.id, label: `${s.label}: ${describe(s)}`, group: 'Saved' });
    return out;
}

/** The option that matches the identity in use. */
export function selectedValue(state) {
    if (state.active.savedAs) return 'saved:' + state.active.savedAs;
    if (state.presets.some((p) => p.profile === state.active.profile)) return 'preset:' + state.active.profile;
    return 'custom';
}

/**
 * What changing to `selected` costs. 'same': nothing to do. 'none': this computer never signed in on the current
 * identity. 'saved': the current identity is saved, nothing is lost. 'erase': it is erased unless saved first.
 */
export function consequenceFor(state, selected) {
    if (selected === selectedValue(state)) return 'same';
    if (!state.active.registered) return 'none';
    if (state.active.savedAs) return 'saved';
    return 'erase';
}

/** Which controls are usable, from the state alone. */
export function viewModel(state, selected) {
    const changeable = !state.locked && !state.active.fromEnv;
    return {
        selectDisabled: !changeable,
        reason: state.locked ? TEXT.locked : state.active.fromEnv ? TEXT.env : '',
        canApply: changeable && selected !== selectedValue(state) && selected !== 'custom',
        canSave: !state.active.savedAs && state.saved.length < state.maxSaved,
        atLimit: state.saved.length >= state.maxSaved,
        canSwitchSaved: changeable,
    };
}

/** The engine's label rule, so a bad label is caught before the request. The engine decides in the end. */
export function validLabel(s) {
    const t = String(s ?? '').trim();
    return [...t].length >= 1 && [...t].length <= 40 && /^[\p{L}\p{Nd} ._\-()'&+#@:]+$/u.test(t) && !/ {2}/.test(t);
}

export function bytesToBase64(bytes) {
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    return btoa(s);
}

/** For the sign-in sheet: the device line, or '' when the engine cannot say. */
export async function fetchDeviceLabel({ engine, fetchFn = fetch }) {
    try {
        const r = await fetchFn(`${engine.replace(/\/+$/, '')}/api/v1/drm/identity`, { signal: AbortSignal.timeout(4000) });
        if (!r.ok) return '';
        const st = await r.json();
        return describe(st?.active);
    } catch { return ''; }
}

function pill(text, danger) {
    const b = document.createElement('button');
    b.type = 'button';
    b.textContent = text;
    b.style.cssText = FF + 'padding:6px 12px;border-radius:8px;font-size:12.5px;font-weight:600;cursor:pointer;border:0.5px solid ' +
        (danger ? `#ff453a;background:#ff453a;color:#fff;` : 'rgba(255,255,255,0.18);background:rgba(255,255,255,0.08);color:rgba(255,255,255,0.88);');
    return b;
}

function accentPill(text) {
    const b = pill(text, false);
    b.style.background = ACCENT; b.style.borderColor = ACCENT; b.style.color = '#fff';
    return b;
}

function textBlock(text, css) {
    const d = document.createElement('div');
    d.textContent = text;
    d.style.cssText = FF + css;
    return d;
}

function field(type, placeholder, label) {
    const i = document.createElement('input');
    i.type = type;
    i.placeholder = placeholder;
    i.setAttribute('aria-label', label);
    if (type === 'password') i.setAttribute('autocomplete', 'new-password');
    i.style.cssText = FF + 'width:100%;box-sizing:border-box;padding:8px 10px;margin-top:8px;border-radius:6px;' +
        'border:0.5px solid rgba(255,255,255,0.2);background:rgba(255,255,255,0.07);color:rgba(255,255,255,0.85);font-size:13px;outline:none;accent-color:' + ACCENT + ';';
    return i;
}

const rowOf = (...kids) => { const r = document.createElement('div'); r.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px;margin-top:12px;'; r.append(...kids); return r; };

/**
 * The Settings section. `bridge` is window.adamBridge (identitySaveFile / identityOpenFile).
 * @returns {Promise<HTMLElement>}
 */
export async function buildIdentitySection({ engine, bridge = globalThis.window?.adamBridge, fetchFn = fetch, onChanged = () => {} }) {
    const { wrap, body } = makeSection('Device identity');
    const base = `${engine.replace(/\/+$/, '')}/api/v1/drm/identity`;
    let state = null;
    let selected = null;
    let panel = null;      // { kind, ... } or null
    let note = null;       // { text, error }
    let busy = false;
    let failedToLoad = false;

    async function call(method, route, { json, raw } = {}) {
        const headers = {};
        if (method !== 'GET') { headers['Content-Type'] = 'application/json'; headers[TOKEN_HEADER] = state?.token ?? ''; }
        const r = await fetchFn(base + route, { method, headers, body: json === undefined ? undefined : JSON.stringify(json), signal: AbortSignal.timeout(90_000) });
        if (!r.ok) {
            const msg = ((await r.text().catch(() => '')) || '').trim();
            throw new Error(r.status === 403 ? 'This page is out of date. Close and reopen Settings, then try again.' : (msg || `The request failed (${r.status}).`));
        }
        return raw ? r.arrayBuffer() : r.json();
    }

    async function load() {
        try { state = await call('GET', ''); failedToLoad = false; } catch { failedToLoad = true; }
        selected = state ? selectedValue(state) : null;
    }

    function setNote(text, error = false) { note = text ? { text, error } : null; }

    async function run(task, okText) {
        if (busy) return false;
        busy = true; render();
        try {
            const res = await task();
            if (res && typeof res === 'object' && res.active) { state = res; selected = selectedValue(state); }
            setNote(okText ?? '', false);
            panel = null;
            return true;
        } catch (e) {
            setNote(String(e?.message || e), true);
            return false;
        } finally {
            busy = false;
            render();
        }
    }

    // ── panels ────────────────────────────────────────────────────────────────
    function applyPanel() {
        const vm = viewModel(state, selected);
        const kind = consequenceFor(state, selected);
        const box = document.createElement('div');
        box.style.cssText = 'padding:4px 0 14px;';
        box.setAttribute('role', 'group');
        box.setAttribute('aria-label', 'Confirm the device identity change');
        const target = optionsFor(state).find((o) => o.value === selected);
        box.appendChild(textBlock(`Switch to ${target?.label ?? ''}?`, 'font-size:13px;font-weight:600;color:rgba(255,255,255,0.9);margin-bottom:6px;'));
        box.appendChild(textBlock(TEXT[kind] ?? '', 'font-size:12px;line-height:1.55;color:rgba(255,255,255,0.7);'));
        const cancel = pill('Cancel');
        cancel.onclick = () => { panel = null; render(); };
        const [targetKind, targetValue] = String(selected).split(/:(.*)/s);
        const request = (saveCurrentAs) => ({ kind: targetKind, value: targetValue, ...(saveCurrentAs ? { saveCurrentAs } : {}) });
        const doApply = (saveAs, okText) => run(async () => call('POST', '/apply', { json: request(saveAs) }), okText);
        const done = `Device identity changed to ${target?.label ?? ''}. ${state.active.registered ? 'Sign in again to register it with Apple.' : ''}`.trim();
        if (kind === 'erase') {
            const name = field('text', 'Name for the saved identity', 'Name for the saved identity');
            name.value = 'Previous identity';
            name.maxLength = 40;
            const msg = textBlock('', 'font-size:12px;min-height:16px;color:#ff453a;margin-top:6px;');
            msg.setAttribute('role', 'status');
            const saveFirst = accentPill('Save current, then switch');
            saveFirst.disabled = vm.atLimit;
            saveFirst.onclick = () => {
                if (!validLabel(name.value)) { msg.textContent = 'Use 1 to 40 letters, digits, spaces and . _ - ( ) \' & + # @ :'; return; }
                doApply(name.value.trim(), done);
            };
            const erase = pill('Switch without saving', true);
            erase.onclick = () => doApply('', done);
            box.append(name, msg);
            if (vm.atLimit) box.appendChild(textBlock('You have reached the limit of saved identities. Delete one first, or switch without saving.', 'font-size:11.5px;color:rgba(255,255,255,0.5);margin-top:4px;'));
            box.appendChild(rowOf(cancel, saveFirst, erase));
        } else {
            const go = accentPill('Switch');
            go.onclick = () => doApply('', done);
            box.appendChild(rowOf(cancel, go));
        }
        return box;
    }

    function savePanel() {
        const box = document.createElement('div');
        box.style.cssText = 'padding:4px 0 14px;';
        box.appendChild(textBlock('Save the current identity so you can switch back to it later.', 'font-size:12px;color:rgba(255,255,255,0.7);'));
        const name = field('text', 'Name', 'Name for the saved identity');
        name.maxLength = 40;
        const msg = textBlock('', 'font-size:12px;min-height:16px;color:#ff453a;margin-top:6px;');
        msg.setAttribute('role', 'status');
        const cancel = pill('Cancel'); cancel.onclick = () => { panel = null; render(); };
        const save = accentPill('Save');
        save.onclick = () => {
            if (!validLabel(name.value)) { msg.textContent = 'Use 1 to 40 letters, digits, spaces and . _ - ( ) \' & + # @ :'; return; }
            run(() => call('POST', '/save', { json: { label: name.value.trim() } }), `Saved “${name.value.trim()}”.`);
        };
        name.addEventListener('keydown', (e) => { if (e.key === 'Enter') save.click(); });
        box.append(name, msg, rowOf(cancel, save));
        return box;
    }

    function exportPanel(p) {
        const box = document.createElement('div');
        box.style.cssText = 'padding:4px 0 14px;';
        box.appendChild(textBlock(`Export ${p.label ?? 'the current identity'} as an encrypted zip file.`, 'font-size:12px;color:rgba(255,255,255,0.7);'));
        const label = p.source === 'active' ? field('text', 'Name stored in the file', 'Name stored in the file') : null;
        if (label) { label.value = 'My identity'; label.maxLength = 40; box.appendChild(label); }
        const one = field('password', `Passphrase (at least ${state.minPassphrase} characters)`, 'Passphrase');
        const two = field('password', 'Repeat the passphrase', 'Repeat the passphrase');
        const msg = textBlock('', 'font-size:12px;min-height:16px;color:#ff453a;margin-top:6px;');
        msg.setAttribute('role', 'status');
        const cancel = pill('Cancel'); cancel.onclick = () => { one.value = two.value = ''; panel = null; render(); };
        const go = accentPill('Export…');
        go.onclick = async () => {
            if (label && !validLabel(label.value)) { msg.textContent = 'Use 1 to 40 letters, digits, spaces and . _ - ( ) \' & + # @ :'; return; }
            if ([...one.value].length < state.minPassphrase) { msg.textContent = `The passphrase needs at least ${state.minPassphrase} characters.`; return; }
            if (one.value !== two.value) { msg.textContent = 'The two passphrases differ.'; return; }
            const pass = one.value;
            one.value = two.value = '';
            const fileLabel = label ? label.value.trim() : p.label;
            await run(async () => {
                const buf = await call('POST', '/export', { raw: true, json: { source: p.source, id: p.id, label: label ? label.value.trim() : undefined, passphrase: pass } });
                const res = await bridge?.identitySaveFile?.(fileLabel, new Uint8Array(buf));
                if (res?.canceled) throw new Error('Export cancelled. Nothing was saved.');
                if (!res?.ok) throw new Error('The file could not be saved.');
                return { exportedAs: res.name };
            }, 'Exported. ' + TEXT.exportNote);
        };
        box.append(...[one, two, msg, textBlock(TEXT.exportNote, 'font-size:11.5px;line-height:1.5;color:rgba(255,255,255,0.5);margin-top:4px;'), rowOf(cancel, go)]);
        return box;
    }

    function importPanel(p) {
        const box = document.createElement('div');
        box.style.cssText = 'padding:4px 0 14px;';
        box.appendChild(textBlock('Enter the passphrase this identity was exported with.', 'font-size:12px;color:rgba(255,255,255,0.7);'));
        box.appendChild(textBlock(TEXT.importNote, 'font-size:11.5px;color:rgba(255,255,255,0.5);margin-top:4px;'));
        const pass = field('password', 'Passphrase', 'Passphrase');
        const msg = textBlock('', 'font-size:12px;min-height:16px;color:#ff453a;margin-top:6px;');
        msg.setAttribute('role', 'status');
        const cancel = pill('Cancel'); cancel.onclick = () => { pass.value = ''; panel = null; render(); };
        const go = accentPill('Import');
        go.onclick = async () => {
            if (!pass.value) { msg.textContent = 'Enter the passphrase.'; return; }
            const value = pass.value;
            pass.value = '';
            await run(() => call('POST', '/import', { json: { passphrase: value, data: bytesToBase64(p.bytes) } }), 'Imported. It is in the saved list.');
        };
        pass.addEventListener('keydown', (e) => { if (e.key === 'Enter') go.click(); });
        box.append(pass, msg, rowOf(cancel, go));
        return box;
    }

    function deletePanel(p) {
        const box = document.createElement('div');
        box.style.cssText = 'padding:4px 0 14px;';
        box.setAttribute('role', 'alertdialog');
        box.appendChild(textBlock(`Delete “${p.label}”?`, 'font-size:13px;font-weight:600;color:rgba(255,255,255,0.9);margin-bottom:6px;'));
        box.appendChild(textBlock(TEXT.deleteWarning, 'font-size:12px;line-height:1.55;color:rgba(255,255,255,0.7);'));
        const cancel = pill('Cancel'); cancel.onclick = () => { panel = null; render(); };
        const exp = accentPill('Export first…');
        exp.onclick = () => { panel = { kind: 'export', source: 'saved', id: p.id, label: `“${p.label}”` }; render(); };
        const del = pill('Delete', true);
        del.onclick = () => run(() => call('POST', '/delete', { json: { id: p.id } }), `Deleted “${p.label}”.`);
        box.appendChild(rowOf(cancel, exp, del));
        return box;
    }

    // ── main render ───────────────────────────────────────────────────────────
    function render() {
        body.textContent = '';
        if (!state) {
            body.appendChild(makeRow('Device model', textBlock(failedToLoad ? 'Unavailable' : 'Loading…', 'font-size:13px;color:rgba(255,255,255,0.5);'),
                'The engine did not answer. Restart Adam and try again.', true));
            return;
        }
        const vm = viewModel(state, selected);

        const select = document.createElement('select');
        select.id = 'adam-identity-select';
        select.setAttribute('aria-label', 'Device model');
        select.style.cssText = FF + 'min-width:230px;padding:6px 8px;border-radius:8px;font-size:13px;color-scheme:dark;' +
            'border:0.5px solid rgba(255,255,255,0.2);background:rgba(255,255,255,0.08);color:rgba(255,255,255,0.88);accent-color:' + ACCENT + ';' +
            (vm.selectDisabled || busy ? 'opacity:0.45;cursor:not-allowed;' : 'cursor:pointer;');
        const groups = {};
        for (const o of optionsFor(state)) {
            if (!groups[o.group]) { groups[o.group] = document.createElement('optgroup'); groups[o.group].setAttribute('label', o.group); select.appendChild(groups[o.group]); }
            const opt = document.createElement('option');
            opt.value = o.value;
            opt.textContent = o.label;
            groups[o.group].appendChild(opt);
        }
        select.value = selected;
        select.disabled = vm.selectDisabled || busy;
        select.onchange = () => { selected = select.value; panel = null; setNote(''); render(); };

        const apply = makeBtn('Apply…');
        apply.disabled = !vm.canApply || busy;
        apply.style.cssText += `background:${vm.canApply && !busy ? ACCENT : 'rgba(255,255,255,0.12)'};color:${vm.canApply && !busy ? '#fff' : 'rgba(255,255,255,0.4)'};` + (vm.canApply && !busy ? '' : 'cursor:not-allowed;');
        apply.onmouseenter = apply.onmouseleave = null;
        apply.onclick = () => { panel = { kind: 'apply' }; setNote(''); render(); };

        const ctl = document.createElement('div');
        ctl.style.cssText = 'display:flex;align-items:center;gap:8px;';
        ctl.append(select, apply);
        body.appendChild(makeRow('Device model', ctl, vm.reason || TEXT.hint, false));

        if (state.saved.length) {
            const list = document.createElement('div');
            list.style.cssText = 'padding:8px 0 4px;border-bottom:0.5px solid rgba(255,255,255,0.07);';
            list.appendChild(textBlock('Saved identities', 'font-size:11px;font-weight:600;color:rgba(255,255,255,0.4);text-transform:uppercase;letter-spacing:0.06em;margin-bottom:4px;'));
            for (const s of state.saved) {
                const r = document.createElement('div');
                r.style.cssText = 'display:flex;align-items:center;gap:8px;padding:5px 0;flex-wrap:wrap;';
                const name = textBlock(`${s.label}`, 'flex:1;min-width:120px;font-size:13px;color:rgba(255,255,255,0.88);');
                name.appendChild(textBlock(`${describe(s)}${state.active.savedAs === s.id ? ' · in use' : ''}`, 'font-size:11px;color:rgba(255,255,255,0.38);'));
                const sw = pill('Switch…'); sw.disabled = !vm.canSwitchSaved || state.active.savedAs === s.id || busy;
                sw.onclick = () => { selected = 'saved:' + s.id; panel = { kind: 'apply' }; setNote(''); render(); };
                const ex = pill('Export…'); ex.disabled = busy;
                ex.onclick = () => { panel = { kind: 'export', source: 'saved', id: s.id, label: `“${s.label}”` }; setNote(''); render(); };
                const de = pill('Delete…'); de.disabled = busy;
                de.onclick = () => { panel = { kind: 'delete', id: s.id, label: s.label }; setNote(''); render(); };
                for (const b of [sw, ex, de]) if (b.disabled) b.style.opacity = '0.45';
                r.append(name, sw, ex, de);
                list.appendChild(r);
            }
            body.appendChild(list);
        }

        const actions = document.createElement('div');
        actions.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px;padding:12px 0;align-items:center;';
        const save = pill('Save current…'); save.disabled = !vm.canSave || busy;
        save.onclick = () => { panel = { kind: 'save' }; setNote(''); render(); };
        const exp = pill('Export current…'); exp.disabled = busy;
        exp.onclick = () => { panel = { kind: 'export', source: 'active', label: 'the current identity' }; setNote(''); render(); };
        const imp = pill('Import…'); imp.disabled = busy;
        imp.onclick = async () => {
            setNote('');
            const res = await bridge?.identityOpenFile?.().catch(() => null);
            if (res?.canceled) return;
            if (!res?.ok) {
                setNote(res?.error === 'too-large' ? 'That file is too large to be an identity.' : res?.error === 'invalid' ? 'That file is not an identity export.' : 'The file could not be read.', true);
                render();
                return;
            }
            panel = { kind: 'import', bytes: res.bytes };
            render();
        };
        for (const b of [save, exp, imp]) if (b.disabled) b.style.opacity = '0.45';
        actions.append(save, exp, imp);
        if (vm.atLimit) actions.appendChild(textBlock(`Limit of ${state.maxSaved} saved identities reached.`, 'font-size:11.5px;color:rgba(255,255,255,0.5);'));
        body.appendChild(actions);

        if (panel) {
            const p = panel.kind === 'apply' ? applyPanel() : panel.kind === 'save' ? savePanel() : panel.kind === 'export' ? exportPanel(panel)
                : panel.kind === 'import' ? importPanel(panel) : deletePanel(panel);
            body.appendChild(p);
        }
        if (note) {
            const n = textBlock(note.text, `font-size:12px;line-height:1.5;padding:0 0 12px;color:${note.error ? '#ff453a' : 'rgba(255,255,255,0.6)'};`);
            n.setAttribute('role', 'status');
            body.appendChild(n);
        }
    }

    await load();
    render();
    onChanged(state);
    return wrap;
}
