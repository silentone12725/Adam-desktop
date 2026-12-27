import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { extractItemId } from '../../src/engine/catalog.js';
import { playbackSource } from '../helpers/playback-source.mjs';

const source = playbackSource();
function body(name, async = false) {
    const start = source.indexOf(`    ${async ? 'async ' : ''}function ${name}(`);
    assert(start >= 0, name);
    return source.slice(start, source.indexOf('\n    }', start) + 6);
}
const plain = value => JSON.parse(JSON.stringify(value));
const tick = () => new Promise(resolve => setImmediate(resolve));

function setup(ids = ['a', 'b', 'c']) {
    const targets = [], discarded = [], listeners = new Map();
    const mk = {
        queue: { items: ids.map(id => ({ id })), position: 0 },
        nowPlayingItem: { id: ids[0] }, repeatMode: 0, shuffleMode: 1,
        addEventListener(name, handler) { listeners.set(name, handler); },
    };
    const context = vm.createContext({
        mk, console: { log() {} }, queueMicrotask,
        _sessionContainers: [{ items: ids.slice(), sourceItems: ids.slice(), playlistId: 'p.test' }],
        _sessionContainerIdx: 0, _sessionItemIdx: 0,
        _adamNavInternal: false, _adamAdvancing: false, _adamGotoTarget: null,
        _adamPendingCI: -1, _adamPendingII: -1, _adamQueuedGoto: null, _adamInGotoTransition: false,
        _queueSyncPending: false, _nextAlacTried: true, _nextAacTried: true, _nextMvTried: true, _nextAlacRetries: 2,
        _extractItemId: extractItemId, _recordItemTypes() {}, _updateTransportButtons() {}, _resumeMark() {},
        _htcDiscardStalePrewarms: id => discarded.push(id),
        _adamGoto: async (...target) => targets.push(target),
    });
    vm.runInContext(body('_syncOwnedQueue') + body('_scheduleOwnedQueueSync') + body('_adamNext', true) + body('_adamPrev', true), context);
    const start = source.indexOf("    mk.addEventListener('queueItemsDidChange', _scheduleOwnedQueueSync);");
    vm.runInContext(source.slice(start, source.indexOf('\n\n', start)), context);
    function change(next, position = 0, event = 'queueItemsDidChange') {
        mk.queue.items = next.map(id => ({ id }));
        mk.queue.position = position;
        listeners.get(event)();
    }
    return { context, mk, targets, discarded, change, items: () => plain(context._sessionContainers[0].items) };
}

test('Play Next from outside a shuffled playlist is next in the displayed and owned queue', async () => {
    const s = setup(['a', 'c', 'b']);
    s.change(['a', 'outside', 'c', 'b']);
    await tick();
    assert.deepEqual(s.items(), ['a', 'outside', 'c', 'b']);
    await s.context._adamNext(true);
    assert.deepEqual(s.targets, [[0, 1]]);
    assert.equal(s.discarded.at(-1), 'outside');
    assert.equal(s.context._nextAlacTried, false);
});

test('repeated insertion, drag reorder, removal and clearing never regenerate the playlist order', async () => {
    const s = setup();
    s.change(['a', 'x', 'b', 'c']);
    s.change(['a', 'y', 'x', 'b', 'c']);
    await tick();
    assert.deepEqual(s.items(), ['a', 'y', 'x', 'b', 'c']);
    s.change(['a', 'c', 'y', 'x', 'b']);
    await tick();
    assert.deepEqual(s.items(), ['a', 'c', 'y', 'x', 'b']);
    s.change(['a', 'c', 'b'], 0, 'queueDidChange');
    await tick();
    assert.deepEqual(s.items(), ['a', 'c', 'b']);
    s.change(['a']);
    await tick();
    await s.context._adamNext(true);
    assert.deepEqual(s.items(), ['a']);
    assert.deepEqual(s.targets, []);
});

test('duplicate entries and a moved current item retain their native occurrence position', async () => {
    const s = setup();
    s.change(['a', 'a', 'b', 'c']);
    await tick();
    assert.deepEqual(s.items(), ['a', 'a', 'b', 'c']);
    s.change(['b', 'a', 'a', 'c'], 2);
    await tick();
    assert.equal(s.context._sessionItemIdx, 2);
    await s.context._adamNext(true);
    assert.deepEqual(s.targets, [[0, 3]]);
});

