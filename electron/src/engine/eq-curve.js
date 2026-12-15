// The response of a parametric EQ, computed from the same type, frequency, gain and Q the WebAudio chain hands its BiquadFilterNodes
// (RBJ cookbook coefficients; WebAudio's shelves use S = 1). Only enabled bands count, and an EQ with none is Off, which also
// bypasses the preamp, so the curve is flat.

function coeffs(b, sr) {
    const A = Math.pow(10, b.gain / 40), w0 = 2 * Math.PI * b.freq / sr, cos = Math.cos(w0), sin = Math.sin(w0);
    if (b.type === 'LSC' || b.type === 'HSC') {
        const al = sin / 2 * Math.SQRT2, t = 2 * Math.sqrt(A) * al;
        if (b.type === 'LSC') {
            return [A * ((A + 1) - (A - 1) * cos + t), 2 * A * ((A - 1) - (A + 1) * cos), A * ((A + 1) - (A - 1) * cos - t),
                (A + 1) + (A - 1) * cos + t, -2 * ((A - 1) + (A + 1) * cos), (A + 1) + (A - 1) * cos - t];
        }
        return [A * ((A + 1) + (A - 1) * cos + t), -2 * A * ((A - 1) + (A + 1) * cos), A * ((A + 1) + (A - 1) * cos - t),
            (A + 1) - (A - 1) * cos + t, 2 * ((A - 1) - (A + 1) * cos), (A + 1) - (A - 1) * cos - t];
    }
    const al = sin / (2 * b.q);
    return [1 + al * A, -2 * cos, 1 - al * A, 1 + al / A, -2 * cos, 1 - al / A];
}

function magDb(c, f, sr) {
    const w = 2 * Math.PI * f / sr, c1 = Math.cos(w), s1 = Math.sin(w), c2 = Math.cos(2 * w), s2 = Math.sin(2 * w);
    const nr = c[0] + c[1] * c1 + c[2] * c2, ni = -(c[1] * s1 + c[2] * s2);
    const dr = c[3] + c[4] * c1 + c[5] * c2, di = -(c[4] * s1 + c[5] * s2);
    return 10 * Math.log10((nr * nr + ni * ni) / (dr * dr + di * di));
}

export function isOff(settings) {
    return !(settings?.bands || []).some(b => b.enabled && b.freq > 0 && b.q > 0);
}

// dB at each frequency in freqs.
export function responseDb(settings, freqs, sr = 48000) {
    if (isOff(settings)) return freqs.map(() => 0);
    const cs = settings.bands.filter(b => b.enabled && b.freq > 0 && b.q > 0 && b.freq < sr / 2).map(b => coeffs(b, sr));
    return freqs.map(f => (settings.preamp || 0) + cs.reduce((db, c) => db + magDb(c, f, sr), 0));
}

export function logFreqs(n = 160, lo = 20, hi = 20000) {
    return Array.from({ length: n }, (_, i) => lo * Math.pow(hi / lo, i / (n - 1)));
}
