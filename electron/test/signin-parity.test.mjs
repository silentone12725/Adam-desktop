// The native client's sign-in must behave as this app's does. Each scenario below is run here against the real
// account sheet, auto sign-in and sign-out code; what can be observed after every step is written to
// engine-rs/native/src/view/signin_parity.json, which the native tests replay (signin_parity_tests.rs).
// A change in behaviour here fails this test until the file is regenerated:
//     UPDATE_SIGNIN_PARITY=1 node --test test/signin-parity.test.mjs
// Wording the app writes itself is recorded as "*"; text from Apple or the engine (marked SERVER) is kept.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { createAccountSheet } from '../src/engine/account-sheet.js';
import { autoAuthenticate } from '../drm-autoauth.mjs';
import { signOutFlow } from '../src/engine/sign-out.js';

const FIXTURE = new URL('../../engine-rs/native/src/view/signin_parity.json', import.meta.url);

// ── a just-enough DOM ────────────────────────────────────────────────────────
class El {
    constructor(tag, doc) { Object.assign(this, { tag, doc, children: [], listeners: {}, dataset: {}, attrs: {}, className: '', value: '', disabled: false, checked: false, open: false, parent: null, _text: '' }); this.classList = { add() {}, remove() {} }; this.style = {}; }
    _own(k) { const n = typeof k === 'string' ? Object.assign(new El('#text', this.doc), { _text: k }) : k; n.parent = this; return n; }
    append(...kids) { this.children.push(...kids.map(k => this._own(k))); }
    appendChild(k) { this.append(k); return k; }
    replaceChildren(...kids) { this.children = []; this.append(...kids); }
    after(k) { const at = this.parent.children.indexOf(this); this.parent.children.splice(at + 1, 0, this.parent._own(k)); }
    remove() { this.parent?.children.splice(this.parent.children.indexOf(this), 1); }
    insertAdjacentHTML() {}
    setAttribute(k, v) { this.attrs[k] = v; }
    addEventListener(t, fn) { (this.listeners[t] ??= []).push(fn); }
    emit(t, ev = {}) { for (const f of this.listeners[t] ?? []) f({ preventDefault() {}, ...ev }); }
    click() { if (!this.disabled) this.emit('click'); }
    focus() { this.doc.focused = this; }
    showModal() { this.open = true; }
    close() { this.open = false; }
    set textContent(t) { this._text = t; this.children = []; }
    get textContent() { return this._text + this.children.map(c => c.textContent).join(''); }
    set innerHTML(_) { this._text = ''; this.children = []; }
    find(pred, out = []) { if (pred(this)) out.push(this); this.children.forEach(c => c.find(pred, out)); return out; }
}
const makeDoc = () => {
    const doc = { focused: null, createElement: (t) => new El(t, doc), getElementById: () => null };
    doc.body = new El('body', doc); doc.head = new El('head', doc);
    return doc;
};
const tick = () => new Promise(r => setImmediate(r));
const own = (s) => (!s || s.includes('SERVER') ? s : '*');

