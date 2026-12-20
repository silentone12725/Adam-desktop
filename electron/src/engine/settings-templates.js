// Download filename/folder template editor: known variables, example rendering,
// validation, and the dropdown + custom-input row UI. Self-contained aside from
// the shared DOM primitives.

import { FF, _adamIOSToggle } from './settings-ui-primitives.js';

export const _DL_KNOWN_VARS = new Set([
    'title','song','artist','album_artist','album','track_number','track',
    'disc_number','disc','year','genre','codec','ext','quality','tag',
    'release_date','releasedate','isrc','id','song_id','url_artist','urlartist',
]);
export const _DL_EX = {
    album_artist: 'Artist Name', artist: 'Artist Name', album: 'Album Title',
    year: '2024', codec: 'alac', quality: 'Lossless', url_artist: 'artist-name',
    'track_number:02d': '01', track_number: '1', disc_number: '1',
    title: 'Song Title', tag: '[E]', ext: 'm4a',
    id: '1234567890', isrc: 'USRC12345678', release_date: '2024-01-15',
};

export function _dlSubhead(text) {
    const h = document.createElement('div');
    h.style.cssText = FF + 'font-size:10px;font-weight:600;letter-spacing:0.06em;color:rgb(var(--adam-ink,255 255 255) / 0.35);padding:14px 0 4px;text-transform:uppercase;';
    h.textContent = text;
    return h;
}

export function _dlDropdown(options, savedValue, onSave) {
    let current = savedValue;
    const wrap = document.createElement('div');
    wrap.style.cssText = 'position:relative;display:inline-block;min-width:180px;';
    const btn = document.createElement('div');
    btn.className = 'adam-qdrop-btn';
    btn.style.cssText += 'font-size:12px;';
    const btnLabel = document.createElement('span');
    btnLabel.style.cssText = 'flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;';
    const chevron = document.createElement('span');
    chevron.className = 'adam-qdrop-chevron';
    chevron.innerHTML = '&#9660;';
    btn.append(btnLabel, chevron);
    const menu = document.createElement('div');
    menu.className = 'adam-qdrop-menu';
    menu.style.cssText += 'display:none;position:absolute;top:calc(100% + 4px);right:0;left:auto;z-index:20;min-width:100%;';
    function setOpt(v, save) {
        current = v;
        const opt = options.find(o => o.value === v);
        btnLabel.textContent = opt ? opt.label : v;
        const sv = String(v);
        menu.querySelectorAll('.adam-qdrop-item').forEach(el =>
            el.classList.toggle('selected', el.dataset.value === sv));
        if (save) onSave(v);
    }
    options.forEach(({ value, label }) => {
        const item = document.createElement('div');
        item.className = 'adam-qdrop-item';
        item.dataset.value = value;
        const accent = document.createElement('div'); accent.className = 'adam-qdrop-accent';
        const lbl = document.createElement('div'); lbl.className = 'adam-qdrop-item-label';
        lbl.textContent = label;
        item.append(accent, lbl);
        item.addEventListener('mousedown', e => { e.preventDefault(); setOpt(value, true); menu.style.display = 'none'; });
        menu.appendChild(item);
    });
    setOpt(current, false);
    wrap.append(btn, menu);
    btn.addEventListener('click', e => {
        e.stopPropagation();
        const open = menu.style.display !== 'none';
        document.querySelectorAll('.adam-qdrop-menu').forEach(m => { m.style.display = 'none'; });
        if (!open) { menu.style.display = 'block'; menu.querySelector('.selected')?.scrollIntoView({ block: 'nearest' }); }
    });
    return { wrap, getValue: () => current, setValue: v => setOpt(v, false) };
}

export const _dlValidateTemplate = tmpl => {
    const matches = tmpl.match(/\{([^}:]+)(?::[^}]+)?\}/g) || [];
    const unknown = matches
        .map(m => m.match(/\{([^}:]+)/)[1].toLowerCase())
        .filter(n => !_DL_KNOWN_VARS.has(n));
    return unknown.length ? `Unknown variables: ${unknown.map(n => '{'+n+'}').join(', ')}` : '';
};

// What the engine's renderTemplate accepts after the colon (engine/core/export/template.go): an optional zero
// flag and a width of at most two digits, then "d". Only the track and disc numbers take one; anything else
// falls back to the plain number there, so it does here.
const _DL_NUM_EX = { track_number: 1, track: 1, disc_number: 1, disc: 1 };
const _dlFormatNumber = (spec, n) => {
    const m = /^(0?)([0-9]{0,2})d$/.exec(spec);
    if (!m) return String(n);
    const width = m[2] ? parseInt(m[2], 10) : 0;
    return String(n).padStart(width, m[1] ? '0' : ' ');
};

export const _dlRenderTemplate = val =>
    (val || '').replace(/\{([^}:]+)(?::([^}]+))?\}/g, (_, k, spec) => {
        const n = _DL_NUM_EX[k.toLowerCase()];
        if (n !== undefined) return spec ? _dlFormatNumber(spec, n) : String(n);
        return _DL_EX[k] || _DL_EX[k.toLowerCase()] || `{${k}}`;
    });

