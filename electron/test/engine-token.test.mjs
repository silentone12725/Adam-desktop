import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ENGINE_TOKEN, engineAuthHeaders, mayAuthorize } from '../engine-token.mjs';

const page = 'https://music.apple.com/us/browse';

test('the secret is long and goes in Authorization', () => {
    assert.match(ENGINE_TOKEN, /^[0-9a-f]{64}$/);
    assert.equal(engineAuthHeaders().Authorization, `Bearer ${ENGINE_TOKEN}`);
});

test("only Apple's page gets the secret added", () => {
    const req = (origin, extra = {}) => ({ requestHeaders: origin ? { Origin: origin } : {}, webContentsId: 1, frame: { url: page }, ...extra });
    assert.equal(mayAuthorize(req('https://music.apple.com'), 1, page), true);
    assert.equal(mayAuthorize(req('https://music.apple.com', { webContentsId: undefined }), 1, page), true); // service worker
    assert.equal(mayAuthorize(req(null), 1, page), true); // <video src>
    assert.equal(mayAuthorize(req(null, { frame: null }), 1, page), true);
    assert.equal(mayAuthorize(req('https://evil.example'), 1, page), false);
    assert.equal(mayAuthorize(req('null'), 1, page), false); // sandboxed frame
    assert.equal(mayAuthorize(req(null, { frame: { url: 'https://ads.example/x' } }), 1, page), false);
    assert.equal(mayAuthorize(req(null, { webContentsId: 2 }), 1, page), false); // a popup
    assert.equal(mayAuthorize(req(null, { webContentsId: undefined }), undefined, undefined), false);
});
