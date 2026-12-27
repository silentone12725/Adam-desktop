import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { fakeAudioParam } from '../helpers/fake-audio-param.mjs';

const source = ['sound-check.js', 'crossfade.js']
    .map(f => readFileSync(new URL(`../../src/playback/${f}`, import.meta.url), 'utf8')).join('\n');
function body(name) {
    const start = source.indexOf(`function ${name}(`);
    let end = source.indexOf('{', start) + 1, depth = 1;
    while (depth) { depth += Number(source[end] === '{') - Number(source[end] === '}'); end++; }
    return source.slice(start, end);
}

function setup(failure) {
    const nodes = [];
    let now = 0, volumeWrites = 0, volume = 0.25;
    const audio = {
        get volume() { return volume; },
        set volume(value) { volumeWrites++; volume = value; },
        muted: false,
    };
    const node = () => {
        const result = { gain: fakeAudioParam(() => now), outputs: [], connect(other) { this.outputs.push(other); } };
        nodes.push(result);
        return result;
    };
    let ctx, source;
    class AudioContext {
        constructor() { ctx = this; }
        state = failure ? 'suspended' : 'running';
        destination = {};
        get currentTime() { return now; }
        createMediaElementSource() {
            assert.equal(source, undefined, 'a media element can be captured only once');
            source = node();
            if (failure === 'connect source') {
                source.connect = target => {
                    if (target !== this.destination) throw new Error(failure);
                    source.outputs.push(target);
                };
            }
            return source;
        }
        createAnalyser() {
            if (failure === 'create analyser') throw new Error(failure);
            return node();
        }
        createGain() { return node(); }
        close() { this.state = 'closed'; return Promise.resolve(); }
        resume() { this.state = 'running'; return Promise.resolve(); }
    }
    const context = vm.createContext({
        console, window: { AudioContext }, getMKAudio: () => audio,
    });
    vm.runInContext(`
        let _audioCtx = null, _audioSrc = null, _audioGain = null, _audioFadeGain = null, _audioAnalyser = null, _audioGraphFailed = false;
        const shared = { _xfSkipNextFadeIn: false };
        let _xfRmsHist = [], _xfPlannedSec = null, _xfPlanSession = null;
        let _crossfadeSec = 0.4, _crossfadeMode = 'auto', _crossfadeManual = 0.4;
        const XF_AUTO_SEC = 0.4, XF_ADAPT_MAX = 1;
        function _xfFadeInSec() { return 0.4; }
        ${['_ensureAudioGraph', '_xfCancel', '_xfRecompute', '_xfRamp', '_xfFadeIn', '_xfFadeOut'].map(body).join('\n')}
        globalThis.fadeIn = () => _xfFadeIn(getMKAudio());
        globalThis.fadeOut = () => _xfFadeOut(getMKAudio(), 0.4, 0.4);
        globalThis.gain = () => _audioFadeGain.gain.value;
        globalThis.cancel = _xfCancel;
        globalThis.disable = () => { _crossfadeMode = 'off'; _xfRecompute(); };
        globalThis.gapless = () => { shared._xfSkipNextFadeIn = true; _xfFadeIn(getMKAudio()); };
        globalThis.setLoudness = value => { _audioGain.gain.value = value; };
        globalThis.failGraph = () => { _audioGraphFailed = true; };
    `, context);
    const advance = seconds => { now += seconds; };
    const finish = () => advance(60);
    return { context, audio, nodes, advance, finish, ctx: () => ctx, source: () => source, writes: () => volumeWrites };
}

test('crossfade keeps the chosen volume and mute through consecutive track transitions', () => {
    const s = setup();
    for (const chosen of [0.25, 0, 0.42]) {
        s.audio.volume = chosen;
        s.audio.muted = chosen === 0;
        const writes = s.writes();
        s.context.fadeIn();
        s.finish();
        s.context.fadeOut();
        s.finish();
        assert.equal(s.writes(), writes, 'fade writes must not become user volume changes');
        assert.equal(s.audio.volume, chosen);
        assert.equal(s.audio.muted, chosen === 0);
        assert.equal(s.context.gain(), 0);
        s.context.fadeIn();
        s.finish();
        assert.equal(s.context.gain(), 1);
    }
});

test('manual volume changes, Sound Check and gapless transitions remain independent of the fade', () => {
    const s = setup();
    s.context.fadeIn();
    s.finish();
    s.context.setLoudness(0.5);
    s.context.fadeOut();
    s.audio.volume = 0.18;
    s.finish();
    s.context.gapless();
    assert.equal(s.audio.volume, 0.18);
    assert.equal(s.context.gain(), 1);
    const loudness = s.source().outputs[0].outputs[0];
    assert.equal(loudness.gain.value, 0.5);
    assert.equal(loudness.outputs[0].outputs[0], s.ctx().destination);
    s.context.fadeOut();
    s.context.disable();
    assert.equal(s.context.gain(), 1);
    s.finish();
    assert.equal(s.context.gain(), 1, 'the cancelled fade-out must not come back');
    assert.equal(s.audio.volume, 0.18);
});

test('an unavailable Web Audio graph leaves the media element volume audible', () => {
    const s = setup();
    s.context.failGraph();
    s.context.fadeIn();
    s.context.fadeOut();
    s.context.cancel();
    assert.equal(s.writes(), 0);
    assert.equal(s.audio.volume, 0.25);
    assert.equal(s.nodes.length, 0);
});


test('failed setup before capture leaves native playback available', () => {
    const s = setup('create analyser');
    s.context.fadeIn();
    assert.equal(s.source(), undefined);
    assert.equal(s.ctx().state, 'closed');
});

test('a captured element keeps one audible output if the effects connection fails', () => {
    const s = setup('connect source');
    s.context.fadeIn();
    s.context.fadeOut();
    assert.deepEqual(s.source().outputs, [s.ctx().destination]);
    assert.equal(s.ctx().state, 'running');
    assert.equal(s.audio.volume, 0.25);
    assert.equal(s.writes(), 0);
});

test('the fade ramps continuously and a fade that interrupts another starts from the current level', () => {
    const s = setup();
    const near = expected => assert.ok(Math.abs(s.context.gain() - expected) < 1e-9, `${s.context.gain()} != ${expected}`);
    s.context.fadeIn();
    near(0);
    s.advance(0.05); near(0.125);
    s.advance(0.15); near(0.5);
    s.context.fadeOut();
    near(0.5);
    s.advance(0.2); near(0.25);
    s.context.cancel();
    near(1);
    s.finish(); near(1);
    s.context.fadeIn();
    near(0);
});
