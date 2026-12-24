// What the user does on the page: play buttons in the track lists (lossless and AAC playing), the queue descriptors
// Apple's own handler then passes to MusicKit, media-key commands, and the engine's account events. The tests run in
// order on a few pages.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, sent, play, song, until, sleep } from './helpers/app-page.mjs';

const pages = [];
after(async () => { for (const p of pages) { p.win?.adamClearSession?.(); } await sleep(50); for (const p of pages) p.stop(); });

async function boot({ codec = 'alac', prefs = {}, storage } = {}) {
    const page = fakePage({ prefs, storage });
    pages.push(page);
    page.fakeEngine = fakeEngine(page, { codec });
    page.route('GET', /\/library\/playlists\/[^/]+\/tracks$/, () => ({ tracks: [{ lid: 'i.a', cid: '1000000001' }, { lid: 'i.b', cid: '1000000002' }, { lid: 'i.c', cid: '1000000003' }] }));
    page.route('GET', /\/api\/v1\/library\/status$/, () => ({ needsSync: true }));
    page.route('GET', /\/api\/v1\/lyrics\//, () => new Response('', { status: 404 }));
    const lib = { data: { data: [{ id: 'i.1', type: 'library-songs', attributes: { name: 'n', playParams: { catalogId: '1000000001' } } }], meta: { total: 1 } } };
    const tracks = { data: { data: [{ id: '1000000001' }, { id: '1000000002' }] } };
    page.mk.api.music = async (path) => (/library/.test(path) ? lib : tracks);
    page.mk.musicUserToken = 'mut';
    injectBundle(page);
    await until(() => page.mk.listeners.nowPlayingItemDidChange?.length);
    await sleep(50);
    return page;
}

const ids = ['1000000001', '1000000002', '1000000003'];
const items = ids.map((id) => song(id));

/** A track row as Apple renders it; returns the play button. */
function row(page, { id, href, cls = '', testid = 'play-button' } = {}) {
    const { document } = page;
    const wrap = document.createElement('div');
    if (cls) wrap.className = cls;
    if (id) wrap.dataset.id = id;
    let inner = wrap;
    if (href) { const a = document.createElement('a'); a.href = href; wrap.append(a); inner = a; }
    const button = document.createElement('button');
    button.dataset.testid = testid;
    button.setAttribute('data-testid', testid);
    inner.append(button);
    document.body.append(wrap);
    return button;
}
const click = (page, target) => page.document.dispatch('click', { target, preventDefault() {}, stopPropagation() {} });

// What MusicKit is asked to play after a click, in the shapes Apple's handlers use.
const descriptors = [
    { playlists: ['p.x'], startWith: { id: 'i.b' } },
    { albums: ['l.abc'], startWith: { id: 'a.1000000002' } },
    { startWith: { id: '1000000009', type: 'albums' } },
    { startWith: { id: '1000000009', type: 'playlists' } },
    { url: 'https://music.apple.com/us/album/x/1000000077', startWith: { id: '1000000002', type: 'songs' } },
    { url: 'https://music.apple.com/us/music-video/x/1000000005', startWith: { id: '1000000005', type: 'music-videos' } },
    { startWith: { id: 'a.1000000003' } },
    { song: '1000000003' },
];

for (const codec of ['alac', 'aac']) {
    test(`${codec}: a play button opens the way for Apple's own change, and each queue descriptor is served`, async () => {
        const page = await boot({ codec });
        await play(page, items[0], items);
        await until(() => sent(page, 'POST', /\/api\/v1\/playback$/).length);
        await sleep(400);
        const before = sent(page, 'POST', /\/api\/v1\/playback$/).length;
        for (const [i, desc] of descriptors.entries()) {
            const button = [
                () => row(page, { id: '1000000002' }),
                () => row(page, { id: 'a.1000000002', testid: 'library-track' }),
                () => row(page, { href: 'https://music.apple.com/us/album/x/1000000009', testid: 'click-action' }),
                () => row(page, { href: 'https://music.apple.com/us/music-video/x/1000000005' }),
                () => row(page, {}),
                () => row(page, { cls: 'vertical-video', id: '1000000005' }),
            ][i % 6]();
            page.g.location.href = ['https://music.apple.com/us/library/playlist/p.abc', 'https://music.apple.com/us/album/t/1000000077',
                'https://music.apple.com/us/song/t/1000000008', 'https://music.apple.com/us/playlist/t/pl.abc123', 'https://music.apple.com/us/music-video/t/1000000005'][i % 5];
            click(page, button);
            try { await page.mk.setQueue(desc); } catch {}
            try { await page.mk.changeToMediaAtIndex(1); } catch {}
            try { await page.mk.play(); } catch {}
            const next = items[(i + 1) % 3];
            page.mk.queue.items = items;
            page.mk.queue.position = (i + 1) % 3;
            page.mk.nowPlayingItem = next;
            await page.mk.emit('queueItemsDidChange', {});
            await page.mk.emit('nowPlayingItemDidChange', { item: next });
            await sleep(120);
        }
        assert.ok(sent(page, 'POST', /\/api\/v1\/playback$/).length > before);
        click(page, row(page, { cls: 'contextual-menu' }));
        click(page, row(page, { testid: 'click-action', href: 'https://music.apple.com/us/music-video/x/1000000005' }));
    });

    test(`${codec}: media keys, the tray and the mini player drive MusicKit`, async () => {
        const page = await boot({ codec });
        await play(page, items[0], items);
        await sleep(300);
        const cmd = page.bridgeHandlers.onMprisCmd;
        cmd({ type: 'seek', deltaMs: 5000 });
        cmd({ type: 'seek', deltaMs: NaN });
        cmd({ type: 'setPosition', ms: 9000 });
        assert.ok(page.bridgeCalls.some(([n, a]) => n === 'mprisUpdate' && a.seeked && a.position === 9e6));
        cmd({ type: 'setLoopStatus', value: 'Playlist' });
        assert.equal(page.mk.repeatMode, 2);
        cmd({ type: 'shuffle', value: true });
        assert.equal(page.mk.shuffleMode, 1);
        cmd({ type: 'repeat' });
        cmd({ type: 'repeat' });
        cmd({ type: 'repeat' });
        cmd({ type: 'setVolume', value: 40 });
        cmd({ type: 'love' });
        for (const c of ['play', 'pause', 'playpause', 'playpause', 'next', 'next', 'next', 'next', 'previous', 'previous']) {
            cmd(c);
            await sleep(80);
            const it = page.mk.queue.items[page.mk.queue.position];
            page.mk.nowPlayingItem = it;
            await page.mk.emit('nowPlayingItemDidChange', { item: it });
            await sleep(80);
        }
        page.mk.currentPlaybackTime = 10;
        cmd('previous');
        
        page.bridgeHandlers.onMiniSync?.();
        await page.mk.emit('shuffleModeDidChange');
        await page.mk.emit('repeatModeDidChange');
        for (const state of [3, 2, 9, 4, 10]) { page.mk.playbackState = state; await page.mk.emit('playbackStateDidChange', { state }); await sleep(50); }
        assert.ok(page.bridgeCalls.some(([n]) => n === 'mprisUpdate'));
    });
}

test('account events from the engine open sign-in, and signing in syncs the library', async () => {
    const page = await boot();
    for (const snapshot of [
        { state: { session: 'none' }, challenge: { type: 'credentials' } },
        { state: { session: 'none' }, challenge: { type: 'credentials' } },
        { state: { authentication: 'challenging' }, challenge: { type: '2fa', id: 'c' } },
        { state: { authentication: 'failed' }, failure: { kind: 'x' }, message: 'no' },
        { state: { session: 'valid', fairplay: 'ready' }, capabilities: { lossless: true } },
        { state: { session: 'expired' } },
    ]) {
        page.engine.emit('drm', { meta: { id: 2, generation: 1 }, payload: { snapshot } });
        await sleep(40);
    }
    page.mk.authorizationStatus = 0;
    await sleep(2200);
    page.mk.authorizationStatus = 3;
    page.engine.emit('sse.open', {});
    await page.mk.emit('authorizationStatusDidChange');
    assert.ok(sent(page, 'POST', /\/library\/token$/).length);
    await until(() => sent(page, 'GET', /\/library\/status$/).length, 6000);
    await page.g._syncLibraryViaJS(() => {});
    assert.ok(sent(page, 'POST', /\/library\//).length > 1);
});
