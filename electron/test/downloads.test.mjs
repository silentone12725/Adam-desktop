// Downloads panel logic (retry/countdown/render) and the context-menu helpers. The two modules import the whole
// renderer bundle, so they cannot be loaded here: the real function sources are extracted by name and run in a
// sandbox with the few collaborators they need stubbed (same technique as new-code.test.mjs).
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import vm from 'node:vm';
import { createDom } from './helpers/dom-stub.mjs';

const dir = path.dirname(fileURLToPath(import.meta.url));
const PANEL = readFileSync(path.join(dir, '..', 'src', 'engine', 'downloads-panel.js'), 'utf8');
const MENU = readFileSync(path.join(dir, '..', 'src', 'engine', 'downloads-menu.js'), 'utf8');

function matchBrace(src, open) {
    let depth = 0;
    for (let j = open; j < src.length; j++) {
        if (src[j] === '{') depth++;
        else if (src[j] === '}' && --depth === 0) return j;
    }
    throw new Error('unbalanced');
}
function fn(src, name) {
    const m = new RegExp('(?:async\\s+)?function\\s+' + name + '\\s*\\(').exec(src);
    if (!m) throw new Error('function not found: ' + name);
    return src.slice(m.index, matchBrace(src, src.indexOf('{', src.indexOf(')', m.index))) + 1);
}
function constant(src, name) {
    const m = new RegExp('const\\s+' + name + '\\s*=\\s*').exec(src);
    if (!m) throw new Error('const not found: ' + name);
    const start = m.index + m[0].length;
    if (src[start] === '{') return src.slice(m.index, matchBrace(src, start) + 1) + ';';
    return src.slice(m.index, src.indexOf('\n', start));
}

// A virtual clock: setTimeout/clearTimeout/Date.now all follow `now`.
function clock() {
    let now = 1_000_000, id = 0;
    const timers = new Map();
    return {
        setTimeout: (f, ms) => { const t = ++id; timers.set(t, { f, at: now + ms }); return t; },
        clearTimeout: (t) => { timers.delete(t); },
        Date: { now: () => now },
        pending: () => timers.size,
        advance(ms) {
            const end = now + ms;
            for (;;) {
                const due = [...timers.entries()].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
                if (!due) break;
                now = due[1].at; timers.delete(due[0]); due[1].f();
            }
            now = end;
        },
    };
}

let sb, clk, doc, retried, fetched;
function build() {
    clk = clock();
    doc = createDom();
    retried = []; fetched = [];
    const ctx = vm.createContext({
        document: doc, console, parseInt, Math, Set, Map, Promise,
        setTimeout: clk.setTimeout, clearTimeout: clk.clearTimeout, Date: clk.Date,
        ENGINE: 'http://engine', window: {},
        fetch: (url, init) => { fetched.push([String(url), init?.method ?? 'GET']); return Promise.resolve({ ok: true }); },
        pollJobs: () => {},
    });
    vm.runInContext([
        'const _failedAt = new Map();',
        constant(PANEL, '_retriedJobs'), constant(PANEL, '_autoRetries'), constant(PANEL, 'MAX_AUTO_RETRIES'),
        'let _dlPrefs = {};',
        fn(PANEL, 'retryJob'), fn(PANEL, 'syncJobRetry'), fn(PANEL, 'renderJobs'),
        fn(PANEL, '_fmtBytes'), fn(PANEL, '_artThumb'), fn(PANEL, '_applyJobRetry'), fn(PANEL, '_tickCountdowns'),
        constant(PANEL, 'PHASE_LABEL'), constant(PANEL, 'PILL_CLASS'),
        // rows are built by buildJobRow/updateJobRow; stand-ins keep renderJobs' own logic under test
        `let built = [], updated = [];
         function buildJobRow(job) { built.push(job.jobId); const r = document.createElement('div'); r.dataset.jobId = job.jobId; return r; }
         function updateJobRow(row, job) { updated.push(job.jobId); }`,
    ].join('\n'), ctx);
    // retries are recorded by wrapping retryJob after the real one adds to _retriedJobs
    vm.runInContext(`const _realRetry = retryJob; retryJob = function(id) { __retried.push(id); return _realRetry(id); };`, Object.assign(ctx, { __retried: retried }));
    sb = ctx;
    return ctx;
}
const run = (code) => vm.runInContext(code, sb);
beforeEach(build);

const job = (jobId, phase, extra = {}) => ({ jobId, phase, assetId: 'A', queuePos: 0, ...extra });

// ── formatting ────────────────────────────────────────────────────────────────

