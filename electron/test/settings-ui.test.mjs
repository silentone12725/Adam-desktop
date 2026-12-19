// Settings dialog building blocks: DOM primitives, the download-template editor and the theme editors.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { installDom, tick } from './helpers/dom-stub.mjs';

const env = installDom();
const P = await import('../src/engine/settings-ui-primitives.js');
const T = await import('../src/engine/settings-templates.js');
const A = await import('../src/engine/settings-acrylic-palette.js');

let bridge;
beforeEach(() => {
    bridge = { calls: [] };
    env.window.adamBridge = new Proxy(bridge, { get: (t, name) => (name in t ? t[name] : (...a) => { t.calls.push([name, ...a]); return t.ret?.[name]; }) });
    env.document.body.children.slice().forEach((c) => c.remove());
});

// ── primitives ────────────────────────────────────────────────────────────────

test('makeSection builds a titled card and returns its body', () => {
    const { wrap, body } = P.makeSection('Display');
    assert.equal(wrap.children[0].textContent, 'Display');
    assert.equal(wrap.children[1], body);
});

test('makeRow shows the label, the optional subtitle, and the control; the last row has no divider', () => {
    const ctl = env.document.createElement('span');
    const row = P.makeRow('Zoom', ctl, 'Page zoom', false);
    assert.match(row.textContent, /Zoom/);
    assert.match(row.textContent, /Page zoom/);
    assert.ok(row.children.includes(ctl));
    assert.match(row.style.cssText, /border-bottom/);
    const last = P.makeRow('Last', ctl, null, true);
    assert.doesNotMatch(last.style.cssText, /border-bottom/);
    assert.equal(last.children[0].children.length, 1, 'no subtitle element without a subtitle');
});

test('statusVal adds a dot only when a state is given', () => {
    const hasDot = (v) => v.children.some((c) => c.tagName === 'SPAN');
    assert.equal(hasDot(P.statusVal('Ready')), false);
    const ok = P.statusVal('Ready', true), bad = P.statusVal('Down', false);
    assert.equal(ok.children[0].style.background, '#34c759');
    assert.equal(bad.children[0].style.background, '#ff3b30');
    assert.equal(ok.textContent, 'Ready');
});

test('makeBtn and makeInput set their text, type and hover state', () => {
    const b = P.makeBtn('Go');
    assert.equal(b.textContent, 'Go');
    b.onmouseenter(); assert.match(b.style.background, /0\.2/);
    b.onmouseleave(); assert.match(b.style.background, /0\.12/);
    const i = P.makeInput('password', 'Secret');
    assert.equal(i.type, 'password');
    assert.equal(i.placeholder, 'Secret');
});

test('the mini reset button runs its handler and highlights on hover', () => {
    let n = 0;
    const b = P._adamMiniBtn(() => n++, '<svg/>');
    assert.equal(b.innerHTML, '<svg/>');
    b.onclick(); assert.equal(n, 1);
    b.onmouseenter(); assert.match(b.style.background, /0\.12/);
    b.onmouseleave(); assert.match(b.style.background, /0\.06/);
});

test('the switch starts in the given state, flips on click, reports the new value, and can be set from code', () => {
    const seen = [];
    const on = P._adamIOSToggle(true, (v) => seen.push(v));
    assert.equal(on._cb.checked, true);
    assert.equal(on.style.background, '#fc3c44');
    on.click();
    assert.deepEqual(seen, [false]);
    assert.equal(on._cb.checked, false);
    assert.notEqual(on.style.background, '#fc3c44');
    on._cb.checked = 1;                      // truthy values coerce
    assert.equal(on._cb.checked, true);
    assert.equal(on.children[0].style.left, '16px');
    assert.deepEqual(seen, [false], 'setting from code must not call onChange');
    const off = P._adamIOSToggle(undefined, () => {});
    assert.equal(off._cb.checked, false);
    assert.equal(off.children[0].style.left, '2px');
});

test('colour conversion accepts hex, converts hsl, and falls back for anything else', () => {
    assert.equal(P._adamCssColorToHex('#a1B2c3'), '#a1B2c3');
    assert.equal(P._adamCssColorToHex('hsl(0, 100%, 50%)'), '#ff0000');
    assert.equal(P._adamCssColorToHex('hsla(120, 100%, 50%, 0.5)'), '#00ff00');
    assert.equal(P._adamCssColorToHex('hsl(240, 100%, 50%)'), '#0000ff');
    assert.equal(P._adamCssColorToHex('hsl(0, 0%, 100%)'), '#ffffff');
    for (const bad of ['red', '#fff', '#12345', 'rgb(1,2,3)', '']) assert.equal(P._adamCssColorToHex(bad), '#336699', bad);
});

