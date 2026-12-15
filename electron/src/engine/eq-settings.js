// Settings → Audio → Equalizer (AutoEQ). The engine fetches AutoEQ's published corrections for a headphone and stores them as
// one parametric EQ that every playback path applies; this section searches the headphone list, picks a target curve, shows
// what is stored, and imports and exports the EqualizerAPO text format other players use.

import { FF, makeSection, makeRow, makeBtn, makeInput } from './settings-ui-primitives.js';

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

export function buildEqSection({ ENGINE, onChange = () => {}, fetchFn = fetch }) {
    const { wrap, body } = makeSection('Equalizer (AutoEQ)');
    const api = async (path, init) => {
        const r = await fetchFn(`${ENGINE}/api/v1/eq${path}`, init);
        if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
        return r;
    };

    const status = document.createElement('div');
    status.style.cssText = FF + 'font-size:13px;color:rgba(255,255,255,0.7);text-align:right;';
    const msg = document.createElement('div');
    msg.style.cssText = FF + 'font-size:11px;min-height:15px;padding:0 0 8px;color:rgba(255,255,255,0.45);';
    const bandsBox = document.createElement('div');
    bandsBox.style.cssText = FF + 'font-size:11px;color:rgba(255,255,255,0.5);line-height:1.6;padding:0 0 10px;display:none;' +
        'font-variant-numeric:tabular-nums;';

    const note = (text, bad) => { msg.textContent = text; msg.style.color = bad ? '#ff6b6b' : 'rgba(255,255,255,0.45)'; };
    const show = s => {
        status.textContent = summarizeEq(s);
        const on = (s?.bands || []).filter(b => b.enabled);
        bandsBox.style.display = on.length ? 'block' : 'none';
        bandsBox.textContent = on.map(bandLabel).join('\n');
        bandsBox.style.whiteSpace = 'pre';
        resetBtn.style.opacity = on.length ? '1' : '0.4';
        resetBtn.disabled = !on.length;
    };
    const saved = async s => { show(s); onChange(s); };

    const resetBtn = makeBtn('Reset');
    resetBtn.onclick = async () => {
        try { await saved(await (await api('', { method: 'DELETE' })).json()); note('Equalizer turned off.'); }
        catch (e) { note(e.message, true); }
    };
    body.appendChild(makeRow('Current equalizer', (() => {
        const d = document.createElement('div');
        d.style.cssText = 'display:flex;align-items:center;gap:10px;';
        d.append(status, resetBtn);
        return d;
    })(), 'One correction for every sound: lossless, AAC, Atmos and music-video audio', false));
    body.appendChild(bandsBox);

    // Search.
    const searchWrap = document.createElement('div');
    searchWrap.style.cssText = 'padding:4px 0 10px;';
    const search = makeInput('search', 'Find your headphones (for example “HD 650”)');
    search.style.marginTop = '0';
    const targetSel = document.createElement('select');
    targetSel.style.cssText = FF + 'margin-top:8px;width:100%;padding:7px 8px;border-radius:6px;font-size:12px;' +
        'background:rgba(255,255,255,0.07);color:rgba(255,255,255,0.85);border:0.5px solid rgba(255,255,255,0.2);';
    const def = document.createElement('option');
    def.value = ''; def.textContent = 'Target curve: default for the headphone type';
    targetSel.appendChild(def);
    const results = document.createElement('div');
    results.style.cssText = 'margin-top:8px;display:flex;flex-direction:column;';
    searchWrap.append(search, targetSel, results);
    body.appendChild(searchWrap);

    let loadedTargets = false;
    const loadTargets = async () => {
        if (loadedTargets) return;
        loadedTargets = true;
        try {
            for (const n of targetNames(await (await api('/targets')).json())) {
                const o = document.createElement('option');
                o.value = n; o.textContent = `Target curve: ${n}`;
                targetSel.appendChild(o);
            }
        } catch (_) { /* the default target still works */ }
    };

    const applyModel = async (m, btn) => {
        btn.disabled = true; btn.textContent = 'Applying…';
        try {
            const r = await api('/apply', {
                method: 'POST', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ name: m.name, source: m.source, form: m.form || 'over-ear', rig: m.rig || '', target: targetSel.value }),
            });
            await saved(await r.json());
            note(`Applied the correction for ${m.name}.`);
        } catch (e) { note('Could not apply: ' + e.message, true); }
        btn.disabled = false; btn.textContent = 'Apply';
    };

    let seq = 0, timer = null;
    const runSearch = async () => {
        const mine = ++seq, q = search.value.trim();
        results.textContent = '';
        if (q.length < 2) { note(''); return; }
        note('Searching…');
        try {
            const d = await (await api(`/models?q=${encodeURIComponent(q)}&limit=8`)).json();
            if (mine !== seq) return;
            note(d.total ? `${d.total} match${d.total === 1 ? '' : 'es'}${d.total > d.models.length ? ', showing the first ' + d.models.length : ''}` : 'No headphones found.');
            for (const m of d.models) {
                const row = document.createElement('div');
                row.style.cssText = 'display:flex;align-items:center;gap:10px;padding:7px 0;border-bottom:0.5px solid rgba(255,255,255,0.07);';
                const lbl = document.createElement('div');
                lbl.style.cssText = FF + 'flex:1;font-size:13px;color:rgba(255,255,255,0.88);line-height:1.3;';
                lbl.textContent = m.name;
                const sub = document.createElement('div');
                sub.style.cssText = 'font-size:11px;color:rgba(255,255,255,0.36);';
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

    // Import and export.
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
            await saved(await (await api('/import', { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: await f.text() })).json());
            note('Imported ' + f.name + '.');
        } catch (e) { note('Import failed: ' + e.message, true); }
    };
    const exp = makeBtn('Export');
    exp.onclick = async () => {
        try {
            const blob = await (await api('/export')).blob();
            const a = document.createElement('a');
            a.href = URL.createObjectURL(blob); a.download = 'adam-eq.txt';
            document.body.appendChild(a); a.click(); a.remove();
            setTimeout(() => URL.revokeObjectURL(a.href), 4000);
        } catch (e) { note('Export failed: ' + e.message, true); }
    };
    io.append(imp, exp, file);
    body.appendChild(makeRow('EqualizerAPO file', io, 'The same text format EasyEffects, Equalizer APO and AutoEq itself use', true));

    api('').then(r => r.json()).then(show).catch(() => { status.textContent = 'Unavailable'; });
    return wrap;
}

