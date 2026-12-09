// Size limits for the encrypted page store (ipc-store.mjs): a stored value, the number of keys, and the whole
// store. Pure, so it is unit-tested without Electron. All sizes are UTF-8 bytes of the JSON.
export const VALUE_MAX = 256 * 1024;
export const KEYS_MAX = 2000;
export const TOTAL_MAX = 8 * 1024 * 1024;

/** JSON size of a value in UTF-8 bytes, or -1 when it cannot be serialised. */
export function valueBytes(value) {
    let json;
    try { json = JSON.stringify(value); } catch { return -1; }
    return json === undefined ? -1 : Buffer.byteLength(json, 'utf8');
}

const entryBytes = (key, bytes) => Buffer.byteLength(key, 'utf8') + bytes + 4; // quotes, colon, comma

/**
 * Tracks the serialized size of one store object without re-serialising all of it on every write. Entries
 * the main process changes directly are picked up the first time they are seen; removed ones are dropped.
 */
export function createSizeTracker() {
    const sizes = new WeakMap();
    const sizesOf = (store) => {
        let m = sizes.get(store);
        if (!m) { m = new Map(); sizes.set(store, m); }
        return m;
    };
    const known = (store, m, key) => {
        let n = m.get(key);
        if (n === undefined) { n = entryBytes(key, Math.max(0, valueBytes(store[key]))); m.set(key, n); }
        return n;
    };
    return {
        total(store) {
            const m = sizesOf(store);
            const keys = Object.keys(store);
            let total = 0;
            for (const k of keys) total += known(store, m, k);
            if (m.size > keys.length) for (const k of [...m.keys()]) if (!Object.hasOwn(store, k)) m.delete(k);
            return total;
        },
        /** @returns {'ok'|'unserialisable'|'value-too-large'|'too-many-keys'|'store-too-large'} */
        check(store, key, value) {
            const bytes = valueBytes(value);
            if (bytes < 0) return 'unserialisable';
            if (bytes > VALUE_MAX) return 'value-too-large';
            const isNew = !Object.hasOwn(store, key);
            if (isNew && Object.keys(store).length >= KEYS_MAX) return 'too-many-keys';
            const m = sizesOf(store);
            const current = this.total(store);
            const old = isNew ? 0 : known(store, m, key);
            return current - old + entryBytes(key, bytes) > TOTAL_MAX ? 'store-too-large' : 'ok';
        },
        set(store, key, value) {
            store[key] = value;
            sizesOf(store).set(key, entryBytes(key, valueBytes(value)));
        },
        remove(store, key) {
            delete store[key];
            sizesOf(store).delete(key);
        },
    };
}
