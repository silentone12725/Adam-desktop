// Last.fm and ListenBrainz IPC: credential handling, request signing/shaping and input validation.
// fetch is replaced by a recorder; nothing leaves the process.
import { test, mock, beforeEach, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { fake } from './helpers/electron-stub.mjs';

const { registerLastfmIpc } = await import('../ipc-lastfm.mjs');
const { registerListenBrainzIpc } = await import('../ipc-listenbrainz.mjs');

const httpsHost = (u) => { try { const x = new URL(u); return x.protocol === 'https:' ? x.hostname : null; } catch { return null; } };
const tick = () => new Promise((r) => setImmediate(r));
const md5 = (s) => crypto.createHash('md5').update(s, 'utf8').digest('hex');

let store, flushes, requests, responder, popupRules;
function wire() {
    fake.ipc.reset();
    fake.BrowserWindow.instances.length = 0;
    store = {}; flushes = 0; requests = []; popupRules = null;
    responder = () => ({});
    mock.method(globalThis, 'fetch', async (url, init = {}) => {
        requests.push({ url: String(url), init });
        const body = await responder(String(url), init);
        return { json: async () => body };
    });
    const deps = { storeLoad: async () => store, storeDirtyFlush: () => { flushes++; } };
    registerLastfmIpc({
        ...deps, getWin: () => null, getHasSandbox: () => true, httpsHost,
        configureAuthPopups: (_wc, allow) => { popupRules = allow; },
    });
    registerListenBrainzIpc(deps);
}
beforeEach(wire);
afterEach(() => mock.restoreAll());

const form = (req) => Object.fromEntries(new URLSearchParams(req.init.body));
const track = { artist: 'A', track: 'T', album: 'Al', albumArtist: 'AA', duration: 200.4 };

// ── Last.fm ──────────────────────────────────────────────────────────────────

test('lastfm:set-credentials keeps the old secret when the new one is blank, and enforces length limits', async () => {
    await fake.ipc.call('lastfm:set-credentials', { apiKey: ' key1 ', secret: ' sec1 ' });
    assert.equal(store.lastfm_api_key, 'key1');
    assert.equal(store.lastfm_secret, 'sec1');
    await fake.ipc.call('lastfm:set-credentials', { apiKey: 'key2', secret: '   ' });
    assert.equal(store.lastfm_api_key, 'key2');
    assert.equal(store.lastfm_secret, 'sec1', 'a blank field means keep');
    await fake.ipc.call('lastfm:set-credentials', { apiKey: 'k'.repeat(129), secret: 's'.repeat(129) });
    assert.equal(store.lastfm_api_key, 'key2');
    assert.equal(store.lastfm_secret, 'sec1');
    await fake.ipc.call('lastfm:set-credentials', { apiKey: 7, secret: {} });
    await fake.ipc.call('lastfm:set-credentials', null);
    await fake.ipc.call('lastfm:set-credentials', undefined);
    assert.equal(store.lastfm_api_key, 'key2');
    assert.equal(flushes, 6);
});

test('lastfm:status never returns the secret and reports connection state', async () => {
    assert.deepEqual(await fake.ipc.call('lastfm:status'), { configured: false, apiKey: '', secretSet: false, connected: false, username: null });
    Object.assign(store, { lastfm_api_key: 'K', lastfm_secret: 'SECRET', lastfm_sk: 'sk', lastfm_user: 'bob' });
    const s = await fake.ipc.call('lastfm:status');
    assert.deepEqual(s, { configured: true, apiKey: 'K', secretSet: true, connected: true, username: 'bob' });
    assert.ok(!JSON.stringify(s).includes('SECRET'));
});

test('lastfm:auth and lastfm:session refuse to run unconfigured', async () => {
    assert.deepEqual(await fake.ipc.call('lastfm:auth'), { error: 'not-configured' });
    assert.deepEqual(await fake.ipc.call('lastfm:session', 'tok'), { error: 'not-configured' });
    assert.equal(requests.length, 0);
});

test('lastfm:auth signs a getToken request with md5 over the sorted params plus the secret, then opens the authorize page', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC' });
    responder = () => ({ token: 'T0KEN' });
    assert.deepEqual(await fake.ipc.call('lastfm:auth'), { token: 'T0KEN' });
    const url = new URL(requests[0].url);
    assert.equal(url.origin + url.pathname, 'https://ws.audioscrobbler.com/2.0/');
    assert.equal(url.searchParams.get('format'), 'json');
    assert.equal(url.searchParams.get('api_sig'), md5('api_keyKEYmethodauth.getToken' + 'SEC'), 'format is excluded from the signature');
    const win = fake.BrowserWindow.instances[0];
    assert.equal(win.options.webPreferences.contextIsolation, true);
    assert.equal(win.options.webPreferences.nodeIntegration, false);
    assert.equal(win.options.webPreferences.partition, 'persist:lastfm-auth');
    assert.equal(win.loaded[0], 'https://www.last.fm/api/auth/?api_key=KEY&token=T0KEN');
});