test('native shuffle order wins and a synchronous Next sees an edit before its deferred event runs', async () => {
    const s = setup();
    s.change(['a', 'c', 'b']);
    await s.context._adamNext(true);
    assert.deepEqual(s.items(), ['a', 'c', 'b']);
    assert.deepEqual(s.targets, [[0, 1]]);
});

test('replacement queues and active navigation cannot overwrite a pending context', async () => {
    for (const field of ['queueNeedsReset', '_adamAdvancing', '_adamNavInternal', '_adamGotoTarget']) {
        const s = setup();
        if (field === 'queueNeedsReset') s.context._sessionContainers[0][field] = true;
        else s.context[field] = field === '_adamGotoTarget' ? 0 : true;
        s.change(['a', 'old-context']);
        await tick();
        assert.deepEqual(s.items(), ['a', 'b', 'c'], field);
    }
    const s = setup();
    s.mk.nowPlayingItem = { id: 'different-context' };
    s.change(['different-context', 'old']);
    await tick();
    assert.deepEqual(s.items(), ['a', 'b', 'c']);
});

test('edits to large queues retain every entry and new catalog identity', async () => {
    const ids = Array.from({ length: 2001 }, (_, index) => String(index));
    const s = setup(ids);
    s.change([ids[0], 'new', ...ids.slice(1)]);
    s.mk.queue.items[1] = { id: 'i.library', attributes: { playParams: { catalogId: 'new' } } };
    await tick();
    assert.equal(s.items().length, 2002);
    assert.equal(s.items()[1], 'new');
});

test('new playlist loading is latest-request-wins and replaces previous contexts', async () => {
    const pending = new Map(), targets = [], modes = [];
    const context = vm.createContext({
        _libraryPlaylistRequest: 0, _sessionContainers: [{ items: ['old'] }],
        _sessionContainerIdx: 0, _sessionItemIdx: 0, _ourBlobUrl: null, _allowCDNTransition: false,
        _cancelNavigation() {}, _closeCDNGate() {},
        _clickThrough: target => targets.push(['apple', target]),
        _prewarmLibraryPlaylist: id => new Promise(resolve => pending.set(id, resolve)),
        _adamGoto: async (...target) => targets.push(target),
        mk: { shuffleMode: 0 }, window: { adamBridge: { mprisUpdate: value => modes.push(value.shuffle) } },
    });
    vm.runInContext(body('_startLibraryPlaylist', true), context);
    const first = context._startLibraryPlaylist('p.old', false);
    const second = context._startLibraryPlaylist('p.new', true);
    pending.get('p.new')({ tracks: [{ cid: '1000001' }, { cid: '1000002' }] });
    await second;
    pending.get('p.old')({ tracks: [{ cid: '9000001' }] });
    await first;
    assert.equal(context._sessionContainers.length, 1);
    assert.equal(context._sessionContainers[0].playlistId, 'p.new');
    assert.deepEqual(plain(context._sessionContainers[0].sourceItems), ['1000001', '1000002']);
    assert.equal(targets.length, 1);
    assert.deepEqual(modes, [true]);
    // A song with no catalog id (an upload, an unmatched track) is left out; the rest of the playlist plays.
    const partial = context._startLibraryPlaylist('p.partial', false);
    pending.get('p.partial')({ tracks: [{ cid: '1000001' }, { cid: '' }, {}, { cid: '1000003' }] });
    await partial;
    assert.deepEqual(plain(context._sessionContainers[0].items), ['1000001', '1000003']);
    const nothing = context._startLibraryPlaylist('p.uploads', false, 'the button');
    pending.get('p.uploads')({ tracks: [{ cid: '' }, {}] });
    await nothing;
    assert.deepEqual(plain(targets.at(-1)), ['apple', 'the button'], 'the click goes back to the page');
    assert.equal(context._sessionContainers[0].playlistId, 'p.partial', 'a playlist with nothing playable must not replace the queue');
});

