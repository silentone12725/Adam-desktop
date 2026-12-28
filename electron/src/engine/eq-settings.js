// Settings → Audio → Equalizer (AutoEQ). The engine fetches AutoEQ's published corrections for a headphone and stores them as
// one parametric EQ that every playback path applies; this section searches the headphone list, picks a target curve, shows
// what is stored, and imports and exports the EqualizerAPO text format other players use.

import { FF, makeSection, makeRow, makeBtn, makeInput, _adamIOSToggle } from './settings-ui-primitives.js';
import { responseDb, logFreqs, isOff } from './eq-curve.js';
import { makeThemedSelect, ensureScrollStyles } from './themed-select.js';

// A one-line description of the stored EQ.
export function summarizeEq(s) {
    const on = (s?.bands || []).filter(b => b.enabled);
    if (!on.length) return 'Off';
    const pre = s.preamp ? `, preamp ${s.preamp > 0 ? '+' : ''}${(+s.preamp).toFixed(1)} dB` : '';
    return `${on.length} band${on.length === 1 ? '' : 's'}${pre}`;
}

export function bandLabel(b) {
    const f = b.freq >= 1000 ? `${+(b.freq / 1000).toFixed(2)} kHz` : `${Math.round(b.freq)} Hz`;
    const g = `${b.gain > 0 ? '+' : ''}${(+b.gain).toFixed(1)} dB`;
    return `${b.type}  ${f}  ${g}  Q ${(+b.q).toFixed(2)}`;
}

// Targets as the engine lists them: either plain names or objects with a name.
export function targetNames(t) {
    const list = Array.isArray(t) ? t : (t?.targets || []);
    return list.map(x => (typeof x === 'string' ? x : x?.name || x?.label)).filter(Boolean);
}

const PINK = '#fc3c44';

// What the Equalizer section is editing: 'manual' (the saved manual EQ) or a device key. Shared by the Equalizer and Device
// presets sections, which sit on the same page.
export const eqEditor = {
    target: 'manual',
    subs: new Set(),
    set(t) { this.target = t || 'manual'; this.emit('target'); },
    emit(why) { for (const f of [...this.subs]) { try { f(why); } catch (_) { /* a closed section */ } } },
};

// One subscription for the engine's "eq" event: the WebAudio chain and any open Equalizer or Device presets section follow.
let _eqEventsWired = false;
export function registerEqEvents(engine = window._adamEngine, sync = () => window._adamEqSync?.()) {
    if (_eqEventsWired || !engine?.on) return;
    _eqEventsWired = true;
    engine.on('eq', () => { sync(); window._adamEqQuick?.refresh?.(); eqEditor.emit('event'); });
}

const q = target => (target === 'manual' ? '' : `?device=${encodeURIComponent(target)}`);
const EMPTY = { preamp: 0, bands: [] };

function numInput(value, step, w) {
    const i = document.createElement('input');
    i.type = 'number'; i.value = value; i.step = step;
    i.style.cssText = FF + `width:${w}px;padding:4px 6px;border-radius:6px;font-size:12px;box-sizing:border-box;` +
        'background:rgb(var(--adam-ink,255 255 255) / 0.07);color:rgb(var(--adam-ink,255 255 255) / 0.88);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.2);';
    return i;
}

