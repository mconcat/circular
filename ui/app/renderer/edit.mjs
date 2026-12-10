import { CreateAdmission } from '@circular/protocol/tables';
import { DEFAULT_EDGE_ATTRS, edgeKeyFromDeclaration, declarationAddressFromValue } from '@circular/protocol/declaration';
import { deriveBoundaryPortId, sameValue } from '@circular/protocol';
import { compactTemplateCommands, replicatorInlet, replicatorPolicy } from '@circular/generator/internal';
import { key, actorNode, landing } from './scene.mjs';
import { footprint } from './layout.mjs';
import { LENS } from './verbs.mjs';
import { retainedConfigRefs } from './config-fields.mjs';
import { readCommit } from './commits.mjs';
import { LOGIN_BUDGET_MS } from './harness-binding.mjs';
import { readFirstPage } from './query.mjs';
import { actorCreateAdmission, edit, setAgentHarness, daemonHarnesses, daemonHarnessesPageFromValue } from '@circular/client';
export const address = value => ({ arm: 'absolute', value });
export function configure(node, config, references) {
  const configRefs = retainedConfigRefs(node.declaration.configRefs, node.declaration.config, config, references);
  return { kind: 'UpsertActor', actor: address(node.address),
    declaration: { actorType: node.declaration.actorType, config, ...(configRefs?.length ? { configRefs } : {}) } };
}
export const setFlags = (node, flags) => ({ kind: 'SetFlags', actor: address(node.address), flags });
export function toggleFlag(node, flag) {
  const { bypass, mute, pause } = node.declaration.flags;
  return setFlags(node, { bypass, mute, pause, [flag]: !node.declaration.flags[flag] });
}
export const present = (node, changes, owner = { actor: address(node.address) }) => ({ kind: 'SetPresentation', owner,
  presentation: changes });
export const labelOf = typed => typed.trim() || null;
export function rename(node, typed) {
  const label = labelOf(typed);
  return label === (node.presentation?.label ?? null) ? [] : [present(node, { label })];
}
export const move = (node, x, y, owner) => present(node, { fixed: { x: BigInt(Math.round(x)), y: BigInt(Math.round(y)) } }, owner);
const same = (a, b) => a !== undefined && b !== undefined && BigInt(a.x) === b.x && BigInt(a.y) === b.y;
export const organize = (nodes, positions) => nodes.flatMap(node => {
  const at = positions.get(node.id), command = move(node, at.x, at.y);
  return same(node.presentation?.fixed, command.presentation.fixed) ? [] : [command];
});
export const dragMove = (node, x, y, owner) =>
  Math.round(x) === Math.round(node.x) && Math.round(y) === Math.round(node.y) ? [] : [move(node, x, y, owner)];
export const dragResize = (node, width, height, owner) =>
  Math.round(width) === Math.round(node.width) && Math.round(height) === Math.round(node.height) ? []
    : [present(node, { size: { w: BigInt(Math.round(width)), h: BigInt(Math.round(height)) } }, owner)];
export const carries = (node, at) => node !== undefined
  && !('x' in at ? dragMove(node, at.x, at.y) : dragResize(node, at.width, at.height)).length;
