// Lossless (VLC) mode flags and the remembered volume.

const _VLC_VOL_KEY = 'adam.vlcVolume';

export let _vlcVolPersist;

export function _rememberVlcVolume(v) {
    if (!(v > 0)) return;
    _vlcVolPersist = v;
    try { localStorage.setItem(_VLC_VOL_KEY, String(v)); } catch (_) {}
}

// Load-time statements, run by engine-playback.js in their original order.
export function initVlcState() {
    // Last audible VLC volume (1-200), kept across tracks and app restarts. Zero is
    // never stored, so a mute never carries into the next track.
    _vlcVolPersist = (() => {
        try {
            const v = parseInt(localStorage.getItem(_VLC_VOL_KEY), 10);
            return v > 0 && v <= 200 ? v : 100;
        } catch (_) { return 100; }
    })();
}
