import assert from 'node:assert/strict';
import test from 'node:test';
import * as core from '../src/index.js';
import { runWithExecutionContext, endpointOf } from '../src/internal.js';

test('agent preserves endpoint config and uses the admitted messaging ports', () => {
  const config = { harness: 'claude', endpoint: { realm: 'team', name: 'worker',
    inbound_policy: { any_known_peer: true }, inbox_capacity: 8n } };
  const commands = [];
  runWithExecutionContext({
    allocateReference: () => ({ arm: 'absolute', value: { scope: [], local: 'worker' } }), emit: command => commands.push(command),
    resolveEdge: () => assert.fail('No wire authored'),
    resolveActor(spelling, received) {
      assert.equal(spelling, 'agent');
      assert.deepEqual(received, config);
      return { declaration: { actorType: 'agent', config: received },
        ports: { inputs: ['send'].map(id => ({ id, primary: id === 'send' })),
          outputs: ['message', 'delivery'].map(id => ({ id, primary: id === 'message' })),
          defaultInput: 'send', defaultOutput: 'message' } };
    },
  }, () => {
    const actor = core.agent(config);
    assert.equal(endpointOf(actor, 'target').port, 'send');
    assert.equal(endpointOf(actor, 'source').port, 'message');
    assert.deepEqual(Object.keys(actor.in), ['send']);
    assert.deepEqual(Object.keys(actor.out), ['message', 'delivery']);
  });
  assert.deepEqual(commands[0].declaration.config, config);
  assert.equal('peer' in core, false);
});
