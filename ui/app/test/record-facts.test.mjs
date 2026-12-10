import test from 'node:test';
import assert from 'node:assert/strict';
import { actorNode, snapshotToScene } from '../renderer/scene.mjs';
import { UNMEASURED } from '../renderer/card-size.mjs';
import { identity } from '../renderer/query.mjs';
import { projectJournal, journalStatus, projectAcceptedCommit } from '../renderer/journal.mjs';
import { numberInput } from '../renderer/view-number.mjs';
import { recordedArrivalsText } from '../renderer/arrivals.mjs';
import { views } from '../renderer/views.mjs';
import { fixture, answered, uint } from './fixtures.mjs';

const address = { scope: [], local: 'counter' };
const flow = base => ({ kind: 'Available', flow: { kind: 'Stream', shape: { kind: 'Base', base } } });
const activate = { kind: 'actor_arrival', result: [uint(1n)], actor: address, index: 0n, edge: [2n], port: '', observed_at_ms: 0n };
const data = { kind: 'actor_arrival', result: [uint(1n)], actor: address, index: 1n, port: 'event', body: 7n, observed_at_ms: 10n };
const node = { id: identity(address), address, arrivals: [activate, data], emitted: [], recordedArrivals: 2n };

test('a lifecycle notice does not increase the data arrival count beside a reading', () => {
  assert.equal(numberInput(node).acceptedArrivals.count, 1n);
  assert.equal(recordedArrivalsText(node), '1 data arrival in this window');
  assert.equal(journalStatus({ items: [activate, data], terminal: 2n }), 'held from 0.000 s');
});

test('a later column index is not a count of data values in the observed window', () => {
  const later = { ...node, arrivals: [{ ...data, index: 500n }], recordedArrivals: 501n };
  assert.equal(numberInput(later).acceptedArrivals.count, 1n);
});

test('a lifecycle notice has its own name while keeping its recorded coordinate', () => {
  const rows = projectJournal({ items: [activate, data] }, [node], () => 'counter');
  assert.equal(rows[0].eventName, 'Lifecycle notice');
  assert.equal(rows[0].index, '0');
  assert.equal(rows[1].eventName, 'Arrival');
});

test('an accepted edit describes the verb without inventing a recorded time', () => {
  const row = projectAcceptedCommit({ edit: { commitId: new Uint8Array([0xab]), commands: [
    { kind: 'RetireActor', actor: { arm: 'absolute', value: address } },
  ] }, metadata: { targetScope: [] } })[0];
  assert.equal(row.eventName, 'Actor removed');
  assert.equal(row.timeReason, 'TIME_UNRECORDED');
  assert.equal(row.time, '—');
  assert.equal(row.command.kind, 'RetireActor');
});

test('a dynamic outlet uses the display name in the port answer', () => {
  const projected = actorNode({ address, declaration: { actorType: 'custom', config: {} }, presentation: { view: { kind: 'form' } } }, {
    ports: { in_ports: [], out_ports: [{ id: '_bi1_012345', primary: true, flow: flow('string'), label: null, display_label: 'Commit' }] },
  }, { out_ports: [] }, UNMEASURED);
  assert.equal(projected.out[0][3], 'Commit');
});

test('changing the view of a form does not change the name of its generated outlet', () => {
  const projected = actorNode({ address, declaration: { actorType: 'form', config: {} }, presentation: { view: { kind: 'basic' } } }, {
    ports: { in_ports: [], out_ports: [{ id: '_bi1_012345', primary: true, flow: flow('string'), label: null, display_label: 'Commit' }] },
  }, { out_ports: [] }, UNMEASURED);
  assert.equal(projected.out[0][3], 'Commit');
});

test('a boundary actor uses its answered caption before its generated address', () => {
  const f = fixture();
  f.snapshot.value.commands = f.snapshot.value.commands.filter(c => c.kind !== 'SetPresentation');
  for (const command of f.snapshot.value.commands.filter(c => c.kind === 'UpsertActor')) command.declaration.config = { label: 'Result' };
  f.ports.value.items[0].out_ports[0].label = 'Result';
  f.snapshot.value.commands.push({ kind: 'UpsertScope', scope: { arm: 'relative', value: [] },
    declaration: { role: 'Concrete' } });
  const graph = snapshotToScene(f.snapshot, answered(f.ports), f.catalog, f.health, f.events, UNMEASURED);
  assert.equal(graph.nodes.find(n => n.address.local === 'a' && n.address.scope.length === 1).title, 'Result');
  assert.equal(graph.nodes.find(n => n.address.local === 'b').title, 'b', 'an ordinary config label is not the actor name');
});

test('numeric outputs offer number and trend views but no agent conversation', () => {
  const choices = views.choices('custom', [], 'basic', { out: [['count', flow('int')]] });
  assert.ok(choices.includes('number'));
  assert.ok(choices.includes('trend'));
  assert.ok(!choices.includes('agent'));
  assert.ok(!choices.includes('task'));
  assert.ok(!choices.includes('transcript'));
  const text = views.choices('custom', [], 'basic', { out: [['value', flow('string')]] });
  assert.ok(!text.includes('number'));
  assert.ok(!text.includes('trend'));
});
