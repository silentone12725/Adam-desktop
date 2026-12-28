// What the settings controls do: each test operates one control and checks what was saved, sent or shown.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, sent, until, sleep } from './helpers/app-page.mjs';
import { elements } from './helpers/drive.mjs';

const page = fakePage({ prefs: { 'streaming-quality': 'hi-res-lossless', 'atmos-cavern-ok': true }, capabilities: { lossless: true, atmos: true, hiRes: true } });
fakeEngine(page);
page.route('GET', /\/api\/v1\/drm\/status$/, () => ({ available: true, state: { fairplay: 'ready', session: 'valid', authentication: 'signed_in' }, capabilities: { lossless: true }, backend: { name: 'adamplay' }, account: { email: 'a@b.test' } }));
page.route('GET', /\/api\/v1\/cache\/stats$/, () => ({ persistent: { sizeBytes: 250 * 1048576, limitBytes: 1000 * 1048576, ttlDays: 7 } }));
page.route('GET', /\/api\/v1\/cache\/mv$/, () => ({ enabled: true, sizeBytes: 100 * 1048576, maxBytes: 2048 * 1048576 }));
page.route('GET', /\/api\/v1\/cavern$/, () => ({ installed: true }));
page.route('GET', /\/api\/v1\/library\/status$/, () => ({ songs: 0 }));