function resumeContext() {
    const context = vm.createContext({
        console, _sessionContainers: [], _sessionContainerIdx: 0, _sessionItemIdx: 0,
        _extractItemId: extractItemId, _resumeSeekWhenReady() {},
        _adamToast: message => { throw new Error(message); },
    });
    const start = source.indexOf('async function _resumePlay(');
    const resume = source.slice(start, source.indexOf('\n}\n', start) + 2);
    vm.runInContext(resume, context);
    return context;
}

test('resume restores the saved edited order and the selected duplicate occurrence', async () => {
    const context = resumeContext();
    const saved = { containers: [{ items: ['a', 'b', 'x', 'b', 'c'] }], containerIdx: 0, itemIdx: 3, adamId: 'b', shuffle: true };
    let selected;
    const mk = {
        shuffleMode: 0,
        queue: { items: [], updateItems(items) { this.items = items; } },
        async setQueue() { this.queue.items = ['c', 'b', 'a', 'x', 'b'].map(id => ({ id })); },
        async changeToMediaAtIndex(index) { selected = index; },
    };
    await context._resumePlay(mk, saved);
    assert.deepEqual(mk.queue.items.map(extractItemId), saved.containers[0].items);
    assert.equal(selected, 3);
    assert.equal(mk.shuffleMode, 1);
});

test('a wrong cold-start item retries without bypassing a decoder already opening the target', async () => {
    for (const opening of [false, true]) {
        const targets = [];
        const context = vm.createContext({
            console: { log() {} }, queueMicrotask, clearTimeout() {},
            mk: { nowPlayingItem: { id: 'wrong' }, queue: { items: [{ id: 'wanted' }] } },
            _extractItemId: extractItemId,
            _adamGotoTarget: 0, _adamGotoTargetId: 'wanted', _allowCDNTransition: true, _mkApiSaved: null,
            _externalPlayGateTimer: null, _adamPendingCI: 0, _adamPendingII: 1,
            _adamAdvancing: true, _adamAdvancingTimer: null, _adamQueuedGoto: [0, 2],
            _adamNavRevision: 4, _currentAssetId: opening ? 'wanted' : 'old',
            _adamGoto: async (...target) => targets.push(plain(target)),
        });
        vm.runInContext(body('_clearAdvancing') + body('_npidfHandler', true), context);
        await context._npidfHandler(1, 4, true);
        await tick();
        assert.deepEqual(targets, opening ? [] : [[0, 2]], 'the latest queued user destination takes precedence');
        assert.equal(context._adamAdvancing, opening);
        assert.equal(context._adamNavRevision, opening ? 4 : 5);
    }
});

test('the active playlist shuffle button toggles mode without replacing or reshuffling the context itself', () => {
    const calls = [];
    const start = source.indexOf('        const playlistMatch = location.pathname.match(');
    const header = source.slice(start, source.indexOf('        // When VLC', start));
    const context = vm.createContext({
        location: { pathname: '/tr/library/playlist/p.current' },
        _sessionContainers: [{ playlistId: 'p.current' }], _sessionContainerIdx: 0,
        _libraryPlaylistRequest: 0, mk: { shuffleMode: 1 }, _appleOwnsClick: false,
        _startLibraryPlaylist: (...args) => { calls.push(args); return Promise.resolve(); },
    });
    vm.runInContext(`function click(e) { ${header} }`, context);
    const button = { matches: () => true };
    const event = { target: { closest: () => button }, preventDefault() {}, stopImmediatePropagation() {} };
    context.click(event);
    assert.equal(context.mk.shuffleMode, 0);
    context.click(event);
    assert.equal(context.mk.shuffleMode, 1);
    assert.deepEqual(calls, []);
    context.location.pathname = '/tr/library/playlist/p.other';
    context.click(event);
    assert.deepEqual(calls, [['p.other', true, event.target]]);
    // A click handed back to the page is left alone.
    context._appleOwnsClick = true;
    context.click(event);
    assert.equal(calls.length, 1);
});

