// The Downloads panel and the context-menu Download item, loaded as real modules (their import of
// the page's boot and shared-state modules are replaced) against a DOM stand-in and a scripted engine.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { createDom, fakeObservers, setGlobals, tick } from '../helpers/rich-dom.mjs';

const fakes = {
    '../playback/boot.js': "export const ENGINE = 'https://engine';",
    '../playback/shared.js': "export const shared = { _engineCaps: { lossless: true }, _downloadsQuality: 'lossless' };",
};
registerHooks({
    resolve(spec, context, next) {
        if (spec in fakes) return { url: `fake:${spec}`, format: 'module', shortCircuit: true };
        return next(spec, context);
    },
    load(url, context, next) {
        if (!url.startsWith('fake:')) return next(url, context);
        return { format: 'module', shortCircuit: true, source: fakes[url.slice(5)] };
    },
});

const Observer = fakeObservers();
const document = createDom();
document.documentElement.getAttribute = () => 'en';
let prefs = {}, jobs = [], postStatus = 200;
const requests = [];
const fetchFake = async (url, init = {}) => {
    requests.push({ url, method: init.method || 'GET', body: init.body ? JSON.parse(init.body) : undefined });
    if (url.includes('/metadata/')) return { ok: true, json: async () => ({ title: 'Meta title', artistName: 'Meta artist', artworkUrl: 'a/{w}x{h}' }) };
    if (init.method === 'POST' && url.endsWith('/api/v1/export')) return { ok: postStatus === 200, status: postStatus, json: async () => ({ jobId: 'new' }) };
    return { ok: true, json: async () => jobs };
};
const clipboard = { written: [], writeText: async function (t) { this.written.push(t); } };
const window = { addEventListener() {}, innerHeight: 900, adamBridge: { getPrefs: async () => prefs } };
setGlobals({
    document, window, MutationObserver: Observer, location: { href: 'https://music.apple.com/us/home' },
    requestAnimationFrame: fn => fn(), navigator: { language: 'en-GB', clipboard }, fetch: fetchFake,
});
document.body.click = () => {};
mock.timers.enable({ apis: ['setTimeout', 'setInterval', 'Date'] });

await import('../../src/engine/downloads-menu.js');
const { openDownloadsPanel } = await import('../../src/engine/downloads-panel.js');

const flush = async () => { for (let i = 0; i < 12; i++) await tick(); };
const rows = () => document.querySelectorAll('#adam-downloads-list [data-job-id]');
const row = (id) => rows().find((r) => r.dataset.jobId === id);
const part = (id, cls) => row(id).querySelector('.' + cls);
async function poll(next) { jobs = next; mock.timers.tick(2000); await flush(); }
const job = (jobId, phase, over = {}) => ({ jobId, assetId: 'a-' + jobId, phase, queuePos: 1, ...over });

test('toggling opens an empty panel, and closing it stops the polling', async () => {
    window.__adamToggleDownloads();
    await flush();
    const panel = document.getElementById('adam-downloads-panel');
    assert.equal(panel.style.display, 'flex');
    assert.match(document.getElementById('adam-downloads-list').textContent, /No downloads yet/);
    window.__adamToggleDownloads();
    assert.equal(panel.style.display, 'none');
    const n = requests.length;
    mock.timers.tick(10000); await flush();
    assert.equal(requests.length, n);
    openDownloadsPanel(); await flush();
    assert.equal(panel.style.display, 'flex');
    assert.equal(document.querySelectorAll('#adam-downloads-panel').length, 1);
});

