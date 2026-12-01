// Pure helpers for the in-app media hotkeys: formatting a bound key for display, normalizing a
// key for comparison, and recognising when a keystroke landed in a text input. No shared state —
// the current bindings map itself stays in engine-playback.js.

// _hotkeyKeyLabel — a KeyboardEvent.key value as shown in the Settings hotkey row.
export function _hotkeyKeyLabel(k) {
    if (k === ' ') return 'Space';
    const map = { ArrowRight: '→', ArrowLeft: '←', ArrowUp: '↑', ArrowDown: '↓', Escape: 'Esc' };
    if (map[k]) return map[k];
    return k.length === 1 ? k.toUpperCase() : k;
}

// _hotkeyNormalize — case-folds single-character keys so bindings compare consistently
// regardless of Shift state; named keys (Escape, ArrowLeft, …) are left as-is.
export function _hotkeyNormalize(k) { return k.length === 1 ? k.toLowerCase() : k; }

// _hotkeyTypingTarget — true when a keydown's target is a text input, so hotkeys don't fire
// while the user is typing into it.
export function _hotkeyTypingTarget(t) {
    if (!t) return false;
    const tag = t.tagName;
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || t.isContentEditable;
}
