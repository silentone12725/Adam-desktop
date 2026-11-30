// Settings → Your data: the inline confirmation in front of "Delete all Adam data…".
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { installDom, tick } from './helpers/dom-stub.mjs';

const env = installDom();
const { buildDataSection } = await import('../src/engine/settings-data.js');

let calls;
function bridge(result) {
    calls = [];
    env.window.adamBridge = { deleteAllData: async (token) => { calls.push(token); if (result instanceof Error) throw result; return result; } };
}
const mount = () => { const w = buildDataSection(); env.document.body.appendChild(w); return w; };
const buttons = () => env.document.body.querySelectorAll('button');
const byText = (t) => buttons().find((b) => b.textContent === t);
const allText = () => env.document.body.textContent;
beforeEach(() => env.document.body.children.slice().forEach((c) => c.remove()));

test('the section has one button and does not ask the main process anything until confirmed', () => {
    bridge({ ok: true });
    mount();
    assert.ok(byText('Delete all Adam data…'));
    assert.deepEqual(calls, []);
    assert.match(allText(), /Your data/i);
});

test('the confirmation says what is removed, that Adam quits and that exported music stays', () => {
    bridge({ ok: true });
    mount();
    byText('Delete all Adam data…').click();
    const t = allText();
    assert.match(t, /permanently deletes/i);
    assert.match(t, /sign-in/i);
    assert.match(t, /caches and logs/i);
    assert.match(t, /Adam closes when this is done/i);
    assert.match(t, /not touched/i);
    assert.ok(byText('Cancel'));
    assert.ok(byText('Delete and quit'));
    assert.deepEqual(calls, []);
});

test('Cancel closes the confirmation and nothing is sent', () => {
    bridge({ ok: true });
    mount();
    byText('Delete all Adam data…').click();
    byText('Cancel').click();
    assert.deepEqual(calls, []);
    assert.equal(byText('Delete all Adam data…').style.display, '');
});

test('Delete and quit sends exactly the confirmation word once and leaves the controls disabled while the app closes', async () => {
    bridge({ ok: true, count: 2 });
    mount();
    byText('Delete all Adam data…').click();
    byText('Delete and quit').click();
    await tick();
    assert.deepEqual(calls, ['DELETE']);
    assert.match(allText(), /Deleting/);
    assert.equal(byText('Delete and quit').disabled, true);
});

test('a refusal or a failed call is shown and the buttons come back', async () => {
    bridge({ ok: false, error: 'nothing could be safely deleted' });
    mount();
    byText('Delete all Adam data…').click();
    byText('Delete and quit').click();
    await tick();
    assert.match(allText(), /Nothing was deleted: nothing could be safely deleted/);
    assert.equal(byText('Delete and quit').disabled, false);

    env.document.body.children.slice().forEach((c) => c.remove());
    bridge(new Error('ipc'));
    mount();
    byText('Delete all Adam data…').click();
    byText('Delete and quit').click();
    await tick();
    assert.match(allText(), /Nothing was deleted/);

    env.document.body.children.slice().forEach((c) => c.remove());
    bridge({ ok: false, error: 'no data found' });
    mount();
    byText('Delete all Adam data…').click();
    byText('Delete and quit').click();
    await tick();
    assert.match(allText(), /no Adam data on this computer/);
});
