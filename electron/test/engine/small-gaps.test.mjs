// MP4 field extraction, loudness boxes, settings tab keys, the template editor's controls, the themed dropdown and
// the netstat / ss / port helpers.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import childProcess from 'node:child_process';
import net from 'node:net';
import { syncBuiltinESMExports } from 'node:module';
import { createDom, setGlobals } from '../helpers/rich-dom.mjs';
import { mp4ParseBoxes } from '../../src/engine/mp4parse.js';
import { _scFindBox, _scParseLoudnessBase } from '../../src/engine/soundcheck-mp4.js';
import { listeningPid, isPortFree } from '../../platform.mjs';

const document = createDom();
setGlobals({ document, window: { addEventListener() {} } });
const { mountTabs } = await import('../../src/engine/settings-tabs.js');
const { _adamMakeTemplateRow, _dlSubhead } = await import('../../src/engine/settings-templates.js');
const { makeThemedSelect } = await import('../../src/engine/themed-select.js');

function box(type, body) {
    const b = new Uint8Array(8 + body.length);
    new DataView(b.buffer).setUint32(0, b.length);
    b.set([...type].map((c) => c.charCodeAt(0)), 4);
    b.set(body, 8);
    return b;
}
const bytes = (len, set) => { const a = new Uint8Array(len); for (const [at, v] of Object.entries(set)) a.set(v, Number(at)); return a; };
const chars = (s) => [...s].map((c) => c.charCodeAt(0));

test('brand, handler, sample entry, scheme and media data fields are read at their offsets', () => {
    // Offsets are relative to the box start; box() adds the 8-byte header, so bodies are shifted by 8.
    const parse = (type, body) => mp4ParseBoxes(box(type, body))[0];
    assert.equal(parse('ftyp', chars('M4A ')).majorBrand, 'M4A ');
    assert.equal(parse('hdlr', bytes(12, { 8: chars('soun') })).handler, 'soun');
    const a = parse('enca', bytes(28, { 16: [0, 2], 24: [0xbb, 0x80] }));
    assert.deepEqual([a.channels, a.sampleRate, a.isEncrypted], [2, 48000, true]);
    assert.equal(parse('mp4a', bytes(28, {})).isEncrypted, false);
    assert.equal(parse('schm', bytes(8, { 4: chars('cbcs') })).schemeType, 'cbcs');
    assert.equal(parse('mdat', Uint8Array.from([1, 255])).hex32, '01 ff');
});

test('loudness is read from a versioned box, and truncated or method-less boxes give NaN', () => {
    const dv = (a) => new DataView(Uint8Array.from(a).buffer);
    const parse = (a) => _scParseLoudnessBase(dv(a), 0, a.length);
    // version 0: flags, peaks(3), count, (method, value, reliability)
    assert.equal(parse([0, 0, 0, 0, 0, 0, 0, 1, 1, 231, 0]), 0);
    // version 2: an entry count and a set id before the peaks
    assert.equal(parse([2, 0, 0, 0, 1, 7, 0, 0, 0, 2, 9, 1, 0, 2, 135, 0]), 135 / 4 - 57.75);
    assert.ok(Number.isNaN(parse([0, 0, 0])));
    assert.ok(Number.isNaN(parse([0, 0, 0, 0, 0, 0, 0])), 'ends before the measurement count');
    // a box claiming a 64-bit size that does not fit
    assert.equal(_scFindBox(dv([0, 0, 0, 1, 97, 98, 99, 100]), 0, 8, 'abcd'), null);
    const large = [0, 0, 0, 1, ...chars('tlou'), 0, 0, 0, 0, 0, 0, 0, 16];
    assert.deepEqual(_scFindBox(dv(large), 0, 16, 'tlou'), { start: 16, end: 16 });
});

test('arrow keys move between settings tabs, and only the chosen page is attached', () => {
    const host = document.createElement('div'), chosen = [];
    const el = () => document.createElement('p');
    const pages = [{ id: 'a', label: 'A', nodes: [el()] }, { id: 'b', label: 'B', nodes: [el()] }];
    mountTabs(document, host, pages, { onSelect: (id) => chosen.push(id) });
    const [a, b] = host.querySelectorAll('button');
    b.onmouseenter(); assert.match(b.style.background, /0\.1/);
    b.onmouseleave(); assert.equal(b.style.background, 'transparent');
    a.onmouseenter(); a.onmouseleave();
    let prevented = 0;
    const key = (btn, k) => btn.onkeydown({ key: k, preventDefault: () => prevented++ });
    key(a, 'ArrowRight'); key(b, 'ArrowRight'); key(a, 'ArrowLeft'); key(a, 'x');
    assert.equal(prevented, 3);
    assert.deepEqual(chosen.slice(-3), ['b', 'a', 'b']);
});

