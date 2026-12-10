import '../renderer/views.mjs';
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { feedFaceData } from '../renderer/view-feed.mjs';
import { toolsFaceData } from '../renderer/view-tools.mjs';
import { identity } from '../renderer/query.mjs';

function collectMjs(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...collectMjs(full));
    else if (entry.name.endsWith('.mjs')) out.push(full);
  }
  return out.sort();
}

test('every Floating Canvas ESM module resolves all static imports cleanly', async () => {
  const floatDir = path.resolve(import.meta.dirname, '../float');
  const files = collectMjs(floatDir);
  assert.ok(files.length > 0, 'float directory must contain .mjs modules');
  for (const file of files) {
    await import(pathToFileURL(file).href);
  }
});

test('feedFaceData prioritizes bound webhook URL over generic viewConfig heading', () => {
  const data = feedFaceData({
    type: 'webhook',
    declaration: { config: { listen: '127.0.0.1:40123', path: '/events' } },
    viewConfig: { heading: 'Events' },
    arrivals: [],
  });
  assert.equal(data.sub, 'http://127.0.0.1:40123/events');
});

test('toolsFaceData surfaces process stdout bytes and preview instead of Empty text on blank arguments', () => {
  const actorVal = { scope: [], local: 'tools' };
  const callerStamp = [1n, 1n, { scope: [], local: 'caller' }];
  const ownStamp = [1n, 2n, actorVal];
  const stdout = new TextEncoder().encode('hello-from-tool\n');
  const arrival = {
    kind: 'actor_arrival',
    actor: actorVal,
    origin: callerStamp,
    port: 'call',
    index: { value: 1n },
    observed_at_ms: 1000n,
    body: { call: 'c1', tool: 'echo_tool', arguments: '' },
  };
  const outcome = {
    kind: 'actor_arrival',
    actor: actorVal,
    origin: ownStamp,
    index: { value: 2n },
    observed_at_ms: 1010n,
    occasion: { origin: callerStamp },
    body: {
      ok: true,
      kind: 'process_result',
      value: { exit: 0n, stdout, stderr: new Uint8Array(), egress_denied: [] },
    },
  };
  const emission = {
    kind: 'actor_emission',
    actor: actorVal,
    port: 'result',
    index: { value: 1n },
    observed_at_ms: 1010n,
    result: [0n],
    body: { call: 'c1', effect: 'spawn', value: { exit: 0n, stdout, stderr: new Uint8Array(), egress_denied: [] } },
  };
  const preprocessed = new Map([
    [arrival.index, { status: 'accepted', value: [[1n, { call: 'c1', tool: 'echo_tool', arguments: '' }, [0n]]] }],
  ]);
  const data = toolsFaceData({
    id: identity(actorVal),
    declaration: { config: { tools: { echo_tool: { effect: 'spawn' } } } },
    arrivals: [arrival, outcome],
    emitted: [emission],
    preprocessed,
  });
  assert.equal(data.pairs.length, 1);
  assert.equal(data.pairs[0].out.sizeText, '16 B');
  assert.deepEqual(data.pairs[0].in.lines, ['hello-from-tool']);
});
