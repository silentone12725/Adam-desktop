// Settings → Device identity: the pure rules (what is selectable, what a change costs), the panels and their
// texts, the greying-out while signed in, every request the section makes, and that text from a file or a label is
// only ever shown as text.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { installDom, tick } from './helpers/dom-stub.mjs';

const env = installDom();
globalThis.btoa ??= (s) => Buffer.from(s, 'binary').toString('base64');
const M = await import('../src/engine/identity-settings.js');
const { optionsFor, selectedValue, consequenceFor, viewModel, validLabel, bytesToBase64, describe, buildIdentitySection, fetchDeviceLabel, TEXT } = M;

const PRESETS = [
    { profile: 'samsung-s9', model: 'Samsung S9', release: '10' },
    { profile: 'pixel-8', model: 'Google Pixel 8', release: '14' },
    { profile: 'nothing-2', model: 'Nothing A065', release: '13' },
];
const mkState = (over = {}) => ({
    active: { profile: 'samsung-s9', model: 'Samsung S9', release: '10', registered: false },
    presets: PRESETS, saved: [], locked: false, maxSaved: 10, minPassphrase: 10, token: 'tok1', ...over,
});

// ── pure rules ────────────────────────────────────────────────────────────────
test('the options list the devices first, then the saved identities, and keep a hand-set model selectable', () => {
    const st = mkState({ saved: [{ id: 'a1', label: 'Work', profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }] });
    const opts = optionsFor(st);
    assert.deepEqual(opts.map((o) => o.value), ['preset:samsung-s9', 'preset:pixel-8', 'preset:nothing-2', 'saved:a1']);
    assert.match(opts[0].label, /default/);
    assert.equal(opts[3].group, 'Saved');
    assert.match(opts[3].label, /Work: Google Pixel 8 \(Android 14\)/);
    const custom = optionsFor(mkState({ active: { profile: 'Google Pixel 9', model: 'Google Pixel 9', release: '10', registered: false } }));
    assert.equal(custom.at(-1).value, 'custom');
    assert.equal(selectedValue(mkState({ active: { profile: 'Google Pixel 9', model: 'Google Pixel 9', release: '10' } })), 'custom');
});

test('the selected option follows the identity in use, a saved copy first', () => {
    assert.equal(selectedValue(mkState()), 'preset:samsung-s9');
    assert.equal(selectedValue(mkState({ active: { profile: 'pixel-8', model: 'x', release: '14', savedAs: 'a1' } })), 'saved:a1');
});

test('what a change costs depends on whether this computer has signed in on the identity and whether it is saved', () => {
    const fresh = mkState();
    assert.equal(consequenceFor(fresh, 'preset:samsung-s9'), 'same');
    assert.equal(consequenceFor(fresh, 'preset:pixel-8'), 'none', 'never signed in: no consequences');
    const used = mkState({ active: { ...fresh.active, registered: true } });
    assert.equal(consequenceFor(used, 'preset:pixel-8'), 'erase');
    const usedSaved = mkState({ active: { ...fresh.active, registered: true, savedAs: 'a1' } });
    assert.equal(consequenceFor(usedSaved, 'preset:pixel-8'), 'saved');
});

test('while signed in everything that changes the identity is greyed out, with the reason', () => {
    const vm = viewModel(mkState({ locked: true }), 'preset:pixel-8');
    assert.equal(vm.selectDisabled, true);
    assert.equal(vm.canApply, false);
    assert.equal(vm.canSwitchSaved, false);
    assert.equal(vm.reason, 'Sign out to change the device identity.');
    const env2 = viewModel(mkState({ active: { ...mkState().active, fromEnv: true } }), 'preset:pixel-8');
    assert.equal(env2.selectDisabled, true);
    assert.match(env2.reason, /ADAM_DEVICE_PROFILE/);
    const open = viewModel(mkState(), 'preset:pixel-8');
    assert.deepEqual([open.selectDisabled, open.canApply, open.canSave, open.reason], [false, true, true, '']);
    assert.equal(viewModel(mkState(), 'preset:samsung-s9').canApply, false, 'choosing what is in use needs no Apply');
    assert.equal(viewModel(mkState(), 'custom').canApply, false);
});

test('saving is allowed while signed in, and stops at the limit or when the identity is already saved', () => {
    assert.equal(viewModel(mkState({ locked: true }), 'preset:samsung-s9').canSave, true);
    assert.equal(viewModel(mkState({ active: { ...mkState().active, savedAs: 'a1' } }), 'saved:a1').canSave, false);
    const full = mkState({ saved: Array.from({ length: 10 }, (_, i) => ({ id: 'id' + i, label: 'L' + i, model: 'm', release: '1' })) });
    const vm = viewModel(full, 'preset:samsung-s9');
    assert.deepEqual([vm.canSave, vm.atLimit], [false, true]);
});

