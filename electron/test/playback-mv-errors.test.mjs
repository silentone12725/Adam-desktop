// A music video going wrong or being unusual: no player container, a track change while the media sources open, a full or
// busy audio buffer, subtitles, the quality list and the counter-pause Apple's player tries.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, shadow, play, song, until, sleep } from './helpers/app-page.mjs';
import { elements } from './helpers/drive.mjs';

const page = fakePage({ prefs: {} });
fakeEngine(page, { codec: 'avc1' });
const { document } = page;
const bytes = () => new Response(new Uint8Array(4096), { status: 200, headers: { 'X-Seg-N': '0', 'X-Seg-T': '0', 'X-Seg-Count': '3', 'X-Video-Codecs': 'avc1.640028', 'Content-Type': 'video/mp4' } });
page.route('POST', /\/api\/v1\/playback$/, ({ body }) => ({ sessionId: 'mv1', assetId: body.assetId, codec: 'aac', durationMs: 200000, capabilities: { video: body.assetId !== '111', seek: true }, videoHeights: [1080, 720],
    qualities: [{ height: 2160, label: '4K' }, { height: 1080, label: '1080p' }, { height: 720, label: '720p' }] }));
page.route('GET', /\/vseg\/manifest$/, () => ({ codecs: 'avc1.640028', segments: 3 }));
page.route('GET', /\/vseg\/init$/, bytes);
page.route('GET', /\/vseg\/seg\/\d+$/, ({ url }) => (/seg\/[3-9]$/.test(url.pathname) ? new Response('', { status: 404 }) : bytes()));
page.route('GET', /\/vseg\/seek/, () => ({ n: 1, t: 6 }));
let audioChunks = () => [new Uint8Array(16)];
page.route('GET', /\/playback\/mv1\/audio$/, () => new Response(new ReadableStream({ start(c) { for (const x of audioChunks()) c.enqueue(x); c.close(); } })));
page.route('GET', /\/api\/v1\/lyrics\//, () => new Response('WEBVTT\n\n00:00.000 --> 00:02.000\nla\n'));

const player = document.createElement('apple-music-video-player');
const root = shadow(player, '<amp-window-takeover><div class="container takeover"><amp-video-player-internal></amp-video-player-internal><amp-playback-controls-exit></amp-playback-controls-exit></div></amp-window-takeover>');
const container = root.querySelector('.container');
const avp = document.createElement('amp-video-player');
shadow(root.querySelector('amp-video-player-internal'), '').append(avp);
shadow(avp, '<div class="gradient"></div><div id="video-container"><video id="apple-music-video-player"></video></div>'
    + '<div class="scrim"><div class="scrim__clickable"></div><div class="scrim__header"></div><div class="scrim__footer"></div><div class="scrim__info"></div></div>');
avp.innerHTML = '<div slot="info"><span>title</span></div><div slot="footer"><amp-playback-controls-progress></amp-playback-controls-progress>'
    + '<amp-playback-controls-play></amp-playback-controls-play><amp-playback-controls-skip direction="forward"></amp-playback-controls-skip>'
    + '<amp-playback-controls-skip direction="backward"></amp-playback-controls-skip><amp-volume-control></amp-volume-control>'
    + '<amp-playback-controls-full-screen></amp-playback-controls-full-screen><amp-captions-control></amp-captions-control></div>';
shadow(avp.querySelector('amp-playback-controls-progress'), '<input type="range" id="playback-progress" min="0" max="200"><span class="time elapsed">0:00</span><span class="time remaining">-3:20</span>');
shadow(avp.querySelector('amp-volume-control'), '<input type="range" min="0" max="1">');
for (const sel of ['amp-playback-controls-play', 'amp-playback-controls-full-screen', 'amp-playback-controls-skip']) shadow(avp.querySelector(sel), '<button></button>');
const captions = avp.querySelector('amp-captions-control');
const menu = document.createElement('amp-contextual-menu-button');
shadow(captions, '').append(menu);
shadow(menu, '<button></button>');

const tracks = [];
const create = document.createElement;
document.createElement = (tag) => {
    const e = create(tag);
    if (String(tag).toLowerCase() === 'video') {
        const list = [{ kind: 'captions', mode: 'showing', activeCues: [{ text: '<i>one & two</i>' }], addEventListener(_, f) { this.changed = f; }, removeEventListener() {} }, { kind: 'metadata', addEventListener() {}, removeEventListener() {} }];
        list.addEventListener = (_, f) => tracks.push(f);
        list.removeEventListener = () => {};
        e.textTracks = list;
    }
    return e;
};
page.answers.storeRead = async (k) => (k === 'hotkeysEnabled' ? 'false' : null);
injectBundle(page);
after(async () => { page.win.adamClearSession?.(); await sleep(50); page.stop(); });
await until(() => page.mk.listeners.nowPlayingItemDidChange?.length);
await sleep(50);
document.body.append(player);

const video = () => elements(container).find((e) => e.tagName === 'VIDEO');

const log = (text) => page.logs.some(([, t]) => t.includes(text));
const audios = () => elements(document.documentElement).filter((e) => e.tagName === 'AUDIO' && e.style.display === 'none');
const all = () => elements(document.documentElement);
let ids = 900;
// Announcing the track settles only once the video has been set up, which the failing ones never are.
const start = async () => { play(page, song(String(++ids), { type: 'musicVideos' })).catch(() => {}); await sleep(200); };
const leave = async () => { page.mk.nowPlayingItem = song('111'); await page.mk.emit('nowPlayingItemDidChange', { item: page.mk.nowPlayingItem }); await sleep(300); };
/** Holds back the `n`th media source made from here on, so that it never opens. */
function holdSource(n) {
    const URLs = page.g.URL, real = URLs.createObjectURL;
    let made = 0;
    URLs.createObjectURL = (ms) => (made++ === n ? 'blob:held' : real(ms));
    return () => { URLs.createObjectURL = real; };
}
function fmp4(base) {
    const u32 = (v) => [v >>> 24, (v >>> 16) & 255, (v >>> 8) & 255, v & 255];
    const box = (type, ...parts) => { const body = parts.flat(); return [...u32(body.length + 8), ...Buffer.from(type), ...body]; };
    const mdhd = box('mdhd', u32(0), u32(0), u32(0), u32(1000), u32(0), u32(0));
    return Uint8Array.from([...box('ftyp', u32(0)), ...box('moov', box('trak', box('mdia', mdhd))), ...box('moof', box('traf', box('tfdt', u32(0), u32(base * 1000))))]);
}

test('no player container: everything made for the video is removed again', async () => {
    page.engine.emit('sse.open', {});
    player.remove();
    await start();
    await sleep(300);
    await leave();
    await until(() => log('MV container not found'), 8000);
    assert.equal(all().filter((e) => e.tagName === 'VIDEO').length, 0);
    document.body.append(player);
});

test('a track change while either media source is still opening tears the video down', async () => {
    for (const [n, message] of [[1, 'audio MSE sourceopen failed'], [0, 'video MSE sourceopen failed']]) {
        const restore = holdSource(n);
        await start();
        await sleep(700);
        restore();
        await leave();
        await until(() => log(message), 8000);
        assert.ok(!video(), `no video is left after ${message}`);
    }
});

test('the audio is shifted to start with the picture, and survives a full or busy buffer', async () => {
    const proto = page.g.MediaSource.prototype, add = proto.addSourceBuffer;
    let script = [], audioSb;
    proto.addSourceBuffer = function (type) {
        const sb = add.call(this, type);
        if (type.includes('mp4a')) {
            audioSb = sb;
            const append = sb.appendBuffer;
            sb.appendBuffer = function (b) { const e = script.shift(); if (e) throw Object.assign(new Error(e), { name: e }); return append.call(this, b); };
            sb.buffered = { length: 1, start: () => 0, end: () => 100 };
        }
        return sb;
    };
    const head = fmp4(10);
    audioChunks = () => [head.slice(0, 6), head.slice(6), new Uint8Array([1]), new Uint8Array([2]), new Uint8Array([3])];
    const run = async (errors, expected) => {
        script = [...errors]; audioSb = null;
        await start();
        await until(() => audioSb && audioSb.appended.length >= expected, 8000);
        await sleep(200);
        const sb = audioSb;
        await leave();
        return sb;
    };
    const ok = await run([null, 'InvalidStateError', null, 'QuotaExceededError'], 4);
    assert.equal(ok.timestampOffset, -10);
    assert.equal(ok.appended.length, 4, 'every chunk ends up appended');
    await run(['TypeError'], 3);
    assert.ok(log('first append failed'));
    await run([null, 'QuotaExceededError', 'QuotaExceededError'], 3);
    await run([null, 'TypeError'], 1);
    assert.ok(log('audio pipe error'));
    audioChunks = () => [new Uint8Array(16), new Uint8Array(16)];
    const plain = await run([], 1);
    assert.equal(plain.timestampOffset, 0);
    audioChunks = () => [new Uint8Array(5 * 1024 * 1024)];
    await run([], 1);
    assert.ok(log('could not read the stream start'));
    proto.addSourceBuffer = add;
    audioChunks = () => [new Uint8Array(16)];
});

test('subtitles are drawn by us, escaped, and the CC button turns them off', async () => {
    await start();
    await until(() => video(), 8000);
    await sleep(700);
    const v = video(), [track] = v.textTracks;
    assert.equal(track.mode, 'hidden');
    track.changed();
    const sub = () => elements(container).find((e) => String(e.innerHTML).includes('one &amp; two'));
    assert.ok(sub(), 'markup from the cue is stripped and the text escaped');
    const added = { kind: 'subtitles', addEventListener() {}, removeEventListener() {} };
    for (const f of tracks) f({ track: added });
    assert.equal(added.mode, 'hidden');
    const cc = elements(menu.shadowRoot).find((e) => e.tagName === 'BUTTON');
    const press = () => cc.dispatch('click', { stopPropagation() {}, stopImmediatePropagation() {} });
    press();
    assert.ok(!sub());
    press();
    assert.ok(sub());
});

test('only the tiers the video has are offered, and the volume slider drives the separate audio', async () => {
    const labels = () => all().filter((e) => /^(4K|1080p|720p|480p)$/.test(e.textContent.trim()) && !e.children.length).map((e) => e.textContent.trim());
    assert.ok(labels().includes('720p'));
    assert.ok(!labels().includes('480p'));
    const volume = avp.querySelector('amp-volume-control').shadowRoot.querySelector('input');
    volume.value = '0'; volume.dispatch('input');
    const audio = audios().at(-1);
    assert.equal(audio.muted, true);
    volume.value = '0.5'; volume.dispatch('input');
    assert.equal(audio.volume, 0.5);
    audio.dispatch('volumechange');
    audio.dispatch('error');
    assert.ok(log('mkAudio error'));
    await leave();
});

test('without a full-screen control the quality button still has a place', async () => {
    const footer = avp.querySelector('[slot="footer"]');
    avp.querySelector('amp-playback-controls-full-screen').remove();
    await start();
    await until(() => video(), 8000);
    await sleep(500);
    await leave();
    footer.remove();
    await start();
    await until(() => video(), 8000);
    await sleep(500);
    assert.ok(video());
    await leave();
});
