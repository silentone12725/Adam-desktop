// Adam Settings is split into tabbed pages so no page grows long. Each section the dialog builds has a key; this module says
// which tab a key belongs to, puts the built sections on their pages, and draws the tab bar. The grouping is by what the user
// is trying to do: who they are, how it sounds, how it looks, what is stored, what it talks to, and the app itself.

import { FF } from './settings-ui-primitives.js';

export const SETTINGS_TABS = [
    { id: 'account', label: 'Overview', sections: ['account', 'engine', 'startup', 'shortcuts', 'discord'] },
    { id: 'audio', label: 'Audio', sections: ['audio', 'eq', 'outputs', 'playback', 'cache'] },
    { id: 'appearance', label: 'Appearance', sections: ['display', 'theme'] },
    { id: 'library', label: 'Library & Downloads', sections: ['library', 'downloads', 'history', 'scrobble'] },
    { id: 'links', label: 'Links', sections: ['links'] },
    { id: 'system', label: 'System and Data', sections: ['identity', 'privacy', 'backup', 'data'] },
];

const FALLBACK_TAB = 'system';

export function tabForSection(key) {
    return (SETTINGS_TABS.find(t => t.sections.includes(key)) || { id: FALLBACK_TAB }).id;
}

// sections: { key: element | null }. Returns the tabs that have at least one section, each with its elements in the order the
// tab lists them. A key no tab knows goes to the System page, so a new section is never lost.
export function arrangeSections(sections) {
    const known = new Set(SETTINGS_TABS.flatMap(t => t.sections));
    const out = [];
    for (const tab of SETTINGS_TABS) {
        const keys = [...tab.sections];
        if (tab.id === FALLBACK_TAB) keys.push(...Object.keys(sections).filter(k => !known.has(k)));
        const nodes = keys.map(k => sections[k]).filter(Boolean);
        if (nodes.length) out.push({ id: tab.id, label: tab.label, nodes });
    }
    return out;
}

// The tab to show: the wanted one when it exists, else the first.
export function pickTab(pages, wanted) {
    return pages.some(p => p.id === wanted) ? wanted : pages[0]?.id;
}

// Draws the tab bar and the pages into `host` and returns select(id). Only the selected page is attached, so the dialog
// stays as short as that page. Arrow keys move between tabs.
export function mountTabs(doc, host, pages, { initial, onSelect } = {}) {
    // A segmented control, as macOS draws one: a rounded group on a faint well, the selected segment filled with the accent.
    // The sticky bar behind it is transparent (no banner across the dialog); only the group itself has a backing.
    const bar = doc.createElement('div');
    bar.setAttribute('role', 'tablist');
    bar.style.cssText = FF + 'position:sticky;top:0;z-index:5;display:flex;justify-content:center;margin:8px -32px 0;' +
        'padding:10px 32px;pointer-events:none;';
    const group = doc.createElement('div');
    group.style.cssText = 'display:inline-flex;gap:2px;padding:2px;border-radius:9px;max-width:100%;overflow-x:auto;' +
        'pointer-events:auto;background:rgb(var(--adam-surface,48 48 54) / 0.6);backdrop-filter:blur(20px) saturate(1.6);-webkit-backdrop-filter:blur(20px) saturate(1.6);' +
        'box-shadow:inset 0 0 0 0.5px rgb(var(--adam-ink,255 255 255) / 0.1);scrollbar-width:none;';
    bar.appendChild(group);
    const pane = doc.createElement('div');
    pane.setAttribute('role', 'tabpanel');
    host.appendChild(bar);
    host.appendChild(pane);

    const buttons = new Map();
    const style = (btn, on) => {
        btn.setAttribute('aria-selected', on ? 'true' : 'false');
        btn.tabIndex = on ? 0 : -1;
        btn.style.cssText = FF + 'flex-shrink:0;border:0;cursor:pointer;white-space:nowrap;border-radius:7px;' +
            'padding:5px 13px;font-size:13px;font-weight:500;letter-spacing:-0.1px;line-height:1.25;' +
            'transition:background .15s,color .15s;' +
            (on ? 'background:#fc3c44;color:#fff;box-shadow:0 1px 2px rgba(0,0,0,0.35);'
                : 'background:transparent;color:rgb(var(--adam-ink,255 255 255) / 0.72);');
    };
    let current = null;
    const select = id => {
        const page = pages.find(p => p.id === id) || pages[0];
        if (!page) return;
        current = page.id;
        for (const [pid, btn] of buttons) style(btn, pid === current);
        while (pane.firstChild) pane.removeChild(pane.firstChild);
        page.nodes.forEach((n, i) => {
            n.style.marginTop = i === 0 ? '18px' : '28px';
            pane.appendChild(n);
        });
        onSelect?.(current);
    };
    for (const p of pages) {
        const btn = doc.createElement('button');
        btn.setAttribute('role', 'tab');
        btn.textContent = p.label;
        style(btn, false);
        btn.onmouseenter = () => { if (p.id !== current) btn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.1)'; };
        btn.onmouseleave = () => { if (p.id !== current) btn.style.background = 'transparent'; };
        btn.onclick = () => select(p.id);
        btn.onkeydown = e => {
            const i = pages.findIndex(x => x.id === current);
            const to = e.key === 'ArrowRight' ? pages[(i + 1) % pages.length]
                : e.key === 'ArrowLeft' ? pages[(i - 1 + pages.length) % pages.length] : null;
            if (!to) return;
            e.preventDefault();
            select(to.id);
            buttons.get(to.id)?.focus?.();
        };
        buttons.set(p.id, btn);
        group.appendChild(btn);
    }
    select(pickTab(pages, initial));
    return select;
}
