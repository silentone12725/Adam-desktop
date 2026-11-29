// The first-use consent popup and the Settings → Privacy section, against a fake adamBridge and a tiny DOM.
import { test, mock, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { installDom, tick } from './helpers/dom-stub.mjs';

const env = installDom();
mock.timers.enable({ apis: ['setTimeout'] });
const mod = await import('../src/engine/telemetry-ui.js');
// The module schedules its own first check 6 s after load; capture that before anything else runs.
const scheduledAt = 6000;

const PAYLOAD = { schema: 1, os: { platform: 'linux' }, app: { version: '1.5.0' } };
let calls;
function bridge(info, { consentRejects = false, describeRejects = false } = {}) {
    calls = { get: 0, consent: [] };
    env.window.adamBridge = {
        getTelemetry: async () => { calls.get++; if (describeRejects) throw new Error('ipc'); return info; },
        setTelemetryConsent: async (v) => { calls.consent.push(v); if (consentRejects) throw new Error('ipc'); return true; },
    };
}
const overlay = () => env.document.body.children.find((c) => c.getAttribute('role') === 'dialog' || c.children.some((k) => k.getAttribute?.('role') === 'dialog'));
const buttons = () => env.document.body.querySelectorAll('button');
const byText = (t) => buttons().find((b) => b.textContent === t);

beforeEach(() => {
    env.document.body.children.slice().forEach((c) => c.remove());
    delete env.window._adamTelemetryConsentShown;
});

test('the popup is shown only when the main process says a decision is needed', async () => {
    bridge({ available: true, needsPrompt: false, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    assert.equal(overlay(), undefined);
    bridge({ available: false, needsPrompt: false, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    assert.equal(overlay(), undefined);
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    assert.ok(overlay());
});

test('nothing is shown, and nothing throws, when the bridge is missing or fails', async () => {
    delete env.window.adamBridge;
    await mod.maybeShowTelemetryConsent();
    assert.equal(overlay(), undefined);
    bridge(null, { describeRejects: true });
    await mod.maybeShowTelemetryConsent();
    assert.equal(overlay(), undefined);
});

test('both choices are equal buttons, nothing is preselected, and focus starts on "No thanks"', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    const no = byText('No thanks'), yes = byText('Share anonymous stats');
    assert.ok(no && yes);
    assert.equal(env.document.activeElement, no);
    assert.deepEqual(calls.consent, []);
    assert.match(env.document.body.textContent, /off until you choose/i);
});

test('"Share" records true once and closes; the buttons lock while the call is in flight', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    const yes = byText('Share anonymous stats'), no = byText('No thanks');
    yes.click();
    assert.equal(yes.disabled, true);
    assert.equal(no.disabled, true);
    no.click(); yes.click();
    await tick();
    assert.deepEqual(calls.consent, [true]);
    assert.equal(overlay(), undefined);
});

test('"No thanks" records false and closes', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    byText('No thanks').click();
    await tick();
    assert.deepEqual(calls.consent, [false]);
    assert.equal(overlay(), undefined);
});

test('the popup still closes if saving the decision fails', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD }, { consentRejects: true });
    await mod.maybeShowTelemetryConsent();
    byText('Share anonymous stats').click();
    await tick();
    assert.equal(overlay(), undefined);
});

test('Escape and a click outside the card decide nothing', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    const ov = env.document.body.children[0];
    env.document.dispatch('keydown', { key: 'Escape' });
    ov.dispatch('keydown', { key: 'Escape' });
    ov.dispatch('click');
    await tick();
    assert.deepEqual(calls.consent, []);
    assert.ok(overlay());
});

test('it is shown once per page when asked again after the first one opened', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    await mod.maybeShowTelemetryConsent();
    assert.equal(env.document.body.children.length, 1);
});

test('overlapping calls open a single popup', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await Promise.all([mod.maybeShowTelemetryConsent(), mod.maybeShowTelemetryConsent(), mod.maybeShowTelemetryConsent()]);
    assert.equal(env.document.body.children.length, 1);
    assert.equal(calls.get, 1, 'the later calls return at once without asking again');
});