export function landed(graph, items, nodeOf = item => item.node) {
  const moving = items.map((item, i) => ({ i, at: item.at, n: nodeOf(item), minY: item.minY ?? -Infinity }))
    .filter(({ n, at, minY }) => n && (n.y < minY || dragMove(n, at.x, at.y).length));
  if (!moving.length) return items;
  const places = landing(graph, moving[0].n.scope, moving.map(({ n, at, minY }) => ({ ...footprint(n), x: at.x, y: at.y, minY })),
    new Set(moving.map(({ n }) => n.id)));
  const next = [...items];
  for (const [k, { i, at }] of moving.entries())
    if (places[k].x !== at.x || places[k].y !== at.y) next[i] = { ...items[i], at: places[k] };
  return next;
}
export function newPlace(graph, metrics, type, local, scope, at, admitted, { middle = false, config, size } = {}) {
  const registration = graph.catalog?.find(r => r.actor_type === type);
  const entry = admitted ? { address: admitted.value.actor.value, declaration: admitted.value.declaration }
    : { address: { scope, local }, declaration: { actorType: type, config: config ?? registration?.template_config } };
  const ports = admitted ? { in_ports: admitted.ports.in, out_ports: admitted.ports.out } : registration;
  const card = actorNode(entry, { ports }, registration, metrics, undefined, graph.createInputs);
  const sized = size?.(card) ?? card;
  const box = footprint(sized, middle ? { x: at.x - Number(sized.width) / 2, y: at.y - Number(sized.height) / 2 } : at);
  return { ...box, ...landing(graph, key(scope), [box])[0], card };
}
export function primaryPort(ports, side, isPrimary = port => port.primary) {
  if (!ports.length) return { refusal: { code: 'CONNECT_PORT_REQUIRED' } };
  const port = ports.length === 1 ? ports[0] : ports.find(isPrimary);
  if (port) return { port };
  return { refusal: { code: side === 'out' ? 'CIRCULAR_NO_DEFAULT_OUTPUT' : 'CIRCULAR_NO_DEFAULT_INPUT' } };
}
export const moveToScope = (nodes, target) => ({ kind: 'MoveToScope', actors: nodes.map(n => address(n.address)), target: address(target) });
export const disconnect = edge => ({ kind: 'RetireEdge', edge: address(edge.address) });
export function retargetEndpoints(graph, edge, out, inlet) {
  if (out === edge.out && inlet === edge.in) return [];
  const from = graph.nodes.find(node => node.id === edge.from), to = graph.nodes.find(node => node.id === edge.to);
  if (!from || !to) return [];
  const wire = connect(graph, from, out, to, inlet);
  return [disconnect(edge), { ...wire, declaration: { ...wire.declaration, attrs: edge.attributes } }];
}
export const retarget = (graph, edge, inlet) => retargetEndpoints(graph, edge, edge.out, inlet);
const gcd = (a, b) => { while (b !== 0n) [a, b] = [b, a % b]; return a; };
export function msToDelay(ms) {
  const n = BigInt(Math.max(0, Math.round(Number(ms))));
  if (n === 0n) return { num: 0n, den: 1n };
  const g = gcd(n, 1000n);
  return { num: n / g, den: 1000n / g };
}
export function setWireAttrs(edge, { delay = edge.attributes.delay, policy = edge.attributes.policy } = {}) {
  const attrs = { ...edge.attributes, delay, policy };
  if (sameValue(attrs, edge.attributes)) return [];
  return [{ kind: 'UpsertEdge', edge: address(edge.address), declaration: { ...edge.address, attrs } }];
}
const isChildScope = (node, scope) => scope.length === node.address.scope.length + 1
  && key(scope.slice(0, -1)) === key(node.address.scope)
  && scope.at(-1).name === node.address.local;
export function removeActors(graph, nodes) {
  const retired = new Set();
  return nodes.flatMap(node => {
    const id = key(node.address);
    if (retired.has(id)) return [];
    retired.add(id);
    return [{ kind: 'RetireActor', actor: address(node.address) }];
  });
}
export function connect(graph, from, out, to, inlet, preprocess = []) {
  const used = new Set(graph.edges.filter(edge => edge.from === from.id && edge.out === out && edge.to === to.id && edge.in === inlet)
    .map(edge => Number(edge.address.ordinal)));
  let ordinal = 0; while (used.has(ordinal)) ordinal++;
  const declaration = { from: { actor: from.address, port: out }, to: { actor: to.address, port: inlet }, ordinal,
    attrs: { ...DEFAULT_EDGE_ATTRS, preprocess } };
  return { kind: 'UpsertEdge', edge: address(edgeKeyFromDeclaration(declaration)), declaration };
}
export function mountRequest(actor, port, mounts = []) {
  const used = new Set(mounts.filter(mount => sameValue(mount.address.scope, actor.scope)).map(mount => mount.address.local));
  let local = actor.local;
  for (let suffix = 1; used.has(local); suffix++) local = `${actor.local}-${suffix}`;
  return { kind: 'UpsertExportMount', mount: address({ scope: actor.scope, local }), declaration: { roles: { request: { actor, port } } } };
}
export const readSavedHarnesses = daemon => readFirstPage(daemon, daemonHarnesses.name).then(daemonHarnessesPageFromValue);

