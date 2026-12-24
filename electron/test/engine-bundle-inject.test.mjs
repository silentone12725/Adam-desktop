// The built bundle is injected as a plain script: a bundle that builds can still throw at injection (missing or
// duplicate binding, assignment to an import). This evaluates it against a stand-in page and runs it through setup.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fakePage, injectBundle, until, sleep } from './helpers/app-page.mjs';

test('engine-bundle.js injects, finishes setup and reports no error', async (t) => {
    const page = fakePage();
    t.after(page.stop);
    const win = injectBundle(page, { built: true });
    await until(() => page.mk.listeners.nowPlayingItemDidChange?.length);
    await sleep(100);
    assert.equal(win.__adamEngineMounted, true);
    for (const hook of ['adamClearSession', 'adamStartSession', 'adamGetQueueInfo']) assert.equal(typeof win[hook], 'function', hook);
    assert.deepEqual(page.logs.filter(([m, s]) => m === 'error' || /ReferenceError|TypeError|is not defined|is not a function/.test(s)), []);
});

test('a second injection is refused by the guard', (t) => {
    const page = fakePage();
    t.after(page.stop);
    page.g.__adamEngineInjected = true;
    assert.throws(() => injectBundle(page, { built: true }), /double-injection guard/);
});
