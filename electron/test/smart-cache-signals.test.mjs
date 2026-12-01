// SmartCache signals beyond the stale-context cases already covered: play counts and pruning, engine job events,
// payload building, album/playlist/queue/startup triggers, and the navigation hook.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';

const calls = [];
let reply = () => ({ ok: true, json: async () => ({ jobId: 'job' }) });
const store = new Map();
const handlers = {};
const popListeners = [];
let href = 'https://music.apple.com/us/browse';
const pushed = [];
globalThis.window = { _adamEngineURL: 'https://engine.test', _adamEngine: { on: (n, f) => { handlers[n] = f; } },
    addEventListener: (t, f) => { if (t === 'popstate') popListeners.push(f); } };
globalThis.document = { cookie: '' };
globalThis.localStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => { if (globalThis.__quotaFull) throw new Error('quota'); store.set(k, v); } };
globalThis.history = { pushState: (...a) => { pushed.push(['push', ...a]); return 'pushed'; }, replaceState: (...a) => { pushed.push(['replace', ...a]); } };
Object.defineProperty(globalThis, 'location', { get: () => ({ href }), configurable: true });
globalThis.fetch = async (url, opts = {}) => { calls.push({ url: String(url), method: opts.method || 'GET', body: opts.body }); return reply(String(url), opts); };
await import('../src/smart-cache.js');
const sc = globalThis.window._adamSmartCache;
const engineHandlers = { ...handlers };   // later imports re-register on their own instance
const tick = async () => { for (let i = 0; i < 6; i++) await new Promise((r) => setImmediate(r)); };
const puts = () => calls.filter((c) => c.method === 'PUT').map((c) => JSON.parse(c.body));
const reset = () => { calls.length = 0; sc._jobs = {}; sc._seq = {}; sc._counts = {}; store.clear(); delete globalThis.__quotaFull; reply = () => ({ ok: true, json: async () => ({ jobId: 'job' }) }); };
const silence = () => { const w = console.warn, l = console.log; console.warn = () => {}; console.log = () => {}; return () => { console.warn = w; console.log = l; }; };

test('recordPlay counts, stamps the time, persists, and ignores a missing id', () => {
    reset();
    sc.recordPlay('7'); sc.recordPlay('7'); sc.recordPlay(''); sc.recordPlay(undefined);
    assert.equal(sc._counts['7'].count, 2);
    assert.ok(sc._counts['7'].lastPlayed > 0);
    assert.deepEqual(Object.keys(JSON.parse(store.get('adam_play_counts'))), ['7']);
});

test('topPlayed orders by count and honours n', () => {
    reset();
    sc._counts = { a: { count: 1 }, b: { count: 9 }, c: { count: 5 } };
    assert.deepEqual(sc.topPlayed(2), ['b', 'c']);
    assert.deepEqual(sc.topPlayed(0), []);
    assert.deepEqual(sc.topPlayed(10), ['b', 'c', 'a']);
});

test('the stored play counts are pruned to 200, keeping the frequently and recently played', () => {
    reset();
    const now = Date.now();
    for (let i = 0; i < 250; i++) sc._counts['old' + i] = { count: 1, lastPlayed: now - 400 * 86400000 };
    sc._counts.hot = { count: 50, lastPlayed: now };
    sc.recordPlay('fresh');
    const kept = JSON.parse(store.get('adam_play_counts'));
    assert.equal(Object.keys(kept).length, 200);
    assert.ok(kept.hot && kept.fresh);
});

test('a full or broken localStorage never throws out of recordPlay', () => {
    reset();
    globalThis.__quotaFull = true;
    const restore = silence();
    try { assert.doesNotThrow(() => sc.recordPlay('1')); } finally { restore(); }
    assert.equal(sc._counts['1'].count, 1, 'the in-memory count still advances');
});

test('a corrupt stored value loads as empty counts', () => {
    // A separate process: re-importing the module here would replace the instance the other tests use.
    const code = `
        globalThis.window = { addEventListener() {} };
        globalThis.localStorage = { getItem: () => '{not json', setItem() {} };
        await import(${JSON.stringify(new URL('../src/smart-cache.js', import.meta.url).href)});
        console.log(JSON.stringify(window._adamSmartCache._counts));`;
    const r = spawnSync(process.execPath, ['--input-type=module', '-e', code], { encoding: 'utf8' });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(r.stdout.trim(), '{}');
});

test('an engine job-finished event clears only the slot holding that job', () => {
    reset();
    sc._jobs = { queue: 'q1', album: 'a1' };
    engineHandlers['prefetch.done']({ payload: { jobId: 'a1' } });
    assert.deepEqual(sc._jobs, { queue: 'q1', album: null });
    engineHandlers['prefetch.cancelled']({ payload: { jobId: 'q1' } });
    assert.equal(sc._jobs.queue, null);
    sc._jobs = { queue: 'q2' };
    engineHandlers['prefetch.done']({ payload: { jobId: 'other' } });
    engineHandlers['prefetch.done']({ payload: {} });
    engineHandlers['prefetch.done']({});
    assert.equal(sc._jobs.queue, 'q2');
});

