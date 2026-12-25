// A music video with both streams ready: buffering, stalls, seeking (direct and re-encoded), the controls and the ways
// playback ends.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, fakeEngine, injectBundle, shadow, sent, play, song, until, sleep } from './helpers/app-page.mjs';
import { elements } from './helpers/drive.mjs';

const page = fakePage({ prefs: {} });
const engine = fakeEngine(page, { codec: 'avc1' });
const { document } = page;
const bytes = () => new Response(new Uint8Array(4096), { status: 200, headers: { 'X-Seg-N': '0', 'X-Seg-T': '0', 'X-Seg-Count': '3', 'X-Video-Codecs': 'avc1.640028', 'Content-Type': 'video/mp4' } });
page.route('POST', /\/api\/v1\/playback$/, ({ body }) => ({ sessionId: 'mv1', assetId: body.assetId, codec: 'aac', durationMs: 200000, capabilities: { video: true, seek: true },
    qualities: [{ height: 2160, label: '4K' }, { height: 1080, label: '1080p' }, { height: 720, label: '720p' }] }));
page.route('GET', /\/vseg\/manifest$/, () => ({ codecs: 'avc1.640028', segments: 3 }));
page.route('GET', /\/vseg\/init$/, bytes);
page.route('GET', /\/vseg\/seg\/\d+$/, ({ url }) => (/seg\/[3-9]$/.test(url.pathname) ? new Response('', { status: 404 }) : bytes()));
let seekAnswer = { n: 1, t: 6 };
page.route('GET', /\/vseg\/seek/, () => seekAnswer);
page.route('GET', /\/playback\/mv1\/audio$/, bytes);
page.answers.storeRead = async (k) => (k === 'hotkeysEnabled' ? 'false' : null);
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
shadow(avp.querySelector('amp-playback-controls-progress'), '<input type="range" id="playback-progress" min="0" max="200"><span class="time elapsed">0:00</span><span class="time remaining">-3:20</span>');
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

const ranges = (...r) => ({ length: r.length, start: (i) => r[i][0], end: (i) => r[i][1] });
const audios = () => elements(document.documentElement).filter((e) => e.tagName === 'AUDIO');
const log = (text) => page.logs.some(([, t]) => t.includes(text));
const press = (key) => document.dispatch('keydown', { key, target: { tagName: 'DIV' }, preventDefault() {}, stopPropagation() {}, stopImmediatePropagation() {} });
const ev = (target) => ({ target, preventDefault() {}, stopPropagation() {}, stopImmediatePropagation() {} });
let v, a, next = 0;

async function open(id) {
    await play(page, song(id, { type: 'musicVideos' }));
    await until(() => video() && audios().some((e) => e.style.display === 'none'), 8000);
    await sleep(500);
    v = video(); a = audios().filter((e) => e.style.display === 'none').at(-1);
    Object.assign(v, { videoWidth: 1920, videoHeight: 1080, readyState: 4, duration: 200 });
    v.buffered = ranges([0, 60]);
    a.buffered = ranges([0, 60]);
    a.dispatch('canplay');
    v.dispatch('canplay');
    await sleep(100);
}

test('both streams ready: the gate opens and the page can drive the video', async () => {
    await open('900');
    page.win.__shared = true;
    assert.equal(a.paused, false, 'audio starts');
    v.dispatch('playing');
    assert.ok(a.paused === false);
    const native = avpShadow.querySelector('video');
    v.pause();
    await native.play();
    assert.equal(v.paused, false);
    native.pause();
    assert.equal(v.paused, true);
    await sleep(20);
    a.play();
    await sleep(20);
    assert.equal(v.paused, false, 'audio and video are mirrored');
    a.pause();
    assert.equal(v.paused, true);
    a.play();
});

