// src/vision-glass.js, run as the page script it is: the ready signal, art tint, nav buttons and the navigation spinner.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import { createDom, fakeObservers, runScript, tick } from './helpers/rich-dom.mjs';

const flush = async () => { for (let i = 0; i < 6; i++) await tick(); };

function load({ before, prefs = { showEqButton: true }, adamReady = true } = {}) {
    const document = createDom();
    document.adoptedStyleSheets = [];
    const Observer = fakeObservers();
    const winL = {}, timers = [], intervals = new Map(), frames = [];
    let pixels = [];
    const canvas = { drawn: 0 };
    const create = document.createElement;
    document.createElement = (tag) => {
        const el = create(tag);
        if (tag === 'canvas') el.getContext = () => ({ drawImage: () => canvas.drawn++, getImageData: () => ({ data: pixels }) });
        return el;
    };
    const root = document.documentElement;
    const vars = {};
    root.style.setProperty = (k, v) => { vars[k] = v; };
    const history = {
        back: mock.fn(), forward: mock.fn(),
        pushState: (_s, _t, url) => { location.href = new URL(url, location.href).href; location.pathname = new URL(location.href).pathname; },
        replaceState: (_s, _t, url) => history.pushState(_s, _t, url),
    };
    const location = { href: 'https://music.apple.com/', pathname: '/' };
    let ready = 0, now = 1000;
    const eq = { toggles: 0, refreshes: 0, toggle() { this.toggles++; }, refresh() { this.refreshes++; } };
    const window = {
        _adamEqQuick: eq, adamBridge: { getPrefs: async () => prefs },
        addEventListener: (t, fn) => { (winL[t] ??= []).push(fn); },
    };
    if (adamReady) window.adamReady = () => ready++;
    const resizers = [];
    before?.(document);
    const context = runScript('src/vision-glass.js', {
        document, window, history, location, URL, console: { warn() {}, log() {} },
        MutationObserver: Observer,
        ResizeObserver: class { constructor(cb) { this.cb = cb; this.on = false; resizers.push(this); } observe() { this.on = true; } disconnect() { this.on = false; } },
        CSSStyleSheet: class { replaceSync(css) { this.css = css; } },
        requestAnimationFrame: (fn) => frames.push(fn),
        getComputedStyle: () => ({ paddingLeft: '40px' }),
        innerHeight: 900,
        Date: { now: () => now },
        setTimeout: (fn, ms) => { timers.push({ fn, ms }); return timers.length; },
        clearTimeout: (id) => { if (timers[id - 1]) timers[id - 1].cleared = true; },
        setInterval: (fn) => { intervals.set(intervals.size + 1, fn); return intervals.size; },
        clearInterval: (id) => intervals.delete(id),
    });
    const emit = (t, e = {}) => (winL[t] ?? []).forEach((f) => f(e));
    return {
        context, document, Observer, window, location, history, vars, canvas, eq, timers, intervals, frames, resizers, emit,
        ready: () => ready, setPixels: (p) => { pixels = p; }, advance: (ms) => { now += ms; },
        run: (ms) => timers.filter((t) => t.ms === ms && !t.cleared).forEach((t) => { t.cleared = true; t.fn(); }),
        tick: () => [...intervals.values()].forEach((f) => f()),
    };
}

function sidebar(document, { logo = true } = {}) {
    const nav = document.createElement('nav'); nav.className = 'navigation';
    const header = document.createElement('header');
    if (logo) {
        const box = document.createElement('div'); box.setAttribute('data-testid', 'logo'); box.dataset.testid = 'logo';
        const a = document.createElement('a'); const svg = document.createElement('svg'); a.appendChild(svg); box.appendChild(a); header.appendChild(box);
    }
    nav.appendChild(header);
    document.body.appendChild(nav);
    return { nav, header };
}
const playerBar = (document) => { const bar = document.createElement('div'); bar.className = 'web-chrome-playback-lcd'; document.body.appendChild(bar); return bar; };

test('ready is signalled at once when the sidebar and player bar are there, and only once', () => {
    const h = load({ before: (d) => { sidebar(d); playerBar(d); } });
    assert.equal(h.ready(), 1);
    assert.equal(h.document.adoptedStyleSheets.length, 1);
    assert.match(h.document.adoptedStyleSheets[0].css, /--adam-glass-blur/);
});

