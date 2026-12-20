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
const STANDARD = { ...PAYLOAD, level: 'standard', userId: 'u'.repeat(64), network: { downMbps: '25-100' }, locale: { language: 'en-US' } };
const MINIMAL = { ...PAYLOAD, level: 'minimal' };
const PAYLOADS = { standard: STANDARD, minimal: MINIMAL };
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

test('layout: two either-or options side by side, a small "No thanks" link below, then "Show the exact data"', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    assert.deepEqual(buttons().map((b) => b.textContent), ['Share full stats', 'Share minimal stats', 'No thanks', 'Show the exact data'], 'DOM order is the Tab order');
    const full = byText('Share full stats'), minimal = byText('Share minimal stats'), no = byText('No thanks');
    assert.equal(byText('Share anonymous stats'), undefined);
    assert.equal(full.style.width, minimal.style.width);
    assert.equal(full.style.background, '#fc3c44', 'the full option is the pink primary');
    assert.notEqual(minimal.style.background, '#fc3c44');
    assert.match(minimal.style.border, /rgb\(var\(--adam-ink,255 255 255\) \/ 0\.4\)/, 'the minimal option is outlined');
    // the two options share one row that wraps on narrow screens
    assert.equal(full.parentNode.parentNode, minimal.parentNode.parentNode);
    assert.match(full.parentNode.parentNode.style.flexWrap, /wrap/);
    // "Recommended" sits above the full option only
    const tags = env.document.body.querySelectorAll('span').filter((x) => x.textContent === 'Recommended');
    assert.equal(tags.length, 1);
    assert.equal(tags[0].parentNode.parentNode, full.parentNode);
    // "No thanks" is a small underlined text link, not a button-sized control, and stays readable
    assert.equal(no.getAttribute('role'), 'button');
    assert.equal(no.style.fontSize, '12px');
    assert.equal(no.style.textDecoration, 'underline');
    assert.equal(no.style.background, 'none');
    assert.match(no.style.color, /rgb\(var\(--adam-ink,255 255 255\) \/ 0\.7/);
    assert.equal(no.disabled, false);
});

test('nothing is preselected: focus starts on the dialog itself, and no decision is recorded', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const card = env.document.body.querySelector('[role=dialog]');
    assert.equal(env.document.activeElement, card);
    assert.equal(card.getAttribute('tabindex'), '-1');
    assert.equal(card.getAttribute('aria-modal'), 'true');
    for (const c of buttons()) assert.notEqual(env.document.activeElement, c);
    const heading = env.document.getElementById(card.getAttribute('aria-labelledby'));
    assert.equal(heading.textContent, 'Help improve Adam?');
    assert.deepEqual(calls.consent, []);
    assert.match(env.document.body.textContent, /Nothing is sent until you choose/);
});

test('every control is keyboard focusable with a visible focus ring', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const css = env.document.getElementById('adam-telemetry-style');
    assert.ok(css);
    assert.match(css.textContent, /\.adam-tel-focus:focus-visible\{outline:1.5px solid rgb\(var\(--adam-ink,255 255 255\) \/ 0.45\)/);
    for (const b of buttons()) {
        assert.ok(b.classList.contains('adam-tel-focus'), b.textContent);
        assert.notEqual(b.getAttribute('tabindex'), '-1', b.textContent);
    }
    // the style element is added once, however often the popup opens
    env.document.body.children.slice().forEach((c) => c.remove());
    delete env.window._adamTelemetryConsentShown;
    await mod.maybeShowTelemetryConsent();
    assert.equal(env.document.head.querySelectorAll('#adam-telemetry-style').length, 1);
});

