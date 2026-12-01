// Races between the reconciler's snapshot and the live repository.
//   node --test electron/test/github/reconcile-race.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { reconcile } from '../../../.github/scripts/reconcile.mjs';
import { fakeGitHub, fakeGit, release, tagRuleset, manifest, mkIssue, mkPull } from './fake-github.mjs';

const world = (over = {}) => fakeGitHub({
    issues: [mkIssue()], pulls: [mkPull()], releases: [release()], rulesets: [tagRuleset()], ...over,
});

test('an issue closed by someone else after the snapshot is not closed again', async () => {
    const w = world();
    const realGet = w.client.get;
    // The human closes the issue after collection, just before the tracker would.
    w.client.get = (path) => {
        if (path === '/issues/50') w.find(50).state = 'closed';
        return realGet(path);
    };
    const r = await reconcile({ client: w.client, git: fakeGit(), manifest });
    assert.deepEqual(r.errors, []);
    assert.equal(w.s.calls.filter((c) => c.m === 'PATCH' && c.p === '/issues/50').length, 0);
    assert.ok(!w.names(w.find(50)).includes('closed-by-tracking'), 'no closed-by-tracking label for a close the tracker did not make');
});

test('a label that was already removed is not a failure', async () => {
    const w = world({ issues: [mkIssue({ labels: [{ name: 'needs-triage' }] })] });
    const realDelete = w.client.delete;
    w.client.delete = (path) => { realDelete(path); return { ok: false, status: 404, error: 'HTTP 404' }; };
    const r = await reconcile({ client: w.client, git: fakeGit(), manifest });
    assert.deepEqual(r.errors, []);
});

test('a failed re-read before closing is reported and nothing is closed', async () => {
    const w = world();
    const realGet = w.client.get;
    w.client.get = (path) => (path === '/issues/50' ? { ok: false, status: 502, error: 'HTTP 502' } : realGet(path));
    const r = await reconcile({ client: w.client, git: fakeGit(), manifest });
    assert.equal(w.find(50).state, 'open');
    assert.match(r.errors.join('\n'), /could not re-read/);
});