test('otherwise ready waits for them, with a ten second fallback', () => {
    const h = load();
    assert.equal(h.ready(), 0);
    const obs = h.Observer.all[0];
    obs.fire();
    sidebar(h.document);
    obs.fire();
    assert.equal(h.ready(), 0, 'no player bar yet');
    playerBar(h.document);
    obs.fire();
    assert.equal(h.ready(), 1);
    h.run(10000);
    assert.equal(h.ready(), 1);
    const slow = load();
    slow.run(10000);
    assert.equal(slow.ready(), 1);
    assert.equal(load({ adamReady: false }).ready(), 0);
});

test('the art tint averages the artwork, skipping near-black and near-white, and follows a replaced image', async () => {
    const h = load({ before: (d) => { sidebar(d); } });
    const lcd = h.document.createElement('div'); lcd.className = 'playback'; h.document.body.appendChild(lcd);
    const img = h.document.createElement('img'); img.setAttribute('src', 'a.jpg'); img.src = 'a.jpg';
    img.decode = async () => { throw new Error('decode'); };
    lcd.appendChild(img);
    h.setPixels([0, 0, 0, 255, 255, 255, 255, 255, 100, 50, 20, 255, 200, 150, 40, 255]);
    const bar = h.Observer.all.find((o) => o.targets.some((t) => t.target === h.document.documentElement && t.options.subtree) && /findPlayerArt/.test(String(o.cb)));
    bar.fire(); bar.fire();
    assert.equal(h.frames.length, 1, 'at most one check per frame');
    h.frames.shift()();
    await flush();
    assert.deepEqual([h.vars['--adam-art-r'], h.vars['--adam-art-g'], h.vars['--adam-art-b']], [150, 100, 30]);
    bar.fire(); h.frames.shift()();                          // same image: nothing re-attached
    assert.equal(h.canvas.drawn, 1);

    const art = h.Observer.on(img)[0];
    h.setPixels([10, 10, 10, 255]);
    img.src = 'b.jpg';
    art.fire([{ type: 'attributes', attributeName: 'src', target: img }, { type: 'childList' }]);
    await flush();
    assert.equal(h.canvas.drawn, 2);
    assert.equal(h.vars['--adam-art-r'], 150, 'an all-dark cover keeps the last tint');
});

test('back and forward follow the history stack; the EQ button shows when wanted and available', async () => {
    let parts;
    const h = load({ before: (d) => { parts = sidebar(d); } });
    await flush();
    const { nav, header } = parts;
    const wrap = h.document.getElementById('adam-nav-buttons');
    assert.equal(wrap.parentNode, nav);
    const [eqBtn, back, fwd] = wrap.children;
    assert.equal(header.querySelector('.adam-wordmark-title').textContent, 'Music');
    assert.deepEqual([back.disabled, fwd.disabled], [true, true]);

    h.history.pushState({}, '', '/us/new');
    h.history.pushState({}, '', '/us/new');                  // same page: no new entry
    h.history.pushState({}, '', '/us/radio');
    assert.deepEqual([back.disabled, fwd.disabled], [false, true]);
    back.click(); fwd.click();
    assert.equal(h.history.back.mock.callCount(), 1);
    assert.equal(h.history.forward.mock.callCount(), 0);
    h.location.href = 'https://music.apple.com/us/new'; h.emit('popstate');
    assert.deepEqual([back.disabled, fwd.disabled], [false, false]);
    fwd.click();
    assert.equal(h.history.forward.mock.callCount(), 1);
    h.location.href = 'https://music.apple.com/us/radio'; h.emit('popstate');
    assert.equal(fwd.disabled, true);
    h.location.href = 'https://music.apple.com/elsewhere'; h.emit('popstate');
    assert.deepEqual([back.disabled, fwd.disabled], [false, true]);
    h.history.replaceState({}, '', '/us/x');

    assert.equal(eqBtn.hidden, true, 'no EQ stored yet');
    h.emit('adam-eq-state', { detail: { available: true, on: true } });
    assert.equal(eqBtn.hidden, false);
    assert.equal(eqBtn.getAttribute('aria-pressed'), 'true');
    h.emit('adam-eq-state', { detail: { available: true, on: false } });
    assert.equal(eqBtn.style.opacity, '0.55');
    h.emit('adam-eq-button-pref', { detail: false });
    assert.equal(eqBtn.hidden, true);
    eqBtn.click();
    assert.equal(h.eq.toggles, 1);
});