// ── templates ─────────────────────────────────────────────────────────────────

test('template validation accepts known variables with or without a format spec, in any case', () => {
    for (const ok of ['{artist} - {title}', '{track_number:02d} - {title}', '{ARTIST}', '', 'no variables', '{album_artist}/{year} - {album}'])
        assert.equal(T._dlValidateTemplate(ok), '', ok);
});

test('template validation names every unknown variable', () => {
    assert.equal(T._dlValidateTemplate('{nope}'), 'Unknown variables: {nope}');
    assert.equal(T._dlValidateTemplate('{title} {foo} {bar:02d}'), 'Unknown variables: {foo}, {bar}');
    assert.equal(T._dlValidateTemplate('{unterminated'), '');
});

test('template rendering fills examples, keeps unknown names visible, and tolerates empty input', () => {
    assert.equal(T._dlRenderTemplate('{album_artist}/{year} - {album}'), 'Artist Name/2024 - Album Title');
    assert.equal(T._dlRenderTemplate('{Title}'), 'Song Title', 'lookup falls back to lower case');
    assert.equal(T._dlRenderTemplate('{mystery}'), '{mystery}');
    assert.equal(T._dlRenderTemplate(''), '');
    assert.equal(T._dlRenderTemplate(undefined), '');
});

test('a zero-padded track number previews padded, as the engine renders it', () => {
    assert.equal(T._dlRenderTemplate('{track_number:02d} - {title}'), '01 - Song Title');
    assert.equal(T._dlRenderTemplate('{track:02d}'), '01');
    assert.equal(T._dlRenderTemplate('{disc_number:02d}'), '01');
    assert.equal(T._dlRenderTemplate('{Track_Number:02d}'), '01', 'variable names are case-insensitive');
    assert.equal(T._dlRenderTemplate('{track_number:03d}'), '001');
    assert.equal(T._dlRenderTemplate('{track_number:2d}'), ' 1', 'a width without the zero flag pads with spaces, as Go does');
    assert.equal(T._dlRenderTemplate('{track_number:d}'), '1');
});

test('an unsupported format spec falls back to the plain number, and other variables ignore a spec', () => {
    assert.equal(T._dlRenderTemplate('{track_number:x}'), '1');
    assert.equal(T._dlRenderTemplate('{track_number:%[9]d}'), '1');
    assert.equal(T._dlRenderTemplate('{track_number:123d}'), '1', 'wider than two digits is refused by the engine');
    assert.equal(T._dlRenderTemplate('{title:02d}'), 'Song Title');
    assert.equal(T._dlRenderTemplate('{track_number}'), '1');
});

test('every variable the validator knows renders to something or stays visible, never throws', () => {
    for (const v of T._DL_KNOWN_VARS) assert.equal(typeof T._dlRenderTemplate(`{${v}}`), 'string');
});

test('the dropdown shows the saved option, selects on mousedown, reports it, and closes', () => {
    const opts = [{ value: 'a', label: 'Alpha' }, { value: 'b', label: 'Beta' }];
    const saved = [];
    const dd = T._dlDropdown(opts, 'a', (v) => saved.push(v));
    const [btn, menu] = dd.wrap.children;
    assert.equal(btn.children[0].textContent, 'Alpha');
    btn.click();
    assert.equal(menu.style.display, 'block');
    const items = menu.children;
    assert.ok(items[0].classList.contains('selected'));
    items[1].dispatch('mousedown');
    assert.deepEqual(saved, ['b']);
    assert.equal(dd.getValue(), 'b');
    assert.equal(btn.children[0].textContent, 'Beta');
    assert.equal(menu.style.display, 'none');
    dd.setValue('a');
    assert.equal(dd.getValue(), 'a');
    assert.deepEqual(saved, ['b'], 'setValue from code does not save');
});

test('an unknown saved dropdown value is shown as-is', () => {
    const dd = T._dlDropdown([{ value: 'a', label: 'Alpha' }], 'zzz', () => {});
    assert.equal(dd.wrap.children[0].children[0].textContent, 'zzz');
});

