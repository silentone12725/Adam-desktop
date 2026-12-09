// Whether two tracks are sequential on the same album (same album, same artist, consecutive
// track number on the same disc) — crossfade only applies within one album's own track order,
// mirroring Android's areSequentialItems() gate (see CLAUDE.md). Pure function of the two items.
export function _xfAreSequential(a, b) {
    if (!a || !b) return false;
    const al = (a.albumName || '').trim().toLowerCase();
    const bl = (b.albumName || '').trim().toLowerCase();
    if (!al || !bl || al !== bl) return false;
    if ((a.artistName || '') !== (b.artistName || '')) return false;
    const ad = a.discNumber ?? 1, bd = b.discNumber ?? 1;
    const at = a.trackNumber, bt = b.trackNumber;
    if (!Number.isFinite(at) || !Number.isFinite(bt)) return false;
    return ad === bd && bt === at + 1;
}