test('byte sizes use the right unit and an unknown size is blank', () => {
    const f = (n) => run(`_fmtBytes(${n})`);
    assert.equal(f(0), ''); assert.equal(f(undefined), '');
    assert.equal(f(512), '512 B'); assert.equal(f(1024), '1.0 KB'); assert.equal(f(1536), '1.5 KB');
    assert.equal(f(1048576), '1.0 MB'); assert.equal(f(5 * 1073741824), '5.00 GB');
});

test('artwork templates get a square size, and a missing url gives nothing', () => {
    assert.equal(run(`_artThumb('https://x/{w}x{h}bb.jpg', 96)`), 'https://x/96x96bb.jpg');
    assert.equal(run(`_artThumb('', 96)`), '');
    assert.equal(run(`_artThumb(null, 96)`), '');
});

test('every phase has a label and a pill class', () => {
    const labels = Object.keys(run('PHASE_LABEL')), pills = Object.keys(run('PILL_CLASS'));
    assert.deepEqual(labels.sort(), pills.sort());
    for (const p of ['queued', 'downloading', 'done', 'failed', 'cancelled']) assert.ok(labels.includes(p), p);
});

// ── automatic retry ───────────────────────────────────────────────────────────

test('a failed job is retried once after the delay, not again on later polls', () => {
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 5000)`);
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 5000)`);   // the next poll sees the same failure
    assert.equal(clk.pending(), 1, 'one timer, not one per poll');
    clk.advance(4999);
    assert.deepEqual(retried, []);
    clk.advance(1);
    assert.deepEqual(retried, ['j1']);
    assert.deepEqual(fetched, [['http://engine/api/v1/export/j1/retry', 'POST']]);
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 5000)`);   // the old job stays failed in the list
    assert.equal(clk.pending(), 0, 'a retried job is never retried again');
});

test('with retry switched off nothing is scheduled, and turning it off cancels a pending retry', () => {
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, false, 5000)`);
    assert.equal(clk.pending(), 0);
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 5000)`);
    assert.equal(clk.pending(), 1);
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, false, 5000)`);
    assert.equal(clk.pending(), 0);
    clk.advance(10000);
    assert.deepEqual(retried, []);
});

