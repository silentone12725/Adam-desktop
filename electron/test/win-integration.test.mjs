// createWinIntegration: taskbar thumbnail buttons, the jump list, taskbar progress and the SMTC push, run against
// a fake window and app. (The pure helpers in win-integration.mjs are covered by platform.test.mjs.)
import { test, mock, beforeEach, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { createWinIntegration, APP_USER_MODEL_ID } from '../win-integration.mjs';

let win, app, cmds, created, now, jsCalls, jsReject;
function make() {
    cmds = []; created = 0; jsCalls = []; jsReject = false;
    win = {
        destroyed: false, wcDestroyed: false, thumbs: [], progress: [],
        isDestroyed() { return this.destroyed; },
        setThumbarButtons(b) { this.thumbs.push(b); },
        setProgressBar(...a) { this.progress.push(a); },
        webContents: {
            isDestroyed: () => win.wcDestroyed,
            executeJavaScript: (code, gesture) => { jsCalls.push({ code, gesture }); return jsReject ? Promise.reject(new Error('page gone')) : Promise.resolve('ok'); },
        },
    };
    app = { id: null, tasks: null, setAppUserModelId(i) { this.id = i; }, setUserTasks(t) { this.tasks = t; } };
    return createWinIntegration({
        app, getWin: () => win, sendCmd: (c) => cmds.push(c),
        nativeImage: { createFromBuffer: (b) => { created++; return { png: b.length }; } },
    });
}
let integration;
beforeEach(() => {
    now = 1_000_000;
    mock.method(Date, 'now', () => now);
    integration = make();
});
afterEach(() => mock.restoreAll());

const meta = (over = {}) => ({ 'xesam:title': 'Song', 'xesam:artist': ['A', 'B'], 'xesam:album': 'Alb', 'mpris:artUrl': 'https://img/a.jpg', 'mpris:length': 200_000_000, ...over });

test('init sets the app id, the three jump-list tasks and the thumbnail buttons', () => {
    integration.init();
    assert.equal(app.id, APP_USER_MODEL_ID);
    assert.deepEqual(app.tasks.map((t) => t.arguments), ['--adam-cmd=playpause', '--adam-cmd=next', '--adam-cmd=previous']);
    assert.ok(app.tasks.every((t) => t.program === process.execPath && t.title && t.description));
    assert.deepEqual(win.thumbs[0].map((b) => b.tooltip), ['Previous', 'Play', 'Next']);
});

test('the four thumbnail icons are built once and then reused', () => {
    integration.init();
    integration.refresh();
    integration.refresh();
    assert.equal(created, 4);
});

test('thumbnail buttons send the matching transport command', () => {
    integration.init();
    const [prev, toggle, next] = win.thumbs[0];
    prev.click(); toggle.click(); next.click();
    assert.deepEqual(cmds, ['previous', 'playpause', 'next']);
});

test('a status change swaps the toggle button between Play and Pause and refreshes the buttons', () => {
    integration.init();
    integration.update({ status: 'Playing' });
    assert.equal(win.thumbs.at(-1)[1].tooltip, 'Pause');
    integration.update({ status: 'Paused' });
    assert.equal(win.thumbs.at(-1)[1].tooltip, 'Play');
    const n = win.thumbs.length;
    integration.update({ status: 'Paused' });
    assert.equal(win.thumbs.length, n, 'same status: buttons untouched');
});

test('taskbar progress follows position/duration, pauses, clamps and clears', () => {
    integration.update({ status: 'Playing', metadata: meta() });
    assert.deepEqual(win.progress.at(-1), [0, { mode: 'normal' }]);
    integration.update({ position: 50_000_000 });
    assert.deepEqual(win.progress.at(-1), [0.25, { mode: 'normal' }]);
    integration.update({ status: 'Paused' });
    assert.deepEqual(win.progress.at(-1), [0.25, { mode: 'paused' }]);
    integration.update({ position: 999_000_000 });
    assert.deepEqual(win.progress.at(-1), [1, { mode: 'paused' }], 'a position past the end is clamped');
    integration.update({ status: 'Stopped' });
    assert.deepEqual(win.progress.at(-1), [-1]);
});

test('an unknown duration clears the progress bar instead of dividing by zero', () => {
    integration.update({ status: 'Playing', metadata: meta({ 'mpris:length': 0 }) });
    assert.deepEqual(win.progress.at(-1), [-1]);
    integration.update({ metadata: { 'xesam:title': 'No length' } });
    assert.deepEqual(win.progress.at(-1), [-1]);
});

test('metadata is converted for the page: artists joined, defaults filled, lengths in ms', () => {
    integration.update({ status: 'Playing', metadata: meta() });
    const script = jsCalls.at(-1).code;
    assert.equal(jsCalls.at(-1).gesture, true);
    assert.match(script, /"title":"Song","artist":"A, B","album":"Alb","artUrl":"https:\/\/img\/a\.jpg"/);
    assert.match(script, /"durationMs":200000/);
    integration.update({ metadata: { 'xesam:artist': 'Solo' } });
    assert.match(jsCalls.at(-1).code, /"title":"","artist":"Solo","album":"","artUrl":""/);
});

test('metadata with hostile text stays inside the JSON literal in the page script', () => {
    integration.update({ metadata: meta({ 'xesam:title': '"});alert(1);//</script>' }) });
    const script = jsCalls.at(-1).code;
    assert.ok(script.includes(JSON.stringify('"});alert(1);//</script>')), 'the title is embedded only as a JSON string');
    assert.doesNotThrow(() => new Function(script), 'the page script is still valid JavaScript');
});

test('bare position ticks are pushed at most once a second; status, metadata and seeks go out at once', () => {
    integration.update({ status: 'Playing', metadata: meta() });
    const base = jsCalls.length;
    now += 200; integration.update({ position: 1_000_000 });
    now += 200; integration.update({ position: 2_000_000 });
    assert.equal(jsCalls.length, base, 'throttled');
    now += 700; integration.update({ position: 3_000_000 });
    assert.equal(jsCalls.length, base + 1, 'a second has passed');
    integration.update({ position: 4_000_000, seeked: true });
    assert.equal(jsCalls.length, base + 2, 'a seek is immediate');
    integration.update({ status: 'Paused' });
    assert.equal(jsCalls.length, base + 3, 'a status change is immediate');
    integration.update({ metadata: meta() });
    assert.equal(jsCalls.length, base + 4, 'a track change is immediate');
});

test('a clock stepped backwards does not hold bare position ticks back', () => {
    integration.update({ status: 'Playing' });
    const base = jsCalls.length;
    now -= 5000;
    integration.update({ position: 1_000_000 });
    assert.equal(jsCalls.length, base + 1, 'a tick is pushed at once when the clock is behind the last push');
    now += 200;
    integration.update({ position: 2_000_000 });
    assert.equal(jsCalls.length, base + 1, 'and throttling resumes from the new time');
    integration.update({ status: 'Paused' });
    assert.equal(jsCalls.length, base + 2);
});

test('a destroyed window or web contents is never touched', () => {
    integration.init();
    const thumbs = win.thumbs.length;
    win.destroyed = true;
    assert.doesNotThrow(() => integration.update({ status: 'Playing', metadata: meta(), position: 1 }));
    assert.doesNotThrow(() => integration.refresh());
    assert.equal(win.thumbs.length, thumbs);
    assert.equal(win.progress.length, 0);
    win.destroyed = false; win.wcDestroyed = true;
    const js = jsCalls.length;
    integration.update({ status: 'Paused' });
    assert.equal(jsCalls.length, js, 'no script for a destroyed web contents');
    win = null;
    assert.doesNotThrow(() => integration.refresh());
});

test('a page that rejects the script does not raise an unhandled rejection', async () => {
    jsReject = true;
    integration.update({ status: 'Playing' });
    await new Promise((r) => setImmediate(r));
});

test('refresh re-asserts the buttons and the progress after the window is recreated', () => {
    integration.update({ status: 'Playing', metadata: meta(), position: 100_000_000 });
    const thumbs = win.thumbs.length, progress = win.progress.length;
    integration.refresh();
    assert.equal(win.thumbs.length, thumbs + 1);
    assert.equal(win.progress.length, progress + 1);
    assert.equal(win.thumbs.at(-1)[1].tooltip, 'Pause');
});

test('handleArgv sends a valid jump-list command and ignores everything else', () => {
    assert.equal(integration.handleArgv(['electron', '--adam-cmd=next']), true);
    assert.deepEqual(cmds, ['next']);
    for (const argv of [[], undefined, null, ['--adam-cmd=shutdown'], ['--adam-cmd=next;x'], ['--adam-cmd='], ['adam-cmd=next']]) assert.equal(integration.handleArgv(argv), false, JSON.stringify(argv));
    assert.deepEqual(cmds, ['next']);
});
