// Theme → Blur (Windows acrylic) controls, and Theme → Accent palette editor.
// Each talks to window.adamBridge directly and is otherwise self-contained.

import { FF, makeRow, makeBtn, _adamCssColorToHex } from './settings-ui-primitives.js';
import { makeThemedSelect } from './themed-select.js';

// Windows blur theme: a per-window host-backdrop Gaussian, with every control persisted by the main process.
// Built-in presets first, in the order the app defines them; the user's own A to Z (case and accents ignored, numbers
// in natural order), so saving, importing or re-saving a preset never moves the others.
export function sortThemePresets(presets) {
    const builtins = presets.filter(x => x.builtin);
    const own = presets.filter(x => !x.builtin)
        .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true }));
    return [...builtins, ...own];
}

export function _adamRenderAcrylicControls(container, info) {
    container.innerHTML = '';
    const THEME_LABELS = { system: 'System', light: 'Light', dark: 'Dark' };
    const cur = { ...info };
    const send = patch => { Object.assign(cur, patch); window.adamBridge.setAcrylic(patch); };
    function select(labels, keys, value, onChange) {
        const el = makeThemedSelect(document, { compact: true, minWidth: 150 });
        keys.forEach(k => el.addOption(k, labels[k]));
        el.value = value;
        el.onchange = () => onChange(el.value);
        return el;
    }
    function slider(value, onChange, { min = 0, max = 1, step = 0.01, format = v => Number(v).toFixed(2) } = {}) {
        const val = document.createElement('span');
        val.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);width:52px;text-align:right;';
        const sl = document.createElement('input');
        sl.type = 'range'; sl.min = min; sl.max = max; sl.step = step;
        sl.style.cssText = 'width:150px;accent-color:#fc3c44;margin:0 10px;';
        const show = v => { sl.value = v; val.textContent = format(+v); };
        sl.oninput = () => { val.textContent = format(+sl.value); onChange(+sl.value); };
        show(value);
        const wrap = document.createElement('div');
        wrap.style.cssText = 'display:flex;align-items:center;';
        wrap.appendChild(sl); wrap.appendChild(val);
        wrap.set = show;
        return wrap;
    }
    const themeSel = select(THEME_LABELS, Object.keys(THEME_LABELS), cur.theme, v => send({ theme: v }));
    const color = document.createElement('input');
    color.type = 'color'; color.value = cur.tintColor;
    color.style.cssText = 'width:44px;height:26px;padding:0;border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.2);border-radius:6px;background:none;cursor:pointer;';
    color.oninput = () => send({ tintColor: color.value });
    const blurSl = slider(cur.blurRadius, v => send({ blurRadius: v }), {
        format: v => `${(30 * Math.pow(v, 1.25)).toFixed(1)} px`,
    });
    const saturationSl = slider(cur.saturation, v => send({ saturation: v }), { max: 2, step: 0.05, format: v => `${v.toFixed(2)}×` });
    const noiseSl = slider(cur.noise, v => send({ noise: v }), { max: 0.1, step: 0.002, format: v => `${(v * 100).toFixed(1)}%` });
    const tintSl = slider(cur.tintOpacity, v => send({ tintOpacity: v }));
    const lumSl = slider(cur.lumOpacity, v => send({ lumOpacity: v }));
    container.appendChild(makeRow('Blur radius', blurSl, 'Gaussian radius follows a gentle curve; zero leaves the backdrop clear', false));
    container.appendChild(makeRow('Saturation', saturationSl, 'Color intensity of the blurred host backdrop', false));
    container.appendChild(makeRow('Noise', noiseSl, 'Fine grain on the glass; fades with the blur', false));
    container.appendChild(makeRow('Theme', themeSel, 'Light or dark luminosity tint; System follows Windows', false));
    container.appendChild(makeRow('Tint color', color, null, false));
    container.appendChild(makeRow('Tint opacity', tintSl, 'Colour laid over the material', false));
    container.appendChild(makeRow('Luminosity opacity', lumSl, 'Theme-coloured layer under the tint; 1 hides the material', false));
    const reset = makeBtn('Reset');
    reset.style.cssText += 'margin:10px 0;display:block;';
    reset.onclick = async () => {
        const d = await window.adamBridge.setAcrylic({ ...info.defaults });
        if (!d) return;
        Object.assign(cur, d);
        themeSel.value = d.theme; color.value = d.tintColor;
        blurSl.set(d.blurRadius); saturationSl.set(d.saturation); noiseSl.set(d.noise);
        tintSl.set(d.tintOpacity); lumSl.set(d.lumOpacity);
    };
    container.appendChild(reset);
}