test('Tab cycles inside the dialog in reading order, and Shift+Tab goes back', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const ov = env.document.body.children[0];
    const [full, minimal, no, link] = buttons();
    const press = (shiftKey) => ov.dispatch('keydown', { key: 'Tab', shiftKey });
    press(false); assert.equal(env.document.activeElement, full, 'from the dialog itself the first control comes first');
    press(false); assert.equal(env.document.activeElement, minimal);
    press(false); assert.equal(env.document.activeElement, no);
    press(false); assert.equal(env.document.activeElement, link);
    press(false); assert.equal(env.document.activeElement, full, 'wraps around instead of leaving the dialog');
    press(true); assert.equal(env.document.activeElement, link);
    press(true); assert.equal(env.document.activeElement, no);
    assert.deepEqual(calls.consent, [], 'moving focus decides nothing');
});

test('Enter and Space on the dialog itself decide nothing', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const ov = env.document.body.children[0];
    for (const key of ['Enter', ' ']) { ov.dispatch('keydown', { key }); ov.dispatch('keyup', { key }); }
    await tick();
    assert.deepEqual(calls.consent, []);
    assert.ok(overlay());
});

test('one click on "Share full stats" records standard at once, closes, and locks the controls while the call is in flight', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const yes = byText('Share full stats'), no = byText('No thanks'), minimal = byText('Share minimal stats');
    yes.click();
    assert.equal(yes.disabled, true);
    assert.equal(no.disabled, true);
    assert.equal(minimal.disabled, true);
    no.click(); yes.click(); minimal.click();
    await tick();
    assert.deepEqual(calls.consent, ['standard']);
    assert.equal(overlay(), undefined);
});

test('one click on "Share minimal stats" records minimal at once and closes', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    byText('Share minimal stats').click();
    await tick();
    assert.deepEqual(calls.consent, ['minimal']);
    assert.equal(overlay(), undefined);
});

