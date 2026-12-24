// A music video: Apple's takeover player is stood in for with the same element tree, the engine serves segments, and
// the controls are operated.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, shadow, sent, play, song, until, sleep } from './helpers/app-page.mjs';
import { operate, elements } from './helpers/drive.mjs';

const page = fakePage({ prefs: {} });
const engine = fakeEngine(page, { codec: 'avc1' });
const { document } = page;
const bytes = () => new Response(new Uint8Array(4096), { status: 200, headers: { 'X-Seg-N': '0', 'X-Seg-T': '0', 'X-Seg-Count': '3', 'X-Video-Codecs': 'avc1.640028', 'Content-Type': 'video/mp4' } });
page.route('POST', /\/api\/v1\/playback$/, ({ body }) => ({ sessionId: 'mv1', assetId: body.assetId, codec: 'aac', durationMs: 200000, capabilities: { video: true, seek: true },
    qualities: [{ height: 2160, label: '4K' }, { height: 1080, label: '1080p' }, { height: 720, label: '720p' }] }));
page.route('GET', /\/vseg\/manifest$/, () => ({ codecs: 'avc1.640028', segments: 3 }));
page.route('GET', /\/vseg\/init$/, bytes);
page.route('GET', /\/vseg\/seg\/\d+$/, ({ url }) => (/seg\/[3-9]$/.test(url.pathname) ? new Response('', { status: 404 }) : bytes()));
page.route('GET', /\/vseg\/seek/, () => ({ n: 1, t: 6 }));
page.route('GET', /\/playback\/mv1\/audio$/, bytes);
page.route('GET', /\/api\/v1\/lyrics\//, () => new Response('WEBVTT\n\n00:00.000 --> 00:02.000\nla\n'));

const player = document.createElement('apple-music-video-player');
const root = shadow(player, '<amp-window-takeover><div class="container takeover"><amp-video-player-internal></amp-video-player-internal><amp-playback-controls-exit></amp-playback-controls-exit></div></amp-window-takeover>');
const container = root.querySelector('.container');
const avp = document.createElement('amp-video-player');
shadow(root.querySelector('amp-video-player-internal'), '').append(avp);
const avpShadow = shadow(avp, '<div class="gradient"></div><div id="video-container"><video id="apple-music-video-player"></video></div>'
    + '<div class="scrim"><div class="scrim__clickable"></div><div class="scrim__header"></div><div class="scrim__footer"></div><div class="scrim__info"></div></div>');
avp.innerHTML = '<div slot="info"><span>title</span></div><div slot="footer"><amp-playback-controls-progress></amp-playback-controls-progress>'
    + '<amp-playback-controls-play></amp-playback-controls-play><amp-playback-controls-skip direction="forward"></amp-playback-controls-skip>'
    + '<amp-playback-controls-skip direction="backward"></amp-playback-controls-skip><amp-volume-control></amp-volume-control>'
    + '<amp-playback-controls-full-screen></amp-playback-controls-full-screen><amp-captions-control></amp-captions-control></div>';
const progress = shadow(avp.querySelector('amp-playback-controls-progress'), '<input type="range" id="playback-progress" min="0" max="200"><span class="time elapsed">0:00</span><span class="time remaining">-3:20</span>');
shadow(avp.querySelector('amp-volume-control'), '<input type="range" min="0" max="1">');
for (const sel of ['amp-playback-controls-play', 'amp-playback-controls-full-screen', 'amp-playback-controls-skip']) shadow(avp.querySelector(sel), '<button></button>');
const captions = avp.querySelector('amp-captions-control');
const menu = document.createElement('amp-contextual-menu-button');
shadow(captions, '').append(menu);
shadow(menu, '<button></button>');

injectBundle(page);
after(async () => { page.win.adamClearSession?.(); await sleep(50); page.stop(); });
await until(() => page.mk.listeners.nowPlayingItemDidChange?.length);
await sleep(50);
document.body.append(player);

const video = () => elements(container).find((e) => e.tagName === 'VIDEO');
const mv = song('900', { type: 'musicVideos' });

test('a music video is placed in the takeover container and fed from the engine', async () => {
    await play(page, mv, [mv, song('901', { type: 'musicVideos' })]);
    await until(() => sent(page, 'GET', /vseg\/init$/).length, 8000);
    assert.equal(container.style.position, 'fixed');
    assert.ok(video(), 'the video element is in the container');
    await sleep(600);
    for (const v of elements(document.documentElement).filter((e) => e.tagName === 'VIDEO' || e.tagName === 'AUDIO')) {
        Object.assign(v, { videoWidth: 1920, videoHeight: 1080, readyState: 4, duration: 200 });
        v.buffered = { length: 1, start: () => 0, end: () => 12 };
        for (const type of ['loadedmetadata', 'loadeddata', 'canplay', 'canplaythrough', 'progress', 'playing', 'timeupdate']) v.dispatch(type);
    }
    await sleep(600);
});

test('seeking, stalls, subtitles and every control', async () => {
    const v = video();
    v.textTracks = Object.assign([{ kind: 'captions', mode: 'showing', activeCues: [{ text: 'hello', line: 0 }], addEventListener() {}, removeEventListener() {} }], { addEventListener() {}, removeEventListener() {} });
    for (const type of ['waiting', 'stalled', 'pause', 'play', 'ratechange', 'resize']) v.dispatch(type);
    v._time = 60; v.dispatch('seeking'); await sleep(200); v.dispatch('seeked'); v.dispatch('timeupdate');
    v._time = 8; v.dispatch('seeking'); await sleep(200); v.dispatch('seeked');
    const skip = (e) => e.tagName === 'AMP-PLAYBACK-CONTROLS-EXIT';
    for (const r of [container, avp, avpShadow, progress, document.body]) await operate(r, { skip, pause: 0, values: ['0', '30', '1'] });
    for (const key of [' ', 'k', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'f', 'm', 'c', 'j', 'l', '0', '5', 'Home', 'End']) {
        document.dispatch('keydown', { key, code: key === ' ' ? 'Space' : key, target: document.body, stopPropagation() {}, stopImmediatePropagation() {} });
    }
    document.fullscreenElement = document.documentElement;
    document.dispatch('fullscreenchange');
    document.fullscreenElement = null;
    document.dispatch('fullscreenchange');
    await sleep(2500);
    v.ended = true; v.dispatch('ended');
    await sleep(300);
});

test('leaving the video removes it', async () => {
    container.querySelector('amp-playback-controls-exit')?.click();
    engine.codec = 'alac';
    page.route('POST', /\/api\/v1\/playback$/, () => ({ sessionId: 'a1', codec: 'alac', durationMs: 180000, capabilities: {} }));
    await play(page, song('111'));
    await until(() => !video(), 8000);
});