export function _adamRenderPaletteEditor(container, thInfo, st, svgClose) {
    container.innerHTML = '';
    const pal = st.curPalette || thInfo.defaultPalette || {};
    const paletteKeys = [
        { key: 'bgColor', label: 'Background' },
        { key: 'accent', label: 'Accent' },
        { key: 'navBg', label: 'Sidebar' },
        { key: 'navBorder', label: 'Border' },
        { key: 'accentActive', label: 'Active' },
    ];
    const grid = document.createElement('div');
    grid.style.cssText = 'display:grid;grid-template-columns:repeat(5,1fr);gap:8px;padding:12px 0;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);';
    paletteKeys.forEach(({ key, label }) => {
        const cell = document.createElement('div');
        cell.style.cssText = 'display:flex;flex-direction:column;align-items:stretch;gap:4px;';
        const swatchWrap = document.createElement('div');
        swatchWrap.style.cssText = `height:30px;border-radius:6px;background:${pal[key]||'#333'};border:1px solid rgb(var(--adam-ink,255 255 255) / 0.1);position:relative;overflow:hidden;cursor:pointer;`;
        const picker = document.createElement('input');
        picker.type = 'color';
        picker.value = _adamCssColorToHex(pal[key] || '#336699');
        picker.style.cssText = 'position:absolute;inset:0;opacity:0;cursor:pointer;width:100%;height:100%;';
        picker.oninput = () => {
            pal[key] = picker.value;
            swatchWrap.style.background = picker.value;
            st.curPalette = { ...pal };
            window.adamBridge.setThemePalette(key, picker.value);
        };
        swatchWrap.appendChild(picker);
        const lbl = document.createElement('div');
        lbl.style.cssText = FF+'font-size:10px;color:rgb(var(--adam-ink,255 255 255) / 0.4);text-align:center;';
        lbl.textContent = label;
        cell.appendChild(swatchWrap);
        cell.appendChild(lbl);
        grid.appendChild(cell);
    });
    container.appendChild(grid);
    const resetBtn = makeBtn('Reset to Apple Music');
    resetBtn.style.cssText += 'margin:10px 0;display:block;';
    resetBtn.onclick = async () => {
        const newPal = await window.adamBridge.resetThemePalette();
        if (newPal) { st.curPalette = newPal; _adamRenderPaletteEditor(container, thInfo, st, svgClose); }
    };
    container.appendChild(resetBtn);
    const presH = document.createElement('div');
    presH.style.cssText = FF+'font-size:11px;font-weight:600;text-transform:uppercase;letter-spacing:0.06em;color:rgb(var(--adam-ink,255 255 255) / 0.4);margin:12px 0 6px;';
    presH.textContent = 'Presets';
    container.appendChild(presH);
    const presetList = document.createElement('div');
    presetList.style.cssText = 'display:flex;flex-wrap:wrap;gap:6px;min-height:24px;margin-bottom:10px;';
    function renderPresets() {
        presetList.innerHTML = '';
        if (!st.thPresets.length) {
            const none = document.createElement('span');
            none.style.cssText = FF+'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.25);';
            none.textContent = 'No saved presets';
            presetList.appendChild(none);
            return;
        }
        st.thPresets = sortThemePresets(st.thPresets);
        st.thPresets.forEach(({ name, builtin }) => {
            const chip = document.createElement('div');
            chip.style.cssText = `display:flex;align-items:center;gap:4px;background:${builtin?'rgba(252,60,68,0.18)':'rgb(var(--adam-ink,255 255 255) / 0.1)'};border-radius:20px;padding:3px 8px 3px 12px;cursor:default;${builtin?'border:1px solid rgba(252,60,68,0.35);':''}`;
            const cl = document.createElement('span');
            cl.style.cssText = FF+'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.8);cursor:pointer;';
            cl.textContent = name;
            cl.onclick = () => {
                const pr = st.thPresets.find(x => x.name === name);
                if (pr) { st.curPalette = pr.palette; window.adamBridge.applyThemePreset(name); _adamRenderPaletteEditor(container, thInfo, st, svgClose); }
            };
            chip.appendChild(cl);
            if (!builtin) {
                const del = document.createElement('button');
                del.innerHTML = svgClose;
                del.style.cssText = 'border:none;background:transparent;color:rgb(var(--adam-ink,255 255 255) / 0.35);cursor:pointer;padding:0 0 0 4px;display:inline-flex;align-items:center;';
                del.onclick = () => {
                    st.thPresets = st.thPresets.filter(x => x.name !== name);
                    window.adamBridge.deleteThemePreset(name);
                    renderPresets();
                };
                chip.appendChild(del);
            }
            presetList.appendChild(chip);
        });
    }
    renderPresets();
    container.appendChild(presetList);
    const actRow = document.createElement('div');
    actRow.style.cssText = 'display:flex;gap:6px;flex-wrap:wrap;padding-bottom:12px;align-items:center;';
    const saveNameInput = document.createElement('input');
    saveNameInput.type = 'text';
    saveNameInput.placeholder = 'Preset name…';
    saveNameInput.style.cssText = FF + 'display:none;padding:4px 8px;border-radius:6px;border:none;font-size:12px;background:rgb(var(--adam-ink,255 255 255) / 0.12);color:rgb(var(--adam-ink,255 255 255) / 0.85);width:110px;';
    const saveBtn = makeBtn('Save preset');
    saveBtn.onclick = () => {
        const showing = saveNameInput.style.display !== 'none';
        saveNameInput.style.display = showing ? 'none' : 'inline-block';
        if (!showing) { saveNameInput.value = ''; saveNameInput.focus(); }
    };
    const saveConfirmBtn = makeBtn('✓');
    saveConfirmBtn.title = 'Confirm save';
    saveConfirmBtn.style.cssText += 'display:none;padding:4px 9px;';
    const doSave = async () => {
        const name = saveNameInput.value.trim();
        if (!name) return;
        const newPresets = await window.adamBridge.saveThemePreset(name);
        if (newPresets) {
            const builtins = st.thPresets.filter(x => x.builtin);
            st.thPresets = [...builtins, ...newPresets];
            renderPresets();
        }
        saveNameInput.style.display = 'none';
        saveConfirmBtn.style.display = 'none';
        saveBtn.textContent = 'Save preset';
    };
    saveConfirmBtn.onclick = doSave;
    saveNameInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') doSave(); if (e.key === 'Escape') { saveNameInput.style.display = 'none'; saveConfirmBtn.style.display = 'none'; } });
    saveNameInput.addEventListener('input', () => {
        saveConfirmBtn.style.display = saveNameInput.value.trim() ? 'inline-block' : 'none';
    });
    const exportBtn = makeBtn('Export');
    exportBtn.onclick = async () => {
        // prompt() is disabled in this renderer and returns null, so the name was always 'current': say so.
        await window.adamBridge.exportThemePreset('current');
    };
    const importBtn = makeBtn('Import');
    importBtn.onclick = async () => {
        const preset = await window.adamBridge.importThemePreset();
        if (preset) {
            st.thPresets = st.thPresets.filter(x => x.name !== preset.name);
            st.thPresets.push(preset);
            renderPresets();
        }
    };
    actRow.appendChild(saveBtn); actRow.appendChild(saveNameInput); actRow.appendChild(saveConfirmBtn); actRow.appendChild(exportBtn); actRow.appendChild(importBtn);
    container.appendChild(actRow);
}