test('keys, the picture and the footer buttons control playback', async () => {
    v._time = 30; a._time = 30; a.volume = 0.5;
    press('ArrowUp'); assert.ok(a.volume > 0.5);
    a.volume = 0.5; press('ArrowDown'); assert.ok(a.volume < 0.5);
    press('m'); assert.equal(a.muted, true); press('m');
    press('ArrowRight'); assert.equal(v.currentTime, 40);
    press('ArrowLeft'); assert.equal(v.currentTime, 30);
    v.pause(); press('k'); assert.equal(v.paused, false);
    press(' '); assert.equal(v.paused, true);
    press(' ');
    let full = 0; document.documentElement.requestFullscreen = async () => { full++; };
    let left = 0; document.exitFullscreen = async () => { left++; };
    press('f');
    document.fullscreenElement = document.documentElement; press('f');
    document.dispatch('fullscreenchange'); press('Escape'); document.fullscreenElement = null;
    assert.equal(full, 1);
    assert.equal(left, 1);
    press('x');
    const clickable = avpShadow.querySelector('.scrim__clickable'), footer = avpShadow.querySelector('.scrim__footer');
    const target = document.createElement('span');
    const was = v.paused;
    clickable.dispatch('click', ev(target));
    assert.equal(v.paused, !was);
    clickable.dispatch('click', ev(document.createElement('button')));
    assert.equal(v.paused, !was);
    clickable.dispatch('click', ev(target));
    const button = (tag, attrs = {}) => { const host = document.createElement(tag); for (const [k, x] of Object.entries(attrs)) host.setAttribute(k, x); const b = document.createElement('button'); host.append(b); return b; };
    const state = v.paused;
    footer.dispatch('click', ev(button('amp-playback-controls-play')));
    assert.equal(v.paused, !state);
    footer.dispatch('click', ev(button('amp-playback-controls-play')));
    v._time = 30;
    footer.dispatch('click', ev(button('amp-playback-controls-skip', { direction: 'forward' })));
    assert.ok(v.currentTime > 30);
    footer.dispatch('click', ev(button('amp-playback-controls-full-screen')));
    footer.dispatch('click', ev(document.createElement('span')));
    container.dispatch('mousemove');
    await sleep(3200);
    assert.equal(container.style.cursor, 'none', 'the controls hide while playing');
});

test('a stall mutes the audio and resynchronises; drift is closed by rate, then by a snap', async () => {
    v.dispatch('seeked'); v.play(); a.play(); v._time = 20; a._time = 20;
    await sleep(20);
    v.dispatch('waiting');
    assert.equal(a.muted, true);
    a._time = 23;
    v.dispatch('playing');
    assert.equal(a.muted, false);
    assert.equal(a.currentTime, v.currentTime);
    a._time = v.currentTime + 0.2; v.dispatch('timeupdate');
    assert.notEqual(v.playbackRate, 1);
    a._time = v.currentTime; v.dispatch('timeupdate');
    assert.equal(v.playbackRate, 1);
    a._time = v.currentTime + 5; v.dispatch('timeupdate');
    assert.equal(a.currentTime, v.currentTime);
    v.dispatch('stalled'); v.dispatch('seeked');
    v.error = { code: 3, message: 'x' }; v.dispatch('error');
    assert.ok(log('deferring to pipe restart'));
});

test('seeking outside the buffer asks the engine, takes its offset and resumes', async () => {
    const del = () => sent(page, 'GET', /vseg\/seek/).length;
    v.buffered = ranges([0, 20]); a.play(); v.play();
    const SB = page.g.MediaSource.prototype.addSourceBuffer;
    page.g.MediaSource.prototype.addSourceBuffer = function (type) { const sb = SB.call(this, type); sb.buffered = ranges([6, 12]); return sb; };
    seekAnswer = { direct: true, n: 1, t: 6, tsOffset: -10, reinit: true };
    let n = del();
    v._time = 100; v.dispatch('seeking');
    await until(() => del() > n, 4000);
    await sleep(500);
    v.buffered = ranges([99, 130]);
    v.dispatch('seeked');
    await sleep(500);
    page.g.MediaSource.prototype.addSourceBuffer = SB;
    delete page.win.__adamVsegDirect?.['avc1.640028'];
    seekAnswer = { direct: true, n: 0, t: 150, reinit: false };
    v.buffered = ranges([0, 20]);
    n = del();
    v._time = 150; v.dispatch('seeking');
    await until(() => del() > n, 4000);
    await sleep(500);
    assert.ok(log('direct probe failed'), 'a fragment placed elsewhere is not trusted');
    assert.ok(del() >= n + 2, 'the engine is asked again for the re-encoded stream');
    v.buffered = ranges([150, 151]);
    v.dispatch('seeked');
    await sleep(400);
    v.buffered = ranges([150, 190]);
    await sleep(400);
});

test('the video ending, or failing for good, moves the queue on and clears the player', async () => {
    const adv = page.logs.filter(([, t]) => t.includes('cleanup gen=')).length;
    v._time = 199; v.dispatch('ended');
    await sleep(500);
    assert.ok(page.logs.filter(([, t]) => t.includes('cleanup gen=')).length > adv);
    assert.equal(a.paused, true);
    await open('902');
    v.error = { code: 4, message: 'unsupported' }; v.dispatch('error');
    await sleep(500);
    assert.ok(log('not retryable'));
    await open('903');
    press('Escape');
    await sleep(300);
    assert.equal(a.paused, true);
    void next; void engine; void shadow; void sent;
});
