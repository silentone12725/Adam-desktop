// Which folders "Delete all Adam data" lists, for each platform, from injected roots and a fake lstat.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { planWipe, cacheRoot } from '../data-wipe-plan.mjs';

const exists = (...paths) => (p) => {
    if (!paths.includes(p)) { const e = new Error('ENOENT'); e.code = 'ENOENT'; throw e; }
    return { isSymbolicLink: () => false };
};

test('Linux: config and cache folders that exist, plus an earlier name that was left behind', () => {
    const home = '/home/dev';
    const r = planWipe({
        configDir: '/home/dev/.config/adam', platform: 'linux', env: {}, home,
        lstat: exists('/home/dev/.config/adam', '/home/dev/.cache/adam', '/home/dev/.config/apple-music-linux'),
    });
    assert.deepEqual(r.targets.sort(), ['/home/dev/.cache/adam', '/home/dev/.config/adam', '/home/dev/.config/apple-music-linux']);
    assert.deepEqual(r.refused, []);
});

test('folders that do not exist are not listed, and the SDK project folders are never candidates', () => {
    const r = planWipe({
        configDir: '/home/dev/.config/adam', platform: 'linux', env: {}, home: '/home/dev',
        lstat: exists('/home/dev/.config/adam', '/home/dev/.config/musickit-sdk-linux', '/home/dev/.cache/musickit-sdk-linux'),
    });
    assert.deepEqual(r.targets, ['/home/dev/.config/adam']);
});

test('XDG_CACHE_HOME is honoured when absolute and ignored when relative', () => {
    assert.equal(cacheRoot('linux', { XDG_CACHE_HOME: '/var/cache/dev' }, '/home/dev'), '/var/cache/dev');
    assert.equal(cacheRoot('linux', { XDG_CACHE_HOME: 'relative/cache' }, '/home/dev'), '/home/dev/.cache');
    assert.equal(cacheRoot('linux', {}, '/home/dev'), '/home/dev/.cache');
    assert.equal(cacheRoot('darwin', {}, '/Users/dev'), '/Users/dev/Library/Caches');
});

test('Windows: %APPDATA%\\adam and %LOCALAPPDATA%\\adam', () => {
    const env = { APPDATA: 'C:\\Users\\dev\\AppData\\Roaming', LOCALAPPDATA: 'C:\\Users\\dev\\AppData\\Local' };
    const r = planWipe({
        configDir: 'C:\\Users\\dev\\AppData\\Roaming\\adam', platform: 'win32', env, home: 'C:\\Users\\dev',
        lstat: exists('C:\\Users\\dev\\AppData\\Roaming\\adam', 'C:\\Users\\dev\\AppData\\Local\\adam'),
    });
    assert.deepEqual(r.targets.sort(), ['C:\\Users\\dev\\AppData\\Local\\adam', 'C:\\Users\\dev\\AppData\\Roaming\\adam']);
});

test('Windows: the updater cache %LOCALAPPDATA%\\adam-updater goes too, a look-alike name does not', () => {
    const env = { APPDATA: 'C:\\Users\\dev\\AppData\\Roaming', LOCALAPPDATA: 'C:\\Users\\dev\\AppData\\Local' };
    const local = 'C:\\Users\\dev\\AppData\\Local';
    const r = planWipe({
        configDir: 'C:\\Users\\dev\\AppData\\Roaming\\adam', platform: 'win32', env, home: 'C:\\Users\\dev',
        lstat: exists('C:\\Users\\dev\\AppData\\Roaming\\adam', `${local}\\adam`, `${local}\\adam-updater`, `${local}\\adam-updater-evil`, `${local}\\adamupdater`),
    });
    assert.deepEqual(r.targets.sort(), [`${local}\\adam`, `${local}\\adam-updater`, 'C:\\Users\\dev\\AppData\\Roaming\\adam']);
    assert.deepEqual(r.refused, []);
});

test('an updater folder that is a symbolic link is refused, never followed', () => {
    const env = { APPDATA: 'C:\\Users\\dev\\AppData\\Roaming', LOCALAPPDATA: 'C:\\Users\\dev\\AppData\\Local' };
    const link = 'C:\\Users\\dev\\AppData\\Local\\adam-updater';
    const r = planWipe({
        configDir: 'C:\\Users\\dev\\AppData\\Roaming\\adam', platform: 'win32', env, home: 'C:\\Users\\dev',
        lstat: (p) => { if (p === link) return { isSymbolicLink: () => true }; const e = new Error('ENOENT'); e.code = 'ENOENT'; throw e; },
    });
    assert.deepEqual(r.targets, []);
    assert.deepEqual(r.refused.map((x) => x.path), [link]);
});

test('Windows without the environment variables falls back to the standard folders under the home folder', () => {
    const r = planWipe({
        configDir: 'C:\\Users\\dev\\AppData\\Roaming\\adam', platform: 'win32', env: {}, home: 'C:\\Users\\dev',
        lstat: exists('C:\\Users\\dev\\AppData\\Roaming\\adam', 'C:\\Users\\dev\\AppData\\Local\\adam'),
    });
    assert.equal(r.targets.length, 2);
});

test('a symbolic link is refused and nothing behind it is listed', () => {
    const r = planWipe({
        configDir: '/home/dev/.config/adam', platform: 'linux', env: {}, home: '/home/dev',
        lstat: (p) => ({ isSymbolicLink: () => p === '/home/dev/.config/adam' }),
    });
    assert.ok(!r.targets.includes('/home/dev/.config/adam'));
    assert.ok(r.refused.some((x) => x.path === '/home/dev/.config/adam' && /symbolic/.test(x.reason)));
});

test('a config folder main did not get from the expected root deletes nothing at all', () => {
    const r = planWipe({ configDir: '/home/dev/Documents/adam', platform: 'linux', env: {}, home: '/home/dev', lstat: () => ({ isSymbolicLink: () => false }) });
    assert.deepEqual(r.targets, []);
    assert.equal(r.refused.length, 1);
});

test('hostile roots are refused: the home folder is named adam, or XDG roots point at the home folder', () => {
    // home itself named "adam": ~/.config/adam is still fine, but /home/adam is never a target
    const r = planWipe({
        configDir: '/home/adam/.config/adam', platform: 'linux', env: {}, home: '/home/adam',
        lstat: exists('/home/adam/.config/adam', '/home/adam'),
    });
    assert.deepEqual(r.targets, ['/home/adam/.config/adam']);
    // a Flatpak config root at the filesystem root level is too shallow to touch
    const shallow = planWipe({
        configDir: '/adam', platform: 'linux', env: { FLATPAK_ID: 'x', XDG_CONFIG_HOME: '/' }, home: '/home/dev',
        lstat: exists('/adam'),
    });
    assert.deepEqual(shallow.targets, []);
    assert.ok(shallow.refused.length >= 1);
});

test('the real roots on this machine plan without throwing and never include foreign folders', () => {
    const r = planWipe({ configDir: new URL('.', import.meta.url).pathname && `${process.env.HOME}/.config/adam` });
    for (const t of r.targets) assert.match(t, /\/(adam|adam-updater|apple-music-linux|aml)$/);
});