// The output layout of Atmos rendering: headphones or a speaker layout. Shown only while Cavern renders (a speaker layout
// needs it).
export function buildLayoutRow({ ENGINE, makeRow, fetchFn = fetch }) {
    const sel = document.createElement('select');
    sel.style.cssText = FF + 'padding:6px 8px;border-radius:6px;font-size:12px;background:rgba(255,255,255,0.07);' +
        'color:rgba(255,255,255,0.85);border:0.5px solid rgba(255,255,255,0.2);';
    const row = makeRow('Spatial output', sel, 'Headphones, or a speaker layout for a receiver or speakers. Applies to the next track', false);
    row.style.display = 'none';
    fetchFn(`${ENGINE}/api/v1/spatial`).then(r => r.json()).then(s => {
        if (!s?.cavern) return;
        for (const l of s.layouts || []) {
            const o = document.createElement('option');
            o.value = l.name;
            o.textContent = l.name === 'binaural' ? 'Headphones (binaural)' : `${l.name} speakers (${l.channels} channels)`;
            sel.appendChild(o);
        }
        sel.value = s.layout;
        row.style.display = '';
    }).catch(() => {});
    sel.onchange = () => fetchFn(`${ENGINE}/api/v1/spatial`, {
        method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ layout: sel.value }),
    }).catch(() => {});
    return row;
}
