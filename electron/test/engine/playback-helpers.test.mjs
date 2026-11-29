// Small state helpers inside engine-playback.js (item types, session indexing, MPRIS position, queue history).
// engine-playback.js is a browser bundle that cannot be imported, so the real functions are extracted by name and
// run in a sandbox with their collaborators.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import vm from 'node:vm';
import { extractItemId, isVideoType, extractItemType } from '../../src/engine/catalog.js';
import { _histArtUrl, _histFmtDur } from '../../src/engine/queue-history-view.js';

const SRC = readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'src', 'engine-playback.js'), 'utf8');

function fn(name) {
    const m = new RegExp('function\\s+' + name + '\\s*\\(').exec(SRC);
    if (!m) throw new Error('not found: ' + name);
    const open = SRC.indexOf('{', SRC.indexOf(')', m.index));
    let depth = 0;
    for (let j = open; j < SRC.length; j++) {
        if (SRC[j] === '{') depth++;
        else if (SRC[j] === '}' && --depth === 0) return SRC.slice(m.index, j + 1);
    }
    throw new Error('unbalanced');
}
const line = (re) => { const m = re.exec(SRC); if (!m) throw new Error('not found: ' + re); return m[0]; };

function sandbox(extra = {}) {
    const ctx = vm.createContext({
        _extractItemId: extractItemId, _isVideoType: isVideoType, _extractItemType: extractItemType,
        _histArtUrl, _histFmtDur, Math, Number, Map, Date, JSON, ...extra,
    });
    vm.runInContext([
        'const _itemTypes = new Map();',
        fn('_recordItemTypes'), line(/const _isVideoId = .*;/),
        'let _sessionContainers = [];', fn('_sessionFlatIds'), fn('_sessionFlatIdx'),
        'let _vlcMode = false, _vlcPosMs = 0, _activeMvControls = null;',
        fn('_mprisPosMs'),
        line(/const _HIST_MAX = \d+;/), 'let _queueHistory = []; let saves = 0, renders = 0;',
        'function _histSaveAsync() { saves++; } function _histRender() { renders++; }',
        fn('_histPush'),
    ].join('\n'), ctx);
    return (code) => vm.runInContext(code, ctx);
}

test('item types are remembered per id, videos recognised, unknown ones ignored', () => {
    const run = sandbox();
    run(`_recordItemTypes([{ id: '1', type: 'songs' }, { id: '2', type: 'music-videos' }, { id: '3', attributes: { playParams: { kind: 'musicVideo' } } }, { id: '4' }, {}, null])`);
    assert.equal(run(`_isVideoId('1')`), false);
    assert.equal(run(`_isVideoId('2')`), true);
    assert.equal(run(`_isVideoId('3')`), true);
    assert.equal(run(`_isVideoId('4')`), false, 'an item with no type is not recorded');
    assert.equal(run(`_isVideoId('missing')`), false);
    assert.equal(run(`_itemTypes.get('1')`), 'songs');
});

test('recording tolerates a missing list and later corrections overwrite earlier types', () => {
    const run = sandbox();
    assert.doesNotThrow(() => run('_recordItemTypes(undefined)'));
    run(`_recordItemTypes([{ id: '9', type: 'songs' }])`);
    run(`_recordItemTypes([{ id: '9', type: 'music-videos' }])`);
    assert.equal(run(`_isVideoId('9')`), true);
});

test('a catalog id is preferred over the library id when recording', () => {
    const run = sandbox();
    run(`_recordItemTypes([{ id: 'i.lib', playParams: { catalogId: '555' }, type: 'music-videos' }])`);
    assert.equal(run(`_isVideoId('555')`), true);
    assert.equal(run(`_isVideoId('i.lib')`), false);
});

test('flat session ids and positions across containers', () => {
    const run = sandbox();
    run(`_sessionContainers = [{ items: ['a', 'b'] }, { items: [] }, { items: ['c', 'd', 'e'] }]`);
    assert.deepEqual([...run('_sessionFlatIds()')], ['a', 'b', 'c', 'd', 'e']);
    assert.equal(run('_sessionFlatIdx(0, 1)'), 1);
    assert.equal(run('_sessionFlatIdx(2, 0)'), 2, 'an empty container adds no offset');
    assert.equal(run('_sessionFlatIdx(2, 2)'), 4);
    run('_sessionContainers = []');
    assert.deepEqual([...run('_sessionFlatIds()')], []);
});

test('MPRIS position: VLC value in VLC mode, MV controls next, else the audio element, else the last VLC value', () => {
    const audio = { currentTime: 12.3456 };
    const run = sandbox({ getMKAudio: () => audio });
    run('_vlcPosMs = 777');
    assert.equal(run('_mprisPosMs()'), 12346);
    audio.currentTime = NaN;
    assert.equal(run('_mprisPosMs()'), 777, 'a non-finite time falls back');
    run('_activeMvControls = { currentTime: 3.2 }');
    assert.equal(run('_mprisPosMs()'), 3200);
    run('_vlcMode = true');
    assert.equal(run('_mprisPosMs()'), 777);
    const none = sandbox({ getMKAudio: () => null });
    none('_vlcPosMs = 5');
    assert.equal(none('_mprisPosMs()'), 5);
});

test('history: records a track, formats it, skips repeats and nameless items, caps the list', () => {
    const run = sandbox();
    run(`_histPush({ id: '1', attributes: { name: 'Song', artistName: 'Artist', durationInMillis: 65000, artwork: { url: 'u/{w}x{h}' }, playParams: { catalogId: 'c1' } } })`);
    const e = JSON.parse(run('JSON.stringify(_queueHistory[0])'));
    assert.equal(e.name, 'Song'); assert.equal(e.artist, 'Artist'); assert.equal(e.duration, '1:05');
    assert.equal(e.artworkUrl, 'u/48x48'); assert.equal(e.catalogId, 'c1'); assert.equal(e.id, '1');
    run(`_histPush({ id: '1', attributes: { name: 'Song' } })`);
    assert.equal(run('_queueHistory.length'), 1, 'the same track twice in a row is not repeated');
    run(`_histPush({ id: '2', attributes: { name: '' } })`); run('_histPush(null)');
    assert.equal(run('_queueHistory.length'), 1);
    assert.equal(run('saves'), 1); assert.equal(run('renders'), 1);
    for (let i = 10; i < 70; i++) run(`_histPush({ id: '${i}', attributes: { name: 'S${i}' } })`);
    assert.equal(run('_queueHistory.length'), 50);
    assert.equal(run('_queueHistory[0].id'), '69', 'newest first');
    assert.equal(run('_histPush({ id: "x", attributes: { name: "N" } }); _queueHistory[0].catalogId'), 'x', 'falls back to the item id');
});