test('rows follow each job through its phases, in queue order', async () => {
    await poll([
        job('b', 'downloading', { queuePos: 2, title: 'Second', artistName: 'Ar', percent: 40, bytesDone: 2048, bytesTotal: 5 * 1048576, artworkUrl: 'http://x/{w}/{h}' }),
        job('a', 'queued', { queuePos: 1 }),
        job('c', 'resolving', { queuePos: 3, output: '/m/x/song.m4a' }),
        job('d', 'done', { queuePos: 4, title: 'D', bytesDone: 2 * 1073741824 }),
        job('e', 'mystery', { queuePos: 5, title: 'E', bytesDone: 12 }),
    ]);
    assert.deepEqual(rows().map((r) => r.dataset.jobId), ['a', 'b', 'c', 'd', 'e']);
    assert.equal(document.getElementById('adam-dl-count').textContent, '4 active');
    assert.equal(document.getElementById('adam-dl-cleardone').style.display, '');
    assert.equal(part('a', 'adam-dl-pill').textContent, 'Queued');
    assert.equal(part('a', 'adam-dl-name').textContent, '', 'no title yet: a skeleton');
    assert.equal(part('a', 'adam-dl-prog-row').style.display, 'none');
    assert.equal(part('b', 'adam-dl-size').textContent, '2.0 KB / 5.0 MB');
    assert.equal(part('b', 'adam-dl-fill').style.width, '40%');
    assert.equal(row('b').querySelector('img').src, 'http://x/84/84');
    assert.equal(part('c', 'adam-dl-name').textContent, 'song.m4a');
    assert.equal(part('d', 'adam-dl-size').textContent, '2.00 GB');
    assert.equal(part('d', 'adam-dl-fill').style.width, '100%');
    assert.equal(part('d', 'adam-dl-cancel').style.display, 'none');
    assert.equal(part('e', 'adam-dl-pill').textContent, 'mystery');
    assert.equal(part('e', 'adam-dl-size').textContent, '12 B');

    // Same jobs again, one gone and one inserted between: existing rows are updated, not rebuilt.
    const same = row('b');
    await poll([job('a', 'tagging', { queuePos: 1, title: 'A' }), job('z', 'moving', { queuePos: 1.5 }), job('b', 'done', { queuePos: 2, title: 'Second' })]);
    assert.deepEqual(rows().map((r) => r.dataset.jobId), ['a', 'z', 'b']);
    assert.equal(row('b'), same);
    assert.equal(part('b', 'adam-dl-pill').textContent, 'Done');
});

test('a failed job counts down, is retried once automatically, and Retry retries at once', async () => {
    prefs = { 'retry-timeout': '10' };
    await poll([job('f', 'failed', { title: 'F' })]);
    mock.timers.tick(1000); await flush();
    await poll([job('f', 'failed', { title: 'F' })]);
    assert.match(part('f', 'adam-dl-countdown').textContent, /^Auto-retry in \d+s$/);
    assert.equal(part('f', 'adam-dl-retry').textContent, 'Retry');
    requests.length = 0;
    mock.timers.tick(9000); await flush();
    const retries = () => requests.filter((r) => r.url.endsWith('/export/f/retry'));
    assert.equal(retries().length, 1);
    await poll([job('f', 'failed', { title: 'F' })]);
    mock.timers.tick(30000); await flush();
    assert.equal(retries().length, 1, 'the same failed job is not retried twice on its own');
    assert.equal(part('f', 'adam-dl-countdown'), null);

    await poll([job('g', 'failed', { title: 'G' })]);
    requests.length = 0;
    part('g', 'adam-dl-retry').click(); await flush();
    assert.equal(part('g', 'adam-dl-retry').textContent, 'Retrying…');
    mock.timers.tick(30000); await flush();
    assert.equal(requests.filter((r) => r.url.endsWith('/export/g/retry')).length, 1, 'the pending auto-retry was cancelled');

    await poll([job('g', 'done', { title: 'G' })]);
    assert.equal(part('g', 'adam-dl-retry'), null);
    prefs = { 'retry-on-fail': false };
    await poll([job('h', 'cancelled', { title: 'H' })]);
    assert.ok(part('h', 'adam-dl-retry'));
    prefs = {};
});

