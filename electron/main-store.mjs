// Preferences and the encrypted store.
import { default as path } from 'path';
import { existsSync, readFileSync as readFile, copyFileSync } from 'fs';
import { readFile as readFileAsync } from 'fs/promises';
import { migrateStoreKeys } from './platform.mjs';
import { writeFileAtomicSync, writeFileAtomic } from './atomic-write.mjs';
import { ensurePrivateDir } from './private-fs.mjs';
import { safeStorage, CONFIG_DIR, PREF_FILE } from './main-env.mjs';
import { shared } from './main-shared.mjs';

export function loadPrefs() {
    try { return JSON.parse(readFile(PREF_FILE, 'utf8')); } catch (e) {
        // A missing file is a fresh install. Anything else (a locked or corrupt file) is kept once beside the original,
        // because the next save writes a file holding only what that save changed.
        if (e?.code !== 'ENOENT') { try { if (!existsSync(`${PREF_FILE}.unreadable`)) copyFileSync(PREF_FILE, `${PREF_FILE}.unreadable`); } catch { /* nothing to keep */ } }
        return {};
    }
}

export function savePrefs(p) {
    ensurePrivateDir(CONFIG_DIR);
    writeFileAtomicSync(PREF_FILE, JSON.stringify(p, null, 2));
}

export let STORE_FILE;

export let _storeCache = null;    // in-memory cache to avoid race on rapid writes

// One load in flight at a time: the page fires many store reads at start-up, and two overlapping loads would each
// install their own object, so a write made to the first one was lost when the second replaced it.
let _storeLoading = null;

export function _storeLoad() {
    if (_storeCache) return Promise.resolve(_storeCache);
    _storeLoading ??= (async () => {
        try {
            const raw = await readFileAsync(STORE_FILE);
            const enc = safeStorage.isEncryptionAvailable();
            _storeCache = enc
                ? JSON.parse(safeStorage.decryptString(raw))
                : JSON.parse(raw.toString('utf8'));
            if (migrateStoreKeys(_storeCache)) { shared._storeDirty = true; _storeFlush(); }
        } catch (e) {
            _storeCache = {};
            // A file that exists but cannot be read (the keyring not unlocked yet, a torn write) would be replaced by the
            // empty store on the next flush. Keep the first copy aside so the history is recoverable.
            if (e?.code !== 'ENOENT') {
                try { if (!existsSync(`${STORE_FILE}.unreadable`)) copyFileSync(STORE_FILE, `${STORE_FILE}.unreadable`); } catch { /* nothing to keep */ }
            }
        }
        return _storeCache;
    })().finally(() => { _storeLoading = null; });
    return _storeLoading;
}

let _storeWrite;

export let _storeWritesPending = 0;         // flushes queued or running: their data is not on disk yet even though _storeDirty is false

// _storeFlushNow writes the store now and resolves to whether that write succeeded.
export function _storeFlushNow() {
    if (shared._storeFlushTimer) { clearTimeout(shared._storeFlushTimer); shared._storeFlushTimer = null; }
    let ok = false;
    _storeWritesPending++;
    _storeWrite = _storeWrite.then(async () => {
        try {
            if (!_storeCache) { ok = true; return; }
            ensurePrivateDir(CONFIG_DIR);
            const enc = safeStorage.isEncryptionAvailable();
            const json = JSON.stringify(_storeCache);
            shared._storeDirty = false; // before the await: a change made while this writes marks it dirty again
            await writeFileAtomic(STORE_FILE, enc ? safeStorage.encryptString(json) : json);
            ok = true;
        } catch (e) {
            shared._storeDirty = true;
            console.warn('[Adam] store flush failed:', e.message);
        } finally { _storeWritesPending--; }
    });
    return _storeWrite.then(() => ok);
}

export function _storeFlush() {
    if (shared._storeFlushTimer) return;
    shared._storeFlushTimer = setTimeout(() => {
        shared._storeFlushTimer = null;
        if (!shared._storeDirty || !_storeCache) return;
        shared._storeDirty = false;
        _storeWritesPending++;
        _storeWrite = _storeWrite.then(async () => {
            try {
                ensurePrivateDir(CONFIG_DIR);
                const enc = safeStorage.isEncryptionAvailable();
                const json = JSON.stringify(_storeCache); // latest state when this step runs
                await writeFileAtomic(STORE_FILE, enc ? safeStorage.encryptString(json) : json);
            } catch (e) {
                shared._storeDirty = true; // keep the change; the next flush retries
                console.warn('[Adam] store flush failed:', e.message);
            } finally { _storeWritesPending--; }
        });
    }, 200);
}

// Convenience for IPC handlers (store:write, lastfm/lb/drm credential writes): the usual
// "mark dirty, flush debounced" pair in one call.
export function _storeDirtyFlush() { shared._storeDirty = true; _storeFlush(); }

// Load-time statements, run by engine-playback.js in their original order.
export function initStore() {
    // ── Encrypted store ───────────────────────────────────────────────────────────
    // Per-key AES-256-GCM encryption via Electron safeStorage (OS keyring / DPAPI).
    // Falls back to plaintext in the same file if safeStorage is unavailable.
    STORE_FILE = path.join(CONFIG_DIR, 'adam-store.enc');

    _storeWrite = Promise.resolve();
}
