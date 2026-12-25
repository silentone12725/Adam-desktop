// Saved native media functions and the handles of intercepted APIs.

export let _iframePlay;

export let _nativePauseRef;

export let _origFnCall;

export let _origFnApply;

export let _nativeReqFS;

// Load-time statements, run by engine-playback.js in their original order.
export function initNativeHandles() {
    // The music.apple.com origin's HTMLMediaElement.prototype.play is gated by Chromium's
    // autoplay policy for that realm, which blocks play() on elements managed by the native
    // amp-video-player controller while MusicKit state=1 (loading). An iframe's play() from
    // a blank realm bypasses this gate and works reliably for the MV native video element.
    _iframePlay = (() => {
        try {
            const ifr = document.createElement('iframe');
            ifr.style.display = 'none';
            document.body.appendChild(ifr);
            const fn = ifr.contentWindow.HTMLMediaElement.prototype.play;
            document.body.removeChild(ifr);
            return fn;
        } catch (e) { return HTMLMediaElement.prototype.play; }
    })();

    // Captured before blockAppleCDN() or any other override — same reference Apple Music
    // saves as 'savedPause' at page-load time. Used by the MV counter-pause interceptor.
    _nativePauseRef = HTMLMediaElement.prototype.pause;

    _origFnCall = Function.prototype.call;

    _origFnApply = Function.prototype.apply;

    _nativeReqFS = Element.prototype.requestFullscreen;
}
