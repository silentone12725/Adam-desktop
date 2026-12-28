// The Windows installer of the native app registers its link schemes through electron/nsis/installer.nsh, but removes
// them with its own list: the two must match, or the uninstaller leaves keys behind.
//   node --test electron/test/installer-native-nsi.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const names = (file, macro) => [...readFileSync(new URL(file, import.meta.url), 'utf8')
    .matchAll(new RegExp(`^\\s*!insertmacro ${macro} "([^"]+)"`, 'gm'))].map((m) => m[1]).sort();

test('the native uninstaller removes every scheme the installer registers', () => {
    const registered = names('../nsis/installer.nsh', 'AdamScheme');
    assert.ok(registered.length > 20, 'the scheme list was not found');
    assert.deepEqual(names('../../scripts/native-installer.nsi', 'AdamSchemeRemove'), registered);
});
