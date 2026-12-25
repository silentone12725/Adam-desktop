// The themed dropdown of Settings (the "Streaming" quality list is the model): a rounded button with a chevron that opens
// a frosted menu, the selected row marked with the accent bar. `ensureDropdownStyles` injects the CSS once, whichever
// settings section is built first; `makeThemedSelect` is a full-width list whose options can be added later (the EQ target
// curves arrive from the engine after the section is drawn).
const STYLE_ID = 'adam-quality-dropdown-style';

const CSS = `
.adam-qdrop-btn {
    display:flex;align-items:center;justify-content:space-between;gap:8px;
    padding:6px 10px 6px 12px;
    background:rgb(var(--adam-ink,255 255 255) / 0.10);
    border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.18);
    border-radius:8px;cursor:pointer;
    font-family:-apple-system,SF Pro Text,system-ui,sans-serif;
    font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.88);
    transition:background 0.15s;user-select:none;white-space:nowrap;
}
.adam-qdrop-btn:hover { background:rgb(var(--adam-ink,255 255 255) / 0.15); }
.adam-qdrop-chevron { font-size:8px;color:rgb(var(--adam-ink,255 255 255) / 0.45);flex-shrink:0; }
.adam-qdrop-menu {
    background:rgb(var(--adam-surface,32 32 36) / 0.72);
    border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.14);
    border-radius:10px;
    box-shadow:0 8px 32px rgba(0,0,0,0.6),0 1px 0 rgb(var(--adam-ink,255 255 255) / 0.06) inset;
    backdrop-filter:blur(40px) saturate(2.0);
    -webkit-backdrop-filter:blur(40px) saturate(2.0);
    overflow:hidden;padding:4px 0;
}
.adam-qdrop-item {
    display:flex;align-items:center;gap:0;
    padding:0;cursor:pointer;
    font-family:-apple-system,SF Pro Text,system-ui,sans-serif;
    font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.88);
    transition:background 0.1s;
    border-radius:0;position:relative;white-space:nowrap;
}
.adam-qdrop-item:hover { background:rgb(var(--adam-ink,255 255 255) / 0.07); }
.adam-qdrop-accent {
    width:3px;align-self:stretch;flex-shrink:0;
    background:transparent;border-radius:0;
    transition:background 0.15s;
}
.adam-qdrop-item.selected .adam-qdrop-accent { background:#fc3c44; }
.adam-qdrop-item-label {
    flex:1;padding:8px 16px 8px 10px;
}
.adam-qdrop-item.selected .adam-qdrop-item-label { color:rgb(var(--adam-ink,255 255 255));font-weight:500; }
`;

const SCROLL_ID = 'adam-macscroll-style';
// A macOS-style overlay scrollbar: a slim rounded thumb with no track that appears while the list is hovered or scrolled.
const SCROLL_CSS = `
.adam-macscroll { scrollbar-width: thin; scrollbar-color: transparent transparent; }
.adam-macscroll:hover { scrollbar-color: rgb(var(--adam-ink,255 255 255) / 0.38) transparent; }
.adam-macscroll::-webkit-scrollbar { width: 11px; height: 11px; background: transparent; }
.adam-macscroll::-webkit-scrollbar-track { background: transparent; }
.adam-macscroll::-webkit-scrollbar-corner { background: transparent; }
.adam-macscroll::-webkit-scrollbar-thumb { background: transparent; border-radius: 10px; border: 3px solid transparent; background-clip: padding-box; }
.adam-macscroll:hover::-webkit-scrollbar-thumb { background-color: rgb(var(--adam-ink,255 255 255) / 0.34); }
.adam-macscroll::-webkit-scrollbar-thumb:hover, .adam-macscroll::-webkit-scrollbar-thumb:active { background-color: rgb(var(--adam-ink,255 255 255) / 0.55); }
`;

export function ensureScrollStyles(doc = document) {
    if (doc.getElementById(SCROLL_ID)) return;
    const s = doc.createElement('style');
    s.id = SCROLL_ID;
    s.textContent = SCROLL_CSS;
    doc.head.appendChild(s);
}

export function ensureDropdownStyles(doc = document) {
    ensureScrollStyles(doc);
    if (doc.getElementById(STYLE_ID)) return;
    const ds = doc.createElement('style');
    ds.id = STYLE_ID;
    ds.textContent = CSS;
    doc.head.appendChild(ds);
}