// ── the sheet ────────────────────────────────────────────────────────────────
async function runSheet(steps) {
    const doc = makeDoc();
    let calls = [], saved = null, savedEmail = '', pending = null, signInError = null, replyOk = true, held = null, hold = false;
    const sheet = createAccountSheet({
        doc,
        savedEmail: async () => savedEmail,
        // The three below do what src/playback/account.js does with the engine.
        signIn: async (email, password, remember) => {
            pending = { email, password, remember };
            calls.push(['authenticate', email, password]);
            if (signInError) { pending = null; return { ok: false, error: signInError }; }
            return { ok: true };
        },
        submitCode: (reply) => {
            calls.push(['challenge', reply]);
            if (hold) return new Promise(r => { held = () => r(replyOk); });
            return Promise.resolve(replyOk);
        },
        onDone: () => { if (pending) saved = { email: pending.email, password: pending.remember ? pending.password : null }; pending = null; },
        onCancel: () => { pending = null; calls.push(['cancel']); },
    });
    const dlg = () => doc.body.children[0];
    const all = (pred) => dlg()?.find(pred) ?? [];
    const cls = (c) => all(e => e.className.split(' ').includes(c))[0];
    const button = (label) => all(e => e.tag === 'button' && e.textContent === label)[0];
    const inputs = () => all(e => e.tag === 'input');
    const observe = () => {
        const out = { calls, saved };
        calls = [];
        if (!sheet.isOpen()) return { ...out, open: false };
        const title = all(e => e.tag === 'h1')[0].textContent;
        const msg = cls('msg');
        const view = title === 'Enter Verification Code' ? 'code' : cls('choice-list') ? 'choice' : 'form';
        Object.assign(out, { open: true, view, title, message: own(msg?.textContent ?? ''), error: !!msg?.textContent && msg.className.includes('err') });
        const busy = !!cls('spin');
        if (view === 'form') { const [email, pass, box] = inputs(); Object.assign(out, { email: email.value, password: pass.value, remember: box.checked, busy }); }
        if (view === 'code') Object.assign(out, { code: inputs().map(i => i.value).join(''), busy });
        if (view === 'choice') out.buttons = cls('choice-list').children.map(b => b.textContent);
        return out;
    };
    const seen = [];
    for (const step of steps) {
        const [op, arg] = step;
        if (op === 'saved') savedEmail = arg;
        else if (op === 'open') await sheet.openSignIn();
        else if (op === 'email' || op === 'password') { const i = inputs()[op === 'email' ? 0 : 1]; i.value = arg; i.emit('input'); }
        else if (op === 'remember') inputs()[2].checked = !inputs()[2].checked;
        else if (op === 'signInError') signInError = arg;
        else if (op === 'replyOk') replyOk = arg;
        else if (op === 'submit') cls('primary')?.click();
        else if (op === 'enter') { const i = inputs()[arg ?? 0]; i.emit('keydown', { key: 'Enter' }); }
        else if (op === 'type') for (const ch of arg) { const i = doc.focused; i.value += ch; i.emit('input'); await tick(); }
        else if (op === 'backspace') { const i = doc.focused; const before = i.value; i.emit('keydown', { key: 'Backspace' }); if (before) i.value = ''; }
        else if (op === 'resend') button('Resend code').click();
        else if (op === 'sms') { button('Can’t get to your devices?').click(); button('Text me a verification code').click(); }
        else if (op === 'choice') cls('choice-list').children[arg].click();
        else if (op === 'cancel') (button('Cancel') ?? button('Cancel Sign-In')).click();
        else if (op === 'hold') hold = true;
        else if (op === 'release') { hold = false; held?.(); held = null; }
        else if (op === 'snapshot') sheet.onSnapshot(arg);
        else throw new Error(`unknown step ${op}`);
        await tick(); await tick();
        seen.push(observe());
    }
    sheet.close();
    return seen;
}

const snap = (authentication, extra = {}) => ['snapshot', { state: { authentication }, ...extra }];
const code = (id) => snap('challenging', { challenge: { id, type: 'two_factor', title: '', metadata: {} } });
const dialog = (id, buttons, title = '') => snap('challenging', { challenge: { id, type: 'dialog_choice', title, metadata: { buttons } } });
const failed = (extra = {}) => snap('failed', extra);
const form = [['open'], ['email', 'me@example.test'], ['password', 'pw']];
const submitted = [...form, ['submit']];
const atCode = [...submitted, code(1)];