test('cancel and Clear done delete jobs on the engine; hidden windows stop polling', async () => {
    await poll([job('i', 'downloading', { title: 'I' }), job('j', 'done', { title: 'J' })]);
    requests.length = 0;
    part('i', 'adam-dl-cancel').click(); await flush();
    assert.deepEqual(requests[0], { url: 'https://engine/api/v1/export/i', method: 'DELETE', body: undefined });
    requests.length = 0;
    document.getElementById('adam-dl-cleardone').click(); await flush();
    assert.deepEqual(requests.filter((r) => r.method === 'DELETE').map((r) => r.url), ['https://engine/api/v1/export/j']);

    document.visibilityState = 'hidden';
    document.dispatch('visibilitychange');
    requests.length = 0;
    mock.timers.tick(10000); await flush();
    openDownloadsPanel(); await flush();
    assert.equal(requests.length, 0);
    document.visibilityState = 'visible';
    document.dispatch('visibilitychange'); await flush();
    assert.ok(requests.length > 0);
    for (const b of document.getElementById('adam-downloads-panel').querySelectorAll('button')) { b.onmouseenter?.(); b.onmouseleave?.(); }
    document.getElementById('adam-downloads-panel').querySelectorAll('button')[1].click();
    assert.equal(document.getElementById('adam-downloads-panel').style.display, 'none');
});

// ── Context menu ──────────────────────────────────────────────────────────
function menuItem(title, glyph) {
    const li = document.createElement('li'); li.className = 'contextual-menu-item';
    const btn = document.createElement('button'); btn.title = title;
    const icon = document.createElement('span'); icon.className = 'contextual-menu-item__icon-container';
    const svg = document.createElement('svg'), path = document.createElement('path');
    if (glyph) path.setAttribute('d', glyph);
    svg.appendChild(path); icon.appendChild(svg); btn.appendChild(icon); li.appendChild(btn);
    return { li, btn, icon };
}
const bodyObserver = () => Observer.on(document.body)[0];
function openMenu(...items) {
    const host = document.createElement('amp-contextual-menu');
    const menu = document.createElement('div'); menu.className = 'contextual-menu';
    for (const i of items) menu.appendChild(i.li);
    host.appendChild(menu);
    document.body.appendChild(host);
    bodyObserver().fire([{ addedNodes: [host], removedNodes: [] }]);
    return { host, menu };
}

// #31: the player bar can show only Credits, Copy Link and the renamed Embed item.
function songMenu(url) {
    const link = menuItem('Copy Link');
    link.btn.addEventListener('click', () => navigator.clipboard.writeText(url).catch(() => {}));
    const result = openMenu(menuItem('View Credits'), link, menuItem('Copy Embed Code'));
    mock.timers.tick(80);
    return result;
}

test('Create Station uses the selected song, preserves the clipboard and queues before playing', async () => {
    const calls = [];
    const mk = {
        nowPlayingItem: { id: '999' },
        async setQueue(desc) { await tick(); calls.push(desc); },
        async play() { calls.push('play'); },
    };
    window.MusicKit = { getInstance: () => mk };
    for (const url of ['https://music.apple.com/gb/album/a/123?i=456', 'https://music.apple.com/us/song/s/456']) {
        const { host, menu } = songMenu(url);
        Observer.on(host)[0].fire();
        const buttons = menu.querySelectorAll('button[title="Create Station"]');
        assert.equal(buttons.length, 1);
        assert.deepEqual(calls, [], 'opening the menu does not change playback');
        buttons[0].click();
        await flush();
        assert.deepEqual(calls.splice(0), [{ station: 'ra.456' }, 'play']);
        assert.deepEqual(clipboard.written, []);
        host.remove();
    }
    delete window.MusicKit;
});

test('the player bar uses the catalog ID of the current library song without invoking Copy Link', async () => {
    const calls = [];
    window.MusicKit = { getInstance: () => ({
        nowPlayingItem: { id: 'i.abc', attributes: { playParams: { catalogId: '123' } } },
        async setQueue(desc) { calls.push(desc); },
        async play() { calls.push('play'); },
    }) };
    const lcd = document.createElement('div'); lcd.className = 'player-lcd';
    document.dispatch('mousedown', { target: lcd });
    const { host, menu } = songMenu('https://music.apple.com/us/song/other/999');
    menu.querySelector('button[title="Create Station"]').click();
    await flush();
    assert.deepEqual(calls, [{ station: 'ra.123' }, 'play']);
    document.dispatch('mousedown', { target: document.body });
    delete window.MusicKit;
    host.remove();
});