test('a failed lookup releases the claim so a later call can still prompt', async () => {
    bridge(null, { describeRejects: true });
    await mod.maybeShowTelemetryConsent();
    assert.equal(env.document.body.children.length, 0);
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    assert.equal(env.document.body.children.length, 1);
});

test('when no prompt is needed the claim is released and nothing is shown', async () => {
    bridge({ available: true, needsPrompt: false, decision: 'declined', payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    assert.equal(env.document.body.children.length, 0);
    assert.equal(env.window._adamTelemetryConsentShown, false);
    await mod.maybeShowTelemetryConsent();
    assert.equal(calls.get, 2, 'asked again, still nothing shown');
    assert.equal(env.document.body.children.length, 0);
});

test('"Show the exact data" reveals the payload and hides it again', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    const link = byText('Show the exact data');
    const pre = env.document.body.querySelector('pre');
    assert.equal(pre.style.display, 'none');
    link.click(); await tick();
    assert.equal(pre.style.display, 'block');
    assert.deepEqual(JSON.parse(pre.textContent), PAYLOAD);
    assert.equal(link.textContent, 'Hide the exact data');
    link.click(); await tick();
    assert.equal(pre.style.display, 'none');
    assert.equal(link.textContent, 'Show the exact data');
});

test('the consent text lists the data and what is never sent', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    await mod.maybeShowTelemetryConsent();
    const text = env.document.body.textContent;
    assert.match(text, /hash/i);
    assert.match(text, /Never sent:.*Apple account.*listening history/);
});

test('Settings: with no collector configured the row says so and offers no switch', async () => {
    bridge({ available: false, decision: null, payload: PAYLOAD });
    const wrap = await mod.buildTelemetrySection();
    assert.match(wrap.textContent, /no statistics server configured/i);
    assert.equal(wrap.querySelectorAll('button').length, 0);
});

test('Settings: the switch reflects the stored decision and writes the new one', async () => {
    bridge({ available: true, decision: 'granted', lastPingAt: null, payload: PAYLOAD });
    const wrap = await mod.buildTelemetrySection();
    const toggle = wrap.querySelectorAll('div').find((d) => d.style.cursor === 'pointer' && d.style.width === '34px');
    assert.equal(toggle.style.background, '#fc3c44', 'on when granted');
    toggle.click(); await tick();
    assert.deepEqual(calls.consent, [false]);
    assert.notEqual(toggle.style.background, '#fc3c44');
    toggle.click(); await tick();
    assert.deepEqual(calls.consent, [false, true]);
});

test('Settings: declined or undecided shows the switch off', async () => {
    for (const decision of ['declined', null]) {
        bridge({ available: true, decision, payload: PAYLOAD });
        const wrap = await mod.buildTelemetrySection();
        const toggle = wrap.querySelectorAll('div').find((d) => d.style.width === '34px');
        assert.notEqual(toggle.style.background, '#fc3c44', String(decision));
    }
});

test('Settings: "Show data" toggles the payload and the last-sent line is truthful', async () => {
    bridge({ available: true, decision: 'granted', lastPingAt: null, payload: PAYLOAD });
    let wrap = await mod.buildTelemetrySection();
    assert.match(wrap.textContent, /Nothing has been sent yet/);
    const show = wrap.querySelectorAll('button').find((b) => b.textContent === 'Show data');
    const pre = wrap.querySelector('pre');
    show.click(); await tick();
    assert.equal(pre.style.display, 'block');
    assert.equal(show.textContent, 'Hide data');
    assert.deepEqual(JSON.parse(pre.textContent), PAYLOAD);
    show.click(); await tick();
    assert.equal(pre.style.display, 'none');

    bridge({ available: true, decision: 'granted', lastPingAt: Date.UTC(2026, 0, 2), payload: PAYLOAD });
    wrap = await mod.buildTelemetrySection();
    assert.match(wrap.textContent, /Last sent/);
});

test('the module checks for the popup 6 s after load, not sooner', async () => {
    // The import above registered one timer; a fresh bridge proves the check runs then and not before.
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD });
    mock.timers.tick(scheduledAt - 1);
    await tick();
    assert.equal(calls.get, 0);
    mock.timers.tick(1);
    await tick(); await tick();
    assert.ok(calls.get >= 1);
    assert.ok(overlay());
});
