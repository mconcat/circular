import test from 'node:test';
import assert from 'node:assert/strict';
import { wallClockOf, wallClocks } from '../renderer/wall-clock.mjs';
import { uint } from './records-peer.mjs';

test('the anchor pairs are read as milliseconds; no lifetime recorded is an empty list', () => {
  assert.deepEqual(wallClockOf({ wall_clocks: [
    { at_ms: uint(0n), wall_ms: uint(1790000000000n) },
    { at_ms: uint(96000n), wall_ms: uint(1790000900000n) },
  ] }), [{ atMs: 0, wallMs: 1790000000000 }, { atMs: 96000, wallMs: 1790000900000 }]);
  assert.deepEqual(wallClockOf({ wall_clocks: [] }), []);
  assert.deepEqual(wallClockOf(null), []);
});

test('anchor and record pairs share one fold keyed by the recorded coordinate', () => {
  const clocks = wallClocks();
  const pairs = wallClockOf({ wall_clocks: [
    { at_ms: uint(0), wall_ms: uint(1000000) }, { at_ms: uint(96000), wall_ms: uint(2000000) },
  ] });
  for (const pair of pairs) assert.equal(clocks.observe(pair), true);
  assert.equal(clocks.observe({ atMs: 0, wallMs: 1000000 }), false);
  assert.equal(clocks.observe({ atMs: 96000, wallMs: 2000000 }), false);
  assert.equal(clocks.at(-1), null);
  assert.deepEqual(clocks.at(51781), { atMs: 0, wallMs: 1000000 });
  assert.deepEqual(clocks.at(96000), { atMs: 96000, wallMs: 2000000 });
  assert.equal(clocks.observe({ atMs: 120000, wallMs: 3000000 }), true);
  assert.deepEqual(clocks.at(), { atMs: 120000, wallMs: 3000000 });
});