test('one click on "No thanks" records false at once and closes', async () => {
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
    byText('Share full stats').click();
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

test('"Show the exact data" reveals both payloads, labelled, and hides them again', async () => {
    bridge({ available: true, needsPrompt: true, payload: STANDARD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const link = byText('Show the exact data');
    const pres = env.document.body.querySelectorAll('pre');
    assert.equal(pres.length, 2);
    assert.ok(pres.every((p) => p.parentNode.style.display === 'none'));
    link.click(); await tick();
    assert.ok(pres.every((p) => p.parentNode.style.display === 'block'));
    assert.deepEqual(JSON.parse(pres[0].textContent), MINIMAL);
    assert.deepEqual(JSON.parse(pres[1].textContent), STANDARD);
    assert.match(env.document.body.textContent, /Minimal/);
    assert.match(env.document.body.textContent, /Full/);
    assert.equal(link.textContent, 'Hide the exact data');
    link.click(); await tick();
    assert.ok(pres.every((p) => p.parentNode.style.display === 'none'));
    assert.equal(link.textContent, 'Show the exact data');
});

test('each option says, right under its button, what it sends and what it leaves out', async () => {
    bridge({ available: true, needsPrompt: true, payload: PAYLOAD, payloads: PAYLOADS });
    await mod.maybeShowTelemetryConsent();
    const caption = (btn) => env.document.getElementById(btn.getAttribute('aria-describedby'));
    const full = byText('Share full stats'), minimal = byText('Share minimal stats');
    assert.equal(caption(full).parentNode, full.parentNode, 'the caption is in the same column as its button');
    assert.equal(caption(minimal).parentNode, minimal.parentNode);
    assert.match(caption(minimal).textContent, /App version and channel, OS and distro, desktop, CPU, memory, graphics vendor, screen, Electron and Chromium versions, whether lossless is available, and a one-way device id/);
    assert.match(caption(minimal).textContent, /Leaves out: user id, connection speed, language and install type/);
    assert.match(caption(full).textContent, /Everything in Minimal, plus a one-way OS-user id, your connection-speed range.*interface language and how Adam was installed/);
    assert.match(env.document.body.textContent, /Never sent:.*Apple account.*listening history/);
    assert.match(env.document.body.textContent, /Turning it off also asks the server to delete/);
});

test('Settings: with no collector configured the row says so and offers no switch', async () => {
    bridge({ available: false, decision: null, payload: PAYLOAD });
    const wrap = await mod.buildTelemetrySection();
    assert.match(wrap.textContent, /no statistics server configured/i);
    assert.equal(wrap.querySelectorAll('button').length, 0);
});

const seg = (wrap) => Object.fromEntries(wrap.querySelectorAll('button').filter((b) => ['Off', 'Minimal', 'Full'].includes(b.textContent)).map((b) => [b.textContent, b]));
const selected = (wrap) => Object.entries(seg(wrap)).filter(([, b]) => b.style.background === '#fc3c44').map(([k]) => k);

test('Settings: the three-way choice reflects the stored level and writes the new one', async () => {
    bridge({ available: true, decision: 'granted', level: 'standard', lastPingAt: null, payload: STANDARD, payloads: PAYLOADS });
    const wrap = await mod.buildTelemetrySection();
    assert.deepEqual(selected(wrap), ['Full']);
    seg(wrap).Minimal.click(); await tick();
    assert.deepEqual(calls.consent, ['minimal']);
    assert.deepEqual(selected(wrap), ['Minimal']);
    seg(wrap).Off.click(); await tick();
    assert.deepEqual(calls.consent, ['minimal', false]);
    seg(wrap).Full.click(); await tick();
    assert.deepEqual(calls.consent, ['minimal', false, 'standard']);
    seg(wrap).Full.click(); await tick();
    assert.deepEqual(calls.consent, ['minimal', false, 'standard'], 'choosing the current level writes nothing');
});

test('Settings: minimal is shown as Minimal; a grant stored without a level counts as Full', async () => {
    bridge({ available: true, decision: 'granted', level: 'minimal', payload: MINIMAL, payloads: PAYLOADS });
    assert.deepEqual(selected(await mod.buildTelemetrySection()), ['Minimal']);
    bridge({ available: true, decision: 'granted', level: null, payload: STANDARD, payloads: PAYLOADS });
    assert.deepEqual(selected(await mod.buildTelemetrySection()), ['Full']);
});

test('Settings: declined or undecided shows Off', async () => {
    for (const decision of ['declined', null]) {
        bridge({ available: true, decision, payload: STANDARD, payloads: PAYLOADS });
        assert.deepEqual(selected(await mod.buildTelemetrySection()), ['Off'], String(decision));
    }
});

test('Settings: "Show data" shows the selected level, follows a change, and says nothing is sent when off', async () => {
    let level = 'standard';
    env.window.adamBridge = {
        getTelemetry: async () => ({ available: true, decision: level ? 'granted' : 'declined', level, lastPingAt: null, payload: PAYLOADS[level ?? 'standard'], payloads: PAYLOADS }),
        setTelemetryConsent: async (v) => { level = v === false ? null : v; return true; },
    };
    const wrap = await mod.buildTelemetrySection();
    assert.match(wrap.textContent, /Nothing sent yet at this setting/);
    const show = wrap.querySelectorAll('button').find((b) => b.textContent === 'Show data');
    const pre = wrap.querySelector('pre');
    show.click(); await tick();
    assert.equal(pre.parentNode.style.display, 'block');
    assert.equal(show.textContent, 'Hide data');
    assert.deepEqual(JSON.parse(pre.textContent), STANDARD);
    seg(wrap).Minimal.click(); await tick(); await tick();
    assert.deepEqual(JSON.parse(pre.textContent), MINIMAL);
    seg(wrap).Off.click(); await tick(); await tick();
    assert.match(pre.textContent, /Nothing is sent while statistics are off/);
    show.click(); await tick();
    assert.equal(pre.parentNode.style.display, 'none');
});

test('Settings: the last-sent line is truthful', async () => {
    bridge({ available: true, decision: 'granted', level: 'standard', lastPingAt: Date.UTC(2026, 0, 2), payload: STANDARD, payloads: PAYLOADS });
    assert.match((await mod.buildTelemetrySection()).textContent, /Last sent/);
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