test('an empty track list still cancels the slot\'s previous job but sends nothing', async () => {
    reset();
    sc._jobs.queue = 'old';
    await sc.sendContext({ type: 'queue', reason: 'r', slot: 'queue', tracks: [], currentIndex: 0 });
    assert.ok(calls.some((c) => c.method === 'DELETE' && c.url.endsWith('/jobs/old')));
    assert.equal(puts().length, 0);
    assert.equal(sc._jobs.queue, null);
});

test('the payload carries storefront, flags, signals and a track id from whichever field has one', async () => {
    reset();
    globalThis.window._adamLossless = true; globalThis.window._adamHiRes = false;
    sc._counts = { A: { count: 4, lastPlayed: 99 } };
    await sc.sendContext({ type: 'album', id: 'x', reason: 'r', slot: 'album', currentIndex: 1, mk: { storefrontId: 'gb' }, tracks: [
        { playParams: { catalogId: 'A' }, attributes: { trackNumber: 3, loved: true, popularity: 0.8 } },
        { attributes: { playParams: { catalogId: 'B' } } },
        { id: 'C' },
        { playParams: { id: 'D' } },
        { attributes: { playParams: { id: 'E' } } },
        { attributes: {} },
        null,
    ] });
    const [p] = puts();
    assert.deepEqual(p.tracks.map((t) => t.assetId), ['A', 'B', 'C', 'D', 'E']);
    assert.equal(p.context.id, 'x');
    assert.equal(p.lossless, true); assert.equal(p.hiRes, false);
    assert.equal(p.tracks[0].storefront, 'gb');
    assert.deepEqual(p.tracks[0].signals, { favorite: true, applePopularity: 0.8, playCount: 4, lastPlayed: 99, queueDistance: 1 });
    assert.equal(p.tracks[0].metadata.albumTrackIndex, 3);
    assert.equal(p.tracks[2].signals.queueDistance, 1, 'distance from the current index');
    delete globalThis.window._adamLossless; delete globalThis.window._adamHiRes;
});

test('with no current track the distance is the position; the storefront defaults to us', async () => {
    reset();
    await sc.sendContext({ type: 'startup', reason: 'r', slot: 'startup', currentIndex: -1, tracks: [{ id: '1' }, { id: '2' }] });
    const [p] = puts();
    assert.equal(p.currentIndex, -1);
    assert.deepEqual(p.tracks.map((t) => t.signals.queueDistance), [0, 1]);
    assert.equal(p.tracks[0].storefront, 'us');
    assert.equal(p.context.id, null);
});

test('a refused or failing request leaves the slot without a job and never throws', async () => {
    reset();
    reply = () => ({ ok: false });
    await sc.sendContext({ type: 'queue', reason: 'r', slot: 'queue', tracks: [{ id: '1' }], currentIndex: 0 });
    assert.equal(sc._jobs.queue ?? null, null);
    reply = () => { throw new Error('offline'); };
    const restore = silence();
    try { await sc.sendContext({ type: 'queue', reason: 'r', slot: 'queue', tracks: [{ id: '1' }], currentIndex: 0 }); } finally { restore(); }
    reply = () => { const e = new Error('x'); e.name = 'AbortError'; throw e; };
    await sc.sendContext({ type: 'queue', reason: 'r', slot: 'queue', tracks: [{ id: '1' }], currentIndex: 0 });
});

test('opening an album fetches its tracks with an encoded id and storefront, then sends album context', async () => {
    reset();
    reply = (url) => (url.includes('/catalog/') ? { ok: true, json: async () => ({ data: [{ relationships: { tracks: { data: [{ id: 't1' }] } } }] }) } : { ok: true, json: async () => ({ jobId: 'J' }) });
    await sc.onAlbumOpen('a b/1', { storefrontId: 'de' });
    assert.ok(calls[0].url.endsWith('/api/v1/catalog/albums/a%20b%2F1?sf=de'));
    assert.equal(puts()[0].context.type, 'album');
    assert.equal(sc._jobs.album, 'J');
});

test('opening a playlist uses the flat tracks fallback and the playlist slot', async () => {
    reset();
    reply = (url) => (url.includes('/catalog/') ? { ok: true, json: async () => ({ tracks: [{ id: 't1' }] }) } : { ok: true, json: async () => ({ jobId: 'P' }) });
    await sc.onPlaylistOpen('pl.1', {});
    assert.ok(calls[0].url.includes('/catalog/playlists/pl.1?sf=us'));
    assert.equal(sc._jobs.playlist, 'P');
});

test('album and playlist opens do nothing on an error reply, no tracks, or a network failure', async () => {
    reset();
    const restore = silence();
    try {
        reply = () => ({ ok: false });
        await sc.onAlbumOpen('1', {}); await sc.onPlaylistOpen('1', {});
        reply = () => ({ ok: true, json: async () => ({ data: [{ relationships: { tracks: { data: [] } } }] }) });
        await sc.onAlbumOpen('1', {}); await sc.onPlaylistOpen('1', {});
        reply = () => { throw new Error('offline'); };
        await sc.onAlbumOpen('1', {}); await sc.onPlaylistOpen('1', {});
    } finally { restore(); }
    assert.equal(puts().length, 0);
});

