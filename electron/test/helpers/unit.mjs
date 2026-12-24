// The whole page script imported from source into this process (one page per test file), with its modules reachable,
// so a test can call a function and look at what it did to the page, the engine and the bridge.
import { pathToFileURL } from 'node:url';
import { fakePage, fakeEngine, electronFile, until, sleep } from './app-page.mjs';

export const load = (rel) => import(pathToFileURL(electronFile(`src/${rel}.js`)).href);
export const mod = (name) => load(`playback/${name}`);

export async function live({ engine: engineOpts, setup, ...pageOpts } = {}) {
    const page = fakePage(pageOpts);
    const engine = fakeEngine(page, engineOpts);
    setup?.(page);
    for (const [k, v] of Object.entries(page.g)) Object.defineProperty(globalThis, k, { value: v, writable: true, configurable: true });
    Object.defineProperty(globalThis, 'window', { value: globalThis, writable: true, configurable: true });
    await load('engine-playback');
    page.win = globalThis;
    await until(() => page.mk.listeners.nowPlayingItemDidChange?.length);
    await sleep(50);
    const { shared } = await mod('shared');
    const stop = async () => { globalThis.adamClearSession?.(); await sleep(30); page.stop(); };
    return { page, engine, shared, stop };
}