test('Apple owns its native action even if it arrives after the rest of the menu', () => {
    const { host, menu } = songMenu('https://music.apple.com/us/song/s/123');
    const native = menuItem('Create Station');
    menu.appendChild(native.li);
    Observer.on(host)[0].fire();
    assert.deepEqual(menu.querySelectorAll('button[title="Create Station"]'), [native.btn]);
    host.remove();
    const album = openMenu(menuItem('Copy Link'), menuItem('Copy Embed Code'));
    mock.timers.tick(80);
    assert.equal(album.menu.querySelector('button[title="Create Station"]'), null);
    album.host.remove();
});

test('a non-song link or failed station queue never plays the previous song', async () => {
    const calls = [];
    window.MusicKit = { getInstance: () => ({
        nowPlayingItem: { id: '999' },
        async setQueue(desc) { calls.push(desc); throw new Error('unavailable'); },
        async play() { calls.push('play'); },
    }) };
    for (const path of ['album/a/123', 'song/s/456']) {
        document.getElementById('adam-toast')?.remove();
        const { menu, host } = songMenu('https://music.apple.com/us/' + path);
        menu.querySelector('button[title="Create Station"]').click();
        await flush();
        assert.equal(document.getElementById('adam-toast').textContent, 'Unable to play this song.');
        host.remove();
    }
    assert.deepEqual(calls, [{ station: 'ra.456' }]);
    delete window.MusicKit;
});

test('known items get Adam\'s icons, which leave when Apple reuses the element for something else', async () => {
    const pin = menuItem('Pin Song'), other = menuItem('Something Else');
    const { host } = openMenu(pin, other);
    mock.timers.tick(80);
    assert.ok(pin.icon.querySelector('[data-adam]'));
    assert.equal(other.icon.querySelector('[data-adam]'), null);
    const guard = Observer.on(pin.icon)[0];
    pin.icon.querySelector('[data-adam]').remove();
    guard.fire();
    assert.ok(pin.icon.querySelector('[data-adam]'), 're-injected after a re-render');
    pin.btn.title = 'Share';
    Observer.on(pin.icon)[0].fire();
    assert.equal(pin.icon.querySelector('[data-adam]'), null);
    Observer.on(host)[0].fire();
    bodyObserver().fire([{ addedNodes: [], removedNodes: [host] }]);
    assert.equal(Observer.on(host).length, 0);
    host.remove();
});

test('nested submenus are clamped above the player bar and shown only from "Add to Playlist"', () => {
    const add = menuItem('Add to Playlist');
    // Recognised by its title in any of Apple's languages (menu-titles), so the English one serves here.
    const { host, menu } = openMenu(add);
    const sub = document.createElement('div'); sub.className = 'contextual-menu contextual-menu--nested';
    sub.rect = { top: 100 };
    const list = document.createElement('ul'); list.className = 'contextual-menu__list';
    sub.appendChild(list); menu.appendChild(sub);
    Observer.on(host)[0].fire();
    assert.equal(list.style['max-height'] ?? list.style.maxHeight, `${900 - 72 - 100 - 10}px`);
    assert.equal(sub.style.visibility, 'hidden');
    add.li.dispatch('mouseenter');
    assert.equal(sub.style.visibility, undefined);
    add.li.dispatch('mouseleave', { relatedTarget: sub });
    assert.equal(sub.style.visibility, undefined, 'moving into the submenu keeps it');
    sub.dispatch('mouseleave', { relatedTarget: add.li });
    assert.equal(sub.style.visibility, undefined);
    sub.dispatch('mouseleave', { relatedTarget: document.body });
    assert.equal(sub.style.visibility, 'hidden');
    add.li.dispatch('mouseenter');
    add.li.dispatch('mouseleave', { relatedTarget: document.body });
    assert.equal(sub.style.visibility, 'hidden');
    host.remove();
});

// The embed item is the one Adam renames to "Download".
async function download(host, embed, target) {
    requests.length = 0;
    if (target) document.dispatch('mousedown', { target });
    const listener = host._listeners.click[0].fn;
    await listener({ target: embed.btn, stopPropagation() {}, preventDefault() {} });
    await flush();
    return requests.find((r) => r.method === 'POST' && r.url.endsWith('/api/v1/export'))?.body;
}

