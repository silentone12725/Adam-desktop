// The verification-code page and recovery choices of the account sheet: keyboard, paste, resend, SMS and polling.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import { createDom, El, tick } from '../helpers/rich-dom.mjs';
import { createAccountSheet } from '../../src/engine/account-sheet.js';

El.prototype.showModal = function () { this.open = true; };
El.prototype.close = function () { this.open = false; };
const flush = async () => { for (let i = 0; i < 6; i++) await tick(); };
const all = (root, pred, out = []) => { if (pred(root)) out.push(root); for (const c of root.children ?? []) all(c, pred, out); return out; };

function setup(extra = {}) {
    const doc = createDom(), sent = [], cancels = [];
    const sheet = createAccountSheet({
        doc, signIn: async () => ({ ok: true }), submitCode: async (c) => { sent.push(c); return true; },
        onCancel: () => cancels.push(1), ...extra,
    });
    const dlg = () => doc.body.children[0];
    const digits = () => all(dlg(), (e) => e.tagName === 'INPUT');
    const btn = (label) => all(dlg(), (e) => e.tagName === 'BUTTON' && e.textContent === label)[0];
    return { sheet, doc, sent, cancels, dlg, digits, btn };
}
const code = (id) => ({ state: { authentication: 'challenging' }, challenge: { type: 'two_factor', id } });

test('digits are filled by paste, moved through with the arrows and Backspace, and submitted when complete', async () => {
    const h = setup();
    h.sheet.onSnapshot(code(1));
    const d = h.digits();
    d[0].value = '1'; d[0].dispatch('input');
    assert.equal(h.doc.activeElement, d[1]);
    d[1].dispatch('keydown', { key: 'Backspace' });
    assert.equal(d[0].value, '');
    assert.equal(h.doc.activeElement, d[0]);
    d[0].dispatch('keydown', { key: 'ArrowRight' });
    assert.equal(h.doc.activeElement, d[1]);
    d[1].dispatch('keydown', { key: 'ArrowLeft' });
    assert.equal(h.doc.activeElement, d[0]);
    d[0].dispatch('keydown', { key: 'Enter' });
    assert.equal(h.sent.length, 0, 'an incomplete code is not sent');
    d[0].dispatch('paste', { clipboardData: { getData: () => '123456' } });
    await flush();
    assert.deepEqual(h.sent, ['123456']);
    assert.match(h.dlg().textContent, /Verifying…/);
    h.sheet.onSnapshot(code(2));                                  // Apple asks again: the code was wrong
    assert.match(h.dlg().textContent, /Incorrect code/);
    assert.equal(h.digits().every((i) => i.value === ''), true);
});

test('a code the engine did not take can be tried again', async () => {
    for (const submitCode of [async () => false, async () => { throw new Error('down'); }]) {
        const h = setup({ submitCode });
        h.sheet.onSnapshot(code(1));
        h.digits()[0].dispatch('paste', { clipboardData: { getData: () => '123456' } });
        await flush();
        assert.match(h.dlg().textContent, /Could not send the code/);
        h.btn('Resend code').click();
        await flush();
        assert.match(h.dlg().textContent, /Could not send\. Try again/);
    }
});

test('resend and the SMS fallback send their special codes and stay busy until Apple answers', async () => {
    const h = setup();
    h.sheet.onSnapshot(code(1));
    const cant = () => h.btn('Can’t get to your devices?');
    const opts = () => all(h.dlg(), (e) => e.classList?.contains('phone-opts'));
    cant().click();
    assert.equal(opts().length, 1);
    cant().click();
    assert.equal(opts().length, 0);
    cant().click(); h.btn('Cancel').click();
    cant().click(); all(opts()[0], (e) => e.textContent === 'Cancel' && e.tagName === 'BUTTON')[0].click();
    assert.equal(opts().length, 0);
    cant().click();
    h.sheet.onSnapshot(code(1));
    h.sheet.close();

    const s = setup();
    s.sheet.onSnapshot(code(1));
    s.btn('Can’t get to your devices?').click();
    s.btn('Text me a verification code').click();
    await flush();
    assert.deepEqual(s.sent, ['__cant_devices__']);
    s.btn('Resend code').click();
    s.btn('Can’t get to your devices?').click();
    await flush();
    assert.equal(s.sent.length, 1, 'nothing more while busy');
    s.sheet.onSnapshot(code(2));
    s.btn('Resend code').click();
    await flush();
    assert.deepEqual(s.sent, ['__cant_devices__', '__resend__']);
});

