import { authoringError } from './prepass.js';
import { createCurrentActorHandle, endpointOf } from '@circular/core/internal';
import { valueKey } from '@circular/protocol';
import { declarationAddressFromValue, edgeKeyFromDeclaration } from '@circular/protocol/declaration';
import { authoringEditAdmission } from '@circular/client';
import { resolvedPorts } from './actor-ports.js';
import { protocolExecutionRejected } from './lowering.js';

class PortSelection {
  constructor(call, side, name = null) { Object.assign(this, { call, side, name }); }
}

export function candidatePorts(call, inputs) {
  const select = (side, name) => new PortSelection(call.id, side, name);
  return { inputs, outputs: [], input: name => select('in', name), output: name => select('out', name),
    defaultInput: select('in'), defaultOutput: select('out') };
}

function endpoints(command) {
  switch (command.kind) {
    case 'UpsertEdge': case 'RetireEdge': return [command.edge.value.from, command.edge.value.to];
    case 'UpsertExportMount': return Object.values(command.declaration.roles);
    case 'UpsertActor': return (command.declaration.configRefs ?? []).map(ref => ref.from);
    default: return [];
  }
}

function candidateCommands(commands, placementOf, program) {
  const needed = new Set(), held = new Set();
  const scopeByCall = new Map();
  const producers = new Map(), readers = new Map(), previous = new Map(), upcoming = new Map();
  const key = (kind, address) => kind + valueKey(address);
  const templates = new Map(commands.filter(c => c.kind === 'UpsertTemplate').map(c => [c.name, c]));
  const requireProducer = (command, producer) => {
    if (!producer) return;
    if (!producers.has(command)) producers.set(command, []);
    producers.get(command).push(producer);
    if (!readers.has(producer)) readers.set(producer, []);
    readers.get(producer).push(command);
  };
  const byModule = new Map(program.templates?.map(t => [t.module, templates.get(t.name)]));
  for (const { referrer, resolved } of program.dependencies) {
    if (byModule.has(referrer)) requireProducer(byModule.get(referrer), byModule.get(resolved));
  }
  for (const command of commands.toReversed()) {
    if (endpoints(command).some(endpoint => endpoint.port instanceof PortSelection)) held.add(command);
    const call = placementOf(command);
    if (command.kind === 'UpsertScope' && call) scopeByCall.set(call, command);
    if (command.kind !== 'UpsertActor') continue;
    const actor = command.actor.value;
    if (call) {
      needed.add(command);
      requireProducer(command, scopeByCall.get(call));
      requireProducer(command, templates.get(call.templateName));
    }
    const id = key('actor', actor);
    if (!upcoming.has(id)) upcoming.set(id, []);
    upcoming.get(id).push(command);
  }
  for (const command of commands) {
    const read = (kind, address, forward = false) => {
      if (!address) return;
      const id = key(kind, address);
      const last = previous.get(id);
      const producer = forward && (!last || last.kind === 'RetireActor') ? upcoming.get(id)?.at(-1) : last;
      requireProducer(command, producer);
    };
    for (const endpoint of endpoints(command)) read('actor', endpoint.actor, true);
    if (command.kind === 'MoveToScope') {
      read('scope', command.target.value);
      for (const actor of command.actors) {
        read('actor', actor.value, true);
        previous.set(key('actor', { scope: command.target.value, local: actor.value.local }), command);
      }
    }
    for (const ref of command.declaration?.refs ?? []) read('actor', ref, true);
    read('actor', command.owner?.actor?.value, true);
    read('annotation', command.owner?.annotation?.value);
    read('actor', command.presentation?.anchor?.target, true);
    for (const field of ['actor', 'annotation', 'mount', 'scope']) {
      const address = command[field]?.value;
      if (!address) continue;
      read(field, address);
      const id = key(field, address);
      previous.set(id, command);
      if (command.kind === 'UpsertActor') upcoming.get(id).pop();
    }
  }
  for (const command of held) for (const reader of readers.get(command) ?? []) held.add(reader);
  for (const command of held) needed.delete(command);
  for (const command of needed) for (const producer of producers.get(command) ?? []) needed.add(producer);
  return commands.filter(command => needed.has(command));
}

