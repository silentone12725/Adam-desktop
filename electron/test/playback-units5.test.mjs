// The page extras: search suggestions moved out of the blurred field, tracklist stats in the header, album-art theming.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { live } from './helpers/unit.mjs';
import { until, sleep } from './helpers/app-page.mjs';

let prefs = { artTheme: true, themeMode: 'accent', artThemeMode: 'old', signedIn: true };
const tweaks = [];
let resizers = 0;
const app = await live({ setup(page) {
    Object.assign(page.answers, { getPrefs: async () => prefs, setTweak: async (...a) => { tweaks.push(a); } });
} });
const { page, shared } = app;
const { document } = page;
after(app.stop);
void shared; void resizers;
const el = (tag, attrs = {}, ...kids) => { const e = document.createElement(tag); for (const [k, v] of Object.entries(attrs)) { if (k === 'class') e.className = v; else if (k === 'text') e.textContent = v; else e.setAttribute(k, v); } for (const k of kids) e.append(k); return e; };
const settle = async (target = document.documentElement) => { page.observers.on(target).forEach((o) => o.fire()); await sleep(40); };
const fireWin = (type, ev = {}) => { for (const f of page.winListeners[type] ?? []) f({ type, ...ev }); };

test('search suggestions are moved to the body, under the search field', async () => {
    const input = el('input', { class: 'search-input__text-field' });
    const bar = el('div', { class: 'search-input-wrapper' }, input);
    bar.getBoundingClientRect = () => ({ left: 10, bottom: 50, width: 300 });
    document.body.appendChild(bar);
    await settle();
    input.dispatch('focus');
    const first = el('div', { class: 'search-suggestions' });
    setTimeout(() => bar.append(first), 45);
    await until(() => first.parentNode === document.body, 2000);
    assert.equal(first.style.top, '56px');
    assert.equal(first.style.width, '300px');
    bar.getBoundingClientRect = () => ({ left: 20, bottom: 60, width: 200 });
    fireWin('resize');
    assert.equal(first.style.left, '20px');
    input.dispatch('input');
    const second = el('div', { class: 'search-suggestions' });
    bar.append(second);
    const observe = (record) => page.observers.on(document.body).forEach((o) => o.fire([record]));
    observe({ addedNodes: [{ nodeType: 3 }, second], removedNodes: [] });
    assert.equal(second.parentNode, document.body);
    first.remove(); second.remove();
    observe({ addedNodes: [], removedNodes: [{ nodeType: 3 }, second] });
    fireWin('resize');
    assert.equal(second.style.top, '66px');
    bar.remove();
    input.dispatch('input');
    await sleep(700);
});

test('the release date and track count move up to the headings; the rest stays in the footer', async () => {
    const headings = el('div', { class: 'headings' });
    const header = el('div', { class: 'container-detail-header' }, headings);
    const src = el('p', { class: 'description footer', 'data-testid': 'tracklist-footer-description', text: '5 June 2020\n12 songs, 40 minutes\n℗ 2020 Label\n\nSomething else' });
    const footer = el('div', { class: 'tracklist-footer' }, src);
    footer.style.display = 'none';
    document.body.append(header, footer);
    await settle();
    const stats = () => document.getElementById('adam-tracklist-stats');
    const rest = () => document.getElementById('adam-tracklist-footer-rest');
    assert.equal(stats().textContent, '5 June 2020\n12 songs, 40 minutes');
    assert.equal(rest().textContent, '℗ 2020 Label\nSomething else');
    assert.equal(rest().className, src.className);
    assert.equal(src.style.display, 'none');
    assert.equal(footer.style.display, '');
    src.textContent = '℗ Label only';
    await settle();
    assert.equal(stats().style.display, 'none');
    header.remove(); footer.remove();
    await settle();
    assert.equal(stats(), null);
    assert.equal(rest(), null);
});

const themed = () => document.body.getAttribute('data-adam-art-theme') !== null;
const art = (src, colour) => {
    const img = el('img'); img.currentSrc = src;
    const comp = el('div', { class: 'artwork-component' }, el('div', { class: 'artwork__main' }, img));
    comp.style.getPropertyValue = () => colour ?? '';
    const header = el('div', { class: 'container-detail-header' }, comp);
    return { header, img, comp };
};

test('an album page takes its colours from the artwork, and gives them back', async () => {
    assert.ok(page.bridgeCalls.some(([n, k, v]) => n === 'setTweak' && k === 'artThemeMode' && v === null), 'the removed setting is cleared');
    void tweaks;
    assert.ok(['accent', 'blur'].includes(document.body.getAttribute('data-adam-mode')));
    const nav = el('nav', { class: 'navigation' });
    nav.getBoundingClientRect = () => ({ width: 240 });
    document.body.appendChild(nav);
    await settle();
    assert.ok(Object.values(document.documentElement.style).includes('240px'), 'the sidebar width is published');
    const wash = el('div', { class: 'artwork-component' }), card = el('div', { class: 'shelf' }, el('div', { class: 'artwork-component' }));
    wash.getBoundingClientRect = () => ({ width: 5000, height: 5000 });
    document.body.append(wash, card);
    // the image cannot be read: Apple's own colour is used
    window.Image = class { decode() { return Promise.reject(new Error('tainted')); } };
    globalThis.Image = window.Image;
    const one = art('https://a/1"x.jpg', '#336699');
    document.body.appendChild(one.header);
    await settle();
    await until(themed);
    assert.equal(wash.getAttribute('data-adam-page-art'), '');
    assert.equal(card.querySelector('.artwork-component').getAttribute('data-adam-art-skip'), '');
    assert.ok(document.getElementById('_adamArtBg') && document.getElementById('_adamArtBlur'));
    fireWin('adam:art-theme', { detail: false });
    await sleep(20);
    assert.equal(themed(), false);
    fireWin('adam:art-theme', { detail: true });
    await until(themed);
    one.header.remove();
    await settle();
    assert.equal(themed(), false);
    // no colour at all: nothing is themed
    const two = art('https://a/2.jpg', '');
    document.body.appendChild(two.header);
    await settle();
    assert.equal(themed(), false);
    two.header.remove();
    await settle();
    // a lazy image themes once it has loaded
    const lazy = art('', '#aa2233');
    document.body.appendChild(lazy.header);
    await settle();
    assert.equal(themed(), false);
    lazy.img.currentSrc = 'https://a/3.jpg';
    lazy.img.dispatch('load');
    await until(themed);
    lazy.header.remove();
    await settle();
});

test("Apple's analytics noise is silenced, other rejections are not", () => {
    let stopped = 0;
    const fire = (message) => fireWin('unhandledrejection', { reason: { message }, preventDefault: () => stopped++ });
    fire('play() method was called without a previous stop()');
    fire('lyrics are already being displayed');
    fire('real failure');
    assert.equal(stopped, 2);
});
void prefs;