test('recovery choices send their index; Escape cancels and the dismissed challenge stays closed', async () => {
    let ok = false;
    const h = setup({ submitCode: async (c) => { h.sent.push(c); if (c === '1') return ok; throw new Error('x'); } });
    const snap = { state: { authentication: 'challenging' }, challenge: { type: 'dialog_choice', id: 5, metadata: { buttons: 'Text me\nCall me' } } };
    h.sheet.onSnapshot(snap);
    assert.match(h.dlg().textContent, /Recovery Options.*Choose how to receive/);
    h.btn('Call me').click(); await flush();
    assert.match(h.dlg().textContent, /Could not send/);
    h.btn('Text me').click(); await flush();
    ok = true;
    h.btn('Call me').click(); await flush();
    h.btn('Call me').click(); await flush();
    assert.deepEqual(h.sent, ['1', '0', '1'], 'busy buttons ignore a second click');
    h.dlg().dispatch('cancel');
    assert.equal(h.sheet.isOpen(), false);
    assert.equal(h.cancels.length, 1);
    h.sheet.onSnapshot(snap);
    assert.equal(h.sheet.isOpen(), false);
});

test('Cancel on the wrong-password dialog answers it and closes; a late "failed" does not reopen it', async () => {
    let release;
    const h = setup({ submitCode: () => new Promise((r) => { release = r; }) });
    h.sheet.onSnapshot({ state: { authentication: 'challenging' }, challenge: { type: 'dialog_choice', id: 9, metadata: { buttons: 'Cancel\nRetry' } } });
    h.btn('Cancel').click(); await flush();
    h.sheet.onSnapshot({ state: { authentication: 'failed' } });
    assert.equal(h.sheet.isOpen(), true, 'the answer is still in flight');
    release(true); await flush();
    assert.equal(h.sheet.isOpen(), false);
});

test('the open sheet polls the engine and finishes when sign-in succeeds', async () => {
    mock.timers.enable({ apis: ['setInterval', 'setTimeout'] });
    try {
        let snaps = [new Error('unreachable'), null, { state: { authentication: 'signed_in' } }], done = 0;
        const h = setup({
            fetchSnapshot: async () => { const s = snaps.shift(); if (s instanceof Error) throw s; return s; },
            onDone: () => done++, pollMs: 100,
        });
        await h.sheet.openSignIn();
        const [email, password] = all(h.dlg(), (e) => e.tagName === 'INPUT');
        email.value = 'me@example.com'; password.value = 'pw';
        password.dispatch('input');
        password.dispatch('keydown', { key: 'Enter' });
        await flush();
        for (let i = 0; i < 4; i++) { mock.timers.tick(100); await flush(); }
        assert.equal(done, 1);
        assert.equal(h.sheet.isOpen(), false);
        await h.sheet.openSignIn({ shouldOpen: () => false });
        assert.equal(h.sheet.isOpen(), false);
        // The password can be shown, and hides itself again.
        await h.sheet.openSignIn();
        const pass = all(h.dlg(), (e) => e.tagName === 'INPUT')[1];
        const eye = all(h.dlg(), (e) => e.classList?.contains('eye'))[0];
        assert.equal(eye.dispatch('mousedown').defaultPrevented, true);
        eye.click();
        assert.equal(eye.getAttribute('aria-pressed'), 'true');
        mock.timers.tick(8000);
        assert.equal(eye.getAttribute('aria-pressed'), 'false');
        assert.ok(pass);
        h.sheet.close();
    } finally { mock.timers.reset(); }
});
