import test from 'node:test';
import assert from 'node:assert/strict';
import { binsRequest } from '../renderer/history.mjs';

test('Journal bins cover both ends of the recorded range on the same grid', () => {
  const { args } = binsRequest([0.025, 0.125], 4);
  assert.deepEqual(args, { from_ms: 25n, to_ms: 150n, bins: 5n });
  assert.equal(binsRequest([1, 1], 4), null);
});