test('a job that stops being failed drops its pending retry', () => {
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 5000)`);
    run(`syncJobRetry(${JSON.stringify(job('j1', 'cancelled'))}, true, 5000)`);
    assert.equal(clk.pending(), 0);
});

test('an asset that keeps failing is retried at most three times, and success resets the count', () => {
    for (let i = 1; i <= 3; i++) {
        run(`syncJobRetry(${JSON.stringify(job('f' + i, 'failed'))}, true, 1000)`);
        clk.advance(1000);
    }
    assert.equal(retried.length, 3);
    run(`syncJobRetry(${JSON.stringify(job('f4', 'failed'))}, true, 1000)`);
    assert.equal(clk.pending(), 0, 'the fourth failure of the same asset gives up');
    run(`syncJobRetry(${JSON.stringify(job('ok', 'done'))}, true, 1000)`);
    run(`syncJobRetry(${JSON.stringify(job('f5', 'failed'))}, true, 1000)`);
    assert.equal(clk.pending(), 1, 'a success starts the count again');
});

test('different assets are counted separately', () => {
    for (let i = 1; i <= 3; i++) { run(`syncJobRetry(${JSON.stringify(job('a' + i, 'failed', { assetId: 'A' }))}, true, 1000)`); clk.advance(1000); }
    run(`syncJobRetry(${JSON.stringify(job('b1', 'failed', { assetId: 'B' }))}, true, 1000)`);
    assert.equal(clk.pending(), 1);
});

// ── rendering ─────────────────────────────────────────────────────────────────

function panel() {
    const list = doc.createElement('div'); list.id = 'adam-downloads-list';
    const count = doc.createElement('span'); count.id = 'adam-dl-count';
    const clear = doc.createElement('button'); clear.id = 'adam-dl-cleardone';
    doc.body.append(list, count, clear);
    return { list, count, clear };
}
const render = (jobs) => run(`renderJobs(${JSON.stringify(jobs)})`);

test('rendering without a list in the page does nothing', () => { assert.doesNotThrow(() => render([job('a', 'queued')])); });

test('an empty list says so and hides the badge and the Clear button', () => {
    const p = panel();
    render([]);
    assert.equal(p.list.textContent, 'No downloads yet');
    assert.equal(p.count.style.display, 'none');
    assert.equal(p.clear.style.display, 'none');
});

test('the badge shows active jobs, else the total; Clear appears only when something finished', () => {
    const p = panel();
    render([job('a', 'downloading', { assetId: '1' }), job('b', 'queued', { assetId: '2' }), job('c', 'done', { assetId: '3' })]);
    assert.equal(p.count.textContent, '2 active');
    assert.equal(p.clear.style.display, '');
    render([job('c', 'done', { assetId: '3' }), job('d', 'cancelled', { assetId: '4' })]);
    assert.equal(p.count.textContent, '2');
    render([job('a', 'queued', { assetId: '1' })]);
    assert.equal(p.clear.style.display, 'none');
});

test('rows are ordered by queue position; existing rows are updated in place, never rebuilt or moved', () => {
    const p = panel();
    render([job('a', 'queued', { queuePos: 2, assetId: '1' }), job('c', 'queued', { queuePos: 3, assetId: '3' })]);
    assert.deepEqual(p.list.children.map((r) => r.dataset.jobId), ['a', 'c']);
    const rowA = p.list.children[0];
    render([job('c', 'queued', { queuePos: 3, assetId: '3' }), job('b', 'queued', { queuePos: 1, assetId: '2' }), job('a', 'queued', { queuePos: 2, assetId: '1' })]);
    assert.deepEqual(p.list.children.map((r) => r.dataset.jobId), ['b', 'a', 'c']);
    assert.equal(p.list.children[1], rowA, 'the same element, not a rebuilt one');
    assert.deepEqual([...run('built')], ['a', 'c', 'b']);
});

test('rows of jobs that disappeared are removed', () => {
    const p = panel();
    render([job('a', 'queued', { assetId: '1' }), job('b', 'queued', { assetId: '2' })]);
    render([job('b', 'queued', { assetId: '2' })]);
    assert.deepEqual(p.list.children.map((r) => r.dataset.jobId), ['b']);
});

test('the retry delay comes from the saved preference, with a 30 s default for missing or bad values', () => {
    panel();
    const delayFor = (prefs) => {
        build(); panel();
        run(`_dlPrefs = ${JSON.stringify(prefs)}`);
        render([job('j', 'failed')]);
        clk.advance(29999);
        const early = retried.length;
        clk.advance(1);
        return [early, retried.length];
    };
    assert.deepEqual(delayFor({}), [0, 1]);
    assert.deepEqual(delayFor({ 'retry-timeout': 'abc' }), [0, 1]);
    assert.deepEqual(delayFor({ 'retry-timeout': '0' }), [0, 1]);
    build(); panel(); run(`_dlPrefs = { 'retry-timeout': '5' }`); render([job('j', 'failed')]);
    clk.advance(5000);
    assert.equal(retried.length, 1);
    build(); panel(); run(`_dlPrefs = { 'retry-on-fail': false }`); render([job('j', 'failed')]);
    clk.advance(60000);
    assert.equal(retried.length, 0);
});

// ── retry row controls ─────────────────────────────────────────────────────────

function jobRow(id) {
    const row = doc.createElement('div'); row.dataset.jobId = id;
    const col = doc.createElement('div'); col.className = 'adam-dl-col';
    row.appendChild(col); doc.body.appendChild(row);
    return { row, col };
}

test('a failed job shows Retry and an Auto-retry countdown that counts down', () => {
    const { row } = jobRow('j1');
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 10000)`);
    run(`_applyJobRetry(document.querySelector('[data-job-id="j1"]'), ${JSON.stringify(job('j1', 'failed'))}, 'failed')`);
    assert.equal(row.querySelector('.adam-dl-retry').textContent, 'Retry');
    assert.equal(row.querySelector('.adam-dl-countdown').textContent, 'Auto-retry in 10s');
    clk.advance(3500);
    run('_tickCountdowns()');
    assert.equal(row.querySelector('.adam-dl-countdown').textContent, 'Auto-retry in 7s');
    clk.advance(6500);
    assert.deepEqual(retried, ['j1']);
    run('_tickCountdowns()');
    assert.equal(row.querySelector('.adam-dl-countdown').textContent, '', 'no countdown once nothing is pending');
});

test('pressing Retry cancels the pending auto-retry and retries once, immediately', () => {
    const { row } = jobRow('j1');
    run(`syncJobRetry(${JSON.stringify(job('j1', 'failed'))}, true, 10000)`);
    run(`_applyJobRetry(document.querySelector('[data-job-id="j1"]'), ${JSON.stringify(job('j1', 'failed'))}, 'failed')`);
    const btn = row.querySelector('.adam-dl-retry');
    btn.click();
    assert.equal(btn.textContent, 'Retrying…');
    assert.equal(btn.disabled, true);
    assert.deepEqual(retried, ['j1']);
    assert.equal(clk.pending(), 0);
    clk.advance(60000);
    assert.deepEqual(retried, ['j1'], 'the cancelled timer must not fire a second retry');
});

test('a cancelled job gets a Retry button but no countdown; other phases get neither', () => {
    const { row } = jobRow('j2');
    run(`_applyJobRetry(document.querySelector('[data-job-id="j2"]'), ${JSON.stringify(job('j2', 'cancelled'))}, 'cancelled')`);
    assert.ok(row.querySelector('.adam-dl-retry'));
    assert.equal(row.querySelector('.adam-dl-countdown'), null);
    run(`_applyJobRetry(document.querySelector('[data-job-id="j2"]'), ${JSON.stringify(job('j2', 'done'))}, 'done')`);
    assert.equal(row.querySelector('.adam-dl-retry'), null);
});