function resolveCommand(command, resolve) {
  if (command.kind === 'UpsertEdge') {
    const declaration = { ...command.declaration, from: resolve(command.declaration.from), to: resolve(command.declaration.to) };
    return { ...command, declaration, edge: { ...command.edge, value: edgeKeyFromDeclaration(declaration) } };
  }
  if (command.kind === 'UpsertActor') return { ...command, declaration: { ...command.declaration,
    configRefs: command.declaration.configRefs.map(ref => ({ ...ref, from: resolve(ref.from) })) } };
  return { ...command, declaration: { ...command.declaration,
    roles: Object.fromEntries(Object.entries(command.declaration.roles).map(([role, endpoint]) => [role, resolve(endpoint)])) } };
}

export async function resolveCandidatePorts(session, scope, commands, admitted, program, origins, keep, atSource) {
  if (!admitted.placed.length) return commands;
  const placements = new Map(admitted.placed.map(call => [call.origin, call]));
  const placementOf = command => placements.get(origins.get(command));
  const handles = new Map();
  const unresolved = endpoint => endpoint.port instanceof PortSelection && !handles.has(endpoint.port.call);
  const resolve = endpoint => {
    if (!(endpoint.port instanceof PortSelection)) return endpoint;
    const { call, side, name } = endpoint.port, handle = handles.get(call);
    const selected = endpointOf(name === null ? handle : handle[side][name], side === 'out' ? 'source' : 'target');
    return { ...endpoint, port: selected.port };
  };
  let filled = commands;
  while (handles.size < admitted.placed.length) {
    const partial = candidateCommands(filled, placementOf, program);
    keep(partial);
    const answer = await authoringEditAdmission(session, scope, partial);
    if (answer.status === 'rejected') throw Object.assign(new Error('authoring admission rejected'), {
      protocol: answer, circularDiagnostics: protocolExecutionRejected(answer).diagnostics });
    const facts = new Map(answer.value.items.map(row => [
      valueKey(declarationAddressFromValue(row.actor, 'actor', 'acceptedHistory').value), row]));
    const before = handles.size;
    for (const command of partial) {
      if (command.kind !== 'UpsertActor') continue;
      const call = placementOf(command);
      if (!call || handles.has(call.id)) continue;
      const row = facts.get(valueKey(command.actor.value));
      if (!row) continue;
      const resolution = admitted.table.get(call.id);
      resolution.ports = resolvedPorts(row.in_ports, row.out_ports);
      handles.set(call.id, createCurrentActorHandle({ ...resolution, actor: command.actor, spelling: call.spelling }));
    }
    if (handles.size === before) {
      const command = filled.find(command => endpoints(command).some(unresolved));
      if (command) {
        const { actor, port } = endpoints(command).find(unresolved);
        throw authoringError('authoring.current.ports-missing', origins.get(command) ?? null, 'Admission', {
          args: [actor.local, port.side, port.name],
        });
      }
      const missing = admitted.placed.find(call => !handles.has(call.id));
      throw authoringError('authoring.current.ports-missing', missing.origin, 'Admission', { args: [missing.binding] });
    }
    filled = filled.map(command => {
      const ports = endpoints(command);
      if (!ports.some(e => e.port instanceof PortSelection) || ports.some(unresolved)) return command;
      const origin = origins.get(command);
      const resolved = atSource(origin, () => resolveCommand(command, resolve));
      if (origin) origins.set(resolved, origin);
      return resolved;
    });
  }
  for (const [i, command] of filled.entries()) {
    const reserve = admitted.reservations.get(commands[i]);
    if (reserve) atSource(origins.get(command), () => reserve(command.edge.value.from, command.edge.value.to));
  }
  return filled;
}