test('nav buttons mount when the sidebar appears later, and again if it is rebuilt', () => {
    const h = load();
    assert.equal(h.document.getElementById('adam-nav-buttons'), null);
    const watchers = () => h.Observer.all.filter((o) => /attach\(\)/.test(String(o.cb)));
    const [first, again] = watchers();
    first.fire();
    const first_nav = sidebar(h.document, { logo: false });
    first_nav.header.rect = { top: 20, height: 50 };
    first.fire();
    const wrap = () => h.document.getElementById('adam-nav-buttons');
    assert.deepEqual([wrap().style.top, wrap().style.height], ['20px', '50px']);
    first_nav.header.rect = { top: 30, height: 0 };
    h.resizers[0].cb();
    assert.equal(wrap().style.height, '44px');
    again.fire();
    first_nav.nav.remove();
    sidebar(h.document);
    again.fire();
    assert.ok(wrap().isConnected);
    assert.equal(h.resizers[0].on, false, 'the old header is no longer observed');
});

test('a sidebar header is found by class, plain header or the block holding the logo', () => {
    for (const [build, expected] of [
        [(d, nav) => { const el = d.createElement('div'); el.className = 'navigation-header'; nav.appendChild(el); return el; }, true],
        [(d, nav) => { const el = d.createElement('div'); el.appendChild(Object.assign(d.createElement('span'), { className: 'logo' })); nav.appendChild(el); return el; }, true],
        [(d, nav) => { const el = d.createElement('div'); nav.appendChild(el); return el; }, true],
    ]) {
        let header;
        const h = load({ before: (d) => { const nav = d.createElement('nav'); nav.className = 'navigation'; header = build(d, nav); d.body.appendChild(nav); } });
        header.rect = { top: 0, height: 10 };
        assert.equal(!!h.document.getElementById('adam-nav-buttons'), expected);
    }
});

function spinner() {
    let link, main;
    const h = load({ before: (d) => {
        const { nav } = sidebar(d);
        link = d.createElement('a'); link.setAttribute('href', '/us/new'); link.href = '/us/new'; link.textContent = 'New';
        link.rect = { right: 200, top: 100, height: 30 }; nav.appendChild(link);
        main = d.createElement('main'); main.rect = { left: 240, top: 0, width: 800 }; d.body.appendChild(main);
    } });
    const click = (href, over = {}) => {
        if (href) { link.href = href; link.setAttribute('href', href); }
        h.emit('click', { isTrusted: true, button: 0, target: link, ...over });
    };
    return { ...h, link, main, click, el: () => h.document.getElementById('adam-nav-activity'), skel: () => h.document.getElementById('adam-nav-skel') };
}

test('a slow navigation shows the spinner and a skeleton until the new page has content', () => {
    const h = spinner();
    h.click('/us/new', { ctrlKey: true });
    h.click('/us/new', { isTrusted: false });
    h.click('/us/new', { target: h.document.body });
    h.click('https://music.apple.com/');                     // already here
    assert.equal(h.intervals.size, 0);
    h.click('/us/new');
    h.run(250);
    assert.equal(h.el().hidden, false);
    assert.equal(h.el().getAttribute('aria-label'), 'Loading New');
    assert.equal(h.el().style.left, '170px');
    assert.equal(h.skel().hidden, false);
    assert.match(h.skel().innerHTML, /class="sk/);
    assert.ok(h.document.documentElement.classList.contains('adam-nav-loading'));
    h.main.rect = { left: 300, top: 10, width: 700 };
    h.emit('resize');
    h.tick();
    assert.equal(h.skel().style.left, '300px');
    h.location.pathname = '/us/new';
    h.tick();
    assert.equal(h.el().hidden, false, 'address changed but no content yet');
    const art = h.document.createElement('div'); art.dataset.testid = 'artwork-component'; art.setAttribute('data-testid', 'artwork-component'); h.main.appendChild(art);
    h.tick();
    assert.equal(h.el().hidden, true);
    assert.equal(h.skel().hidden, true);
    assert.equal(h.intervals.size, 0);
});

test('every kind of page has a skeleton, and a stalled load gives up', () => {
    const seen = new Set();
    for (const path of ['/us/search', '/us/library/artists', '/us/library/music-videos', '/us/album/n/1', '/us/library/songs', '/us/library/albums', '/us/new', '/us/radio']) {
        const h = spinner();
        h.click(path);
        h.run(250);
        assert.ok(h.skel().innerHTML.length > 100, path);
        seen.add(h.skel().innerHTML);
        h.advance(21000);
        h.tick();
        assert.equal(h.el().hidden, true, path);
    }
    assert.equal(seen.size, 8, 'each kind draws its own layout');
});
