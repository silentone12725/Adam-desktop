// Pure MP4 box parsing for Sound Check (loudness normalization): find a path of nested boxes in a
// DataView and parse the ISO 23003-4 LoudnessBaseBox. No shared state.

// _scFindBox — the first box of `type` directly inside [start,end), or null.
export function _scFindBox(dv, start, end, type) {
    let p = start;
    while (p + 8 <= end) {
        let size = dv.getUint32(p);
        const t = String.fromCharCode(dv.getUint8(p + 4), dv.getUint8(p + 5), dv.getUint8(p + 6), dv.getUint8(p + 7));
        let hdr = 8;
        if (size === 1) {
            if (p + 16 > end) break; // 64-bit largesize would over-read the buffer
            size = dv.getUint32(p + 8) * 4294967296 + dv.getUint32(p + 12); hdr = 16;
        }
        if (size < hdr || p + size > end) break;
        if (t === type) return { start: p + hdr, end: p + size };
        p += size;
    }
    return null;
}

// _scFindPath — walks a sequence of nested box types from [start,end), returning the innermost
// box's body range, or null if any step in the path is missing.
export function _scFindPath(dv, start, end, path) {
    let s = start, e = end;
    for (const type of path) {
        const box = _scFindBox(dv, s, e, type);
        if (!box) return null;
        s = box.start; e = box.end;
    }
    return { start: s, end: e };
}

// _scParseLoudnessBase — a tlou/alou LoudnessBaseBox → program/anchor loudness in LKFS, or NaN.
export function _scParseLoudnessBase(dv, start, end) {
    let p = start;
    if (p + 4 > end) return NaN;
    const version = dv.getUint8(p); p += 4; // version + 3 flag bytes
    let count = 1;
    if (version >= 2) { count = dv.getUint8(p) & 0x3f; p += 1; }
    for (let i = 0; i < count && p < end; i++) {
        if (version >= 1) p += 1;   // EQ_set_ID / downmix id
        p += 3;                     // sample_peak(12) + true_peak(12)
        if (p >= end) break;
        const measCount = dv.getUint8(p); p += 1;
        for (let m = 0; m < measCount && p + 3 <= end; m++) {
            const methodDef = dv.getUint8(p), methodVal = dv.getUint8(p + 1);
            p += 3; // method_definition + method_value + reliability
            if (methodDef === 1 || methodDef === 2) return methodVal / 4.0 - 57.75;
        }
    }
    return NaN;
}
