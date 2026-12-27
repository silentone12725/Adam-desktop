import { test } from 'node:test';
import assert from 'node:assert/strict';
import { applePicture, clean } from './worker.js';

test('only Apple picture addresses are taken', () => {
  assert.ok(applePicture('https://is1-ssl.mzstatic.com/image/thumb/AMCArtistImages/v4/a/1920x1920bb.jpg'));
  for (const bad of ['http://is1-ssl.mzstatic.com/image/thumb/a.jpg', 'https://evil.com/image/thumb/a.jpg',
    'https://mzstatic.com.evil.com/image/thumb/a.jpg', 'https://a.mzstatic.com/other', 7]) assert.equal(applePicture(bad), false, String(bad));
});

test('coordinates out of range are refused', () => {
  const ok = { width: 1920, height: 1920, faces: [[10, -40, 600, 800]] };
  assert.deepEqual(clean(ok), ok);
  assert.ok(clean({ width: 1920, height: 1920, faces: [] }));
  for (const bad of [{ ...ok, width: 0 }, { ...ok, faces: [[1, 2, 3]] }, { ...ok, faces: [[5000, 0, 10, 10]] },
    { ...ok, faces: [[0, 0, NaN, 10]] }, { ...ok, faces: Array(65).fill([0, 0, 10, 10]) }]) assert.equal(clean(bad), null);
});
