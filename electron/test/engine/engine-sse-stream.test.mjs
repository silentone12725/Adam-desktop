// The SSE client's connection loop: subscribe and unsubscribe, reading a stream, retry hints and reconnecting.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';

const tick = () => new Promise((r) => setImmediate(r));
const flush = async () => { for (let i = 0; i < 20; i++) await tick(); };
const calls = [];
let answers = [];
globalThis.window = {};
globalThis.fetch = async (url, init) => {
    calls.push({ url, headers: init.headers, signal: init.signal });
    const next = answers.shift();
    if (!next) return new Promise(() => {});
    return next();
};
const stream = (text) => () => ({ ok: true, body: new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode(text)); c.close(); } }) });

mock.timers.enable({ apis: ['setTimeout', 'Date'] });
mock.method(Math, 'random', () => 0.5);
console.log = () => {}; console.warn = () => {}; console.error = () => {};
let start;
answers = [() => new Promise((r) => { start = r; })];
const first = stream(': ping\nretry: 4000\nid: 7\nevent: hello\ndata: {"meta":{"generation":3},"payload":1}\n\ndata: plain\r\ndata: two\r\n\r\nretry: x\nfield-only\n\n');
const got = [];
const early = (e) => got.push(e);
await import('../../src/engine-sse.js');
const sse = window._adamEngine;
sse.on('hello', early).on('message', early);
sse.once('sse.open', () => got.push('open'));

test('events are dispatched, the last id is remembered and the stream reconnects with it', async () => {
    assert.equal(calls[0].url, 'https://127.0.0.1:20025/api/v1/events');
    start(first());
    await flush();
    assert.deepEqual(got, ['open', { meta: { generation: 3 }, payload: 1 }, 'plain\ntwo']);
    assert.equal(sse._generation, 3);
    answers = [() => ({ ok: false, status: 503 })];
    mock.timers.tick(4000);                                   // the server's retry hint
    await flush();
    assert.equal(calls[1].headers['Last-Event-ID'], '7');
    assert.equal(calls[0].signal.aborted, true);
});

test('failures back off, a handler that throws is contained, and an abort does not reconnect', async () => {
    assert.equal(sse._connected, false);
    answers = [() => { throw Object.assign(new Error('aborted'), { name: 'AbortError' }); }];
    mock.timers.tick(30000);
    await flush();
    assert.equal(calls.length, 3);
    assert.equal(sse._retryTimer, null);
    sse.off('hello', early).off('never', early);
    sse.once('x', () => { throw new Error('boom'); });
    sse._dispatch('x', 1);
    assert.equal(sse._listeners.get('x').size, 0);
    sse._scheduleReconnect();
    const timer = sse._retryTimer;
    sse._scheduleReconnect();
    assert.equal(sse._retryTimer, timer, 'one pending reconnect at a time');
});
