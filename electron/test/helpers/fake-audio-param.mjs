// The part of AudioParam that crossfade uses, on a caller-supplied clock (seconds).
// As in the browser, setting .value does not remove a scheduled ramp.
export function fakeAudioParam(clock = () => performance.now() / 1000) {
    let base = 1, start = null, ramp = null;
    return {
        get value() {
            if (!ramp) return base;
            const t = clock();
            if (t >= ramp.end) return ramp.to;
            return start.value + (ramp.to - start.value) * Math.max(0, (t - start.time) / (ramp.end - start.time));
        },
        set value(v) { base = v; },
        cancelScheduledValues() { start = ramp = null; },
        setValueAtTime(value, time) { base = value; start = { value, time }; },
        linearRampToValueAtTime(to, end) { ramp = { to, end }; },
    };
}