const profile = { profile: 'p1', label: 'Phone', model: 'M', os: '14', registered: true, savedAs: '', fromEnv: false };
page.route('GET', /\/api\/v1\/drm\/identity$/, () => ({ active: profile, presets: [], saved: [], locked: false, lockReason: '', maxSaved: 4 }));
page.route('GET', /\/api\/v1\/eq/, () => ({ preamp: 0, bands: [], enabled: false, models: [], targets: [], outputs: [] }));
page.route('GET', /\/api\/v1\/audio\//, () => ({ devices: [], outputs: [], current: '' }));

const link = (scheme, over) => ({ scheme, group: 'g1', groupTitle: 'Music links', note: 'note', enabled: false, active: false, ...over });
let lbConnected = false, lastfmSession = {};
Object.assign(page.answers, {
    linksGet: async () => [link('music', { enabled: true, active: true }), link('itms', { enabled: true }), link('musics', { group: 'g2', groupTitle: 'Secure links' })],
    linksSet: async (scheme, on) => [link(scheme, { enabled: on })],
    getThemeInfo: async () => ({ mode: 'blur', palette: {}, defaultPalette: { accent: '#fc3c44', bgColor: '#000000', navBg: '#303030', navBorder: '#404040', accentActive: '#ff5560' }, themePresets: [], acrylic: null }),
    lastfmStatus: async () => ({ connected: false }),
    lastfmAuth: async () => ({ token: 'tok' }),
    lastfmSession: async () => lastfmSession,
    lbStatus: async () => (lbConnected ? { connected: true, username: 'listener' } : { connected: false }),
    lbSetToken: async (t) => { lbConnected = t === 'good'; },
});

const { document } = page;
const nav = document.createElement('nav');
nav.className = 'navigation';
const account = document.createElement('div');
account.setAttribute('data-testid', 'account-menu');
nav.append(account);
document.body.append(nav);
const win = injectBundle(page);
after(async () => { page.win.adamClearSession?.(); await sleep(50); page.stop(); });
await until(() => typeof win.__adamOpenEngineSettings === 'function');

const dialog = () => document.getElementById('adam-settings-dialog');
const all = () => elements(dialog());
/** Shows one page of the dialog; only the selected page is in the document. */
const tab = (label) => all().find((e) => e.getAttribute('role') === 'tab' && e.textContent === label).click();
const reopen = async () => {
    dialog()?.querySelector('#adam-settings-close')?.click();
    await sleep(400);
    await win.__adamOpenEngineSettings();
    await until(() => dialog()?.querySelectorAll('[role="tabpanel"]').length);
};
const button = (label) => all().find((e) => e.tagName === 'BUTTON' && e.textContent === label);
/** The switch in the row with this title. */
function toggle(title) {
    const found = all().find((e) => e._cb && e.parentNode.children[0]?.children[0]?.textContent === title);
    if (!found) throw new Error(`no switch for ${title}: ${all().filter((e) => e._cb).map((e) => e.parentNode.children[0]?.children[0]?.textContent)}`);
    return found;
}
const calls = (name) => page.bridgeCalls.filter(([n]) => n === name).map(([, ...a]) => a);
const tweaks = (key) => calls('setTweak').filter(([k]) => k === key).map(([, v]) => v);
const shows = (text) => all().some((e) => String(e.textContent).includes(text));
const slider = (max) => all().find((e) => e.tagName === 'INPUT' && e.type === 'range' && String(e.max) === String(max));
const bodies = (method, re) => sent(page, method, re).map((r) => JSON.stringify(r.body));

test('the sidebar gets the settings, downloads and mini player buttons beside the account row', async () => {
    for (const target of [document, document.documentElement, document.body]) page.observers.on(target).forEach((o) => o.fire([{ type: 'childList', target, addedNodes: [nav], removedNodes: [] }]));
    const cog = await until(() => document.getElementById('adam-settings-cog'), 8000);
    const downloads = document.getElementById('adam-downloads-btn'), mini = document.getElementById('adam-miniplayer-btn');
    assert.deepEqual([cog.style.right, downloads.style.right, mini.style.right], ['10px', '46px', '82px']);
    cog.onmouseenter();
    const lit = cog.style.background;
    cog.onmouseleave();
    assert.notEqual(cog.style.background, lit);
    let toggled = 0;
    win.__adamToggleDownloads = () => { toggled++; };
    downloads.click();
    assert.equal(toggled, 1);
    mini.click();
    assert.equal(calls('toggleMiniPlayer').length, 1);
    cog.click();
    await until(() => dialog()?.open && dialog().querySelectorAll('[role="tabpanel"]').length, 8000);
});

test('turning lossless off saves it, and the reset button brings it back', async () => {
    await reopen();
    tab('Audio');
    const lossless = toggle('Lossless Audio');
    lossless.click();
    assert.equal(tweaks('lossless-enabled').at(-1), false);
    lossless.click();
    assert.equal(tweaks('lossless-enabled').at(-1), true);
    lossless.click();
    const reset = all().find((e) => e.tagName === 'BUTTON' && e.parentNode?.children[0]?.style?.opacity === '0.38');
    reset.click();
    assert.equal(lossless._cb.checked, true);
    assert.equal(tweaks('streaming-quality').at(-1), 'lossless');
});

test('spatial audio is switched on at once when Cavern is installed and accepted, and off again', async () => {
    const atmos = toggle('Spatial Audio (Atmos)');
    atmos.click();
    await until(() => tweaks('atmos-enabled').at(-1) === true);
    assert.equal(atmos._cb.checked, true);
    atmos.click();
    await until(() => tweaks('atmos-enabled').at(-1) === false);
});

test('the song and video cache limits are saved and sent to the engine', async () => {
    tab('Audio');
    assert.ok(shows('250 MB / 1000 MB'));
    const songs = slider(10000);
    songs.value = '1200'; songs.dispatch('input'); songs.dispatch('change');
    assert.deepEqual(calls('setPref').at(-1), ['persistLimitMB', 1200]);
    await until(() => bodies('PUT', /cache\/config$/).some((b) => b.includes('1200')));
    const reset = () => all().filter((e) => e.tagName === 'BUTTON' && elements(e.parentNode).some((s) => s === songs));
    reset().at(-1).click();
    assert.equal(String(songs.value), '500');
    await until(() => bodies('PUT', /cache\/config$/).some((b) => b.includes('500')));
    const video = all().find((e) => e.tagName === 'INPUT' && e.type === 'range' && e !== songs && String(e.value) === '2048');
    video.value = '1024'; video.dispatch('input'); video.dispatch('change');
    await until(() => bodies('PUT', /cache\/mv$/).some((b) => b.includes(String(1024 * 1048576))));
    all().filter((e) => e.tagName === 'BUTTON' && elements(e.parentNode).some((s) => s === video)).at(-1).click();
    await until(() => bodies('PUT', /cache\/mv$/).some((b) => b.includes(String(2048 * 1048576))));
    toggle('Cache MV segments').click();
    await until(() => bodies('PUT', /cache\/mv$/).some((b) => b.includes('"enabled":false')));
});

test('link schemes are listed by group and can be claimed', async () => {
    tab('Links');
    assert.ok(shows('Music links') && shows('Secure links'));
    assert.ok(shows('note · active'));
    assert.ok(shows('not active yet'));
    toggle('musics://').click();
    await until(() => calls('linksSet').length);
    assert.deepEqual(calls('linksSet').at(-1), ['musics', true]);
});

test('each theme mode is saved and marked on the page', async () => {
    tab('Appearance');
    for (const [label, mode] of [['Accent', 'accent'], ['Custom CSS', 'custom'], ['Blur', 'blur']]) {
        button(label).click();
        assert.equal(document.body.getAttribute('data-adam-mode'), mode);
        assert.deepEqual(calls('setThemeMode').at(-1), [mode]);
    }
    assert.ok(shows('Your wallpaper is blurred'));
});

test('library sync reports progress, then the counts or the error', async () => {
    tab('Library & Downloads');
    const seen = [];
    win._syncLibraryViaJS = async (progress) => {
        for (const args of [[10], [20, 'playlists'], [20, 'tracks:2/4']]) {
            progress(...args);
            seen.push(all().map((e) => e.textContent).find((t) => /^(Songs|Playlist tracks)[: ]/.test(t)));
        }
        return { songs: 20, playlists: 4 };
    };
    button('Sync Now').click();
    await until(() => shows('Done — 20 songs, 4 playlists'));
    assert.deepEqual(seen, ['Songs: 10…', 'Songs done (20). Fetching playlists…', 'Playlist tracks: 2/4']);
    assert.ok(shows('20 songs · 4 playlists · synced just now'));
    win._syncLibraryViaJS = async () => { throw new Error('offline'); };
    button('Sync Now').click();
    await until(() => shows('Error: offline'));
    assert.equal(button('Sync Now').disabled, false);
});

test('Last.fm connects once the window has been approved', async () => {
    tab('Library & Downloads');
    const connect = button('Connect');
    connect.click();
    await until(() => connect.textContent === 'Finish connecting');
    connect.click();
    await until(() => connect.textContent === 'Approve in the window, then retry');
    lastfmSession = { username: 'scrobbler' };
    connect.click();
    await until(() => shows('scrobbler'));
    button('Disconnect').click();
    await until(() => calls('lastfmDisconnect').length);
});

test('ListenBrainz refuses a wrong token and keeps the right one', async () => {
    await reopen();
    tab('Library & Downloads');
    const input = all().find((e) => e.tagName === 'INPUT' && e.parentNode && elements(e.parentNode.parentNode).some((s) => s.tagName === 'BUTTON' && s.textContent === 'Connect') && e.type !== 'checkbox' && e.type !== 'range');
    const connect = elements(input.parentNode.parentNode).find((e) => e.tagName === 'BUTTON' && e.textContent === 'Connect');
    input.value = '  '; connect.click();
    assert.equal(calls('lbSetToken').length, 0);
    input.value = 'bad'; connect.click();
    await until(() => connect.textContent === 'Invalid');
    input.value = 'good'; connect.click();
    await until(() => shows('listener'));
    button('Disconnect').click();
    await until(() => calls('lbDisconnect').length);
});

test('a sign-out that ends after Settings was closed does not reopen it', async () => {
    let release;
    const gate = new Promise((r) => { release = r; });
    let asked = 0;
    page.route('POST', /\/api\/v1\/drm\/logout$/, async () => { asked++; await gate; return {}; });
    await reopen();
    tab('Overview');
    button('Sign Out').click();
    await until(() => asked === 1);
    dialog().querySelector('#adam-settings-close').click();
    await sleep(400);
    release();
    await sleep(300);
    assert.equal(!!dialog().open, false);
});

test('only one shortcut button waits for a key, and a dropdown button closes its own menu', async () => {
    await reopen();
    tab('Overview');
    const keys = all().filter((e) => e.tagName === 'BUTTON' && (e.textContent === '\u2192' || e.textContent === '\u2190'));
    assert.equal(keys.length, 2);
    const first = keys[0].textContent;
    keys[0].click();
    keys[1].click();
    assert.equal(keys[0].textContent, first);
    assert.equal(keys[1].textContent, 'Press a key\u2026');

    tab('Audio');
    const drop = all().find((e) => e.className === 'adam-qdrop-btn');
    const menu = drop.parentNode.children[1];
    drop.click();
    assert.notEqual(menu.style.display, 'none');
    drop.click();
    assert.equal(menu.style.display, 'none');
});
