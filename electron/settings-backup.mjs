// Settings backup: one JSON file holding the app's preferences, the manual EQ and the output presets. Secrets (Last.fm and
// ListenBrainz tokens, the Apple session) live in the encrypted store and are never part of it.

export const BACKUP_VERSION = 1;
const SECRET_KEY = /token|secret|password|session|credential|apikey|api_key/i;
const MAX_VALUE_CHARS = 20000;
const PROTO_KEYS = new Set(['__proto__', 'constructor', 'prototype']);

// Only plain data under identifier keys goes in or out; main-owned keys (window geometry and the like) are the caller's `skip`.
export function cleanPrefs(prefs, skip = new Set()) {
    const out = {};
    for (const [k, v] of Object.entries(prefs || {})) {
        if (!/^[A-Za-z_][\w.-]{0,63}$/.test(k) || SECRET_KEY.test(k) || PROTO_KEYS.has(k) || skip.has(k)) continue;
        if (v === undefined || typeof v === 'function') continue;
        let text;
        try { text = JSON.stringify(v); } catch { continue; }
        if (text.length > MAX_VALUE_CHARS) continue;
        out[k] = JSON.parse(text);
    }
    return out;
}

export function buildBackup({ prefs, eq, skip, now = new Date() }) {
    return { app: 'adam', version: BACKUP_VERSION, created: now.toISOString(), prefs: cleanPrefs(prefs, skip), eq: eq ?? null };
}

// Returns {prefs, eq} or throws a message fit for the user.
export function parseBackup(text, skip) {
    let b;
    try { b = JSON.parse(text); } catch { throw new Error('This is not an Adam backup file.'); }
    if (!b || b.app !== 'adam' || typeof b.version !== 'number') throw new Error('This is not an Adam backup file.');
    if (b.version > BACKUP_VERSION) throw new Error('This backup was made by a newer version of Adam.');
    if (b.prefs != null && (typeof b.prefs !== 'object' || Array.isArray(b.prefs))) throw new Error('The backup’s preferences are damaged.');
    return { prefs: cleanPrefs(b.prefs, skip), eq: b.eq ?? null };
}