export async function bindHarness(daemon, name, program, settings) {
  const binding = program === null ? undefined
    : (await readSavedHarnesses(daemon)).items.find(row => row.name === name);
  const pool = binding?.saved_pool;
  settings ??= binding?.saved_settings;
  return setAgentHarness(daemon, { name, program, ...(pool ? { pool } : {}), ...(settings ? { settings } : {}) });
}
export function refreshHarnessPath(daemon) {
  return setAgentHarness(daemon, { harnessPath: { budgetMs: LOGIN_BUDGET_MS } });
}
const standing = (graph, actor) => graph.nodes.some(node => key(node.address) === key(actor));
export function freshLocal(graph, scope, base) {
  let local = base;
  for (let n = 2; standing(graph, { scope, local }); n++) local = `${base}${n}`;
  return local;
}
const acceptedTag = BigInt(CreateAdmission.find(row => row.name === 'Accepted').tag);
const missingTag = BigInt(CreateAdmission.find(row => row.name === 'Missing').tag);
export const acceptedActor = item => item?.[0] === acceptedTag ? item[1] : undefined;
export async function createActor(session, graph, scope, local, registration, config) {
  const actor = address({ scope, local });
  if (standing(graph, actor.value)) throw Object.assign(new Error('ACTOR_EXISTS'), { code: 'ACTOR_EXISTS' });
  const result = await actorCreateAdmission(session, registration.actor_type, config, actor.value);
  if (result.status !== 'accepted') return result;
  const item = result.value.items[0];
  if (item?.[0] === missingTag) return { missing: item[1].missing };
  const row = acceptedActor(item);
  if (!row) throw Object.assign(new Error('ADMISSION_UNAVAILABLE'), { code: 'ADMISSION_UNAVAILABLE' });
  return { status: 'accepted', value: { kind: 'UpsertActor', actor: declarationAddressFromValue([1n, row.authored_actor], 'actor', 'mutation'),
    declaration: { actorType: row.actor_type, config: row.config } }, ports: { in: row.in_ports, out: row.out_ports } };
}
const refused = (code, message) => Object.assign(new Error(message ?? code), { code });
function newContainer(graph, nodes, parent, local, registration) {
  const actor = { scope: parent, local };
  if (standing(graph, actor)) throw refused('ACTOR_EXISTS');
  const card = actorNode({ address: actor, declaration: { actorType: registration.actor_type, config: registration.template_config } },
    { ports: registration }, registration, graph.metrics, undefined, graph.createInputs);
  const [at] = landing(graph, key(parent), [footprint(card, { x: Math.min(...nodes.map(n => n.x)), y: Math.min(...nodes.map(n => n.y)) })],
    new Set(nodes.map(n => n.id)));
  return { actor, place: move({ address: actor }, at.x, at.y) };
}
export function foldIntoNewScope(graph, nodes, parent, local, registration) {
  const { actor, place } = newContainer(graph, nodes, parent, local, registration);
  const target = [...parent, { name: local }];
  return [
    { kind: 'UpsertActor', actor: address(actor),
      declaration: { actorType: registration.actor_type, config: registration.template_config } },
    { kind: 'UpsertScope', scope: address(target), declaration: { role: 'Concrete' } },
    place,
    moveToScope(nodes, target),
  ];
}
export function foldIntoNewReplicator(graph, nodes, parent, local, registration, policy) {
  const { actor, place } = newContainer(graph, nodes, parent, local, registration);
  if (!replicatorPolicy(policy)) throw refused('authoring.prepass.replicator-policy');
  const members = new Set(nodes.map(n => n.id));
  const inCell = a => ({ ...a, scope: a.scope.slice(parent.length) });
  const relative = value => ({ arm: 'relative', value });
  const endpoint = (end, at = inCell) => ({ actor: at(end.actor), port: end.port });
  const wire = (from, to, ordinal, attrs, spell = relative) => {
    const declaration = { from, to, ordinal, attrs };
    return { kind: 'UpsertEdge', edge: spell(edgeKeyFromDeclaration(declaration)), declaration };
  };
  const value = [];
  for (const n of nodes) {
    const actor = relative(inCell(n.address)), { flags, ...declaration } = n.declaration;
    if (declaration.configRefs) declaration.configRefs = declaration.configRefs.map(reference => ({ ...reference, from: endpoint(reference.from) }));
    value.push({ kind: 'UpsertActor', actor, declaration });
    if (Object.values(flags).some(Boolean)) value.push({ kind: 'SetFlags', actor, flags });
    const presentation = Object.fromEntries(Object.entries(LENS.presentation.view(graph.declared, { actor: n.address }) ?? {})
      .filter(([axis, value]) => value != null && (axis !== 'collapsed' || value)));
    if (Object.keys(presentation).length) value.push({ kind: 'SetPresentation', owner: { actor: relative(inCell(n.address)) },
      presentation: presentation.anchor?.target ? { ...presentation, anchor: { ...presentation.anchor, target: inCell(presentation.anchor.target) } } : presentation });
    for (const scope of graph.scopes.filter(s => s.declaration && isChildScope(n, s.address)))
      value.push({ kind: 'UpsertScope', scope: relative(scope.address.slice(parent.length)), declaration: scope.declaration });
  }
  for (const mount of (graph.exportMounts ?? []).filter(m => Object.values(m.declaration.roles ?? {}).some(b => b && members.has(key(b.actor)))))
    value.push({ kind: 'UpsertExportMount', mount: relative(inCell(mount.address)), declaration: { ...mount.declaration,
      roles: Object.fromEntries(Object.entries(mount.declaration.roles).filter(([, b]) => b != null).map(([role, b]) => [role, endpoint(b)])) } });
  const boundaries = { in: new Map(), out: new Map() }, outer = [];
  const boundary = (side, inner) => {
    const at = key([inner.actor, inner.port]);
    if (boundaries[side].has(at)) return boundaries[side].get(at);
    const local = `b${new TextEncoder().encode(inner.actor.local).length}_${inner.actor.local}_${inner.port}_${side}`;
    const made = { label: `${inner.actor.local}.${inner.port}`, at: { scope: [], local },
      port: deriveBoundaryPortId(side === 'in' ? 'inlet' : 'outlet', { scope: [], local }, 0n) };
    const declaration = { actorType: side === 'in' ? 'input' : 'output', config: { label: made.label } };
    const existing = value.find(c => c.kind === 'UpsertActor' && key(c.actor.value) === key(made.at));
    if (existing && (key(existing.declaration) !== key(declaration)
      || value.some(c => c.kind === 'SetFlags' && key(c.actor.value) === key(made.at) && Object.values(c.flags).some(Boolean))))
      throw refused('boundary_synthesis_refused', `Boundary ${made.label} conflicts with actor ${local} in the cell template`);
    if (!existing) value.push({ kind: 'UpsertActor', actor: relative(made.at), declaration });
    value.push(side === 'in' ? wire({ actor: made.at, port: made.port }, endpoint(inner), 0, DEFAULT_EDGE_ATTRS)
      : wire(endpoint(inner), { actor: made.at, port: made.port }, 0, DEFAULT_EDGE_ATTRS));
    boundaries[side].set(at, made);
    return made;
  };
  const inlet = primaryPort(registration.in_ports ?? [], 'in');
  for (const edge of graph.edges) {
    const from = members.has(edge.from), to = members.has(edge.to), { ordinal } = edge.address;
    if (from && to) value.push(wire(endpoint(edge.address.from), endpoint(edge.address.to), ordinal, edge.attributes));
    else if (to) {
      boundary('in', edge.address.to);
      if (inlet.refusal) throw refused(inlet.refusal.code);
      outer.push(wire(edge.address.from, { actor, port: inlet.port.id }, ordinal, edge.attributes, address));
    } else if (from) outer.push(wire({ actor, port: boundary('out', edge.address.from).port }, edge.address.to, ordinal, edge.attributes, address));
  }
  const topics = type => value.filter(c => c.kind === 'UpsertActor' && c.declaration.actorType === type)
    .map(c => c.declaration.config?.label).sort();
  let name = 'cell';
  for (let n = 2; graph.declared.templates.has(key(name)); n++) name = `cell${n}`;
  const config = { template: name, in: topics('input'), out: topics('output'), ...policy };
  if (!replicatorInlet(config)) throw refused('authoring.prepass.template-inlet-count');
  let commands;
  try { commands = compactTemplateCommands(value); }
  catch (error) { if (typeof error?.code === 'string') throw refused(error.code, error.message); throw error; }
  return [
    { kind: 'UpsertTemplate', name, commands },
    ...removeActors(graph, nodes),
    { kind: 'UpsertActor', actor: address(actor), declaration: { actorType: registration.actor_type, config } },
    place,
    ...outer,
  ];
}
export function moveIntoScope(graph, nodes, target) {
  const placed = nodes.filter(n => n.presentation?.fixed);
  const places = landing(graph, key(target), placed.map(n => footprint(n)));
  return [...placed.flatMap((n, i) => dragMove(n, places[i].x, places[i].y)), moveToScope(nodes, target)];
}