test('a track change sends the queue around the current position, and an empty queue sends nothing', async () => {
    reset();
    await sc.onTrackChange({ queue: { items: [], position: 0 } });
    await sc.onTrackChange(undefined);
    assert.equal(puts().length, 0);
    await sc.onTrackChange({ queue: { items: [{ id: '1' }, { id: '2' }, { id: '3' }], position: 1 } });
    const [p] = puts();
    assert.equal(p.currentIndex, 1);
    assert.equal(p.context.type, 'queue');
});

test('startup warming sends the three most played, and only when idle with some history', async () => {
    reset();
    await sc.warmOnStartup({});
    assert.equal(puts().length, 0, 'no history yet');
    sc._counts = { a: { count: 1 }, b: { count: 4 }, c: { count: 3 }, d: { count: 2 } };
    await sc.warmOnStartup({ nowPlayingItem: {} });
    assert.equal(puts().length, 0, 'something is already playing');
    await sc.warmOnStartup({});
    assert.deepEqual(puts()[0].tracks.map((t) => t.assetId), ['b', 'c', 'd']);
});

test('navigation: content pages warm once, repeated hooks are ignored, leaving a page forgets it', async () => {
    reset();
    sc._navigationObserved = false;
    reply = (url) => (url.includes('/catalog/') ? { ok: true, json: async () => ({ tracks: [{ id: 't' }] }) } : { ok: true, json: async () => ({ jobId: 'N' }) });
    const mk = { storefrontId: 'us' };
    href = 'https://music.apple.com/us/browse';
    sc.observeNavigation(() => mk);
    sc.observeNavigation(() => mk);                                  // second install is a no-op
    assert.equal(popListeners.length, 1);
    href = 'https://music.apple.com/us/album/some-name/12345';
    assert.equal(history.pushState({}, '', href), 'pushed', 'the router still gets its return value');
    history.replaceState({}, '', href);                              // same page again
    await tick();
    const albumFetches = () => calls.filter((c) => c.url.includes('/catalog/albums/12345')).length;
    assert.equal(albumFetches(), 1);
    href = 'https://music.apple.com/us/browse'; history.pushState({}, '', href);
    href = 'https://music.apple.com/us/album/some-name/12345'; history.pushState({}, '', href);
    await tick();
    assert.equal(albumFetches(), 2, 'coming back warms again');
    href = 'https://music.apple.com/us/playlist/mix/pl.u-abc'; popListeners[0]();
    await tick();
    assert.ok(calls.some((c) => c.url.includes('/catalog/playlists/pl.u-abc')));
    const before = calls.length;
    href = 'https://music.apple.com/us/library/playlists/p.XYZ'; history.pushState({}, '', href);
    await tick();
    assert.equal(calls.length, before, 'library playlists rely on queue lookahead only');
});

test('a failure inside the navigation hook never escapes into the router', async () => {
    reset();
    sc._navigationObserved = false; sc._lastNavKey = null;
    history.pushState = () => 'orig'; history.replaceState = () => {};
    href = 'https://music.apple.com/us/browse';
    const restore = silence();
    try {
        sc.observeNavigation(() => { throw new Error('mk gone'); });
        href = 'https://music.apple.com/us/album/x/999';
        assert.doesNotThrow(() => history.pushState({}, '', href));
        assert.equal(history.pushState({}, '', href), 'orig');
    } finally { restore(); }
});

test('installing on a content page survives a getMk that throws', () => {
    reset();
    sc._navigationObserved = false; sc._lastNavKey = null;
    href = 'https://music.apple.com/us/album/x/1000';
    const restore = silence();
    try { assert.doesNotThrow(() => sc.observeNavigation(() => { throw new Error('not configured'); })); } finally { restore(); }
});

test('a page loaded before MusicKit is configured is warmed on the next router event, not lost', async () => {
    reset();
    sc._navigationObserved = false; sc._lastNavKey = null;
    reply = (url) => (url.includes('/catalog/') ? { ok: true, json: async () => ({ tracks: [{ id: 't' }] }) } : { ok: true, json: async () => ({ jobId: 'N' }) });
    history.pushState = () => 'orig'; history.replaceState = () => {};
    href = 'https://music.apple.com/us/album/late/777';
    let ready = false;
    const restore = silence();
    try {
        sc.observeNavigation(() => { if (!ready) throw new Error('not configured'); return { storefrontId: 'us' }; });
        await tick();
        assert.equal(calls.filter((c) => c.url.includes('/catalog/albums/777')).length, 0, 'nothing to warm with yet');
        ready = true;
        history.replaceState({}, '', href);
        await tick();
        assert.equal(calls.filter((c) => c.url.includes('/catalog/albums/777')).length, 1, 'the same page is tried again once MusicKit exists');
    } finally { restore(); }
});
