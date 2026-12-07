// Workflow guards must survive a repository rename: nothing may hard-code the repository name.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const dir = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../../.github/workflows');

test('no workflow compares github.repository to a literal name', () => {
    for (const f of readdirSync(dir).filter((n) => n.endsWith('.yml'))) {
        const text = readFileSync(path.join(dir, f), 'utf8');
        assert.doesNotMatch(text, /github\.repository\s*==\s*'/, `${f} hard-codes the repository name; use github.repository_owner`);
    }
});

test('the tracker runs the default branch script whatever event started it', () => {
    const text = readFileSync(path.join(dir, 'tracking.yml'), 'utf8');
    assert.match(text, /ref:\s*\$\{\{\s*github\.event\.repository\.default_branch/);
});
