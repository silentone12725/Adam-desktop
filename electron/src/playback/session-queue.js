// Containers of the play session, item types and the lyrics freeze timer.
import {
    extractItemId as _extractItemId, isVideoType as _isVideoType, extractItemType as _extractItemType,
} from '../engine/catalog.js';
import { shared } from './shared.js';

// _extractItemId / _isVideoType / _extractItemType are imported from ./engine/catalog.js above.

// Container items stay bare IDs so every index calculation below is untouched;
// the song/music-video distinction rides alongside in this map. Needed because
// _adamGoto's queue-rebuild has to name the right descriptor key, and an MV sent
// as {songs:[id]} is not a valid catalog song. Playlists can mix both types.
export const _itemTypes = new Map(); // id → 'music-videos' | 'songs'

// Remember the type of every item MK hands us, so a later cross-container jump
// can rebuild the queue with the correct descriptor.
export function _recordItemTypes(mkItems) {
    for (const it of mkItems ?? []) {
        const id = _extractItemId(it);
        if (!id) continue;
        const t = _extractItemType(it);
        if (t) _itemTypes.set(id, _isVideoType(t) ? 'music-videos' : 'songs');
    }
}

export const _isVideoId = (id) => _itemTypes.get(id) === 'music-videos';

export function _sessionFlatIds() {
    return shared._sessionContainers.flatMap(c => c.items);
}

export function _sessionFlatIdx(ci, ii) {
    let n = 0;
    for (let i = 0; i < ci; i++) n += shared._sessionContainers[i].items.length;
    return n + ii;
}

let _vlcLyricsFreezeTimer = null; // fires timeupdate at frozen pos while VLC paused (keeps karaoke at exact word)

export function _startLyricsFreeze(mkAudio) {
    if (_vlcLyricsFreezeTimer) return;
    _vlcLyricsFreezeTimer = setInterval(
        () => mkAudio.dispatchEvent(new Event('timeupdate')), 100);
}

export function _stopLyricsFreeze() {
    if (!_vlcLyricsFreezeTimer) return;
    clearInterval(_vlcLyricsFreezeTimer);
    _vlcLyricsFreezeTimer = null;
}
