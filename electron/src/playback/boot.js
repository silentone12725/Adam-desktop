// One-time injection guard, settings-key migration and the engine address.

export let ENGINE;

export let _ADAM_DEBUG;

// Load-time statements, run by engine-playback.js in their original order.
export function initBoot() {
    // One-time move of persisted page settings from the app's earlier name (aml-x / aml_x -> adam-x / adam_x).
    try {
        for (const k of Object.keys(localStorage)) {
            if (!/^aml[-_]/.test(k)) continue;
            const n = 'adam' + k.slice(3);
            if (localStorage.getItem(n) === null) localStorage.setItem(n, localStorage.getItem(k));
            localStorage.removeItem(k);
        }
    } catch (_) {}

    if (window.__adamEngineInjected) throw new Error('[Adam] double-injection guard');

    window.__adamEngineInjected = true;

    ENGINE = window._adamEngineURL || 'https://127.0.0.1:20025';

    // HTTPS origin for MV <video src> (engine serves TLS on the same port).
    // A real HTTPS origin avoids the mixed-content block AND the custom-protocol seek bug
    // (electron#38749) → Chrome's native byte-range seeking works.
    _ADAM_DEBUG = !!(window.adamBridge?.isDev || window.adamBridge?.debug) || localStorage.getItem('_ADAM_DEBUG') === '1';
}