const PRESETS = [{ value: '{artist} - {title}', label: 'Default' }, { value: '{title}', label: 'Title only' }];
function makeRowFor(saved, key = 'dl-song-template') {
    let previews = 0;
    const row = T._adamMakeTemplateRow('Song', PRESETS, saved, key, '.m4a', {}, () => previews++);
    return { row, previews: () => previews };
}

test('template row: a preset value starts in dropdown mode with an example and no Reset', () => {
    const { row } = makeRowFor('{artist} - {title}');
    const [top, custom, example] = row.children;
    assert.equal(example.textContent, 'Artist Name - Song Title.m4a');
    assert.equal(custom.style.display, 'none');
    const reset = top.children.find((c) => c.textContent === 'Reset');
    assert.equal(reset.style.display, 'none', 'default selected: nothing to reset');
    assert.ok(!bridge.calls.some((c) => c[0] === 'setTweak'), 'drawing the row writes nothing back');
});

test('template row: a non-preset value starts in custom mode, validated', () => {
    const { row } = makeRowFor('{album} {title}');
    const [, custom] = row.children;
    assert.equal(custom.style.display, 'block');
    assert.match(custom.children[1].textContent, /Valid/);
});

test('opening Settings keeps a saved custom template and writes nothing back', () => {
    const { row, previews } = makeRowFor('{album} {title}');
    assert.equal(row.children[1].children[0].value, '{album} {title}');
    assert.ok(!bridge.calls.some((c) => c[0] === 'setTweak'), 'nothing is saved just by drawing the row');
    assert.equal(row.children[2].textContent, 'Album Title Song Title.m4a', 'the example still reflects the saved template');
    assert.match(row.children[1].children[1].textContent, /Valid/);
    assert.ok(previews() >= 1, 'the combined preview is still refreshed');
});

test('switching Custom on or off by hand still saves', () => {
    const { row } = makeRowFor('{album} {title}');
    const toggle = row.children[0].children[1].children[0];
    toggle.click ? toggle.click() : toggle.dispatchEvent?.({ type: 'click' });
    assert.ok(bridge.calls.some((c) => c[0] === 'setTweak' && c[1] === 'dl-song-template' && c[2] !== '{album} {title}'),
        'turning Custom off saves the dropdown value');
});

test('template row: typing an invalid template shows the error, clears the example, and saves nothing new', () => {
    const { row } = makeRowFor('{album} {title}');
    const [, custom, example] = row.children;
    const input = custom.children[0];
    const before = bridge.calls.length;
    input.value = '{wat}';
    input.oninput();
    assert.match(custom.children[1].textContent, /Unknown variables: \{wat\}/);
    assert.equal(example.textContent, '');
    assert.equal(bridge.calls.length, before);
    input.onblur();
    assert.match(input.style.borderColor, /255,69,58/);
    input.value = '{title}';
    input.oninput();
    assert.match(custom.children[1].textContent, /Valid/);
    assert.deepEqual(bridge.calls.at(-1), ['setTweak', 'dl-song-template', '{title}']);
});

test('template row: an empty custom value is accepted, saved empty, and shows no example', () => {
    const { row } = makeRowFor('{album} {title}');
    const [, custom, example] = row.children;
    custom.children[0].value = '';
    custom.children[0].oninput();
    assert.equal(custom.children[1].textContent, '');
    assert.equal(example.textContent, '');
    assert.deepEqual(bridge.calls.at(-1), ['setTweak', 'dl-song-template', '']);
});

test('template row: switching Custom off returns to the dropdown value; Reset restores the first preset', () => {
    const { row, previews } = makeRowFor('{title}');
    const [top, custom] = row.children;
    const [ddWrap, label, reset] = top.children;
    assert.equal(reset.style.display, 'inline-block', 'non-default preset: Reset offered');
    const toggle = label.children[0];
    toggle.click();                         // on
    assert.equal(custom.style.display, 'block');
    assert.equal(ddWrap.style.display, 'none');
    toggle.click();                         // off
    assert.equal(ddWrap.style.display, 'inline-block');
    reset.onclick();
    assert.deepEqual(bridge.calls.at(-1).slice(0, 3), ['setTweak', 'dl-song-template', '{artist} - {title}']);
    assert.equal(reset.style.display, 'none');
    assert.ok(previews() >= 2);
});

