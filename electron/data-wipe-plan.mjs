// Which folders "Delete all Adam data" removes. Computed only from the same roots main.mjs uses for its config
// folder plus the per-user cache root, never from anything the page sends. Pure apart from the injected
// lstat/realpath, so it can be tested for any platform.
import os from 'os';
import path from 'path';
import { lstatSync } from 'fs';
import { createRequire } from 'module';
import { configRoot } from './platform.mjs';

const { ALLOWED_NAMES, isSafeTarget } = createRequire(import.meta.url)('./wipe-helper.cjs');

const flavour = (platform) => (platform === 'win32' ? path.win32 : path.posix);

/** The per-user cache root the engine uses (os.UserCacheDir): Linux XDG_CACHE_HOME, Windows %LOCALAPPDATA%. */
export function cacheRoot(platform = process.platform, env = process.env, home = os.homedir()) {
    const p = flavour(platform);
    if (platform === 'win32') return env.LOCALAPPDATA || p.join(home, 'AppData', 'Local');
    if (platform === 'darwin') return p.join(home, 'Library', 'Caches');
    return env.XDG_CACHE_HOME && p.isAbsolute(env.XDG_CACHE_HOME) ? env.XDG_CACHE_HOME : p.join(home, '.cache');
}

/**
 * @param {{configDir: string, platform?: string, env?: object, home?: string, lstat?: (p: string) => {isSymbolicLink(): boolean}}} o
 * @returns {{targets: string[], refused: Array<{path: string, reason: string}>}} only folders that exist and pass isSafeTarget
 */
export function planWipe({ configDir, platform = process.platform, env = process.env, home = os.homedir(), lstat = lstatSync }) {
    const p = flavour(platform);
    const cfgRoot = configRoot(platform, env, home);
    const roots = [cfgRoot, cacheRoot(platform, env, home)];
    const candidates = [];
    for (const root of roots) for (const name of ALLOWED_NAMES) candidates.push(p.join(root, name));
    const refused = [];
    // main.mjs's own config folder must be one of the candidates; if it is not, something else decided it and
    // nothing is deleted rather than guessing.
    if (!candidates.includes(configDir)) return { targets: [], refused: [{ path: String(configDir), reason: 'config folder is not under the expected root' }] };

    const targets = [];
    for (const candidate of [...new Set(candidates)]) {
        let st;
        try { st = lstat(candidate); } catch { continue; } // not there: nothing to delete
        if (st.isSymbolicLink()) { refused.push({ path: candidate, reason: 'symbolic link' }); continue; }
        const safe = isSafeTarget(candidate, { platform, home });
        if (!safe.ok) { refused.push({ path: candidate, reason: safe.reason }); continue; }
        targets.push(candidate);
    }
    return { targets, refused };
}
