// Discord presence, deep links and scrobbling (page side).
import { isVideoType as _isVideoType } from '../engine/catalog.js';
import { getMKAudio } from '../engine/mk-dom.js';
import { _histArtUrl } from '../engine/queue-history-view.js';
import { _deepLinkOpen } from '../engine/deep-link-actions.js';
import { _mkInstance } from './mk-session.js';
import { _resumeCurrentPositionSec } from './resume.js';
import { shared } from './shared.js';

export function _isPausedNow() {
    if (shared._vlcMode) return shared._vlcPaused;
    if (shared._activeMvControls) return shared._activeMvControls.paused;
    return getMKAudio()?.paused ?? false;
}

// ── Deep link navigation ──────────────────────────────────────────────────────
// Handles adam:// and https://music.apple.com/ URLs forwarded by main.mjs.
// MusicKit descriptor reference:
//   songs:       mk.setQueue({ song:        id })
//   albums:      mk.setQueue({ album:       id })
//   playlists:   mk.setQueue({ playlist:    id })
//   music-video: mk.setQueue({ musicVideo:  id })
//   artist:      not directly queueable — navigate via mk.changeUserStorefront or history.pushState
export function _deepLinkSetup(mk) {
    window.adamBridge?.onOpenUrl?.((intent) => {
        _deepLinkOpen(mk, intent).catch(() => {});
    });
}

export function _discordUpdateNow() {
    if (!shared._discordEnabled || !window.adamBridge?.discordUpdate) return;
    const item = _mkInstance?.nowPlayingItem;
    if (!item || !shared._currentAssetId) return;
    const a = item.attributes ?? {};
    const posSec  = _resumeCurrentPositionSec();
    const durSec  = shared._durationSec || (a.durationInMillis || 0) / 1000;
    const playing = !_isPausedNow();
    const startedAtMs = Date.now() - Math.round(posSec * 1000);

    // Build Apple Music deep-link: music.apple.com/{sf}/{type}/{slug}/{id}
    const sf       = _mkInstance?.storefrontId ?? 'us';
    const isVideo  = _isVideoType(item.type);
    const itemType = isVideo ? 'music-video' : 'song';
    const slug     = (a.name || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'track';
    const appleUrl = `https://music.apple.com/${sf}/${itemType}/${slug}/${shared._currentAssetId}`;

    window.adamBridge.discordUpdate({
        name:        a.name || '',
        artist:      a.artistName || '',
        album:       a.albumName || '',
        artworkUrl:  _histArtUrl(a.artwork, 512),
        playing,
        startedAtMs: playing ? startedAtMs : 0,
        endsAtMs:    playing && durSec ? startedAtMs + Math.round(durSec * 1000) : 0,
        appleUrl,
        isVideo,
    });
}

export async function _discordSetup() {
    try {
        const raw = await window.adamBridge?.storeRead('discordEnabled');
        shared._discordEnabled = (raw === 'true' || raw === true);
    } catch (_) {}
    const audio = getMKAudio();
    if (audio) {
        audio.addEventListener('play',  _discordUpdateNow);
        audio.addEventListener('pause', _discordUpdateNow);
    }
    // Discord rate-limits SET_ACTIVITY (~5/15s); a 10s refresh keeps both the
    // AAC and VLC paths in sync without relying on per-codec event parity.
    setInterval(() => { if (shared._discordEnabled) _discordUpdateNow(); }, 10000);
    if (shared._discordEnabled) _discordUpdateNow();
}

let _scrobbleTimer   = null; // single per-track timer feeding all connected services

async function _lastfmRefreshStatus() {
    try { const s = await window.adamBridge?.lastfmStatus(); shared._lastfmConnected = !!s?.connected; return s; }
    catch (_) { return null; }
}

async function _lbRefreshStatus() {
    try { const s = await window.adamBridge?.lbStatus(); shared._lbConnected = !!s?.connected; return s; }
    catch (_) { return null; }
}

// Fire now-playing to every connected service and schedule the scrobble once.
export function _scrobbleOnTrackChange() {
    if (_scrobbleTimer) { clearInterval(_scrobbleTimer); _scrobbleTimer = null; }
    if (!shared._lastfmConnected && !shared._lbConnected) return;
    const item = _mkInstance?.nowPlayingItem;
    if (!item) return;
    const a = item.attributes ?? {};
    const artist = a.artistName || '';
    const track  = a.name || '';
    if (!artist || !track) return;
    const durSec = shared._durationSec || (a.durationInMillis || 0) / 1000;
    const meta = {
        artist, track,
        album:       a.albumName || '',
        albumArtist: a.albumArtistName || a.artistName || '',
        duration:    durSec || undefined,
    };
    if (shared._lastfmConnected) window.adamBridge?.lastfmNowPlaying?.(meta);
    if (shared._lbConnected)     window.adamBridge?.lbNowPlaying?.(meta);
    if (durSec && durSec < 30) return; // don't scrobble tracks under 30s
    const thresholdSec = durSec ? Math.min(240, durSec / 2) : 60;
    const startedAt = Date.now();
    // Count the time the track actually plays: a pause does not bring the scrobble nearer.
    let played = 0, last = startedAt;
    const myTimer = setInterval(() => {
        if (_scrobbleTimer !== myTimer) { clearInterval(myTimer); return; }
        const now = Date.now();
        if (!_isPausedNow()) played += now - last;
        last = now;
        if (played < thresholdSec * 1000) return;
        clearInterval(myTimer);
        _scrobbleTimer = null;
        const scrob = { ...meta, timestamp: Math.floor(startedAt / 1000) };
        if (shared._lastfmConnected) window.adamBridge?.lastfmScrobble?.(scrob);
        if (shared._lbConnected)     window.adamBridge?.lbScrobble?.(scrob);
    }, 1000);
    _scrobbleTimer = myTimer;
}

export async function _scrobbleSetup() {
    await Promise.all([_lastfmRefreshStatus(), _lbRefreshStatus()]);
}