test('template row: album templates get the album placeholder', () => {
    const { row } = makeRowFor('{album} {title}', 'dl-album-folder');
    assert.equal(row.children[1].children[0].placeholder, '{album_artist}/{year} - {album}');
    assert.equal(makeRowFor('{album} {title}').row.children[1].children[0].placeholder, '{track_number:02d} - {title}');
});

// ── acrylic + palette editors ──────────────────────────────────────────────────

const ACRYLIC = { theme: 'dark', tintColor: '#112233', blurRadius: 0.5, saturation: 1, noise: 0.02, tintOpacity: 0.3, lumOpacity: 0.7,
    defaults: { theme: 'system', tintColor: '#000000', blurRadius: 0.4, saturation: 1.2, noise: 0.01, tintOpacity: 0.1, lumOpacity: 0.5 } };

test('acrylic controls render seven rows plus Reset, with the values formatted', () => {
    const c = env.document.createElement('div');
    A._adamRenderAcrylicControls(c, ACRYLIC);
    assert.equal(c.children.length, 8);
    const text = c.textContent;
    assert.match(text, /Blur radius/);
    assert.match(text, /\d+\.\d px/);
    assert.match(text, /1\.00×/);
    assert.match(text, /2\.0%/);
});

test('acrylic: changing a control sends only that patch; re-rendering replaces the old content', () => {
    const c = env.document.createElement('div');
    A._adamRenderAcrylicControls(c, ACRYLIC);
    A._adamRenderAcrylicControls(c, ACRYLIC);
    assert.equal(c.children.length, 8);
    const select = c.querySelector('.adam-themed-select');
    select.value = 'light'; select.onchange();
    assert.deepEqual(bridge.calls.at(-1), ['setAcrylic', { theme: 'light' }]);
    const slider = c.querySelectorAll('input').find((i) => i.type === 'range');
    slider.value = '0.8'; slider.oninput();
    assert.deepEqual(bridge.calls.at(-1), ['setAcrylic', { blurRadius: 0.8 }]);
    const color = c.querySelectorAll('input').find((i) => i.type === 'color');
    color.value = '#abcdef'; color.oninput();
    assert.deepEqual(bridge.calls.at(-1), ['setAcrylic', { tintColor: '#abcdef' }]);
});

test('acrylic: Reset sends the defaults and refreshes every control from the reply; a null reply changes nothing', async () => {
    const c = env.document.createElement('div');
    A._adamRenderAcrylicControls(c, ACRYLIC);
    const reset = c.children.at(-1);
    bridge.ret = { setAcrylic: null };
    await reset.onclick();
    const select = c.querySelector('.adam-themed-select');
    assert.equal(select.value, 'dark', 'unchanged after a null reply');
    bridge.ret = { setAcrylic: ACRYLIC.defaults };
    await reset.onclick();
    assert.equal(select.value, 'system');
    assert.deepEqual(bridge.calls.at(-1), ['setAcrylic', ACRYLIC.defaults]);
    assert.equal(c.querySelectorAll('input').find((i) => i.type === 'color').value, '#000000');
});

const PAL = { bgColor: '#000000', accent: '#fc3c44', navBg: '#303030', navBorder: 'hsl(0, 0%, 100%)', accentActive: '#ff0000' };
function palette(extra = {}) {
    const c = env.document.createElement('div');
    const st = { curPalette: { ...PAL }, thPresets: [{ name: 'Apple Music', builtin: true, palette: PAL }, { name: 'Mine', palette: { ...PAL, accent: '#00ff00' } }], ...extra };
    A._adamRenderPaletteEditor(c, { defaultPalette: PAL }, st, '<svg>x</svg>');
    return { c, st };
}

test('palette editor: five swatches, converts hsl to hex for the picker, picking writes through', () => {
    const { c, st } = palette();
    const pickers = c.querySelectorAll('input').filter((i) => i.type === 'color');
    assert.equal(pickers.length, 5);
    assert.equal(pickers[3].value, '#ffffff');
    pickers[1].value = '#123456'; pickers[1].oninput();
    assert.deepEqual(bridge.calls.at(-1), ['setThemePalette', 'accent', '#123456']);
    assert.equal(st.curPalette.accent, '#123456');
});

test('palette editor: falls back to the default palette, and to grey when a key is missing', () => {
    const c = env.document.createElement('div');
    A._adamRenderPaletteEditor(c, { defaultPalette: { accent: '#fc3c44' } }, { thPresets: [] }, '');
    const pickers = c.querySelectorAll('input').filter((i) => i.type === 'color');
    assert.equal(pickers[1].value, '#fc3c44');
    assert.equal(pickers[0].value, '#336699');
});

