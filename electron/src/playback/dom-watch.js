// One coalesced DOM observer shared by all watchers.
import { _powerMode, _isCharging, _setPowerMode } from './power.js';

// ── Coalesced DOM watching ────────────────────────────────────────────────────
// Apple Music mutates the DOM continuously — virtualised lists while scrolling,
// lazy artwork, shelf hydration. Every document-wide MutationObserver we add runs
// its callback on each of those mutations, so N observers x M mutations of DOM
// queries land on the main thread and surface as scroll jank. Route them through
// one shared observer instead and coalesce to a single animation frame: work per
// mutation burst becomes O(1) rather than O(M), and rAF stops delivering entirely
// while the window is hidden or occluded, so a backgrounded player costs nothing.
const _domSettleCbs = new Set();

let _domSettleObs = null;

let _domSettleQueued = false;

export function watchDomSettled(fn) {
    _domSettleCbs.add(fn);
    if (!_domSettleObs) {
        _domSettleObs = new MutationObserver(() => {
            if (_domSettleQueued) return;
            _domSettleQueued = true;
            requestAnimationFrame(() => {
                _domSettleQueued = false;
                // Snapshot: a callback may unregister itself while we iterate.
                for (const cb of [..._domSettleCbs]) {
                    try { cb(); } catch (err) { console.warn('[Adam DOM] watcher threw:', err); }
                }
            });
        });
        // documentElement covers body, so one observer serves every caller.
        _domSettleObs.observe(document.documentElement, { childList: true, subtree: true });
    }
    try { fn(); } catch (_) {}   // initial pass, matching the old observe()+call() pattern
    return () => _domSettleCbs.delete(fn);
}

// Load-time statements, run by engine-playback.js in their original order.
export function initDomWatch() {
    // RAF jitter probe — delayed 3 s so page-load jitter doesn't falsely trigger.
    // Threshold 55 ms (two missed 30fps frames) is a reliable signal of CPU throttle.
    // Skipped entirely when charging is confirmed.
    ;

    (function probeJitter() {
        setTimeout(() => {
            if (_isCharging === true) return;
            let n = 0, sum = 0, prev = performance.now();
            const probe = now => {
                if (n > 0) sum += now - prev;
                prev = now;
                if (++n < 16) { requestAnimationFrame(probe); return; }
                const avg = sum / (n - 1);
                if (avg > 55 && _powerMode === 'full') _setPowerMode('reduced');
            };
            requestAnimationFrame(probe);
        }, 3000);
    })();
}
