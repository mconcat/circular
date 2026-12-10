import test from 'node:test';
import assert from 'node:assert/strict';
import { presentationValue, presentationFromValue } from '../src/declaration-values.js';
import { actorCreateInputSlotFromValue } from '../src/observation-rows.js';
import { actorCatalogItemFromValue } from '../src/actor-query.js';

const target = { scope: [], local: 'peer' };
test('presentation relations and axes use their wire tags and reject unpublished names', () => {
  for (const [kind, field, name, arm, tag] of [
    ['Relative', 'relation', 'Before', 2n, 1n], ['Relative', 'relation', 'After', 2n, 2n],
    ['Align', 'axis', 'Horizontal', 3n, 1n], ['Align', 'axis', 'Vertical', 3n, 2n],
  ]) {
    const input = { collapsed: false, anchor: { kind, target, [field]: name } };
    const wire = { collapsed: false, anchor: [arm, target, tag] };
    assert.deepEqual(presentationValue(input), wire);
    assert.deepEqual(presentationFromValue(wire), input);
    for (const unknown of ['future', 'toString', 'constructor', '__proto__']) {
      assert.throws(() => presentationValue({ ...input, anchor: { kind, target, [field]: unknown } }),
        { code: kind === 'Relative' ? 'RELATION_UNKNOWN' : 'AXIS_UNKNOWN' });
    }
    assert.throws(() => presentationFromValue({ ...wire, anchor: [arm, target, 99n] }),
      { code: kind === 'Relative' ? 'RELATION_UNKNOWN' : 'AXIS_UNKNOWN' });
  }
});

const slot = constraint => ({ constraint, path: [[1n, 'value']], requirement: [1n],
  shape: [1n], snippet: null, label: null, description: null, group: null });
test('create-input domains reject unknown spellings and keep harness names in closed tags', () => {
  for (const constraint of [[1n, 'milliseconds'], [10n, 'nonzero_milliseconds'], [6n, 'tool_name'], [5n, ['claude', 'codex']]]) {
    assert.deepEqual(actorCreateInputSlotFromValue(slot(constraint)), slot(constraint));
  }
  for (const constraint of [[1n, 'seconds'], [10n, 'seconds'], [6n, 'agent_harness_name'], [6n, 'future']]) {
    assert.throws(() => actorCreateInputSlotFromValue(slot(constraint)), /create-input constraint has an unknown tag or invalid arguments/);
  }
});

const row = presentation_role => ({ actor_type: 'custom', label: 'Custom', description: '', presentation_role,
  source: false, view_config: null, config_schema: 1n, creatable: true, template_config: null,
  in_ports: [], out_ports: [], ports_unavailable_reason: null, unavailable_reason: null });
test('catalog roles reject unknown tags, arguments and arity', () => {
  for (const role of [[1n], [2n], [3n, 'source'], [3n, 'sink'], [4n, 'one'], [4n, 'keyed_many']]) {
    assert.deepEqual(actorCatalogItemFromValue(row(role)), row(role));
  }
  for (const role of [[99n], [3n, 'future'], [4n, 'future'], [4n, 'one', 'extra'], [1n, 'one'], [4n]]) {
    assert.throws(() => actorCatalogItemFromValue(row(role)), /presentation_role/);
  }
});
