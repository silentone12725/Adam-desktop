import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { classifyVlcEnd } from '../../src/engine/vlc-end.js';

const source = readFileSync(new URL('../../src/playback/vlc-poll.js', import.meta.url), 'utf8');
function fn(code, name, next) {
    return code.slice(code.indexOf(`function ${name}(`), code.indexOf(`function ${next}(`));
}
const handler = fn(source, '_vlcHandleEnded', '_vlcHandleStateChange');

// Playback state lives in `shared`; `extra` presets it, and the returned context holds it.
function setup(extra = {}, code = handler) {
    const calls = { next: 0, retry: 0, stop: 0, pause: 0, toast: 0 };
    const shared = {
        _durationSec: 240, _vlcRetryCount: 0, _vlcSourceEof: false, _vlcSourceFailed: false,
        _vlcSeekOffsetMs: 0, _vlcPaused: false, _vlcLoading: true, _allowCDNTransition: false,
        _adamNextRef() { calls.next++; return Promise.resolve(); },
        ...extra,
    };
    const context = vm.createContext({
        shared, classifyVlcEnd, VLC_MAX_RETRIES: 2, Event, console,
        stopVLCPoll() {}, _vlcRetryFrom() { calls.retry++; },
        _adamToast() { calls.toast++; }, _t: (key) => key, t: (key) => key,
        _reopenCurrentTrack(sec) { calls.reopen = sec; },
        fetch() { calls.stop++; throw new Error('unexpected command after a terminal state'); },
        audio: { dispatchEvent(event) { assert.equal(event.type, 'pause'); calls.pause++; } },
    });
    vm.runInContext(code, context);
    return { context, shared, calls, end(pos, reason = 'ended') {
        context._vlcHandleEnded(pos, context.audio, reason);
    } };
}

test('the real end handler retries twice and stops without advancing the queue', () => {
    const { shared, calls, end } = setup();
    end(0); end(0); end(0);
    assert.deepEqual(calls, { next: 0, retry: 2, stop: 0, pause: 1, toast: 1 });
    assert.equal(shared._vlcPaused, true);
    assert.equal(shared._vlcLoading, false);
    assert.equal(shared._durationSec, 240);
    shared._vlcRestart(); // Play after the failure opens the track again, from the start here
    assert.equal(calls.reopen, 0);
    delete calls.reopen;
});

test('natural ends still advance multiple tracks, including a short clean data end', () => {
    const { calls, end } = setup({ _vlcSourceEof: true });
    for (const pos of [210000, 237000, 240000]) end(pos);
    assert.deepEqual(calls, { next: 3, retry: 0, stop: 0, pause: 0, toast: 0 });
});

test('a source failure near the reported end is retried and stops instead of becoming natural EOF', () => {
    const { calls, end } = setup({ _vlcSourceFailed: true });
    end(239900); end(239900); end(239900);
    assert.equal(calls.next, 0);
    assert.equal(calls.retry, 2);
    assert.equal(calls.stop, 0);
});

test('poll startup clears the previous track\'s source failure', () => {
    const { context, shared, calls, end } = setup({ _vlcSourceFailed: true, _sessionId: 'next', _vlcPollGeneration: 1 });
    Object.assign(context, { _vlcSilence: { reset() {} }, T: () => ({ poll: 250 }), setInterval: () => 1 });
    const start = source.indexOf('function startVLCPoll(');
    vm.runInContext(source.slice(start, source.indexOf('\n}\n', start) + 2), context);
    context.startVLCPoll(context.audio);
    assert.equal(shared._vlcSourceFailed, false);
    shared._vlcSourceEof = true;
    end(239000);
    assert.equal(calls.next, 1);
});

test('the generated bundle executes the same failure stop and natural end behavior', () => {
    const bundle = readFileSync(new URL('../../engine-bundle.js', import.meta.url), 'utf8');
    const start = bundle.indexOf('function classifyVlcEnd(');
    assert.ok(start >= 0);
    const classifier = bundle.slice(start, bundle.indexOf('\n  }\n', start) + 4);
    const endHandler = fn(bundle, '_vlcHandleEnded', '_vlcHandleStateChange');
    const { shared, calls, end } = setup({}, classifier + '\n' + endHandler);
    end(0); end(0); end(0);
    assert.deepEqual(calls, { next: 0, retry: 2, stop: 0, pause: 1, toast: 1 });
    shared._vlcSourceEof = true;
    shared._vlcRetryCount = 0;
    end(239000);
    assert.equal(calls.next, 1);
    shared._vlcRetryCount = 2;
    end(239500, 'error');
    assert.equal(calls.next, 2);
    shared._vlcSourceFailed = true;
    end(239500, 'error');
    assert.equal(calls.next, 2);
    assert.equal(calls.pause, 2);
});

test('the real handler advances clean-EOF decoder tails but stops conflicting source failures', () => {
    for (const retry of [0, 1, 2]) {
        const { calls, end } = setup({ _vlcSourceEof: true, _vlcRetryCount: retry });
        end(239500, 'error');
        assert.equal(calls.next, 1);
        assert.equal(calls.retry, 0);
    }
    const { calls, end } = setup({ _vlcSourceEof: true, _vlcSourceFailed: true, _vlcRetryCount: 2 });
    end(239500, 'error');
    assert.equal(calls.next, 0);
    assert.equal(calls.pause, 1);
});