test('the authorize window only allows popups to last.fm and the two sign-in providers; a second auth reuses the window', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC' });
    responder = () => ({ token: 'T' });
    await fake.ipc.call('lastfm:auth');
    for (const ok of ['https://www.last.fm/x', 'https://last.fm/', 'https://accounts.google.com/o', 'https://www.facebook.com/dialog']) assert.ok(popupRules(ok), ok);
    for (const no of ['https://evil.test/', 'https://last.fm.evil.test/', 'http://www.last.fm/', 'javascript:1', 'https://notlast.fm/']) assert.ok(!popupRules(no), no);
    await fake.ipc.call('lastfm:auth');
    assert.equal(fake.BrowserWindow.instances.length, 1);
    assert.equal(fake.BrowserWindow.instances[0].focused, 1);
    assert.equal(fake.BrowserWindow.instances[0].loaded.length, 2);
});

test('the authorize window denies every permission request', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC' });
    responder = () => ({ token: 'T' });
    await fake.ipc.call('lastfm:auth');
    const sess = fake.BrowserWindow.instances.at(-1).webContents.session;
    assert.equal(sess.permissionHandlers.length, 1);
    let granted = null;
    sess.permissionHandlers[0]({}, 'media', ok => { granted = ok; });
    assert.equal(granted, false);
});

test('lastfm:auth reports Last.fm errors and network failures without throwing', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC' });
    responder = () => ({ message: 'Invalid API key' });
    assert.deepEqual(await fake.ipc.call('lastfm:auth'), { error: 'Invalid API key' });
    responder = () => { throw new Error('offline'); };
    assert.deepEqual(await fake.ipc.call('lastfm:auth'), { error: 'offline' });
});

test('lastfm:session exchanges the pending token and stores only the session key and user name', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC' });
    assert.deepEqual(await fake.ipc.call('lastfm:session'), { error: 'no-token' });
    responder = (url) => (url.includes('auth.getToken') ? { token: 'PEND' } : { session: { key: 'SK', name: 'alice' } });
    await fake.ipc.call('lastfm:auth');
    assert.deepEqual(await fake.ipc.call('lastfm:session'), { username: 'alice' });
    assert.equal(store.lastfm_sk, 'SK');
    assert.equal(store.lastfm_user, 'alice');
    assert.match(requests.at(-1).url, /token=PEND/);
    assert.deepEqual(await fake.ipc.call('lastfm:session'), { error: 'no-token' }, 'the pending token is single use');
    responder = () => ({ error: 14 });
    assert.match((await fake.ipc.call('lastfm:session', 'explicit')).error, /not authorized yet/);
});

test('lastfm:disconnect removes the session but keeps the credentials', async () => {
    Object.assign(store, { lastfm_api_key: 'K', lastfm_secret: 'S', lastfm_sk: 'x', lastfm_user: 'u' });
    assert.deepEqual(await fake.ipc.call('lastfm:disconnect'), { ok: true });
    assert.deepEqual(Object.keys(store).sort(), ['lastfm_api_key', 'lastfm_secret']);
});

test('lastfm:scrobble POSTs a signed form with the cleaned fields', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC', lastfm_sk: 'SK' });
    fake.ipc.call('lastfm:scrobble', { ...track, timestamp: 1_700_000_000 });
    await tick(); await tick();
    assert.equal(requests.length, 1);
    const r = requests[0];
    assert.equal(r.init.method, 'POST');
    assert.equal(r.init.headers['Content-Type'], 'application/x-www-form-urlencoded');
    const f = form(r);
    assert.equal(f.method, 'track.scrobble');
    assert.equal(f.timestamp, '1700000000');
    assert.equal(f.duration, '200');
    assert.equal(f.albumArtist, 'AA');
    assert.equal(f.format, 'json');
    const signed = Object.keys(f).filter((k) => k !== 'format' && k !== 'api_sig').sort().map((k) => k + f[k]).join('') + 'SEC';
    assert.equal(f.api_sig, md5(signed));
    assert.equal(r.url, 'https://ws.audioscrobbler.com/2.0/', 'POST params stay out of the URL');
});

test('lastfm:nowplaying sends updateNowPlaying and does not need a timestamp', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC', lastfm_sk: 'SK' });
    fake.ipc.call('lastfm:nowplaying', track);
    await tick(); await tick();
    assert.equal(form(requests[0]).method, 'track.updateNowPlaying');
    assert.equal(form(requests[0]).timestamp, undefined);
});