export function _adamMakeTemplateRow(label, presets, savedValue, prefKey, suffix, prefs, updatePreview) {
    const isCustom = !presets.some(p => p.value === savedValue);
    const rowWrap = document.createElement('div');
    rowWrap.style.cssText = 'display:flex;flex-direction:column;gap:5px;';
    const topRow = document.createElement('div');
    topRow.style.cssText = 'display:flex;align-items:center;gap:8px;flex-wrap:wrap;';
    const customLbl = document.createElement('span');
    customLbl.style.cssText = FF + 'display:inline-flex;align-items:center;gap:6px;color:rgb(var(--adam-ink,255 255 255) / 0.4);font-size:11px;flex-shrink:0;';
    const _customToggleEl = _adamIOSToggle(isCustom, () => syncMode && syncMode());
    const customCb = _customToggleEl._cb;
    customLbl.append(_customToggleEl, document.createTextNode('Custom'));
    const resetBtn = document.createElement('button');
    resetBtn.textContent = 'Reset';
    resetBtn.title = 'Restore default';
    resetBtn.style.cssText = FF + 'padding:2px 8px;background:rgb(var(--adam-ink,255 255 255) / 0.06);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.12);border-radius:5px;color:rgb(var(--adam-ink,255 255 255) / 0.38);font-size:10.5px;cursor:pointer;flex-shrink:0;transition:all 0.15s;';
    resetBtn.onmouseenter = () => { resetBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.12)'; resetBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.7)'; };
    resetBtn.onmouseleave = () => { resetBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.06)'; resetBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.38)'; };
    const { wrap: ddWrap, getValue, setValue } = _dlDropdown(presets, isCustom ? presets[0].value : savedValue, v => {
        window.adamBridge?.setTweak(prefKey, v);
        exampleEl.textContent = _dlRenderTemplate(v) + (suffix || '');
        updatePreview();
    });
    const exampleEl = document.createElement('div');
    exampleEl.style.cssText = FF + 'font-size:10.5px;color:rgb(var(--adam-ink,255 255 255) / 0.32);font-family:ui-monospace,monospace;padding:1px 0;min-height:14px;';
    const customWrap = document.createElement('div');
    customWrap.style.cssText = 'display:flex;flex-direction:column;gap:4px;';
    const customInp = document.createElement('input');
    customInp.type = 'text';
    customInp.value = isCustom ? savedValue : (getValue() || '');
    customInp.placeholder = prefKey.includes('album') ? '{album_artist}/{year} - {album}' : '{track_number:02d} - {title}';
    customInp.style.cssText = FF + 'width:100%;padding:5px 10px;border-radius:7px;background:rgb(var(--adam-ink,255 255 255) / 0.08);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.15);color:rgb(var(--adam-ink,255 255 255) / 0.88);font-size:12px;box-sizing:border-box;outline:none;transition:border-color 0.15s;';
    customInp.onfocus = () => { customInp.style.borderColor = 'rgba(252,60,68,0.45)'; };
    customInp.onblur = () => {
        const err = _dlValidateTemplate(customInp.value);
        customInp.style.borderColor = err ? 'rgba(255,69,58,0.5)' : customInp.value ? 'rgba(48,209,88,0.4)' : 'rgb(var(--adam-ink,255 255 255) / 0.15)';
    };
    const validMsg = document.createElement('div');
    validMsg.style.cssText = FF + 'font-size:10.5px;min-height:14px;';
    // persist is false while the row is first drawn: showing a saved value must never write anything back.
    const applyCustom = (val, persist = true) => {
        const err = _dlValidateTemplate(val);
        if (err) {
            validMsg.style.color = '#ff453a';
            validMsg.textContent = '⚠ ' + err;
            customInp.style.borderColor = 'rgba(255,69,58,0.5)';
            exampleEl.textContent = '';
        } else {
            validMsg.style.color = '#30d158';
            validMsg.textContent = val ? '✓ Valid' : '';
            customInp.style.borderColor = val ? 'rgba(48,209,88,0.4)' : 'rgb(var(--adam-ink,255 255 255) / 0.15)';
            if (persist) window.adamBridge?.setTweak(prefKey, val);
            exampleEl.textContent = val ? (_dlRenderTemplate(val) + (suffix || '')) : '';
            updatePreview();
        }
    };
    customInp.oninput = () => applyCustom(customInp.value);
    customWrap.append(customInp, validMsg);
    // persist is false for the first draw: the row then only reflects what is saved, and a saved custom
    // template is not replaced by the dropdown's first preset.
    const syncMode = (persist = true) => {
        const custom = customCb.checked;
        ddWrap.style.display = custom ? 'none' : 'inline-block';
        customWrap.style.display = custom ? 'block' : 'none';
        resetBtn.style.display = (custom || getValue() === presets[0].value) ? 'none' : 'inline-block';
        if (custom) {
            if (persist) customInp.value = getValue();
            applyCustom(customInp.value, persist);
        } else {
            if (persist) window.adamBridge?.setTweak(prefKey, getValue());
            exampleEl.textContent = _dlRenderTemplate(getValue()) + (suffix || '');
            updatePreview();
        }
    };
    resetBtn.onclick = () => {
        customCb.checked = false;
        setValue(presets[0].value);
        window.adamBridge?.setTweak(prefKey, presets[0].value);
        exampleEl.textContent = _dlRenderTemplate(presets[0].value) + (suffix || '');
        updatePreview();
        syncMode();
    };
    syncMode(false);
    topRow.append(ddWrap, customLbl, resetBtn);
    rowWrap.append(topRow, customWrap, exampleEl);
    return rowWrap;
}
