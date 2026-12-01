// Pure helpers inside main.mjs (it cannot be imported: it starts Electron). As in ipc-hardening.test.mjs, each
// function's real source is extracted by name and run in a sandbox with only the stubs it needs.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import vm from 'node:vm';
import { isSafeColor } from '../theme-presets.mjs';

const MAIN = readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'main.mjs'), 'utf8');

function extractFn(name) {
    const m = new RegExp('function\\s+' + name + '\\s*\\(').exec(MAIN);
    assert.ok(m, `function ${name} not found in main.mjs`);
    const open = MAIN.indexOf('{', m.index);
    let depth = 0;
    for (let j = open; j < MAIN.length; j++) {
        if (MAIN[j] === '{') depth++;
        else if (MAIN[j] === '}' && --depth === 0) return MAIN.slice(m.index, j + 1);
    }
    assert.fail(`unbalanced braces in ${name}`);
}
function extractConst(name) {
    const m = new RegExp('const\\s+' + name + '\\s*=').exec(MAIN);
    assert.ok(m, `const ${name} not found in main.mjs`);
    let end = MAIN.indexOf(';\n', m.index);
    return MAIN.slice(m.index, end + 1) + '\n';
}
function load({ fns = [], consts = [], globals = {} }) {
    const ctx = { URL, JSON, String, Number, Set, Object, RegExp, Array, parseInt, Date, ...globals };
    vm.createContext(ctx);
    // Top-level `function`/`const` are not properties of the context: export them explicitly.
    const code = consts.map(extractConst).join('') + fns.map(extractFn).join('\n') +
        `\n;globalThis.__api = { ${fns.join(', ')} };`;
    vm.runInContext(code, ctx);
    return ctx.__api;
}

// ── _withAlpha ───────────────────────────────────────────────────────────────

test('_withAlpha rewrites hsl/hsla and 6-digit hex colours and leaves everything else untouched', () => {
    const { _withAlpha } = load({ fns: ['_withAlpha'] });
    assert.equal(_withAlpha('hsl(358, 87%, 60%)', 0.5), 'hsla(358, 87%, 60%, 0.5)');
    assert.equal(_withAlpha('hsla(358, 87%, 60%, 0.28)', 0.1), 'hsla(358, 87%, 60%, 0.1)');
    assert.equal(_withAlpha('#fc3c44', 0.25), 'rgba(252,60,68,0.25)');
    assert.equal(_withAlpha('#FC3C44', 1), 'rgba(252,60,68,1)');
    assert.equal(_withAlpha('#fc3', 0.5), '#fc3', '3-digit hex is returned as is');
    assert.equal(_withAlpha('red', 0.5), 'red');
    assert.equal(_withAlpha('hsl(1, 2%)', 0.5), 'hsl(1, 2%)', 'too few components: unchanged');
});

test('_withAlpha returns an empty string for non-strings', () => {
    const { _withAlpha } = load({ fns: ['_withAlpha'] });
    for (const v of [null, undefined, '', 0, 5, {}, []]) assert.equal(_withAlpha(v, 0.5), '');
});

// ── pageLogLevel ─────────────────────────────────────────────────────────────

test('pageLogLevel maps Chromium numeric levels and passes string levels through', () => {
    const { pageLogLevel } = load({ fns: ['pageLogLevel'], consts: ['PAGE_LEVELS'] });
    assert.deepEqual([0, 1, 2, 3].map((l) => pageLogLevel({ level: l })), ['verbose', 'info', 'warning', 'error']);
    assert.equal(pageLogLevel({ level: 9 }), 'info', 'an out-of-range level is plain info');
    assert.equal(pageLogLevel({ level: 'error' }), 'error');
    assert.equal(pageLogLevel({ level: '' }), 'info');
    assert.equal(pageLogLevel({}), 'info');
});

// ── buildTweakCSS ────────────────────────────────────────────────────────────

test('buildTweakCSS hides upsell and the preview badge by default and Radio only on request', () => {
    const { buildTweakCSS } = load({ fns: ['buildTweakCSS'] });
    const def = buildTweakCSS({});
    assert.match(def, /cwc-upsell-banner/);
    assert.match(def, /preview-badge/);
    assert.doesNotMatch(def, /navigation-item__radio/);
    const off = buildTweakCSS({ hideUpsell: false, hidePreviewBadge: false });
    assert.equal(off.trim(), '');
    assert.match(buildTweakCSS({ hideRadio: true }), /navigation-item__radio\{display:none!important\}/);
});