test('scrobbles and now-playing are dropped for bad payloads and when not connected', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC', lastfm_sk: 'SK' });
    const bad = [null, 'x', {}, { artist: 'A' }, { track: 'T' }, { ...track, duration: -1 }, { ...track, duration: 99999 },
        { ...track, timestamp: 5 }, { ...track, timestamp: 'now' }, { ...track, timestamp: 4e12 }];
    for (const b of bad) fake.ipc.call('lastfm:scrobble', b);
    fake.ipc.call('lastfm:scrobble', track);                  // no timestamp: scrobble requires one
    for (const b of [null, {}, { artist: 'A' }, { ...track, duration: 'long' }]) fake.ipc.call('lastfm:nowplaying', b);
    delete store.lastfm_sk;
    fake.ipc.call('lastfm:nowplaying', track);
    fake.ipc.call('lastfm:scrobble', { ...track, timestamp: 1_700_000_000 });
    await tick(); await tick();
    assert.equal(requests.length, 0);
});

test('a network error while scrobbling is swallowed', async () => {
    Object.assign(store, { lastfm_api_key: 'KEY', lastfm_secret: 'SEC', lastfm_sk: 'SK' });
    responder = () => { throw new Error('offline'); };
    fake.ipc.call('lastfm:scrobble', { ...track, timestamp: 1_700_000_000 });
    await tick(); await tick();
    assert.equal(requests.length, 1);
});

// ── ListenBrainz ─────────────────────────────────────────────────────────────

test('lb:set-token trims, stores, and rejects non-strings and over-long tokens', async () => {
    assert.deepEqual(await fake.ipc.call('lb:set-token', '  abc  '), { ok: true });
    assert.equal(store.lb_token, 'abc');
    for (const bad of [42, {}, ['x'], 'x'.repeat(257)]) assert.deepEqual(await fake.ipc.call('lb:set-token', bad), { ok: false });
    assert.equal(store.lb_token, 'abc');
    assert.deepEqual(await fake.ipc.call('lb:set-token', null), { ok: true });
    assert.equal(store.lb_token, '');
});

test('lb:status is disconnected without a token and validates it against ListenBrainz otherwise', async () => {
    assert.deepEqual(await fake.ipc.call('lb:status'), { connected: false });
    assert.equal(requests.length, 0);
    store.lb_token = 'TOK';
    responder = () => ({ valid: true, user_name: 'carol' });
    assert.deepEqual(await fake.ipc.call('lb:status'), { connected: true, username: 'carol' });
    assert.equal(requests[0].url, 'https://api.listenbrainz.org/1/validate-token');
    assert.equal(requests[0].init.headers.Authorization, 'Token TOK');
    responder = () => ({ valid: false });
    assert.deepEqual(await fake.ipc.call('lb:status'), { connected: false, username: null });
    responder = () => { throw new Error('offline'); };
    assert.deepEqual(await fake.ipc.call('lb:status'), { connected: true, username: null });
});

test('lb:disconnect deletes the token', async () => {
    store.lb_token = 'TOK';
    await fake.ipc.call('lb:disconnect');
    assert.equal('lb_token' in store, false);
});

test('lb:nowplaying and lb:scrobble shape the submit-listens payload', async () => {
    store.lb_token = 'TOK';
    fake.ipc.call('lb:nowplaying', track);
    await tick(); await tick();
    let body = JSON.parse(requests[0].init.body);
    assert.equal(requests[0].url, 'https://api.listenbrainz.org/1/submit-listens');
    assert.equal(requests[0].init.method, 'POST');
    assert.deepEqual(body, { listen_type: 'playing_now', payload: [{ track_metadata: { artist_name: 'A', track_name: 'T', release_name: 'Al' } }] });
    fake.ipc.call('lb:scrobble', { artist: 'A', track: 'T', timestamp: 1_700_000_000 });
    await tick(); await tick();
    body = JSON.parse(requests[1].init.body);
    assert.deepEqual(body, { listen_type: 'single', payload: [{ listened_at: 1_700_000_000, track_metadata: { artist_name: 'A', track_name: 'T' } }] });
});

test('lb submissions are skipped without a token or with an invalid report, and errors are swallowed', async () => {
    fake.ipc.call('lb:nowplaying', track);
    fake.ipc.call('lb:scrobble', { ...track, timestamp: 1_700_000_000 });
    await tick(); await tick();
    assert.equal(requests.length, 0, 'no token');
    store.lb_token = 'TOK';
    for (const b of [null, {}, 'x', { artist: 'A' }]) fake.ipc.call('lb:nowplaying', b);
    for (const b of [null, track, { ...track, timestamp: 1.5 }]) fake.ipc.call('lb:scrobble', b);
    await tick(); await tick();
    assert.equal(requests.length, 0, 'invalid reports');
    responder = () => { throw new Error('offline'); };
    fake.ipc.call('lb:nowplaying', track);
    await tick(); await tick();
    assert.equal(requests.length, 1);
});