test('the label rule matches the engine: plain letters, digits and a few marks', () => {
    for (const ok of ['Work laptop', 'pixel-8 (test)', 'O\'Brien #2', 'Ünï', 'a'.repeat(40)]) assert.equal(validLabel(ok), true, ok);
    for (const bad of ['', '   ', 'a'.repeat(41), '<b>', 'a\u202eb', 'a\u200bb', 'a/b', 'a  b', 'a\nb', 'x`y', 'a$b', 'emoji \u{1F600}']) assert.equal(validLabel(bad), false, JSON.stringify(bad));
});

test('bytes are base64-encoded in chunks and round trip', () => {
    const big = new Uint8Array(100_000).map((_, i) => i % 251);
    assert.deepEqual(new Uint8Array(Buffer.from(bytesToBase64(big), 'base64')), big);
    assert.equal(bytesToBase64(new Uint8Array(0)), '');
    assert.equal(describe({ model: 'Google Pixel 8', release: '14' }), 'Google Pixel 8 (Android 14)');
    assert.equal(describe(undefined), '');
});

// ── the section, against a fake engine ────────────────────────────────────────
let calls, engine, bridge, fileResult;
const jsonRes = (status, body) => ({ ok: status < 400, status, json: async () => body, text: async () => (typeof body === 'string' ? body : JSON.stringify(body)), arrayBuffer: async () => body });

function fakeEngine(state, over = {}) {
    calls = [];
    engine = state;
    const handler = async (url, init = {}) => {
        const route = url.replace('https://engine.test/api/v1/drm/identity', '') || '/';
        const method = init.method || 'GET';
        const body = init.body ? JSON.parse(init.body) : undefined;
        calls.push({ method, route, body, token: init.headers?.['X-Adam-Identity-Token'] });
        if (over[method + ' ' + route]) return over[method + ' ' + route](body);
        if (method === 'GET') return jsonRes(200, engine);
        if (init.headers?.['X-Adam-Identity-Token'] !== engine.token) return jsonRes(403, 'identity change token missing or expired');
        if (engine.locked && route === '/apply') return jsonRes(409, 'the device identity can only be changed while signed out');
        if (route === '/apply') {
            const [k, v] = [body.kind, body.value];
            if (body.saveCurrentAs) engine.saved.push({ id: 'new' + engine.saved.length, label: body.saveCurrentAs, ...engine.active });
            const p = k === 'preset' ? PRESETS.find((x) => x.profile === v) : engine.saved.find((x) => x.id === v);
            engine.active = { profile: p.profile, model: p.model, release: p.release, registered: false };
            return jsonRes(200, engine);
        }
        if (route === '/save') { engine.saved.push({ id: 's' + engine.saved.length, label: body.label, ...engine.active }); engine.active.savedAs = 's' + (engine.saved.length - 1); return jsonRes(200, engine); }
        if (route === '/delete') { engine.saved = engine.saved.filter((s) => s.id !== body.id); return jsonRes(200, engine); }
        if (route === '/export') return jsonRes(200, new Uint8Array([0x50, 0x4b, 3, 4]).buffer);
        if (route === '/import') return body.passphrase === 'right passphrase' ? (engine.saved.push({ id: 'imp', label: 'Imported', profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }), jsonRes(200, engine)) : jsonRes(400, 'this file is not a valid identity export, or the passphrase is wrong');
        return jsonRes(404, 'no');
    };
    return handler;
}

async function mount(state, over, over2 = {}) {
    const fetchFn = fakeEngine(state, over);
    bridge = {
        saved: [],
        identitySaveFile: async (label, bytes) => { bridge.saved.push([label, bytes]); return over2.save ?? { ok: true, name: 'x.zip' }; },
        identityOpenFile: async () => fileResult ?? { ok: true, bytes: new Uint8Array([0x50, 0x4b, 1, 2, 3]) },
    };
    const wrap = await buildIdentitySection({ engine: 'https://engine.test', bridge, fetchFn });
    env.document.body.appendChild(wrap);
    await tick(); await tick();
    return wrap;
}
const everything = (n = env.document.body) => n.children.flatMap((c) => (c.nodeType === 1 ? [c, ...everything(c)] : []));
const buttons = () => env.document.body.querySelectorAll('button');
const byText = (t) => buttons().find((b) => b.textContent === t);
const text = () => env.document.body.textContent;
const select = () => env.document.getElementById('adam-identity-select');
const inputs = () => env.document.body.querySelectorAll('input');
const settle = async () => { await tick(); await tick(); await tick(); };
beforeEach(() => { env.document.body.children.slice().forEach((c) => c.remove()); fileResult = null; });