test('palette editor: builtin presets cannot be deleted, saved ones can, and an empty list says so', () => {
    const { c, st } = palette();
    const chips = c.querySelectorAll('div').filter((d) => d.style.borderRadius === '20px');
    assert.equal(chips.length, 2);
    assert.equal(chips[0].querySelectorAll('button').length, 0);
    chips[1].querySelector('button').click();
    assert.deepEqual(st.thPresets.map((p) => p.name), ['Apple Music']);
    assert.deepEqual(bridge.calls.at(-1), ['deleteThemePreset', 'Mine']);
    chips[1].querySelector('button').remove();
    const e = palette({ thPresets: [] });
    assert.match(e.c.textContent, /No saved presets/);
});

test('palette editor: clicking a preset applies it and redraws with its colours', () => {
    const { c, st } = palette();
    const span = c.querySelectorAll('span').find((s) => s.textContent === 'Mine');
    span.onclick();
    assert.deepEqual(bridge.calls.at(-1), ['applyThemePreset', 'Mine']);
    assert.equal(st.curPalette.accent, '#00ff00');
    assert.equal(c.querySelectorAll('input').filter((i) => i.type === 'color')[1].value, '#00ff00');
});

test('palette editor: saving needs a name, keeps builtins, replaces the saved list, and Enter submits', async () => {
    const { c, st } = palette();
    const btns = c.querySelectorAll('button');
    const save = btns.find((b) => b.textContent === 'Save preset');
    const name = c.querySelectorAll('input').find((i) => i.type === 'text');
    const confirm = btns.find((b) => b.textContent === '✓');
    assert.equal(name.style.display, 'none');
    save.click();
    assert.equal(name.style.display, 'inline-block');
    name.value = '  '; name.dispatch('input');
    assert.equal(confirm.style.display, 'none', 'blank name cannot be confirmed');
    await confirm.onclick();
    assert.ok(!bridge.calls.some((x) => x[0] === 'saveThemePreset'));
    name.value = 'New one'; name.dispatch('input');
    assert.equal(confirm.style.display, 'inline-block');
    bridge.ret = { saveThemePreset: [{ name: 'New one', palette: PAL }] };
    name.dispatch('keydown', { key: 'Enter' });
    await tick();
    assert.deepEqual(bridge.calls.at(-1), ['saveThemePreset', 'New one']);
    assert.deepEqual(st.thPresets.map((p) => p.name), ['Apple Music', 'New one']);
    assert.equal(name.style.display, 'none');
});

test('palette editor: Escape hides the name box, Import replaces a same-named preset, Export asks for "current"', async () => {
    const { c, st } = palette();
    const btns = c.querySelectorAll('button');
    const name = c.querySelectorAll('input').find((i) => i.type === 'text');
    btns.find((b) => b.textContent === 'Save preset').click();
    name.dispatch('keydown', { key: 'Escape' });
    assert.equal(name.style.display, 'none');
    bridge.ret = { importThemePreset: { name: 'Mine', palette: { ...PAL, accent: '#0000ff' } } };
    await btns.find((b) => b.textContent === 'Import').onclick();
    assert.equal(st.thPresets.filter((p) => p.name === 'Mine').length, 1);
    assert.equal(st.thPresets.find((p) => p.name === 'Mine').palette.accent, '#0000ff');
    await btns.find((b) => b.textContent === 'Export').onclick();
    assert.deepEqual(bridge.calls.at(-1), ['exportThemePreset', 'current']);
    bridge.ret = { importThemePreset: null };
    const n = st.thPresets.length;
    await btns.find((b) => b.textContent === 'Import').onclick();
    assert.equal(st.thPresets.length, n);
});

test('palette editor: Reset to Apple Music redraws from the returned palette, and ignores a null reply', async () => {
    const { c, st } = palette();
    const reset = c.querySelectorAll('button').find((b) => b.textContent === 'Reset to Apple Music');
    bridge.ret = { resetThemePalette: null };
    await reset.onclick();
    assert.equal(st.curPalette.accent, '#fc3c44');
    bridge.ret = { resetThemePalette: { ...PAL, accent: '#abcdef' } };
    await reset.onclick();
    assert.equal(st.curPalette.accent, '#abcdef');
    assert.equal(c.querySelectorAll('input').filter((i) => i.type === 'color')[1].value, '#abcdef');
});