export function uuid() {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40; b[8] = (b[8] & 0x3f) | 0x80;
  const h = [...b].map(v => v.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}
export function editor(session, issueCommitId = () => new TextEncoder().encode(uuid())) {
  let busy = false;
  const issued = new Map();
  const spell = id => Array.from(id, b => b.toString(16).padStart(2, '0')).join('');
  const readOnce = (pending, commit) => {
    const read = pending.read;
    pending.read = undefined;
    read?.(commit);
  };
  let cursor, continuous = false;
  const waits = new Set();
  const unread = () => { for (const wait of [...waits]) { waits.delete(wait); wait.resolve(false); } };
  const readThrough = until => !continuous ? Promise.resolve(false)
    : cursor >= until ? Promise.resolve(true) : new Promise(resolve => waits.add({ until, resolve }));
  return {
    get busy() { return busy; },
    authored: commit => {
      const id = spell(commit.edit.commitId), pending = issued.get(id);
      if (!pending) return false;
      issued.delete(id);
      readOnce(pending, commit);
      return true;
    },
    following: after => { unread(); cursor = after; continuous = true; },
    observed: at => { cursor = at; for (const wait of [...waits]) if (wait.until <= at) { waits.delete(wait); wait.resolve(true); } },
    release: () => { continuous = false; unread(); },
    submit: async (anchor, commands, read) => {
      if (busy) throw Object.assign(new Error('EDIT_BUSY'), { code: 'EDIT_BUSY' });
      if (!anchor?.authoringRevision || !anchor?.environment) throw Object.assign(new Error('EDIT_BASELINE_UNAVAILABLE'), { code: 'EDIT_BASELINE_UNAVAILABLE' });
      busy = true;
      try {
        const request = { scope: anchor.scope, commitId: issueCommitId(), expectedRevision: anchor.authoringRevision,
          expectedEnvironment: anchor.environment, commands };
        const id = spell(request.commitId), pending = { read };
        issued.set(id, pending);
        const result = await edit(session, request).catch(error => { issued.delete(id); throw error; });
        if (result.status === 'accepted') return { ...result, folded: readThrough(result.value.metadata.cursor).then(async folded => {
          if (pending.read) {
            const commit = await readCommit(session, anchor, result.value.metadata.cursor);
            readOnce(pending, commit && spell(commit.edit.commitId) === id ? commit : undefined);
          }
          return folded;
        }) };
        pending.read = undefined;
        if (result.status === 'rejected') issued.delete(id);
        return { ...result, command: { kind: 'Edit', ...request } };
      } finally { busy = false; }
    },
  };
}