test('controlled navigation selects the correct duplicate slot in a mirrored queue', async () => {
    const targets = [];
    const context = vm.createContext({
        console: { log() {} }, performance, setTimeout: () => 1,
        _adamAdvancing: false, _adamNavRevision: 0, _adamReadyRevision: 1,
        _sessionContainers: [{ items: ['a', 'a', 'b'], queueMirrored: true }],
        _extractItemId: extractItemId, _isVideoId: () => false,
        stopVLCPoll() {}, getMKAudio: () => null, _updateTransportButtons() {}, _scheduleOwnedQueueSync() {},
        _clearAdvancing() {}, document: { querySelector: () => null },
        mk: { queue: { items: [{ id: 'a' }, { id: 'a' }, { id: 'b' }] },
            changeToMediaAtIndex: async index => targets.push(index) },
    });
    vm.runInContext(body('_adamGoto', true), context);
    await context._adamGoto(0, 1);
    assert.deepEqual(targets, [1]);
});

test('a new library context rebuilds its own queue even when its first song is in the old queue', async () => {
    const commands = [];
    const container = { playlistId: 'p.new', sourceItems: ['b', 'c'], items: ['b', 'c'], queueNeedsReset: true, isShuffled: false };
    const mk = {
        queue: { items: [{ id: 'old' }, { id: 'b' }] }, shuffleMode: 1,
        async setQueue(descriptor) { commands.push(plain(descriptor)); this.queue.items = descriptor.songs.map(id => ({ id })); },
        async play() { commands.push('play'); },
        async changeToMediaAtIndex() { throw new Error('the old context must not be reused'); },
    };
    const context = vm.createContext({
        mk, console: { log() {} }, performance, setTimeout: () => 1,
        _adamAdvancing: false, _adamNavRevision: 0, _adamReadyRevision: 1,
        _sessionContainers: [container],
        _extractItemId: extractItemId, _isVideoId: () => false,
        stopVLCPoll() {}, getMKAudio: () => null, _updateTransportButtons() {}, _scheduleOwnedQueueSync() {},
        _clearAdvancing() {}, document: { querySelector: () => null },
    });
    vm.runInContext(body('_adamGoto', true), context);
    await context._adamGoto(0, 0);
    assert.deepEqual(commands, [{ songs: ['b', 'c'], startWith: { id: 'b' } }, 'play']);
    assert.equal(mk.shuffleMode, 0);
    assert.equal(container.queueNeedsReset, false);
});


test('external Play invalidates a playlist fetch before it can replace the new selection', async () => {
    let finish;
    const context = vm.createContext({
        _libraryPlaylistRequest: 0, _adamNavRevision: 0, trackEventRevision: 0,
        _sessionContainers: [{ items: ['current'] }], _clearAdvancing() {},
        _prewarmLibraryPlaylist: () => new Promise(resolve => { finish = resolve; }),
    });
    vm.runInContext(body('_cancelNavigation') + body('_startLibraryPlaylist', true), context);
    const loading = context._startLibraryPlaylist('p.old', false);
    context._cancelNavigation();
    finish({ tracks: [{ cid: '1000001' }] });
    await loading;
    assert.deepEqual(plain(context._sessionContainers), [{ items: ['current'] }]);
});

test('a failed queue replacement releases navigation and cannot play the previous queue', async () => {
    const calls = [];
    const context = vm.createContext({
        console: { log() {}, warn() {} }, performance, setTimeout: () => 1,
        _adamAdvancing: false, _adamNavRevision: 0,
        _sessionContainers: [{ playlistId: 'p.new', items: ['new'], sourceItems: ['new'], queueNeedsReset: true }],
        _extractItemId: extractItemId, _isVideoId: () => false,
        stopVLCPoll() {}, getMKAudio: () => null,
        _cancelNavigation() { context._adamAdvancing = false; calls.push('cancel'); },
        _adamToast: message => calls.push(message), _t: key => key,
        mk: { queue: { items: [] },
            setQueue: async () => { throw new Error('unavailable'); },
            play: async () => calls.push('old-play') },
    });
    vm.runInContext(body('_adamGoto', true), context);
    await context._adamGoto(0, 0);
    assert.equal(context._adamAdvancing, false);
    assert.deepEqual(calls, ['cancel', 'playbackFailed']);
});


