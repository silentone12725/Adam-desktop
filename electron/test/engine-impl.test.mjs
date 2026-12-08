import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { engineImpl, engineFileName, rustEngineFileName, resolveEngineBin, engineBinCandidates } from '../platform.mjs';

const base = { resourcesPath: '/res', devDir: '/dev/res' };
const none = () => false;

test('the Go engine is the default and ADAM_ENGINE_IMPL=rust selects the Rust one', () => {
    assert.equal(engineImpl({}), 'go');
    assert.equal(engineImpl({ ADAM_ENGINE_IMPL: 'go' }), 'go');
    assert.equal(engineImpl({ ADAM_ENGINE_IMPL: 'nonsense' }), 'go');
    assert.equal(engineImpl({ ADAM_ENGINE_IMPL: 'Rust' }), 'rust');
    assert.equal(rustEngineFileName('win32'), 'engine-rs.exe');
    assert.equal(rustEngineFileName('linux'), 'engine-rs');
});

test('ADAM_ENGINE_BIN wins exactly as given, then the packaged binary, then the development one', () => {
    for (const [env, plat, name] of [[{}, 'linux', 'engine'], [{ ADAM_ENGINE_IMPL: 'rust' }, 'linux', 'engine-rs'], [{ ADAM_ENGINE_IMPL: 'rust' }, 'win32', 'engine-rs.exe'], [{}, 'win32', 'engine.exe']]) {
        const sep = (p) => path.join(...p);
        // As given: not normalised, not required to be absolute.
        assert.equal(resolveEngineBin({ ...base, env: { ...env, ADAM_ENGINE_BIN: 'rel/../bin' }, plat, packaged: true, exists: none }), 'rel/../bin');
        assert.equal(resolveEngineBin({ ...base, env, plat, packaged: true, exists: () => true }), path.join('/res', name));
        assert.equal(resolveEngineBin({ ...base, env, plat, packaged: false, exists: (p) => p === path.join('/dev/res', name) }), path.join('/dev/res', name));
        // Nothing built yet: the packaged place, so the "not found" message names a real one.
        assert.equal(resolveEngineBin({ ...base, env, plat, packaged: false, exists: none }), path.join('/res', name));
        void sep;
    }
});

test('both implementations are candidates for orphan recovery', () => {
    const goDev = path.join('/dev/res', engineFileName('linux'));
    const c = engineBinCandidates({ ...base, plat: 'linux', packaged: false, exists: (p) => p === goDev });
    assert.ok(c.includes(goDev));
    assert.ok(c.includes(path.join('/res', 'engine')) && c.includes(path.join('/res', 'engine-rs')));
    const packaged = engineBinCandidates({ ...base, plat: 'linux', packaged: true, exists: none });
    assert.deepEqual(packaged, [path.join('/res', 'engine'), path.join('/res', 'engine-rs')]);
});
