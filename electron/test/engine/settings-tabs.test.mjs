import test from 'node:test';
import assert from 'node:assert/strict';
import { SETTINGS_TABS, tabForSection, arrangeSections, pickTab, mountTabs } from '../../src/engine/settings-tabs.js';

test('every section sits on exactly one tab and unknown keys fall to System', () => {
    const all = SETTINGS_TABS.flatMap(t => t.sections);
    assert.equal(new Set(all).size, all.length, 'no section on two tabs');
    assert.equal(tabForSection('theme'), 'appearance');
    assert.equal(tabForSection('eq'), 'audio');
    assert.equal(tabForSection('cache'), 'library');
    assert.equal(tabForSection('brand-new-section'), 'system');
});

test('arranging keeps each tab’s order, drops empty tabs and nulls, and keeps unknown sections', () => {
    const el = n => ({ n });
    const pages = arrangeSections({ playback: el('p'), audio: el('a'), theme: el('t'), mystery: el('m'), eq: null });
    assert.deepEqual(pages.map(p => p.id), ['audio', 'appearance', 'system']);
    assert.deepEqual(pages[0].nodes.map(n => n.n), ['a', 'p'], 'the tab’s own order, not the input order');
    assert.deepEqual(pages[2].nodes.map(n => n.n), ['m']);
});

test('the wanted tab is used when it exists, else the first', () => {
    const pages = [{ id: 'a' }, { id: 'b' }];
    assert.equal(pickTab(pages, 'b'), 'b');
    assert.equal(pickTab(pages, 'zzz'), 'a');
    assert.equal(pickTab([], 'a'), undefined);
});

// A document just big enough for mountTabs.
function fakeDoc() {
    const mk = () => ({
        children: [], style: {}, attrs: {},
        setAttribute(k, v) { this.attrs[k] = v; },
        appendChild(c) { this.children.push(c); return c; },
        removeChild(c) { this.children.splice(this.children.indexOf(c), 1); },
        get firstChild() { return this.children[0] || null; },
    });
    return { createElement: mk };
}

test('only the selected page is attached, and selecting swaps it', () => {
    const doc = fakeDoc(), host = doc.createElement();
    const n = id => ({ id, style: {} });
    const pages = [{ id: 'a', label: 'A', nodes: [n('a1'), n('a2')] }, { id: 'b', label: 'B', nodes: [n('b1')] }];
    const seen = [];
    const select = mountTabs(doc, host, pages, { initial: 'a', onSelect: id => seen.push(id) });
    const pane = host.children[1];
    assert.deepEqual(pane.children.map(c => c.id), ['a1', 'a2']);
    assert.equal(pane.children[0].style.marginTop, '18px');
    assert.equal(pane.children[1].style.marginTop, '28px');
    select('b');
    assert.deepEqual(pane.children.map(c => c.id), ['b1']);
    assert.deepEqual(seen, ['a', 'b']);
    const bar = host.children[0].children[0]; // the segmented group inside the sticky bar
    assert.equal(bar.children[0].attrs['aria-selected'], 'false');
    assert.equal(bar.children[1].attrs['aria-selected'], 'true');
    assert.match(bar.children[1].style.cssText, /#fc3c44/, 'the active tab uses the Apple Music pink');
});