const SHEET = {
    'an empty form sends nothing': [['open'], ['submit'], ['email', 'me@example.test'], ['enter'], ['submit']],
    'Enter in a filled form sends it': [...form, ['enter', 1]],
    'a known account is pre-filled': [['saved', 'old@example.test'], ['open']],
    'spaces around the email are dropped': [['open'], ['email', '  me@example.test '], ['password', ' pw '], ['submit']],
    'success without remembering keeps only the email': [...submitted, snap('signed_in')],
    'success with remembering keeps the password': [...form, ['remember'], ['submit'], snap('signed_in')],
    'FairPlay ready ends the sign-in': [...submitted, ['snapshot', { state: { authentication: 'signing_in', fairplay: 'ready' } }]],
    'lossless capability ends the sign-in': [...submitted, ['snapshot', { state: { authentication: 'signing_in' }, capabilities: { cbcs: true } }]],
    'a refused request shows the engine words': [...form, ['signInError', 'SERVER: DRM backend not available'], ['submit']],
    'typing clears the message': [...form, ['signInError', 'SERVER: no'], ['submit'], ['password', 'pw2']],
    'a failure keeps the form and shows why': [...submitted, failed({ failure: { message: 'SERVER: wrong password' } })],
    'a failure falls back to the snapshot message': [...submitted, failed({ message: 'SERVER: the engine said' })],
    'a failure with no words has its own': [...submitted, failed()],
    'a failure nothing asked about is ignored': [...form, failed({ failure: { message: 'SERVER: old' } })],
    'a failure then a second try': [...submitted, failed(), ['submit'], code(2)],
    'a code request opens the code boxes': atCode,
    'six digits send the code': [...atCode, ['type', '123456']],
    'letters are not digits': [...atCode, ['type', '1a2']],
    'backspace in an empty box clears the one before': [...atCode, ['type', '12'], ['backspace'], ['type', '9']],
    'the same challenge again changes nothing': [...atCode, ['type', '12'], code(1)],
    'a new challenge after a code means it was wrong': [...atCode, ['type', '123456'], code(2), ['type', '654321']],
    'a re-ask that beats the response is still a wrong code': [...atCode, ['hold'], ['type', '123456'], code(2), ['release']],
    'a code that cannot be sent': [...atCode, ['replyOk', false], ['type', '123456']],
    'resend then a fresh challenge': [...atCode, ['type', '12'], ['resend'], code(2)],
    'the text message route': [...atCode, ['sms'], code(2)],
    'resend that cannot be sent': [...atCode, ['replyOk', false], ['resend']],
    'a failure at the code step goes back to an empty form': [...atCode, failed({ failure: { message: 'SERVER: gave up' } })],
    'a failure at the code step with no words': [...atCode, failed()],
    'the sheet goes on listening after that': [...atCode, failed(), code(5)],
    'a failure that brings a new question shows the question': [...atCode, failed({ challenge: { id: 3, type: 'dialog_choice', title: 'T', metadata: { buttons: 'A\nB' } } })],
    'cancel on the form before sending': [['open'], ['cancel']],
    'cancel while signing in stops the engine': [...submitted, ['cancel']],
    'cancel at the code step': [...atCode, ['cancel']],
    'a cancelled question is not asked again': [...atCode, ['cancel'], ['open'], code(1), code(2)],
    'a question arriving with the sheet closed opens it': [code(4)],
    'a dialog arriving with the sheet closed opens it': [dialog(4, 'Text\nCancel', 'Recovery')],
    'success with the sheet closed does nothing': [snap('signed_in')],
    'a failure with the sheet closed does nothing': [failed({ failure: { message: 'SERVER: x' } })],
    'a dialog without a title': [...submitted, dialog(2, 'Text Message\nCancel')],
    'choosing a dialog button sends its place': [...submitted, dialog(2, 'Phone\nDevice'), ['choice', 1], code(3)],
    'a button that cannot be sent': [...submitted, dialog(2, 'Phone\nDevice'), ['replyOk', false], ['choice', 0]],
    'the same dialog asked again after a new id': [...submitted, dialog(2, 'A\nB'), ['choice', 0], dialog(3, 'A\nB')],
    'Retry on a wrong password answers Cancel and asks again': [['saved', 'old@example.test'], ...submitted, dialog(2, 'Retry\nCancel', 'Check'), ['choice', 0], dialog(2, 'Retry\nCancel')],
    'Retry with no saved account': [...submitted, dialog(2, 'Cancel\nRetry'), ['choice', 1]],
    'Cancel on a wrong password closes the sheet': [...submitted, dialog(2, 'Retry\nCancel'), ['choice', 1]],
    'a failure that beats the response to Retry is ignored': [...submitted, dialog(2, 'Retry\nCancel'), ['hold'], ['choice', 0], failed({ failure: { message: 'SERVER: late' } }), ['release']],
    'a failure on an unanswered dialog is ignored': [...submitted, dialog(2, 'A\nB'), failed()],
};