test('crossing between containers with a shared song rebuilds only the selected list', async () => {
    const s = setup(['shared', 'old']);
    const containers = [{ items: ['shared', 'old'] }, { items: ['shared', 'new'] }];
    const calls = [];
    Object.assign(s.context, {
        _sessionContainers: containers, performance, setTimeout: () => 1,
        _adamNavRevision: 0, _adamReadyRevision: 1, _isVideoId: () => false,
        stopVLCPoll() {}, getMKAudio: () => null, _clearAdvancing() {},
        document: { querySelector: () => null },
    });
    Object.assign(s.mk, {
        async setQueue(desc) {
            calls.push(plain(desc.songs));
            this.queue.items = desc.songs.map(id => ({ id }));
        },
        async changeToMediaAtIndex(index) { calls.push(index); },
        async play() {},
    });
    vm.runInContext(body('_adamGoto', true), s.context);
    await s.context._adamGoto(1, 0);
    assert.deepEqual(calls, [['shared', 'new']]);
    Object.assign(s.context, { _sessionContainerIdx: 1, _sessionItemIdx: 0,
        _adamGotoTarget: null, _adamNavInternal: false, _adamAdvancing: false,
        _adamPendingCI: -1, _adamInGotoTransition: false });
    s.change(['shared', 'inserted', 'new']);
    await tick();
    assert.deepEqual(containers.map(c => plain(c.items)), [['shared', 'old'], ['shared', 'inserted', 'new']]);
    s.context._adamGoto = async (...target) => s.targets.push(target);
    await s.context._adamPrev();
    await s.context._adamNext(true);
    assert.deepEqual(s.targets, [[0, 1], [1, 1]]);
});

for (const [scenario, nativeIds, expectedIndex] of [
    ['shuffled with no updateItems', ['b', 'b', 'a', 'c'], 1],
    ['deduplicated', ['c', 'a', 'b'], 2],
    ['target absent', ['a', 'c'], -1],
]) {
    test('resume with ' + scenario + ' selects the saved song', async () => {
        const context = resumeContext();
        const saved = { containers: [{ items: ['old', 'b'] }, { items: ['a', 'b', 'c', 'b'] }],
            containerIdx: 1, itemIdx: 3, adamId: 'b', shuffle: true };
        const commands = [];
        const mk = { queue: { items: [] },
            async setQueue(desc) {
                commands.push(plain(desc));
                this.queue.items = (desc.song ? [desc.song] : nativeIds).map(id => ({ id }));
            },
            async changeToMediaAtIndex(i) { commands.push([i, this.queue.items[i]?.id]); },
            async play() { commands.push('play'); },
        };
        if (scenario === 'deduplicated') mk.queue.updateItems = () => assert.fail('incomplete queue');
        await context._resumePlay(mk, saved);
        assert.deepEqual(commands[0], { songs: ['a', 'b', 'c', 'b'] });
        assert.deepEqual(commands.slice(1), expectedIndex < 0 ? [{ song: 'b' }, 'play'] : [[expectedIndex, 'b']]);
        assert.deepEqual(plain(context._sessionContainers[0].items), ['old', 'b']);
        const current = context._sessionContainers[context._sessionContainerIdx];
        assert.equal(current.items[context._sessionItemIdx], 'b');
        assert.deepEqual(plain(current.items), expectedIndex < 0 ? ['b'] : nativeIds);
    });
}

test('station refill and appended autoplay items remain reachable after a queue edit', async () => {
    const s = setup(['playing']);
    let refills = 0;
    s.context._mkOrigSkipToNext = () => { refills++; };
    s.mk.queue.playbackMode = 1;
    await s.context._adamNext();
    assert.equal(refills, 1);
    assert.deepEqual(s.targets, []);
    s.change(['playing', 'station']);
    await s.context._adamNext();
    assert.deepEqual(s.targets, [[0, 1]]);
    s.mk.queue.playbackMode = 0;
    s.mk.autoplayEnabled = true;
    s.context._sessionItemIdx = 1;
    s.mk.nowPlayingItem = { id: 'station' };
    s.change(['playing', 'station', 'autoplay'], 1);
    await s.context._adamNext();
    assert.deepEqual(s.targets, [[0, 1], [0, 2]]);
    assert.equal(refills, 1);
});
