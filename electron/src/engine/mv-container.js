// Waits for Apple's music-video takeover container to exist in the DOM. Pure async helper: all
// state (the abort signal, timeout) is passed in by the caller.
export function getMVContainer(signal, timeoutMs = 10000) {
    return new Promise((resolve, reject) => {
        signal.addEventListener('abort', () => reject(new Error('aborted')), { once: true });
        const deadline = Date.now() + timeoutMs;
        const poll = () => {
            if (signal.aborted) return;
            const awk = document.querySelector('apple-music-video-player')
                ?.shadowRoot?.querySelector('amp-window-takeover');
            const c = awk?.querySelector('.container.takeover');
            if (c && c.offsetHeight > 0) { resolve(c); return; }
            if (Date.now() > deadline) { reject(new Error('MV container not found')); return; }
            setTimeout(poll, 100);
        };
        poll();
    });
}