// ── sign in again at launch ──────────────────────────────────────────────────
const out = { state: { authentication: 'signed_out' } };
const later = (state, extra = {}) => ({ state, timestamp: '2999-01-01T00:00:00Z', ...extra });
const AUTO = {
    'FairPlay is ready': { before: { state: { fairplay: 'ready' } } },
    'the session is valid': { before: { state: { session: 'valid' } } },
    'a sign-in is running': { before: { state: { authentication: 'signing_in' } } },
    'a question is waiting': { before: { state: { authentication: 'challenging' } } },
    'already signed in': { before: { state: { authentication: 'signed_in' } } },
    'the status cannot be read': { before: null },
    'the details are refused outright': { before: out, post: 400 },
    'there is no DRM layer': { before: out, post: 503 },
    'it signs in': { before: out, then: [later({ authentication: 'signed_in' })] },
    'FairPlay comes up': { before: out, then: [later({ fairplay: 'ready' })] },
    'what was said before the attempt is ignored': { before: out, then: [{ state: { authentication: 'failed' }, timestamp: '2000-01-01T00:00:00Z' }, later({ authentication: 'signed_in' })] },
    'it is cancelled for wanting a code': { before: out, then: [later({ authentication: 'signed_out' }, { message: 'SERVER: sign-in Cancelled' })] },
    'it asks for a code': { before: out, then: [later({ authentication: 'challenging' })] },
    'setup failed': { before: out, then: [later({ authentication: 'failed' }, { failure: { kind: 'setup' } })] },
    'it timed out': { before: out, then: [later({ authentication: 'failed' }, { failure: { kind: 'timeout' } })] },
    'setup failed, said in the message': { before: out, then: [later({ authentication: 'failed' }, { message: 'FairPlay setup: SERVER missing' })] },
    'the password is wrong': { before: out, then: [later({ authentication: 'failed' }, { failure: { kind: 'invalid_credentials' } })] },
    'signed out without a cancel keeps waiting': { before: out, then: [later({ authentication: 'signed_out' }), later({ authentication: 'signed_in' })] },
};

async function runAuto({ before, post = 202, then = [] }) {
    let posted = false, at = 0, email = true, password = true, sent = [];
    const request = async (method, path, body) => {
        if (method === 'POST') { posted = true; sent.push([body.email, body.password, body.unattended]); return { status: post }; }
        if (!posted) return before && { status: 200, json: before };
        return { status: 200, json: then[Math.min(at++, then.length - 1)] };
    };
    let clock = Date.parse('2026-06-01T00:00:00Z');
    await autoAuthenticate({
        request, creds: { email: 'a@b.test', password: 'pw' },
        forget: async () => { email = false; password = false; },
        dropPassword: async () => { password = false; },
        sleep: async (ms) => { clock += ms; }, now: () => clock,
    });
    return { sent: sent.length, emailKept: email, passwordKept: password };
}

// ── sign out ─────────────────────────────────────────────────────────────────
async function runSignOut(scope, engineOk) {
    let asked = null, backstop = null;
    const r = await signOutFlow({
        engine: 'https://e', scope,
        fetchFn: async (url) => { asked = url.replace('https://e', ''); return { ok: engineOk }; },
        clearCredentials: async (o) => { backstop = o.backstop; return { ok: true }; },
    });
    return { asked, backstop, ok: r.ok };
}

test('the native sign-in fixture matches what this app does', async () => {
    const data = { sheet: [], auto: [], signOut: [] };
    for (const [name, steps] of Object.entries(SHEET)) {
        const seen = await runSheet(steps);
        data.sheet.push({ name, steps: steps.map((s, i) => ({ do: s, see: seen[i] })) });
    }
    for (const [name, c] of Object.entries(AUTO)) data.auto.push({ name, ...c, want: await runAuto(c) });
    for (const scope of ['account', 'device']) {
        for (const engineOk of [true, false]) data.signOut.push({ scope, engineOk, want: await runSignOut(scope, engineOk) });
    }
    const text = `${JSON.stringify(data)}\n`;
    if (process.env.UPDATE_SIGNIN_PARITY) writeFileSync(FIXTURE, text);
    assert.deepEqual(JSON.parse(readFileSync(FIXTURE, 'utf8')), JSON.parse(text),
        'sign-in behaviour changed: regenerate with UPDATE_SIGNIN_PARITY=1 and make the native tests pass');
});