export function buildEqSection({ ENGINE, onChange = () => {}, fetchFn = fetch }) {
    const { wrap, body } = makeSection('Equalizer (AutoEQ)');
    const api = async (path, init) => {
        const r = await fetchFn(`${ENGINE}/api/v1/eq${path}`, init);
        if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
        return r;
    };
    const json = (method, obj) => ({ method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(obj) });

    let st = null;            // GET /eq: the active EQ and where it came from
    let edit = { ...EMPTY };  // the editor's target settings
    let deviceName = '';
    let editTarget = null;    // the target `edit` was loaded for
    let loadSeq = 0;          // only the newest load() may replace the editor

    const header = document.createElement('div');
    header.style.cssText = FF + 'display:flex;align-items:center;gap:10px;padding:2px 0 8px;font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.55);';
    const status = document.createElement('div');
    status.style.cssText = FF + 'font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.7);text-align:right;';
    const msg = document.createElement('div');
    msg.style.cssText = FF + 'font-size:11px;min-height:15px;padding:0 0 8px;color:rgb(var(--adam-ink,255 255 255) / 0.45);';
    const note = (text, bad) => { msg.textContent = text; msg.style.color = bad ? '#ff6b6b' : 'rgb(var(--adam-ink,255 255 255) / 0.45)'; };

    // Graph
    const canvas = document.createElement('canvas');
    canvas.width = 1200; canvas.height = 260;
    canvas.style.cssText = 'width:100%;height:130px;display:block;border-radius:8px;background:rgba(0,0,0,0.25);';
    const caption = document.createElement('div');
    caption.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);padding:4px 0 10px;line-height:1.5;';
    function draw() {
        const g = canvas.getContext('2d'), W = canvas.width, H = canvas.height;
        g.clearRect(0, 0, W, H);
        const x = f => W * Math.log(f / 20) / Math.log(1000), y = db => H / 2 - (db / 12) * (H / 2 - 12);
        const ink = getComputedStyle(document.documentElement).getPropertyValue('--adam-ink').trim() || '255 255 255'; // canvas cannot read var()
        g.strokeStyle = `rgb(${ink} / 0.1)`; g.fillStyle = `rgb(${ink} / 0.35)`; g.font = '20px system-ui'; g.lineWidth = 1;
        for (const f of [50, 100, 200, 500, 1000, 2000, 5000, 10000]) {
            g.beginPath(); g.moveTo(x(f), 0); g.lineTo(x(f), H); g.stroke();
            g.fillText(f >= 1000 ? f / 1000 + 'k' : String(f), x(f) + 3, H - 6);
        }
        for (const d of [-12, -6, 0, 6, 12]) { g.beginPath(); g.moveTo(0, y(d)); g.lineTo(W, y(d)); g.stroke(); }
        const sr = window._adamSampleRate?.() || 48000, fs = logFreqs(200);
        const db = responseDb(edit, fs, sr);
        g.strokeStyle = PINK; g.lineWidth = 3; g.beginPath();
        fs.forEach((f, i) => { const yy = Math.max(2, Math.min(H - 2, y(db[i]))); i ? g.lineTo(x(f), yy) : g.moveTo(x(f), yy); });
        g.stroke();
        const lines = [];
        const t = eqEditor.target;
        lines.push(t === 'manual' ? 'Manual EQ' : `Device: ${deviceName || t}`);
        if (st && ((t === 'manual' && st.mode !== 'manual') || (t !== 'manual' && !(st.mode === 'device' && st.device === t)))) lines.push('Not playing on this output');
        if (isOff(edit)) lines.push('Off');
        lines.push('Lossless uses a 10-band approximation' + (window._adamSampleRate?.() ? '' : '; drawn at 48 kHz'));
        caption.textContent = lines.join(' · ');
    }

    // Band editor
    const bandsBox = document.createElement('div');
    bandsBox.style.cssText = 'padding:0 0 10px;display:flex;flex-direction:column;gap:6px;';
    let saveTimer = null, saveFor = null;
    function scheduleSave() {
        draw();
        // Bound now: the editor may show another target by the time the timer fires.
        const target = editTarget ?? eqEditor.target, settings = edit;
        if (saveFor === target) clearTimeout(saveTimer);
        saveFor = target;
        saveTimer = setTimeout(async () => {
            try {
                await api(q(target), json('PUT', { preamp: +settings.preamp || 0, bands: settings.bands }));
                note('Saved' + (st && !playsTarget(target) ? '. Not playing on this output' : '.'));
            } catch (e) { note(e.message, true); }
        }, 350);
    }
    const playsTarget = (t) => (t === 'manual' ? st?.mode === 'manual' : st?.mode === 'device' && st?.device === t);
    function renderBands() {
        bandsBox.textContent = '';
        const pre = document.createElement('div');
        pre.style.cssText = 'display:flex;align-items:center;gap:8px;' + FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.6);';
        const pi = numInput(edit.preamp ?? 0, '0.1', 70);
        pi.oninput = () => { edit.preamp = parseFloat(pi.value) || 0; scheduleSave(); };
        pre.append('Preamp', pi, 'dB');
        bandsBox.appendChild(pre);
        edit.bands.forEach((b, i) => {
            const row = document.createElement('div');
            row.style.cssText = 'display:flex;align-items:center;gap:6px;flex-wrap:wrap;';
            const on = document.createElement('input'); on.type = 'checkbox'; on.checked = !!b.enabled;
            on.onchange = () => { b.enabled = on.checked; scheduleSave(); };
            const ty = makeThemedSelect(document, { compact: true, minWidth: 64 });
            for (const k of ['PK', 'LSC', 'HSC']) ty.addOption(k, k);
            ty.value = b.type; ty.onchange = () => { b.type = ty.value; scheduleSave(); };
            const mk = (key, step, w, unit) => {
                const inp = numInput(b[key], step, w);
                inp.oninput = () => { const v = parseFloat(inp.value); if (Number.isFinite(v)) { b[key] = v; scheduleSave(); } };
                const l = document.createElement('span'); l.textContent = unit;
                l.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);';
                return [inp, l];
            };
            const rm = makeBtn('Remove');
            rm.onclick = () => { edit.bands.splice(i, 1); renderBands(); scheduleSave(); };
            row.append(on, ty, ...mk('freq', '1', 74, 'Hz'), ...mk('gain', '0.1', 62, 'dB'), ...mk('q', '0.05', 58, 'Q'), rm);
            bandsBox.appendChild(row);
        });
        const add = makeBtn('Add band');
        add.onclick = () => {
            if (edit.bands.length >= 64) { note('At most 64 bands.', true); return; }
            edit.bands.push({ type: 'PK', freq: 1000, gain: 0, q: 1, enabled: true });
            renderBands(); scheduleSave();
        };
        bandsBox.appendChild(add);
    }

    const resetBtn = makeBtn('Reset');
    resetBtn.onclick = async () => {
        try { await api(q(eqEditor.target), { method: 'DELETE' }); await load(); onChange(); note('Equalizer turned off.'); }
        catch (e) { note(e.message, true); }
    };
    const backBtn = makeBtn('Back to this output');
    backBtn.onclick = () => eqEditor.set(st?.mode === 'device' ? st.device : 'manual');
    async function load() {
        const seq = ++loadSeq;
        let next;
        try { next = await (await api('')).json(); } catch (_) { if (seq === loadSeq) status.textContent = 'Unavailable'; return; }
        const t = eqEditor.target;
        let settings = next.manual, name = '';
        if (t !== 'manual') {
            const d = await (await api(`/devices/${encodeURIComponent(t)}`)).json();
            settings = d.settings;
            name = d.alias || '';
        }
        if (seq !== loadSeq) return;
        st = next; deviceName = name; editTarget = t;
        edit = JSON.parse(JSON.stringify(settings || EMPTY));
        edit.bands = edit.bands || [];
        header.textContent = t === 'manual' ? 'Editing: Manual EQ' : `Editing: ${deviceName || 'device preset'}`;
        header.appendChild(backBtn);
        backBtn.style.display = (t === 'manual' && st.mode !== 'device') || (st.mode === 'device' && st.device === t) ? 'none' : '';
        status.textContent = summarizeEq(st) + (st.mode === 'bypass' ? ' (bypassed)' : st.mode === 'device' ? ' (device)' : '');
        resetBtn.style.opacity = '1';
        onSwitch._cb.checked = st.mode !== 'bypass' && (st.bands || []).some(b => b.enabled);
        renderBands();
        draw();
    }
    eqEditor.subs.add(() => { if (wrap.isConnected) load(); });

    const top = document.createElement('div');
    top.style.cssText = 'display:flex;align-items:center;gap:10px;';
    // On/off without losing the bands: the same bypass/restore the nav-bar button uses.
    const onSwitch = _adamIOSToggle(false, async v => {
        try {
            await api('/active', json('PUT', { mode: v ? 'restore' : 'bypass' })); await load(); onChange(); window._adamEqQuick?.refresh?.();
            if (v && st?.mode === 'bypass') note('There is no equalizer to turn on yet: add a band or pick your headphones below.', true);
        }
        catch (e) { note(e.message, true); await load(); }
    });
    onSwitch.title = 'Equalizer on or off';
    top.append(status, onSwitch, resetBtn);
    body.appendChild(makeRow('Current equalizer', top, 'One correction for every sound: lossless, AAC, Atmos and music-video audio', false));
    {   // the quick on/off button in the nav bar: off by default, shown only while an EQ is set up
        const bridge = window.adamBridge;
        const quick = _adamIOSToggle(false, v => {
            bridge?.setTweak?.('showEqButton', v);
            window.dispatchEvent(new CustomEvent('adam-eq-button-pref', { detail: v }));
        });
        Promise.resolve(bridge?.getPrefs?.()).then(p => { if (p?.showEqButton === true) quick._cb.checked = true; }).catch(() => {});
        body.appendChild(makeRow('Show EQ button', quick, 'A quick equalizer on/off button next to the back and forward arrows. Shown only while an EQ is set up.', false));
    }
    body.appendChild(header);
    body.appendChild(canvas);
    body.appendChild(caption);
    body.appendChild(bandsBox);

    // Search
    const searchWrap = document.createElement('div');
    searchWrap.style.cssText = 'padding:4px 0 10px;';
    const search = makeInput('search', 'Find your headphones (for example “HD 650”)');
    search.style.marginTop = '0';
    const targetSel = makeThemedSelect(document, { placeholder: 'Target curve: default for the headphone type' });
    targetSel.wrap.style.marginTop = '8px';
    targetSel.addOption('', 'Target curve: default for the headphone type');
    const results = document.createElement('div');
    ensureScrollStyles(document);
    results.className = 'adam-macscroll';
    // Every match is listed; the list scrolls inside the section instead of cutting the results off.
    results.style.cssText = 'margin-top:8px;display:flex;flex-direction:column;max-height:300px;overflow-y:auto;padding-right:4px;';
    searchWrap.append(search, targetSel.wrap, results);
    body.appendChild(searchWrap);

    let loadedTargets = false;
    const loadTargets = async () => {
        if (loadedTargets) return;
        loadedTargets = true;
        try {
            for (const n of targetNames(await (await api('/targets')).json())) {
                targetSel.addOption(n, `Target curve: ${n}`);
            }
        } catch (_) { /* the default target still works */ }
    };

    const applyModel = async (m, btn) => {
        btn.disabled = true; btn.textContent = 'Applying…';
        try {
            await api(`/apply${q(eqEditor.target)}`, json('POST', { name: m.name, source: m.source, form: m.form || 'over-ear', rig: m.rig || '', target: targetSel.value }));
            await load(); onChange();
            note(`Applied the correction for ${m.name}.` + (playsTarget() ? '' : ' Not playing on this output.'));
        } catch (e) { note('Could not apply: ' + e.message, true); }
        btn.disabled = false; btn.textContent = 'Apply';
    };

    let seq = 0, timer = null;
    const runSearch = async () => {
        const mine = ++seq, qy = search.value.trim();
        results.textContent = '';
        if (qy.length < 2) { note(''); return; }
        note('Searching…');
        try {
            const d = await (await api(`/models?q=${encodeURIComponent(qy)}&limit=1000`)).json();
            if (mine !== seq) return;
            note(d.total ? `${d.total} match${d.total === 1 ? '' : 'es'}${d.total > d.models.length ? ', showing the first ' + d.models.length + ' (narrow the search)' : ''}` : 'No headphones found.');
            for (const m of d.models) {
                const row = document.createElement('div');
                row.style.cssText = 'display:flex;align-items:center;gap:10px;padding:7px 0;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);';
                const lbl = document.createElement('div');
                lbl.style.cssText = FF + 'flex:1;font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.88);line-height:1.3;';
                lbl.textContent = m.name;
                const sub = document.createElement('div');
                sub.style.cssText = 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.36);';
                sub.textContent = [m.source, m.rig, m.form].filter(Boolean).join(' · ');
                lbl.appendChild(sub);
                const ap = makeBtn('Apply');
                ap.style.background = PINK; ap.style.color = '#fff';
                ap.onmouseenter = ap.onmouseleave = null;
                ap.onclick = () => applyModel(m, ap);
                row.append(lbl, ap);
                results.appendChild(row);
            }
        } catch (e) { if (mine === seq) note('Search failed: ' + e.message, true); }
    };
    search.oninput = () => { clearTimeout(timer); timer = setTimeout(runSearch, 300); };
    search.onfocus = loadTargets;
    body.appendChild(msg);

    // Import and export (of the editor's target)
    const io = document.createElement('div');
    io.style.cssText = 'display:flex;gap:8px;';
    const file = document.createElement('input');
    file.type = 'file'; file.accept = '.txt,text/plain'; file.style.display = 'none';
    const imp = makeBtn('Import…');
    imp.onclick = () => file.click();
    file.onchange = async () => {
        const f = file.files?.[0];
        file.value = '';
        if (!f) return;
        try {
            await api(`/import${q(eqEditor.target)}`, { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: await f.text() });
            await load(); onChange();
            note('Imported ' + f.name + '.');
        } catch (e) { note('Import failed: ' + e.message, true); }
    };
    const exp = makeBtn('Export');
    exp.onclick = async () => {
        try {
            const r = await api(`/export${q(eqEditor.target)}`);
            const blob = await r.blob();
            const a = document.createElement('a');
            a.href = URL.createObjectURL(blob); a.download = `adam-eq-${eqEditor.target === 'manual' ? 'manual' : 'device'}.txt`;
            document.body.appendChild(a); a.click(); a.remove();
            setTimeout(() => URL.revokeObjectURL(a.href), 4000);
        } catch (e) { note('Export failed: ' + e.message, true); }
    };
    io.append(imp, exp, file);
    body.appendChild(makeRow('EqualizerAPO file', io, 'The same text format EasyEffects, Equalizer APO and AutoEq itself use', true));

    load();
    return wrap;
}

