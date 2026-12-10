import '../renderer/views.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import { CircularUInt as UInt } from '@circular/protocol';
import { identity } from '../renderer/query.mjs';
import { taskFaceData, taskPage } from '../renderer/view-task.mjs';

for (const unreadable of [false, true]) test(`an outcome and its emissions stay with their ${unreadable ? 'unreadable' : 'readable'} input across later inlet readings`, () => {
  const actor = { scope: [], local: 'worker' }, source = { scope: [], local: 'source' };
  const stamp = (owner, seq) => [new UInt(1n), new UInt(0n), owner, new UInt(seq), new UInt(1n)];
  const ok = [new UInt(1n)];
  const turn = index => ({ kind: 'actor_arrival', actor, index, at: stamp(actor, index),
    observed_at_ms: index, port: 'in', origin: stamp(source, index), body: 'work', result: ok });
  const first = turn(1n), second = turn(2n);
  if (unreadable) {
    delete first.body;
    first.body_unreadable = { code: 'READ_UNAVAILABLE', slot: null };
  }
  const outcome = { kind: 'actor_arrival', actor, index: 3n, at: stamp(actor, 3n), observed_at_ms: 3n,
    origin: stamp(actor, 3n), occasion: { origin: first.origin }, body: { kind: 'completed', ok: true } };
  const emission = { kind: 'actor_emission', actor, index: 3n, at: stamp(actor, 4n),
    observed_at_ms: 4n, port: 'out', body: 'done', result: ok };
  for (const suppressed of [true, false]) {
    const elements = suppressed ? [[2n]] : [[1n, 'more work', ok]];
    const node = { id: identity(actor), in: [['in', null, null, null, null, true]], out: [['out', null, null, null, null, true]],
      preprocessed: new Map([[1n, { status: 'accepted', value: [[1n, 'work', ok]] }], [2n, { status: 'accepted', value: elements }]]) };
    Object.assign(node, taskPage(node, { items: [first, second, outcome, emission] }));
    const { exchanges } = taskFaceData(node);
    assert.equal(exchanges.length, 2);
    assert.equal(exchanges[0].turn.code, unreadable ? 'READ_UNAVAILABLE' : null);
    assert.equal(exchanges[0].turn.withheld, false);
    assert.equal(exchanges[0].step?.ok, true);
    assert.deepEqual(exchanges[0].answers.map(item => item.text), ['done']);
    assert.equal(exchanges[1].turn.suppressed, suppressed ? 1 : 0);
    assert.equal(exchanges[1].turn.code, suppressed ? 'TURN_SUPPRESSED' : null);
    assert.equal(exchanges[1].step, null);
    assert.deepEqual(exchanges[1].answers, []);
  }
});

for (const viaLatest of [false, true]) test(`an unreadable filtered arrival stays withheld in the ${viaLatest ? 'latest reading' : 'arrival page'}`, () => {
  const actor = { scope: [], local: 'worker' }, source = { scope: [], local: 'source' };
  const stamp = (owner, seq) => [new UInt(1n), new UInt(0n), owner, new UInt(seq), new UInt(1n)];
  const ok = [new UInt(1n)];
  const arrival = index => ({ kind: 'actor_arrival', actor, index, at: stamp(actor, index),
    observed_at_ms: index, port: 'in', origin: stamp(source, index), result: ok });
  const filtered = { ...arrival(1n), body_unreadable: { code: 'READ_UNAVAILABLE', slot: null } };
  const active = { ...arrival(2n), body: 'work' };
  const elements = [[2n, { step: { index: { value: 0n }, kind: 'filter' } }]];
  const outcome = { kind: 'actor_arrival', actor, index: 3n, at: stamp(actor, 3n), observed_at_ms: 3n,
    origin: stamp(actor, 3n), occasion: { origin: active.origin }, body: { kind: 'completed', ok: true } };
  const emission = { kind: 'actor_emission', actor, index: 3n, at: stamp(actor, 4n),
    observed_at_ms: 4n, port: 'out', body: 'done', result: ok };
  const node = { id: identity(actor), in: [['in', null, null, null, null, true]], out: [['out', null, null, null, null, true]],
    preprocessed: new Map([[2n, { status: 'accepted', value: [[1n, 'work', ok]] }]]) };
  if (viaLatest) node.latest = { received: { arrival: filtered, elements } };
  else node.preprocessed.set(1n, { status: 'accepted', value: elements });
  Object.assign(node, taskPage(node, { items: [filtered, active, outcome, emission] }));
  const [held, completed] = taskFaceData(node).exchanges;
  assert.equal(held.turn.code, 'TURN_SUPPRESSED');
  assert.equal(held.turn.withheld, true);
  assert.equal(held.open, false);
  assert.equal(held.step, null);
  assert.deepEqual(held.answers, []);
  assert.equal(completed.step.ok, true);
  assert.deepEqual(completed.answers.map(answer => answer.text), ['done']);
});