test('signed out: the dropdown works, the model hint shows, nothing is sent until Apply is confirmed', async () => {
    await mount(mkState());
    assert.equal(select().disabled, false);
    assert.match(text(), /Device identity/i);
    assert.match(text(), /Only the default has been tested/);
    assert.equal(byText('Apply…').disabled, true, 'nothing chosen yet');
    select().value = 'preset:pixel-8'; select().dispatch('change');
    assert.equal(byText('Apply…').disabled, false);
    assert.deepEqual(calls.map((c) => c.method), ['GET'], 'choosing is not changing');
});

test('signed in: the dropdown, Apply and Switch are greyed out and the reason is shown; saving stays available', async () => {
    const st = mkState({ locked: true, saved: [{ id: 'a1', label: 'Work', profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }], active: { ...mkState().active, registered: true } });
    await mount(st);
    assert.equal(select().disabled, true);
    assert.match(select().style.cssText, /opacity:0\.45/);
    assert.match(select().style.cssText, /not-allowed/);
    assert.equal(byText('Apply…').disabled, true);
    assert.equal(byText('Switch…').disabled, true);
    assert.match(text(), /Sign out to change the device identity/);
    assert.equal(byText('Save current…').disabled, false);
    assert.equal(byText('Export current…').disabled, false);
    assert.equal(byText('Import…').disabled, false);
});

