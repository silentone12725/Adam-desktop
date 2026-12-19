// Adapted from silentone12725/apple-music-linux PR #1 (https://github.com/silentone12725/apple-music-linux/pull/1), Adam naming.
// MusicKit's CDN playbackActions can omit PLAY/NEXT/PREVIOUS while libvlc has
// a valid independent session. Use the existing transport slots, with controls
// whose availability follows that session rather than an empty MediaSource.
export function installTransportControls({ root = document, state, command }) {
    const original = new Map();
    // SF Symbols proportions as the native transport has them: filled glyphs with rounded corners (a round-joined
    // stroke in the fill colour), at the native 28 px, so the injected buttons sit with the rest of the controls.
    const SVG = 'viewBox="0 0 32 28" width="28" height="28" aria-hidden="true"';
    const ROUND = 'fill="currentColor" stroke="currentColor" stroke-width="2.4" stroke-linejoin="round" stroke-linecap="round"';
    const playIcon = `<svg ${SVG}><path ${ROUND} d="M11 6.2v15.6c0 .9 1 1.4 1.8.9l12.4-7.8c.7-.4.7-1.4 0-1.8L12.8 5.3c-.8-.5-1.8 0-1.8.9z"/></svg>`;
    const pauseIcon = `<svg ${SVG}><rect ${ROUND} x="9.6" y="5.4" width="4.2" height="17.2" rx="1.6"/><rect ${ROUND} x="18.2" y="5.4" width="4.2" height="17.2" rx="1.6"/></svg>`;
    const skipIcon = previous => `<svg ${SVG}><g ${ROUND}${previous ? ' transform="translate(32 0) scale(-1 1)"' : ''}><path d="M6.2 7.2v13.6c0 .8.9 1.2 1.5.8l8.3-6.8c.5-.4.5-1.1 0-1.5L7.7 6.4c-.6-.4-1.5 0-1.5.8zM16.6 7.2v13.6c0 .8.9 1.2 1.5.8l8.3-6.8c.5-.4.5-1.1 0-1.5l-8.3-6.9c-.6-.4-1.5 0-1.5.8z"/></g></svg>`;
    function button(host, action, icon, label) {
        let b = host.querySelector('[data-aml-transport]');
        if (!b) {
            b = root.createElement('button');
            b.dataset.amlTransport = action;
            b.dataset.testid = `aml-transport-${action}`;
            b.style.cssText = 'display:flex;align-items:center;justify-content:center;width:28px;height:28px;padding:0;border:0;background:transparent;color:inherit;cursor:pointer';
            b.onclick = event => {
                event.preventDefault(); event.stopImmediatePropagation();
                const s = state();
                if (s.active) command(action === 'play' ? (s.paused ? 'play' : 'pause') : action);
            };
            host.appendChild(b);
        }
        if (b.innerHTML !== icon) b.innerHTML = icon;
        if (b.getAttribute('aria-label') !== label) b.setAttribute('aria-label', label);
        return b;
    }
    function restore() {
        for (const [node, display] of original) node.style.display = display;
        original.clear();
        root.querySelectorAll('[data-aml-transport]').forEach(b => b.remove());
    }
    function sync() {
        const s = state();
        for (const node of original.keys()) if (!node.isConnected) original.delete(node);
        if (!s.active) { restore(); return; }
        for (const host of root.querySelectorAll('amp-playback-controls-play, amp-playback-controls-item-skip')) {
            for (const native of host.querySelectorAll('button:not([data-aml-transport])')) {
                if (!original.has(native)) original.set(native, native.style.display);
                if (native.style.display !== 'none') native.style.display = 'none';
            }
            if (host.tagName === 'AMP-PLAYBACK-CONTROLS-PLAY') {
                button(host, 'play', s.paused ? playIcon : pauseIcon, s.paused ? 'Play' : 'Pause');
            } else {
                const previous = host.getAttribute('direction') === 'previous';
                const action = previous ? 'previous' : 'next';
                const icon = skipIcon(previous);
                const b = button(host, action, icon, previous ? 'Previous track' : 'Next track');
                const disabled = previous ? !s.canPrevious : !s.canNext;
                if (b.disabled !== disabled) b.disabled = disabled;
                b.style.opacity = disabled ? '0.35' : '';
            }
        }
    }
    // React only to a replaced transport subtree, not every attribute we write.
    const observer = new MutationObserver(records => {
        if (records.some(r => [...r.addedNodes, ...r.removedNodes].some(n =>
            n.nodeType === 1 && (n.matches?.('amp-playback-controls-play, amp-playback-controls-item-skip, button') ||
                n.querySelector?.('amp-playback-controls-play, amp-playback-controls-item-skip'))))) sync();
    });
    observer.observe(root.documentElement, { childList: true, subtree: true });
    sync();
    return { sync, dispose() { observer.disconnect(); restore(); } };
}
