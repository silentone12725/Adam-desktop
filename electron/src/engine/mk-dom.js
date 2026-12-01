// Pure DOM/cookie accessors used throughout engine-playback.js. No shared state — each call
// re-reads the DOM/cookie, so there is nothing to keep in sync by extracting these.

// getMKAudio — the <audio> element MusicKit (or our own MSE pipe) is driving.
export function getMKAudio() {
    return document.getElementById('apple-music-player') || document.querySelector('audio') || null;
}

// getMUT — the Media User Token MusicKit JS leaves in a cookie, read directly (no mk.* call
// touches it, and some requests need it before MusicKit has finished initialising).
export function getMUT() {
    const c = document.cookie.split(';').find(s => s.trim().startsWith('media-user-token='));
    return c ? decodeURIComponent(c.trim().slice('media-user-token='.length)) : '';
}