test('buildTweakCSS output never contains page-supplied text', () => {
    const { buildTweakCSS } = load({ fns: ['buildTweakCSS'] });
    const css = buildTweakCSS({ hideUpsell: '</style><script>x</script>', hideRadio: 'body{}' });
    assert.doesNotMatch(css, /script|body\{/);
});

// ── _paletteEntryOk ──────────────────────────────────────────────────────────

test('_paletteEntryOk accepts palette keys with colour-shaped values and refuses CSS-breaking text', () => {
    const { _paletteEntryOk } = load({ fns: ['_paletteEntryOk'], consts: ['_PALETTE_KEYS'], globals: { isSafeColor } });
    for (const [k, v] of [['accent', '#fc3c44'], ['bgColor', 'rgb(0,0,0)'], ['accentActive', 'hsla(358, 87%, 60%, 0.28)'], ['navBg', '#303030'], ['appearance', 'dark']]) assert.equal(_paletteEntryOk(k, v), true, `${k}=${v}`);
    for (const v of ['red;} body{display:none', '"x"', 'a'.repeat(101), '', "'", 'x\\y', '<s>', 'a:b', 'a{b}', 5, null, {}]) assert.equal(_paletteEntryOk('accent', v), false, String(v));
    for (const k of ['__proto__', 'constructor', 'unknown', '', null, 5]) assert.equal(_paletteEntryOk(k, '#000000'), false, String(k));
    // a colour value must not be able to make the window fetch or run anything
    for (const v of ['url(//evil.example/x)', 'url(https://evil.example/x)', 'URL( //evil.example/x )', 'image-set(a 1x)',
        '-webkit-image-set(a 1x)', 'expression(alert(1))', 'element(#x)', 'cross-fade(a, b)', 'var(--x)', 'attr(x)', 'rgb(0,0,url(//e))']) {
        assert.equal(_paletteEntryOk('accent', v), false, v);
    }
    for (const v of ['red', 'rgba(255,255,255,0.5)', 'hsl(10 20% 30% / 0.4)', 'color-mix(in srgb, red 50%, blue)', 'oklch(0.7 0.1 30)', 'calc(1 + 2)']) {
        assert.equal(_paletteEntryOk('tint', v), true, v);
    }
    assert.equal(_paletteEntryOk('appearance', 'Dark'), false);
    assert.equal(_paletteEntryOk('appearance', 'dark;x'), false);
});

// ── saved password handling ──────────────────────────────────────────────────

function passwordApi({ encryption = true, backend = 'gnome_libsecret', platform = 'linux', sealThrows = false, openThrows = false } = {}) {
    const sealed = [];
    const globals = {
        process: { platform },
        console: { warn() {} },
        safeStorage: { isEncryptionAvailable: () => encryption, getSelectedStorageBackend: () => backend },
        ensurePrivateDir() {}, CONFIG_DIR: '/cfg',
        sealLocal: (pw) => { if (sealThrows) throw new Error('no key'); sealed.push(pw); return `sealed:${pw}`; },
        openLocal: (enc) => { if (openThrows) throw new Error('bad'); return enc.replace('sealed:', ''); },
        path,
    };
    const api = load({ fns: ['_keyringBacked', '_forgetPassword', '_keepPassword', '_savedPassword'], consts: ['LOCAL_KEY_FILE'], globals });
    return { api, sealed };
}

test('with a real keyring the password goes into the (encrypted) store as is', () => {
    const { api, sealed } = passwordApi();
    const store = {};
    assert.equal(api._keepPassword(store, 'pw'), true);
    assert.deepEqual(store, { drm_password: 'pw' });
    assert.deepEqual(sealed, []);
    assert.equal(api._savedPassword(store), 'pw');
});

test('without a usable keyring the password is sealed with the local key instead', () => {
    for (const opts of [{ encryption: false }, { backend: 'basic_text' }, { backend: 'unknown' }]) {
        const { api } = passwordApi(opts);
        const store = { drm_password: 'old' };
        assert.equal(api._keepPassword(store, 'pw'), true, JSON.stringify(opts));
        assert.equal(store.drm_password, undefined, 'a plaintext copy is removed');
        assert.equal(store.drm_password_enc, 'sealed:pw');
        assert.equal(api._savedPassword(store), 'pw');
    }
});

test('a password that cannot be sealed is dropped and reported as not kept', () => {
    const { api } = passwordApi({ encryption: false, sealThrows: true });
    const store = { drm_password: 'old', drm_password_enc: 'old' };
    assert.equal(api._keepPassword(store, 'pw'), false);
    assert.deepEqual(store, {}, 'no stale copy survives a failed save');
});

test('_savedPassword returns an empty string when nothing is stored or the sealed copy cannot be opened', () => {
    const ok = passwordApi().api;
    assert.equal(ok._savedPassword({}), '');
    assert.equal(ok._savedPassword({ drm_password: '' }), '');
    assert.equal(ok._savedPassword({ drm_password: 5 }), '');
    const broken = passwordApi({ openThrows: true }).api;
    assert.equal(broken._savedPassword({ drm_password_enc: 'sealed:x' }), '');
});

test('_forgetPassword removes both forms and nothing else', () => {
    const { api } = passwordApi();
    const store = { drm_password: 'a', drm_password_enc: 'b', drm_email: 'e' };
    api._forgetPassword(store);
    assert.deepEqual(store, { drm_email: 'e' });
});

test('_keyringBacked is false when the keyring query itself throws, and ignores the backend off Linux', () => {
    const throwing = load({ fns: ['_keyringBacked'], globals: { process: { platform: 'linux' }, safeStorage: { isEncryptionAvailable() { throw new Error('x'); } } } });
    assert.equal(throwing._keyringBacked(), false);
    const mac = load({ fns: ['_keyringBacked'], globals: { process: { platform: 'win32' }, safeStorage: { isEncryptionAvailable: () => true, getSelectedStorageBackend: () => 'basic_text' } } });
    assert.equal(mac._keyringBacked(), true);
});