test('never signed in: applying says it has no consequences and sends one apply request with the token', async () => {
    await mount(mkState());
    select().value = 'preset:pixel-8'; select().dispatch('change');
    byText('Apply…').click();
    assert.match(text(), new RegExp(TEXT.none.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
    assert.ok(!byText('Switch without saving'), 'no scary choice when nothing is lost');
    byText('Switch').click();
    await settle();
    const apply = calls.find((c) => c.route === '/apply');
    assert.deepEqual(apply.body, { kind: 'preset', value: 'pixel-8' });
    assert.equal(apply.token, 'tok1');
    assert.match(text(), /Device identity changed to Google Pixel 8/);
    assert.equal(select().value, 'preset:pixel-8');
});

test('signed in before and not saved: it warns that the identity is erased and offers to save it first', async () => {
    await mount(mkState({ active: { ...mkState().active, registered: true } }));
    select().value = 'preset:nothing-2'; select().dispatch('change');
    byText('Apply…').click();
    const t = text();
    assert.match(t, /erases the current identity/);
    assert.match(t, /Android ID/);
    assert.match(t, /new device/);
    assert.match(t, /verification code/);
    assert.ok(byText('Save current, then switch') && byText('Switch without saving') && byText('Cancel'));
    byText('Cancel').click();
    assert.ok(!byText('Switch without saving'));
    assert.equal(calls.filter((c) => c.route === '/apply').length, 0, 'cancelling sends nothing');
});

test('save then switch sends the name with the apply; an invalid name is refused before any request', async () => {
    await mount(mkState({ active: { ...mkState().active, registered: true } }));
    select().value = 'preset:nothing-2'; select().dispatch('change');
    byText('Apply…').click();
    const name = inputs()[0];
    name.value = '<b>bad</b>';
    byText('Save current, then switch').click();
    assert.match(text(), /1 to 40 letters/);
    assert.equal(calls.filter((c) => c.route === '/apply').length, 0);
    name.value = 'Old laptop';
    byText('Save current, then switch').click();
    await settle();
    assert.deepEqual(calls.find((c) => c.route === '/apply').body, { kind: 'preset', value: 'nothing-2', saveCurrentAs: 'Old laptop' });
    assert.match(text(), /Old laptop/);
});

test('switch without saving sends no name', async () => {
    await mount(mkState({ active: { ...mkState().active, registered: true } }));
    select().value = 'preset:pixel-8'; select().dispatch('change');
    byText('Apply…').click();
    byText('Switch without saving').click();
    await settle();
    assert.deepEqual(calls.find((c) => c.route === '/apply').body, { kind: 'preset', value: 'pixel-8' });
});

test('an identity that is already saved says nothing is lost', async () => {
    await mount(mkState({ active: { ...mkState().active, registered: true, savedAs: 'a1' }, saved: [{ id: 'a1', label: 'Mine', profile: 'samsung-s9', model: 'Samsung S9', release: '10' }] }));
    select().value = 'preset:pixel-8'; select().dispatch('change');
    byText('Apply…').click();
    assert.match(text(), /current identity is saved/);
    assert.ok(!byText('Switch without saving'));
});

test('switching to a saved identity sends its id', async () => {
    await mount(mkState({ saved: [{ id: 'a1', label: 'Work', profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }] }));
    byText('Switch…').click();
    assert.match(text(), /Switch to Work: Google Pixel 8/);
    byText('Switch').click();
    await settle();
    assert.deepEqual(calls.find((c) => c.route === '/apply').body, { kind: 'saved', value: 'a1' });
});

test('an engine refusal is shown and nothing else changes', async () => {
    await mount(mkState(), { 'POST /apply': () => jsonRes(409, 'the device identity can only be changed while signed out') });
    select().value = 'preset:pixel-8'; select().dispatch('change');
    byText('Apply…').click();
    byText('Switch').click();
    await settle();
    assert.match(text(), /only be changed while signed out/);
    assert.equal(select().value, 'preset:pixel-8', 'the choice stays so the user can try again');
});

test('an expired token says to reopen Settings', async () => {
    await mount(mkState({ token: 'tok1' }), { 'POST /save': () => jsonRes(403, 'x') });
    byText('Save current…').click();
    inputs()[0].value = 'Name';
    byText('Save').click();
    await settle();
    assert.match(text(), /out of date/i);
});

test('saving names the current identity', async () => {
    await mount(mkState());
    byText('Save current…').click();
    inputs()[0].value = 'Home PC';
    byText('Save').click();
    await settle();
    assert.deepEqual(calls.find((c) => c.route === '/save').body, { label: 'Home PC' });
    assert.match(text(), /Saved “Home PC”/);
    assert.equal(byText('Save current…').disabled, true, 'it is saved now');
});

test('delete warns that it cannot be undone, offers to export first, and only then deletes', async () => {
    await mount(mkState({ saved: [{ id: 'a1', label: 'Work', profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }] }));
    byText('Delete…').click();
    assert.match(text(), /can't be undone/);
    assert.match(text(), /export it first/);
    assert.ok(byText('Export first…') && byText('Delete') && byText('Cancel'));
    assert.equal(calls.filter((c) => c.route === '/delete').length, 0);
    byText('Cancel').click();
    assert.equal(calls.filter((c) => c.route === '/delete').length, 0);
    byText('Delete…').click();
    byText('Delete').click();
    await settle();
    assert.deepEqual(calls.find((c) => c.route === '/delete').body, { id: 'a1' });
    assert.ok(!byText('Delete…'));
});

test('export first leads to the export form for that identity', async () => {
    await mount(mkState({ saved: [{ id: 'a1', label: 'Work', profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }] }));
    byText('Delete…').click();
    byText('Export first…').click();
    assert.match(text(), /Export “Work”/);
    assert.equal(inputs().length, 2, 'two passphrase fields for a saved identity');
});

test('export checks the passphrase before asking the engine, then saves the bytes through the main process', async () => {
    await mount(mkState());
    byText('Export current…').click();
    const [label, one, two] = inputs();
    label.value = 'My identity';
    one.value = 'short'; two.value = 'short';
    byText('Export…').click();
    assert.match(text(), /at least 10 characters/);
    one.value = 'a long passphrase'; two.value = 'a different one!!';
    byText('Export…').click();
    assert.match(text(), /differ/);
    assert.equal(calls.filter((c) => c.route === '/export').length, 0);
    one.value = two.value = 'a long passphrase';
    byText('Export…').click();
    await settle();
    const req = calls.find((c) => c.route === '/export');
    assert.deepEqual(req.body, { source: 'active', label: 'My identity', passphrase: 'a long passphrase' });
    assert.equal(bridge.saved.length, 1);
    assert.equal(bridge.saved[0][0], 'My identity');
    assert.deepEqual([...bridge.saved[0][1]], [0x50, 0x4b, 3, 4]);
    assert.match(text(), /Exported/);
    assert.match(text(), /no way to recover/);
    assert.equal(one.value + two.value, '', 'the passphrase fields are cleared as soon as the request is made');
});

test('a cancelled export dialog is reported and nothing is claimed saved', async () => {
    await mount(mkState(), {}, { save: { ok: false, canceled: true } });
    byText('Export current…').click();
    const [label, one, two] = inputs();
    label.value = 'X'; one.value = two.value = 'a long passphrase';
    byText('Export…').click();
    await settle();
    assert.match(text(), /Export cancelled/);
    assert.doesNotMatch(text(), /^Exported/);
});

test('import reads the file through the main process, asks for the passphrase, and sends the bytes as base64', async () => {
    await mount(mkState());
    byText('Import…').click();
    await settle();
    assert.match(text(), /passphrase this identity was exported with/);
    assert.match(text(), /Only import identities you exported yourself/);
    inputs()[0].value = 'wrong passphrase';
    byText('Import').click();
    await settle();
    assert.match(text(), /not a valid identity export/);
    byText('Import…') && void 0;
    inputs()[0].value = 'right passphrase';
    byText('Import').click();
    await settle();
    const ok = calls.filter((c) => c.route === '/import').at(-1);
    assert.equal(ok.body.data, Buffer.from([0x50, 0x4b, 1, 2, 3]).toString('base64'));
    assert.match(text(), /Imported/);
    assert.match(text(), /Imported: Google Pixel 8/);
});

test('import reports an unreadable, oversize or wrong file, and a cancelled dialog is silent', async () => {
    await mount(mkState());
    for (const [res, re] of [[{ ok: false, error: 'too-large' }, /too large/], [{ ok: false, error: 'invalid' }, /not an identity export/], [{ ok: false, error: 'read' }, /could not be read/]]) {
        fileResult = res;
        byText('Import…').click();
        await settle();
        assert.match(text(), re);
    }
    fileResult = { ok: false, canceled: true };
    byText('Import…').click();
    await settle();
    assert.equal(calls.filter((c) => c.route === '/import').length, 0);
});

test('a label or a model with HTML or direction tricks is shown as plain text', async () => {
    const evil = '<img src=x onerror=alert(1)>';
    const rtl = 'abc\u202edef';
    await mount(mkState({ saved: [{ id: 'a1', label: evil, profile: 'pixel-8', model: rtl, release: '14' }] }));
    const all = everything();
    assert.ok(all.length > 20, 'the walk must actually see the tree');
    assert.equal(all.filter((e) => e.tagName === 'IMG' || e.tagName === 'SCRIPT').length, 0, 'nothing from the data may become an element');
    assert.equal(all.filter((e) => e.innerHTML !== '' && e.innerHTML !== undefined).length, 0, 'innerHTML is never used for data');
    assert.ok(text().includes(evil), 'the label appears literally');
    byText('Delete…').click();
    assert.ok(text().includes(`Delete “${evil}”?`));
});

test('an engine that does not answer shows an unavailable row, not an empty page', async () => {
    const fetchFn = async () => { throw new Error('refused'); };
    const wrap = await buildIdentitySection({ engine: 'https://engine.test', bridge: {}, fetchFn });
    env.document.body.appendChild(wrap);
    assert.match(env.document.body.textContent, /Unavailable/);
});

test('the sign-in sheet line: the engine label, or nothing', async () => {
    const f = (state, ok = true) => async () => ({ ok, json: async () => state });
    assert.equal(await fetchDeviceLabel({ engine: 'https://e', fetchFn: f(mkState()) }), 'Samsung S9 (Android 10)');
    assert.equal(await fetchDeviceLabel({ engine: 'https://e', fetchFn: f(null, false) }), '');
    assert.equal(await fetchDeviceLabel({ engine: 'https://e', fetchFn: async () => { throw new Error('x'); } }), '');
});

test('every control of the section uses the Apple Music pink and none uses blue', async () => {
    await mount(mkState({ active: { ...mkState().active, registered: true } }));
    select().value = 'preset:pixel-8'; select().dispatch('change');
    byText('Apply…').click();
    const css = everything().map((e) => e.style.cssText.toLowerCase()).join(';');
    assert.ok(css.length > 200, 'the walk must actually see styled elements');
    assert.match(css, /#fc3c44/);
    assert.doesNotMatch(css, /#0a84ff/);
});

test('at the limit, "save current, then switch" is disabled and the way out is explained', async () => {
    const full = Array.from({ length: 10 }, (_, i) => ({ id: 'id' + i, label: 'L' + i, profile: 'pixel-8', model: 'Google Pixel 8', release: '14' }));
    await mount(mkState({ saved: full, active: { ...mkState().active, registered: true } }));
    select().value = 'preset:nothing-2'; select().dispatch('change');
    byText('Apply…').click();
    assert.equal(byText('Save current, then switch').disabled, true);
    assert.match(text(), /reached the limit/);
    assert.equal(byText('Switch without saving').disabled, false);
    assert.equal(byText('Save current…').disabled, true);
    assert.match(text(), /Limit of 10 saved identities reached/);
});

test('passphrases for an import are cleared as soon as the request is made', async () => {
    await mount(mkState());
    byText('Import…').click();
    await settle();
    const field = inputs()[0];
    field.value = 'right passphrase';
    byText('Import').click();
    await settle();
    assert.equal(field.value, '');
});