// A themed drop-in for <select>. The returned element (also reachable as `.wrap`) has `value`, `disabled` and `onchange`
// like a select, plus `addOption(value, label, group?)` and `clear()`. `compact` sizes it to its content instead of the
// full row, `minWidth` sets a floor. Options added with a `group` sit under a small non-selectable heading.
export function makeThemedSelect(doc, { placeholder = '', onChange = null, compact = false, minWidth = 0 } = {}) {
    ensureDropdownStyles(doc);
    const options = [];
    let current = '';
    let disabled = false;
    let lastGroup = null;
    const wrap = doc.createElement('div');
    wrap.className = 'adam-themed-select';
    wrap.style.cssText = 'position:relative;' + (compact ? 'display:inline-block;' : 'display:block;width:100%;') +
        (minWidth ? `min-width:${minWidth}px;` : '');
    const btn = doc.createElement('div');
    btn.className = 'adam-qdrop-btn';
    btn.style.fontSize = '12px';
    const label = doc.createElement('span');
    label.style.cssText = 'flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;';
    const chevron = doc.createElement('span');
    chevron.className = 'adam-qdrop-chevron';
    chevron.textContent = '\u25BC';
    btn.append(label, chevron);
    const menu = doc.createElement('div');
    menu.className = 'adam-qdrop-menu adam-macscroll';
    menu.style.cssText += 'display:none;position:absolute;top:calc(100% + 4px);left:0;' + (compact ? 'min-width:100%;' : 'right:0;') +
        'z-index:10;max-height:240px;overflow-y:auto;';
    const close = () => { menu.style.display = 'none'; };
    const paint = () => {
        const o = options.find(x => x.value === current);
        label.textContent = o ? o.label : placeholder;
        for (const el of menu.children) if (el.dataset.value !== undefined) el.classList.toggle('selected', el.dataset.value === current);
    };
    const fire = () => { if (typeof wrap.onchange === 'function') wrap.onchange(); if (onChange) onChange(current); };
    const addGroup = text => {
        const h = doc.createElement('div');
        h.style.cssText = 'padding:8px 16px 4px 13px;font-size:10px;font-weight:600;letter-spacing:.06em;text-transform:uppercase;' +
            'color:rgb(var(--adam-ink,255 255 255) / 0.38);cursor:default;';
        h.textContent = text;
        menu.appendChild(h);
    };
    wrap.addOption = (value, text, group) => {
        if (group && group !== lastGroup) addGroup(group);
        lastGroup = group || null;
        options.push({ value, label: text });
        const item = doc.createElement('div');
        item.className = 'adam-qdrop-item';
        item.dataset.value = value;
        const accent = doc.createElement('div');
        accent.className = 'adam-qdrop-accent';
        const lbl = doc.createElement('div');
        lbl.className = 'adam-qdrop-item-label';
        lbl.textContent = text;
        item.append(accent, lbl);
        item.addEventListener('mousedown', e => {
            e.preventDefault();
            close();
            if (value !== current) { current = value; paint(); fire(); }
        });
        menu.appendChild(item);
        paint();
    };
    wrap.clear = () => { options.length = 0; lastGroup = null; menu.textContent = ''; paint(); };
    btn.addEventListener('click', e => {
        e.stopPropagation();
        if (disabled) return;
        const open = menu.style.display !== 'none';
        doc.querySelectorAll('.adam-qdrop-menu').forEach(m => { m.style.display = 'none'; });
        if (!open) {
            menu.style.display = 'block';
            menu.querySelector('.selected')?.scrollIntoView({ block: 'nearest' });
        }
    });
    // Settings is rebuilt on every opening: a select that has left the page stops listening.
    let shown = false;
    const outside = () => {
        if (wrap.isConnected) shown = true;
        else if (shown) doc.removeEventListener('click', outside);
        close();
    };
    doc.addEventListener('click', outside);
    wrap.append(btn, menu);
    Object.defineProperty(wrap, 'value', { get: () => current, set: v => { current = v; paint(); }, configurable: true });
    Object.defineProperty(wrap, 'disabled', {
        get: () => disabled,
        set: v => { disabled = !!v; btn.style.opacity = disabled ? '0.45' : ''; btn.style.cursor = disabled ? 'not-allowed' : 'pointer'; },
        configurable: true,
    });
    wrap.wrap = wrap;
    paint();
    return wrap;
}