// ── menu helpers ──────────────────────────────────────────────────────────────

function menuCtx() {
    const ctx = vm.createContext({ parseInt });
    vm.runInContext([fn(MENU, '_parseAMHref'), constant(MENU, '_dlPref'), constant(MENU, '_MV_RES_HEIGHT'), fn(MENU, 'buildDownloadOptions')].join('\n'), ctx);
    return (code) => vm.runInContext(code, ctx);
}

test('Apple Music links resolve to the right kind of item and storefront', () => {
    const m = menuCtx();
    const p = (u) => JSON.parse(JSON.stringify(m(`_parseAMHref(${JSON.stringify(u)})`)));
    assert.deepEqual(p('https://music.apple.com/gb/album/x/123?i=456'), { type: 'song', id: '456', storefront: 'gb' });
    assert.deepEqual(p('https://music.apple.com/us/song/name/789'), { type: 'song', id: '789', storefront: 'us' });
    assert.deepEqual(p('https://music.apple.com/us/music-video/name/555'), { type: 'video', id: '555', storefront: 'us' });
    assert.deepEqual(p('https://music.apple.com/us/playlist/name/pl.abc123'), { type: 'playlist', id: 'pl.abc123', storefront: 'us' });
    assert.deepEqual(p('https://music.apple.com/us/library/playlists/p.AbC9'), { type: 'playlist', id: 'p.AbC9', storefront: 'us', isLibrary: true });
    assert.deepEqual(p('https://music.apple.com/fr/album/name/321'), { type: 'album', id: '321', storefront: 'fr' });
});

test('links that are not Apple Music, or not an item, resolve to nothing', () => {
    const m = menuCtx();
    for (const u of ['', null, undefined, 'https://example.com/album/x/1', 'https://music.apple.com/us/browse', 'https://music.apple.com/us/artist/x/1'])
        assert.equal(m(`_parseAMHref(${JSON.stringify(u)})`), null, String(u));
});

test('a song-in-album link wins over the album it sits in', () => {
    const m = menuCtx();
    assert.equal(m(`_parseAMHref('https://music.apple.com/us/album/x/1?i=2').type`), 'song');
});

test('download options: defaults, the dl-* names, and the older names as a fallback', () => {
    const m = menuCtx();
    const o = (prefs) => JSON.parse(JSON.stringify(m(`buildDownloadOptions(${JSON.stringify(prefs)})`)));
    const d = o({});
    assert.equal(d.EmbedArtwork, true); assert.equal(d.ArtworkSize, 1200); assert.equal(d.EmbedLyrics, true);
    assert.equal(d.LrcType, 'lyrics'); assert.equal(d.LrcFormat, 'lrc'); assert.equal(d.OverwritePolicy, 'skip');
    assert.equal(d.ConvertToFLAC, false); assert.equal(d.SaveLrcSidecar, false); assert.equal(d.KeepOriginal, false);
    assert.equal(d.ExplicitChoice, '[E]'); assert.equal(d.CleanChoice, ''); assert.equal(d.MasterChoice, '[M]');
    assert.equal(o({ 'dl-embed-art': false }).EmbedArtwork, false);
    assert.equal(o({ 'embed-artwork': false }).EmbedArtwork, false, 'legacy name still honoured');
    assert.equal(o({ 'dl-embed-art': true, 'embed-artwork': false }).EmbedArtwork, true, 'the new name wins');
    assert.equal(o({ 'dl-artwork-size': '600' }).ArtworkSize, 600);
    assert.equal(o({ 'convert-to-flac': true }).ConvertToFLAC, true);
    assert.equal(o({ 'dl-ffmpeg-enabled': true }).ConvertToFLAC, true);
});

test('download options: markers can be switched off or customised', () => {
    const m = menuCtx();
    const o = (prefs) => JSON.parse(JSON.stringify(m(`buildDownloadOptions(${JSON.stringify(prefs)})`)));
    assert.equal(o({ 'explicit-enabled': false }).ExplicitChoice, '');
    assert.equal(o({ 'explicit-marker': '(E)' }).ExplicitChoice, '(E)');
    assert.equal(o({ 'clean-enabled': true }).CleanChoice, '[C]');
    assert.equal(o({ 'clean-enabled': true, 'clean-marker': '(C)' }).CleanChoice, '(C)');
    assert.equal(o({ 'adm-enabled': false }).MasterChoice, '');
    assert.equal(m(`_MV_RES_HEIGHT['4k']`), 2160);
});