test('the template row saves a preset or a custom template and Reset restores the default', () => {
    const saved = [];
    window.adamBridge = { setTweak: (k, v) => saved.push([k, v]) };
    let previews = 0;
    const presets = [{ label: 'One', value: '{title}' }, { label: 'Two', value: '{artist}' }];
    const prefs = {};
    const row = _adamMakeTemplateRow('Name', presets, '{album}', 'k', '.m4a', prefs, () => previews++);
    assert.equal(_dlSubhead('x').textContent, 'x');
    const reset = row.querySelectorAll('button').find((b) => b.textContent === 'Reset');
    reset.onmouseenter(); reset.onmouseleave();
    reset.click();
    assert.ok(saved.some(([k]) => k === 'k'), 'reset saves the default');
    assert.equal(saved.at(-1)[1], '{title}');
    const items = row.querySelectorAll('.adam-qdrop-item');
    assert.ok(items.length >= 2, 'the preset list is drawn');
    { items[1].dispatch('mousedown'); assert.equal(saved.at(-1)[1], '{artist}'); assert.ok(previews > 0); }
});

test('the themed dropdown opens one menu at a time, picks by mouse, and ignores clicks while disabled', () => {
    let picked = [];
    const sel = makeThemedSelect(document, { placeholder: 'Pick', onChange: (v) => picked.push(v) });
    let changes = 0; sel.onchange = () => changes++;
    sel.addOption('1', 'One', 'G'); sel.addOption('2', 'Two', 'G');
    document.body.appendChild(sel);
    const [btn, menu] = sel.children;
    btn.dispatch('click');
    assert.equal(menu.style.display, 'block');
    btn.dispatch('click');
    assert.equal(menu.style.display, 'none');
    btn.dispatch('click');
    menu.querySelectorAll('.adam-qdrop-item')[1].dispatch('mousedown');
    assert.deepEqual([sel.value, changes, picked], ['2', 1, ['2']]);
    menu.querySelectorAll('.adam-qdrop-item')[1].dispatch('mousedown');
    assert.equal(changes, 1, 'choosing the current value changes nothing');
    sel.disabled = true;
    assert.equal(sel.disabled, true);
    btn.dispatch('click');
    assert.equal(menu.style.display, 'none');
    sel.disabled = false;
    sel.clear();
    assert.match(sel.textContent, /Pick/);
});

test('the listening pid comes from netstat or ss, and a taken port is not free', async (t) => {
    let fail = false;
    t.mock.method(childProcess, 'execFile', (cmd, a, o, cb) => cb(fail ? new Error('x') : null,
        cmd === 'netstat' ? '  TCP    127.0.0.1:20025   0.0.0.0:0   LISTENING   77\r\n' : 'LISTEN users:(("engine",pid=88,fd=3))'));
    syncBuiltinESMExports();
    t.after(() => { t.mock.restoreAll(); syncBuiltinESMExports(); });
    assert.equal(await listeningPid(20025, 'win32'), 77);
    assert.equal(await listeningPid(20025, 'linux'), 88);
    fail = true;
    assert.equal(await listeningPid(20025, 'linux'), 0);
    const server = net.createServer();
    await new Promise((r) => server.listen(0, '127.0.0.1', r));
    const { port } = server.address();
    assert.equal(await isPortFree(port), false);
    await new Promise((r) => server.close(r));
    assert.equal(await isPortFree(port), true);
});

test('the Dolby Atmos label is named for screen readers and sizes with the text', async () => {
    const { dolbyAtmosLabel } = await import('../../src/engine/dolby-badge.js');
    assert.match(dolbyAtmosLabel(), /aria-label="Dolby Atmos"[^>]*[^<]*font-size:13px/);
    assert.match(dolbyAtmosLabel(20), /width="22" height="15\.6"/);
});
