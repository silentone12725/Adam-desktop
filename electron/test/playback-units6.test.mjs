// Session navigation and MusicKit's state events as the page setup wires them, on a page playing lossless.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { live, mod } from './helpers/unit.mjs';
import { sent, play, song, until, sleep } from './helpers/app-page.mjs';

let libraryStatus = { needsSync: true };
const app = await live({ engine: { codec: 'alac' }, setup(page) {
    page.route('GET', /\/api\/v1\/library\/status$/, () => libraryStatus);
    page.route('GET', /\/api\/v1\/lyrics\//, () => new Response('', { status: 404 }));
    page.mk.musicUserToken = 'mut';
    page.mk.api.music = async (path) => (/library\/songs/.test(path)
        ? { data: { data: [], next: '/v1/me/library/songs?offset=0', meta: { total: 0 } } }
        : { data: { errors: [{ title: 'no' }] } });
} });
const { page, shared } = app;
const { document, mk } = page;
after(async () => { page.win?.adamClearSession?.(); await sleep(20); app.stop(); });
const PS = window.MusicKit.PlaybackStates;
const audio = () => document.getElementById('apple-music-player');
const ids = ['1000000001', '1000000002', '1000000003'];
const items = ids.map((id) => song(id));
const calls = (name) => mk.calls.filter((c) => c[0] === name);

await until(() => mk.listeners.nowPlayingItemDidChange?.length);
await sleep(50);
await play(page, items[0], items);
await until(() => sent(page, 'POST', /\/api\/v1\/playback$/).length);
await sleep(300);

function containers(list, ci = 0, ii = 0) {
    Object.assign(shared, { _sessionContainers: list.map((l) => ({ items: [...l] })), _sessionContainerIdx: ci, _sessionItemIdx: ii, _adamPendingCI: -1, _adamPendingII: -1 });
}
// The track MusicKit was last asked for, whichever way it was asked.
function asked() {
    const [name, arg] = mk.calls.findLast((c) => c[0] === 'setQueue' || c[0] === 'changeToMediaAtIndex') ?? [];
    if (name === 'changeToMediaAtIndex') { const q = mk.calls.findLast((c) => c[0] === 'setQueue')?.[1]; return q ? q.musicVideo ?? q.songs[arg] : mk.queue.items[arg]?.id; }
    return arg?.musicVideo ?? arg?.startWith?.id;
}
/** One navigation, followed by the change MusicKit announces for it, so that the next one is not queued behind it. */
async function step(fn) {
    mk.calls.length = 0;
    fn().catch(() => {});
    await sleep(60);
    const id = asked();
    if (id) { mk.nowPlayingItem = song(id); await mk.emit('nowPlayingItemDidChange', { item: mk.nowPlayingItem }); await sleep(150); }
    return id;
}

test('next and previous walk the session containers as the Android app does', async () => {
    const two = [ids, ['1000000004', '1000000005']];
    mk.repeatMode = 0; mk.queue.items = [];
    containers(two, 0, 0);
    assert.equal(await step(() => shared._adamNextRef(true)), '1000000002');
    containers(two, 0, 2);
    assert.equal(await step(() => shared._adamNextRef(true)), '1000000004', 'into the next container');
    containers(two, 1, 0);
    assert.equal(await step(() => shared._adamPrevRef()), '1000000003', 'back to the previous container, at its end');
    containers(two, 0, 0);
    assert.equal(await step(() => shared._adamPrevRef()), undefined, 'nothing before the first track');
    mk.repeatMode = 2; containers([ids], 0, 2);
    assert.equal(await step(() => shared._adamNextRef(true)), ids[0]);
    mk.repeatMode = 1; containers([ids], 0, 1);
    assert.equal(await step(() => shared._adamNextRef(false)), ids[1]);
    mk.repeatMode = 0; containers([ids], 0, 2);
    mk.queue.items = [...items, song('1000000006')];
    assert.equal(await step(() => shared._adamNextRef(true)), '1000000006', 'what MusicKit has loaded since extends the container');
    containers([ids], 0, 2);
    mk.queue.items = items; mk.queue.playbackMode = 1;
    assert.equal(await step(() => shared._adamNextRef(true)), undefined);
    mk.queue.playbackMode = 0;
    shared._sessionContainerIdx = -1;
    assert.equal(await step(() => shared._adamPrevRef()), undefined);
    assert.equal(await step(() => shared._adamNextRef(true)), undefined);
});

test('a session with a music video queues songs without it, and the video on its own', async () => {
    const queueMod = await mod('session-queue');
    queueMod._recordItemTypes([{ id: '1000000007', type: 'music-videos', attributes: { playParams: { id: '1000000007', kind: 'musicVideo' } } }]);
    assert.equal(queueMod._isVideoId('1000000007'), true);
    mk.repeatMode = 0; mk.queue.items = [];
    containers([['1000000001', '1000000007', '1000000002']], 0, 0);
    assert.equal(await step(() => shared._adamNextRef(true)), '1000000007');
    containers([['1000000001', '1000000007', '1000000002']], 0, 1);
    queueMod._recordItemTypes([{ id: '1000000007', type: 'music-videos' }]);
    mk.calls.length = 0;
    shared._adamNextRef(true).catch(() => {});
    await sleep(60);
    assert.deepEqual(calls('setQueue')[0][1], { songs: ['1000000001', '1000000002'] });
    assert.deepEqual(calls('changeToMediaAtIndex')[0], ['changeToMediaAtIndex', 1]);
    mk.nowPlayingItem = items[1];
    await mk.emit('nowPlayingItemDidChange', { item: items[1] });
    await sleep(150);
    mk.queue.items = items;
});

test("MusicKit's play and pause drive the lossless player, or the video", async () => {
    page.route('POST', /\/vlc\/(pause|resume)$/, () => new Response(''));
    const count = (w) => sent(page, 'POST', new RegExp(`/vlc/${w}$`)).length;
    shared._vlcMode = true; shared._vlcPaused = false;
    (await mod('vlc-transport'))._vlcTransport.reset();
    const before = count('pause');
    mk.pause();
    await until(() => count('pause') > before);
    assert.equal(shared._vlcPaused, true);
    await mk.play();
    await until(() => count('resume') > 0);
    const video = [];
    shared._vlcMode = false; shared._activeMvControls = { play: () => video.push('play'), pause: () => video.push('pause'), seekTo() {}, currentTime: 0, paused: false };
    mk.pause(); await mk.play();
    assert.deepEqual(video, ['pause', 'play']);
    shared._activeMvControls = null;
    mk.pause(); shared._msePaused = true; await mk.play();
    assert.equal(shared._msePaused, false);
});

test('a change of MusicKit state reaches MPRIS and, in lossless mode, the player', async () => {
    const statuses = () => page.bridgeCalls.filter(([n, m]) => n === 'mprisUpdate' && m.status).map(([, m]) => m.status);
    const emit = async (s) => { mk.playbackState = s; await mk.emit('playbackStateDidChange', { state: s }); await sleep(10); };
    shared._vlcMode = true; shared._vlcPosMs = 1000; shared._vlcPaused = true;
    const resumes = sent(page, 'POST', /\/vlc\/resume$/).length;
    await emit(PS.playing);
    assert.equal(statuses().at(-1), 'Playing');
    assert.equal(sent(page, 'POST', /\/vlc\/resume$/).length, resumes + 1);
    await emit(PS.paused);
    assert.equal(statuses().at(-1), 'Paused');
    assert.equal(shared._vlcPaused, true);
    await emit(PS.stopped);
    assert.equal(statuses().at(-1), 'Stopped');
    // After a failed track, Play from Apple's own button opens it again instead of resuming.
    let restarts = 0;
    shared._vlcPaused = true; shared._vlcRestart = () => { restarts++; };
    await emit(PS.playing);
    assert.equal(restarts, 1);
    assert.equal(shared._vlcRestart, null);
    assert.equal(sent(page, 'POST', /\/vlc\/resume$/).length, resumes + 1);
    // a long pause: the session is checked, and reopened when the engine lost it
    const poll = await mod('vlc-poll');
    page.route('POST', /\/touch$/, () => new Response(null, { status: 404 }));
    shared._sessionId = shared._sessionId ?? 's'; shared._currentAssetId = ids[0];
    const opened = sent(page, 'POST', /\/api\/v1\/playback$/).length;
    shared._lastPauseAt = Date.now() - poll._LONG_PAUSE_MS - 1000;
    mk.nowPlayingItem = items[0];
    await emit(PS.playing);
    await until(() => sent(page, 'POST', /\/api\/v1\/playback$/).length > opened, 3000);
    await sleep(200);
    shared._vlcMode = false;
});

test('a track change MusicKit did not announce is picked up', async () => {
    const opened = () => sent(page, 'POST', /\/api\/v1\/playback$/).map((r) => r.body.assetId);
    mk.nowPlayingItem = song('1000000009');
    shared._htcSkippedItem = null;
    shared._vlcRestart = () => assert.fail('the failed track is gone');
    mk.playbackState = PS.playing;
    await mk.emit('playbackStateDidChange', {});
    await until(() => opened().includes('1000000009'), 3000);
    assert.equal(shared._vlcRestart, null);
});

test('an error dialog raised while we change tracks is suppressed; DRM events update what is possible', async () => {
    const dialog = document.createElement('dialog');
    dialog.id = 'mk-dialog';
    dialog.innerText = 'Something went wrong';
    const proto = window.HTMLDialogElement.prototype;
    assert.ok(proto.showModal);
    dialog.showModal();
    shared._snapshotEventId = 5;
    shared._engineCaps = { lossless: false }; shared._losslessWaitDone = true;
    page.engine.emit('drm', { meta: { id: 3 }, payload: { capabilities: { cbcs: true }, state: { session: 'x' } } });
    assert.equal(shared._engineCaps.lossless, false, 'older than the snapshot');
    let opened = 0; window.__adamOpenEngineSettings = () => opened++;
    shared._credentialChallengeShown = false;
    page.engine.emit('drm', { meta: { id: 9 }, payload: { capabilities: { cbcs: true, atmos: false }, state: { session: 'valid' }, challenge: { type: 'credentials' } } });
    assert.equal(shared._engineCaps.lossless, true);
    assert.equal(shared._losslessWaitDone, false);
    assert.equal(opened, 1);
    page.engine.emit('drm', { meta: { id: 10 }, payload: { challenge: { type: 'credentials' }, state: {} } });
    assert.equal(opened, 1);
});

test('the skip buttons are greyed when there is nowhere to go', async () => {
    const button = (direction) => { const b = document.createElement('amp-playback-controls-skip'); b.localName = 'amp-playback-controls-skip'; b.setAttribute('direction', direction); document.body.appendChild(b); return b; };
    const prev = button('back'), next = button('forward');
    mk.repeatMode = 0; containers([['1000000001']], 0, 0);
    shared._vlcMode = false; mk.playbackState = PS.paused;
    await mk.emit('repeatModeDidChange', {});
    await mk.emit('playbackStateDidChange', {});
    await mk.emit('queueItemsDidChange', {});
    mk.nowPlayingItem = song('1000000001'); mk.queue.items = [mk.nowPlayingItem]; mk.queue.position = 0;
    await mk.emit('nowPlayingItemDidChange', { item: mk.nowPlayingItem });
    await sleep(300);
    containers([['1000000001']], 0, 0);
    await mk.emit('nowPlayingItemDidChange', { item: mk.nowPlayingItem });
    await sleep(300);
    assert.equal(prev.style.opacity, '0.35');
    assert.equal(next.style.pointerEvents, 'none');
    void audio; void libraryStatus;
});
