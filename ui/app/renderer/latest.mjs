import { actorLatestEmissions, actorLatestReceived, actorLatestEmissionsPageFromValue } from '@circular/client';
import { actorIdentityValue } from '@circular/protocol/establishment';
import { actorKey, identity, journalRows, readCompleteAnswer } from './query.mjs';
import { observeActors } from './scene.mjs';
import { isEmission, receivedRows, readInlets, inletValues } from './arrivals.mjs';
import { sessionLost } from './attachment.mjs';
import { inSpace, readFailureCode } from './reasons.mjs';

function newer(row, held) {
  if (!held) return true;
  for (const i of [0, 1, 3, 4]) {
    const a = row.at[i].value, b = held.at[i].value;
    if (a !== b) return a > b;
  }
  return false;
}

function mergeOutlets(held, incoming) {
  if (!incoming) return held;
  const byPort = new Map(held?.otherOutlets?.map(row => [row.port, row]));
  if (held) {
    const { otherOutlets, ...head } = held;
    byPort.set(head.port, head);
  }
  let newest = held, changed = false;
  const { otherOutlets, turn_emissions, ...head } = incoming;
  for (const row of [...(otherOutlets ?? turn_emissions ?? []), head]) {
    if (!newer(row, byPort.get(row.port))) continue;
    byPort.set(row.port, row);
    if (newer(row, newest)) newest = row;
    changed = true;
  }
  if (!changed) return held;
  const latest = byPort.get(newest.port);
  byPort.delete(newest.port);
  return { ...latest, otherOutlets: [...byPort.values()] };
}

async function emissionRows(session, lens) {
  const page = await readCompleteAnswer(session, actorLatestEmissions.name, null, journalRows, lens);
  const actors = new Map();
  for (const row of actorLatestEmissionsPageFromValue(page).items) {
    const id = actorKey(row.actor);
    actors.set(id, mergeOutlets(actors.get(id), row));
  }
  return actors;
}

export async function recordedLatest(session, graph, lens) {
  let emissions, emissionCode;
  try { emissions = await emissionRows(session, lens); }
  catch (error) { emissionCode = readFailureCode(error); }
  const patches = await readInlets(session, graph.nodes, node => receivedRows(node, { items: node.arrivals }));
  return observeActors(graph, node => {
    const preprocessed = patches.get(node.id)?.preprocessed, arrivals = receivedRows(node, { items: node.arrivals });
    const edgeArrivals = new Map();
    let received = null, previousReceived, receivedCode;
    for (const row of arrivals) {
      if (row.edge) edgeArrivals.set(identity(row.edge), row.index);
      const result = preprocessed?.get(row.index), answer = inletValues(result);
      if (result?.status !== 'accepted') { receivedCode = answer.code; continue; }
      if (answer.values.length) {
        previousReceived = received;
        received = { arrival: row, elements: result.value };
        receivedCode = undefined;
      }
    }
    if (!received && !receivedCode && node.recordedArrivals > (node.arrivals?.length ?? 0))
      receivedCode = 'ARRIVAL_UNOBSERVED';
    return { preprocessed, latest: { emission: emissions?.get(node.id) ?? null, emissionCode,
      received, previousReceived, receivedCode, edgeArrivals } };
  });
}

export function latestObservation(session, publish) {
  const actors = new Map(), pending = new Map();
  let windows = new Set(), standing = false;

  async function emissions(added) {
    let rows, emissionCode;
    try {
      rows = await emissionRows(session);
    } catch (error) { emissionCode = readFailureCode(error); }
    const changed = new Set();
    for (const actor of added) {
      if (actors.get(actor.id) !== actor) continue;
      actor.latest = rows
        ? { ...actor.latest, emission: mergeOutlets(actor.latest.emission, rows.get(actor.id)) ?? null, emissionCode: undefined }
        : { ...actor.latest, emissionCode };
      changed.add(actor.id);
    }
    if (changed.size) publish(changed);
  }

  async function receive(id) {
    if (pending.has(id)) { pending.set(id, true); return; }
    do {
      const actor = actors.get(id);
      if (!windows.has(id)) break;
      pending.set(id, false);
      let received, receivedCode, edgeArrivals;
      try {
        const answer = await actorLatestReceived(session, actorIdentityValue(actor.address));
        if (answer.status === 'accepted') {
          const { arrival, elements, edge_arrivals } = answer.value;
          received = arrival === null ? null : { arrival, elements };
          edgeArrivals = new Map(edge_arrivals.map(([edge, index]) => [identity(edge), index]));
        } else receivedCode = inSpace('Query', answer.diagnostics[0].code);
      } catch (error) {
        if (sessionLost.has(error.code)) break;
        receivedCode = readFailureCode(error);
      }
      if (actors.get(id) === actor && windows.has(id)) {
        const latest = actor.latest;
        const previousReceived = received?.arrival.index === latest.received?.arrival.index
          ? latest.previousReceived : latest.received;
        actor.latest = { ...latest, previousReceived, received, receivedCode, edgeArrivals };
        await publish(new Set([id]), Boolean(edgeArrivals?.size));
      }
    } while (pending.get(id));
    pending.delete(id);
  }

  return {
    project(graph, ids, inlets) {
      return observeActors(graph, node => {
        const actor = actors.get(node.id), before = node.latest;
        if (standing && actor?.latest.emission && actor.latest.emission !== before?.emission) {
          actor.latest = { ...actor.latest, previousEmission: before?.emissionCode ? undefined : before?.emission };
        }
        return { ...inlets?.get(node.id), latest: actor?.latest };
      }, ids);
    },
    sync(nodes, receives) {
      const previous = windows, added = [], changed = new Set(), present = new Set();
      windows = receives;
      for (const node of nodes) {
        present.add(node.id);
        let actor = actors.get(node.id);
        const sameLife = actor?.address === node.address;
        if (!sameLife) {
          actor = { id: node.id, address: node.address, latest: {} };
          actors.set(node.id, actor);
          added.push(actor);
          if (node.latest !== undefined) changed.add(node.id);
        }
        const wanted = receives.has(node.id);
        if (wanted === (sameLife && previous.has(node.id))) continue;
        if (wanted && standing) void receive(node.id);
        if (!wanted) {
          const { received, receivedCode, previousReceived, edgeArrivals, ...latest } = actor.latest;
          actor.latest = latest;
          changed.add(node.id);
        }
      }
      for (const id of actors.keys()) if (!present.has(id)) actors.delete(id);
      if (changed.size) publish(changed);
      if (!standing || added.length) return emissions(added);
    },
    stood() {
      standing = true;
      for (const id of windows) void receive(id);
    },
    batch(fresh) {
      const arrivals = new Map(), emissions = new Map();
      for (const row of fresh) {
        const id = actorKey(row.actor);
        if (isEmission(row)) {
          const actor = actors.get(id);
          if (!actor) continue;
          const held = emissions.get(actor) ?? actor.latest.emission;
          const merged = mergeOutlets(held, row);
          if (merged !== held) emissions.set(actor, merged);
        } else if (row.kind === 'actor_arrival' && windows.has(id)) {
          arrivals.set(id, actors.get(id));
        }
      }
      for (const [actor, emission] of emissions)
        actor.latest = { ...actor.latest, emission, emissionCode: undefined };
      return arrivals;
    },
    received(arrivals) {
      for (const [id, actor] of arrivals)
        if (actors.get(id) === actor && windows.has(id)) void receive(id);
    },
    leave() { actors.clear(); windows.clear(); pending.clear(); },
  };
}