test('Download resolves the track from "Copy Link" without touching the clipboard', async () => {
    prefs = { 'dl-embed-art': false, 'dl-lyrics': false, 'dl-mv-quality': '720p', 'download-dir': '/d', 'clean-enabled': true, 'dl-filename-track': 'F' };
    const embed = menuItem('Copy Embed Code'), link = menuItem('Copy Link');
    link.btn.addEventListener('click', () => { navigator.clipboard.writeText('https://music.apple.com/gb/album/n/1?i=555').catch(() => {}); });
    const { host } = openMenu(embed, link);
    const body = await download(host, embed);
    assert.equal(body.AssetID, '555');
    assert.equal(body.Storefront, 'gb');
    assert.equal(body.Language, 'en-GB');
    assert.equal(body.MVMaxHeight, 720);
    assert.equal(body.OutputDir, '/d');
    assert.equal(body.Options.EmbedArtwork, false);
    assert.equal(body.Options.EmbedLyrics, false);
    assert.equal(body.Options.CleanChoice, '[C]');
    assert.match(body.FilenameTemplate, /\/F$/);
    assert.equal(body.HintTitle, 'Meta title');
    assert.deepEqual(clipboard.written, []);
    assert.equal(document.getElementById('adam-downloads-panel').style.display, 'flex');
    prefs = {};
    host.remove();
});

test('without "Copy Link" the link comes from the clicked row, for each kind of URL', async () => {
    const embed = menuItem('Copy Embed Code');
    const { host } = openMenu(embed);
    const cases = [
        ['https://music.apple.com/us/song/n/12', { AssetID: '12', Video: false }],
        ['https://music.apple.com/us/music-video/n/13', { AssetID: '13', Video: true }],
        ['https://music.apple.com/us/playlist/n/pl.abc123', { AssetID: 'pl.abc123', Playlist: true }],
        ['https://music.apple.com/us/library/playlists/p.XyZ1', { AssetID: 'p.XyZ1', LibraryPlaylist: true }],
        ['https://music.apple.com/us/album/n/14', { AssetID: '14', Playlist: false }],
    ];
    for (const [href, want] of cases) {
        const rowEl = document.createElement('div'), a = document.createElement('a'), dots = document.createElement('button');
        a.href = href; a.setAttribute('href', href); rowEl.append(a, dots); document.body.appendChild(rowEl);
        const body = await download(host, embed, dots);
        const { AssetID, ...caps } = want;
        assert.equal(body.AssetID, AssetID, href);
        for (const [k, v] of Object.entries(caps)) assert.equal(body.Capabilities[k], v, href + ' ' + k);
        rowEl.remove();
    }
    // Nothing recognisable anywhere: nothing is posted.
    const lone = document.createElement('div'); document.body.appendChild(lone);
    assert.equal(await download(host, embed, lone), undefined);
    host.remove();
});

test('MusicKit supplies the title when it has the track; an engine refusal is logged, not thrown', async (t) => {
    window.MusicKit = { getInstance: () => ({ developerToken: 'dev', musicUserToken: 'mut', nowPlayingItem: { id: '77', attributes: { name: 'N', artistName: 'A', artwork: { url: 'u' } } } }) };
    location.href = 'https://music.apple.com/us/song/n/77';
    const embed = menuItem('Copy Embed Code');
    const { host } = openMenu(embed);
    const body = await download(host, embed, document.body);
    assert.equal(body.HintTitle, 'N');
    assert.equal(body.Token, 'dev');
    postStatus = 503;
    const error = t.mock.method(console, 'error', () => {});
    await download(host, embed, document.body);
    assert.equal(error.mock.callCount(), 1);
    // A click elsewhere in the menu is left alone.
    requests.length = 0;
    await host._listeners.click[0].fn({ target: menuItem('Share').btn });
    assert.equal(requests.length, 0);
});

test('a "Copy Link" that never writes times out and falls back to the page', async () => {
    postStatus = 200;
    const embed = menuItem('Copy Embed Code'), link = menuItem('Copy Link');
    const { host } = openMenu(embed, link);
    requests.length = 0;
    const done = host._listeners.click[0].fn({ target: embed.btn, stopPropagation() {}, preventDefault() {} });
    mock.timers.tick(1000);
    await done; await flush();
    assert.equal(requests.find((r) => r.method === 'POST').body.AssetID, '77');
});
