import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { onceFromSender } from '../once-from-sender.mjs';

const trusted = { sender: 'page' };
const allowed = (e) => e.sender === 'page';

test('runs once, for the first message from an allowed sender', () => {
    const em = new EventEmitter();
    const calls = [];
    onceFromSender(em, 'ui', allowed, (_e, ...a) => calls.push(a), () => calls.push('refused'));
    em.emit('ui', trusted, 1);
    em.emit('ui', trusted, 2);
    assert.deepEqual(calls, [[1]]);
    assert.equal(em.listenerCount('ui'), 0);
});

test('a message from another sender is refused and does not use up the one shot', () => {
    const em = new EventEmitter();
    const calls = [];
    onceFromSender(em, 'ui', allowed, () => calls.push('ran'), () => calls.push('refused'));
    em.emit('ui', { sender: 'popup' });
    em.emit('ui', { sender: 'popup' });
    assert.deepEqual(calls, ['refused', 'refused']);
    assert.equal(em.listenerCount('ui'), 1);
    em.emit('ui', trusted);
    assert.deepEqual(calls, ['refused', 'refused', 'ran']);
});

test('the returned function cancels the listener', () => {
    const em = new EventEmitter();
    let ran = false;
    const cancel = onceFromSender(em, 'ui', allowed, () => { ran = true; });
    cancel();
    em.emit('ui', trusted);
    assert.equal(ran, false);
});

test('the allowed check receives the channel', () => {
    const em = new EventEmitter();
    let seen;
    onceFromSender(em, 'app:ui-ready', (e, ch) => { seen = ch; return true; }, () => {});
    em.emit('app:ui-ready', trusted);
    assert.equal(seen, 'app:ui-ready');
});