// Settings → Audio → Output presets: the user sets a preset for any output (Bluetooth or wired), and Adam switches to it when
// that output becomes the system default.
export function buildDevicesSection({ ENGINE, bridge = window.adamBridge, fetchFn = fetch }) {
    const { wrap, body } = makeSection('Output presets');
    const api = (path, init) => fetchFn(`${ENGINE}/api/v1/eq${path}`, init).then(async r => {
        if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
        return r;
    });
    const json = (method, obj) => ({ method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(obj) });
    const msg = document.createElement('div');
    msg.style.cssText = FF + 'font-size:11px;min-height:15px;padding:0 0 8px;color:rgb(var(--adam-ink,255 255 255) / 0.45);';
    const say = (t, bad) => { msg.textContent = t; msg.style.color = bad ? '#ff6b6b' : 'rgb(var(--adam-ink,255 255 255) / 0.45)'; };
    const list = document.createElement('div');

    const sel = makeThemedSelect(document, { compact: true, minWidth: 170 });
    for (const [v, l] of [['off', 'EQ off'], ['manual', 'Use my manual EQ']]) sel.addOption(v, l);
    sel.onchange = () => api('/output-settings', json('PUT', { fallback: sel.value })).catch(e => say(e.message, true));
    let toggle = null;

    async function render() {
        let view;
        try { view = await (await api('/devices')).json(); } catch (_) { list.textContent = 'Unavailable'; return; }
        const outs = (await bridge?.audioOutputs?.().catch(() => [])) || [];
        sel.value = view.fallback;
        if (toggle) toggle._cb.checked = !!view.enabled;
        list.textContent = '';
        const rows = new Map();
        for (const o of outs) rows.set(o.key, { key: o.key, name: o.name, bluetooth: o.bluetooth, here: true, isDefault: o.isDefault });
        for (const [key, d] of Object.entries(view.devices || {})) {
            const r = rows.get(key) || { key, name: d.name || key, here: false };
            rows.set(key, { ...r, dev: d });
        }
        if (!rows.size) { list.textContent = 'No audio outputs found.'; list.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.4);padding:6px 0;'; }
        for (const r of rows.values()) {
            const d = r.dev;
            const row = document.createElement('div');
            row.style.cssText = 'display:flex;align-items:center;gap:8px;padding:9px 0;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);flex-wrap:wrap;';
            const lbl = document.createElement('div');
            lbl.style.cssText = FF + 'flex:1;min-width:160px;font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.88);line-height:1.3;';
            if (r.here) {   // a drawn radio dot: Apple Music pink while this is the output in use, a plain ring otherwise
                const dot = document.createElement('span');
                dot.style.cssText = 'display:inline-block;width:9px;height:9px;border-radius:50%;box-sizing:border-box;margin-right:8px;vertical-align:baseline;' +
                    (r.isDefault ? 'background:#fc3c44;border:1.5px solid #fc3c44;box-shadow:0 0 0 2px rgba(252,60,68,0.25);'
                        : 'border:1.5px solid rgb(var(--adam-ink,255 255 255) / 0.45);');
                dot.setAttribute('aria-hidden', 'true');
                lbl.appendChild(dot);
            }
            lbl.appendChild(document.createTextNode(d?.alias || r.name));
            const sub = document.createElement('div');
            sub.style.cssText = 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);';
            const preset = d?.settings ? (d.preset?.model || 'Custom') : 'None';
            sub.textContent = `${r.bluetooth ? 'Bluetooth' : 'Wired'} · ${preset}${r.here ? '' : ' · not connected'}${r.isDefault ? ' · in use' : ''}`;
            lbl.appendChild(sub);
            const setup = makeBtn('Set up…');
            setup.onclick = () => { eqEditor.set(r.key); say(`Editing ${d?.alias || r.name}: pick headphones or edit bands in the Equalizer above.`); };
            const rename = makeBtn('Rename');
            rename.onclick = () => {
                const inp = makeInput('text', 'Name'); inp.value = d?.alias || ''; inp.style.cssText += 'width:150px;margin:0;';
                lbl.replaceChildren(inp); inp.focus();
                const done = async () => { try { await api(`/devices/${encodeURIComponent(r.key)}/alias`, json('PUT', { alias: inp.value })); } catch (e) { say(e.message, true); } render(); };
                inp.onkeydown = e => { if (e.key === 'Enter') done(); else if (e.key === 'Escape') { inp.onblur = null; render(); } };
                inp.onblur = done;
            };
            row.append(lbl, setup, rename);
            if (d?.settings) {
                const rm = makeBtn('Remove preset');
                rm.onclick = async () => { try { await api(`/devices/${encodeURIComponent(r.key)}`, { method: 'DELETE' }); } catch (e) { say(e.message, true); } render(); };
                row.appendChild(rm);
            } else {
                const cp = makeBtn('Copy my manual EQ');
                cp.onclick = async () => {
                    try {
                        const m = (await (await api('')).json()).manual || { preamp: 0, bands: [] };
                        if (isOff(m)) { say('Your manual EQ has no enabled bands to copy.', true); return; }
                        await api(`/devices/${encodeURIComponent(r.key)}`, json('PUT', m)); say('Copied.');
                    } catch (e) { say(e.message, true); }
                    render();
                };
                row.appendChild(cp);
            }
            list.appendChild(row);
        }
    }

    toggle = _adamIOSToggle(false, on => api('/output-settings', json('PUT', { enabled: on })).then(() => say(on ? 'Presets follow the output.' : 'Presets are off: the manual EQ plays.')).catch(e => say(e.message, true)));
    body.appendChild(makeRow('Change EQ with the output', toggle, 'When the system output changes, the EQ follows that output’s preset', false));
    body.appendChild(makeRow('Outputs without a preset', sel, 'What plays on an output you have not set up', false));
    const note = document.createElement('div');
    note.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);line-height:1.5;padding:8px 0;';
    note.textContent = 'Device presets follow the system default output; per-app routing set in the OS is not detected.';
    body.append(note, msg, list);
    eqEditor.subs.add(() => { if (wrap.isConnected) render(); });
    render();
    return wrap;
}

// The output layout of Atmos rendering: headphones or a speaker layout. Shown only while Cavern renders (a speaker layout
// needs it).
export function buildLayoutRow({ ENGINE, makeRow, fetchFn = fetch }) {
    const sel = makeThemedSelect(document, { compact: true, minWidth: 190 });
    const row = makeRow('Spatial output', sel, 'Headphones, or a speaker layout for a receiver or speakers. Applies to the next track', false);
    row.style.display = 'none';
    fetchFn(`${ENGINE}/api/v1/spatial`).then(r => r.json()).then(s => {
        if (!s?.cavern) return;
        for (const l of s.layouts || []) {
            sel.addOption(l.name, l.name === 'binaural' ? 'Headphones (binaural)' : `${l.name} speakers (${l.channels} channels)`);
        }
        sel.value = s.layout;
        row.style.display = '';
    }).catch(() => {});
    sel.onchange = () => fetchFn(`${ENGINE}/api/v1/spatial`, {
        method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ layout: sel.value }),
    }).catch(() => {});
    return row;
}
