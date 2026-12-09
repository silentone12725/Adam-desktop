// Logs the engine's response to a gapless pre-cache request. Pure function of the fetch Response.
export function _prewarmHandlePrecache(r) {
    if (r.status === 204) console.log('[Adam Gapless] disk cache already populated — gapless ready ✓');
    else if (r.status === 202) console.log('[Adam Gapless] disk cache download started in engine background');
    else console.warn(`[Adam Gapless] precache returned unexpected ${r.status}`);
}
