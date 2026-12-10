import { authoredPortName } from '../../protocol/src/internal/authored-port-name.js';
import { exportBindings, exportAlias, nameKey, nameParts, scopedNameKey, lookupNameKey, lookupName } from '../../generator/src/declaration-names.js';
import { resolvedPorts } from './actor-ports.js';
import { actorHandleType } from './portflow-types.js';
import { snapshotPorts } from '../../generator/src/snapshot-ports.js';
import { guardHandle, COMBINATOR_NAMES, metadataOf, createCurrentActorHandle, createCurrentEdgeHandle, emitDeclaration, endpointOf } from '@circular/core/internal';
import { authoringError } from './prepass.js';
import { actorSpelling } from '@circular/generator/internal';
import { isContainerSpelling } from '../../core/src/constructor-syntax.js';
const fail = name => { throw authoringError(`authoring.current.${name}`, null); };
const key = value => JSON.stringify(value, (_name, item) => {
  if (item && typeof item === 'object' && !Array.isArray(item)) return Object.fromEntries(Object.keys(item).sort().map(name => [name, item[name]]));
  return item;
});

const actorKeyOf = actor => actor && typeof actor === 'object' && 'arm' in actor && 'value' in actor ? actor.value : actor;
const refuse = (name, detail) => {
  throw authoringError(`authoring.current.${name}`, null, 'Host', { args: [detail] });
};
/**
 * `current.edge(source, target, { ordinal })` finds the edge by
 * its endpoints, so an input actor's outlet or a container boundary port — derived ids (`_bi1_…`) the
 * author never wrote — needs no spelled key. The endpoints resolve through the handles' own port tables
 * and the result is the same key the snapshot index already holds; an omitted ordinal is 0, as on
 * declaration. The one-argument key form is kept. A handle names its actor from the root and the index
 * key names it from the snapshot's scope (`scope`), so the search drops that scope from the handles' names.
 */
export function edgeLookup(edges, lookup, scope) {
  const fromSnapshot = actor => {
    const value = actorKeyOf(actor);
    return value && typeof value === 'object' && Array.isArray(value.scope) ? { ...value, scope: value.scope.slice(scope.length) } : value;
  };
  return (first, target, options) => {
    if (target === undefined && options === undefined) return lookup(edges, String(first));
    if (options !== undefined && (options === null || typeof options !== 'object' || Array.isArray(options)
      || Object.keys(options).some(name => name !== 'ordinal'))) {
      refuse('edge-options-invalid', 'current.edge(source, target, options) takes only { ordinal }');
    }
    const ordinal = options?.ordinal ?? 0;
    if (!Number.isSafeInteger(ordinal) || ordinal < 0) refuse('edge-options-invalid', 'wire ordinal must be a non-negative integer');
    const from = endpointOf(first, 'source'), to = endpointOf(target, 'target');
    const searched = key({ from: { actor: fromSnapshot(from.actor), port: from.port }, ordinal,
      to: { actor: fromSnapshot(to.actor), port: to.port } });
    if (!edges.has(searched)) refuse('lookup-missing', searched);
    return edges.get(searched);
  };
}

/** Pure generation from a complete immutable index. No RPC during lookup or property access. */
export function generateCurrentModule(index) {
  index = { ...index, ...Object.fromEntries(['actors', 'edges', 'scopes', 'exports', 'annotations'].map(name => [name, new Map(index[name])])) };
  for (const name of ['actors', 'exports', 'annotations']) index[name] = new Map(
    [...index[name]].map(([id, handle]) => [lookupNameKey(id), handle]));
  const lookup = (map, name) => { if (!map.has(name)) fail('lookup-missing'); return map.get(name); };
  const current = Object.freeze(guardHandle(Object.fromEntries(['actor', 'edge', 'scope', 'export', 'annotation'].map(
    (name, i) => [name, name === 'edge' ? edgeLookup(index.edges, lookup, index.anchor?.scope ?? [])
      : id => lookup(index[['actors', 'edges', 'scopes', 'exports', 'annotations'][i]], ['actor', 'export', 'annotation'].includes(name) ? lookupNameKey(String(id)) : String(id))])), 'circular:current'));
  const exports = guardHandle(Object.create(null), 'circular:current');
  exports.current = current; exports.default = current;
  const lines = ['// Generated from the daemon authoring snapshot. Do not edit.', 'import { current } from "@circular/authoring/current";', 'export { current };', 'export default current;'];
  const declarations = ['// Generated port types from the current daemon authoring snapshot. Do not edit.', 'import type { CircularValue } from "@circular/protocol";', 'import type { CurrentHandleMode, SourceEndpoint, TargetEndpoint } from "@circular/core";', 'import type { CurrentLookupNamespace } from "@circular/authoring";', 'export declare const current: CurrentLookupNamespace;', 'export default current;'];
  const actorType = prefix => {
    const parent = nameParts(prefix);
    const children = [...index.actors.keys()].filter(name => {
      const parts = nameParts(name);
      return parts.length === parent.length + 1 && nameKey(parts.slice(0, -1)) === prefix;
    });
    const handle = index.actors.get(prefix);
    const metadata = metadataOf(handle);
    const base = actorHandleType({ ...metadata, currentHandle: handle });
    return !Object.hasOwn(handle, 'actors') ? base : base + ' & { readonly actors: { ' + children.map(name => `readonly ${JSON.stringify(nameParts(name).at(-1))}: ${actorType(name)};`).join(' ') + ' } }';
  };
  const roots = [...index.actors].filter(([key]) => nameParts(key).length === 1);
  const locals = exportBindings(roots.map(([key]) => nameParts(key)[0]), ['current']);
  for (const [key, handle] of roots) {
    const name = nameParts(key)[0];
    if (Object.hasOwn(exports, name)) fail('export-collision');
    exports[name] = handle;
    const identifier = locals.get(name);
    lines.push(`const ${identifier} = current.actor(${JSON.stringify(lookupName(nameParts(key)))});`);
    lines.push(exportAlias(identifier, name));
    declarations.push(`declare const ${identifier}: ${actorType(key)};`);
    declarations.push(exportAlias(identifier, name));
  }
  return Object.freeze({ anchor: index.anchor, current, exports: Object.freeze(exports),
    text: lines.join('\n') + '\n', declarations: declarations.join('\n') + '\n' });
}

/** Snapshot then port facts on the same session, fenced by the exact authoring revision. */
export async function hydrateCurrentProject(session, scope, pageLimit, suppliedSnapshot = null) {
  const result = await snapshotPorts(session, scope, pageLimit, suppliedSnapshot);
  if (result.status !== 'accepted') fail('snapshot-incomplete');
  const facts = await result.readPorts(key);
  if (facts.status === 'rejected') fail('ports-rejected');
  if (facts.status === 'anchor-mismatch') fail('anchor-mismatch');
  const snapshot = result.value;
  const base = snapshot.anchor.scope;
  const revision = snapshot.anchor.authoringRevision;
  const index = { anchor: snapshot.anchor, actors: new Map(), edges: new Map(), scopes: new Map(), exports: new Map(), annotations: new Map() };
  const fromRoot = value => Array.isArray(value) ? [...base, ...value] : { ...value, scope: [...base, ...value.scope] };
  const absolute = address => {
    if (address.arm !== 'relative') fail('snapshot-address');
    return { arm: 'absolute', value: fromRoot(address.value) };
  };
  const binding = value => {
    try { return scopedNameKey(value); }
    catch { fail('keyed-namespace-not-supported'); }
  };
  for (const command of snapshot.commands) {
    if (command.kind === 'UpsertActor') {
      if (COMBINATOR_NAMES.includes(command.declaration.actorType)) fail('combinator-actor-not-supported');
      const actor = absolute(command.actor), fact = facts.admissions.get(key(command.actor.value));
      if (!fact) fail('ports-missing');
      const container = isContainerSpelling(command.declaration.actorType);
      const ports = resolvedPorts(fact.in_ports, fact.out_ports);
      if (container && [ports.inputs, ports.outputs].some(rows => new Set(rows.map(authoredPortName)).size !== rows.length)) {
        fail('boundary-mismatch');
      }
      const handle = createCurrentActorHandle({ actor, declaration: command.declaration, revision: revision.revision,
        spelling: actorSpelling(command.declaration.actorType, command.actor.value.scope, command.declaration.config), ports });
      if (container) {
        Object.defineProperty(handle, 'actors', { enumerable: true, value: Object.create(null) });
      }
      index.actors.set(binding(command.actor.value), handle);
    } else if (command.kind === 'UpsertEdge') {
      const endpoint = p => ({ ...p, actor: { arm: 'absolute', value: fromRoot(p.actor) } });
      const declaration = { from: endpoint(command.declaration.from), to: endpoint(command.declaration.to),
        ordinal: command.declaration.ordinal, attrs: command.declaration.attrs };
      const edge = { arm: 'absolute', value: { from: { ...command.declaration.from, actor: declaration.from.actor.value },
        to: { ...command.declaration.to, actor: declaration.to.actor.value }, ordinal: declaration.ordinal } };
      index.edges.set(key(command.edge.value), createCurrentEdgeHandle({ edge, declaration }));
    } else if (command.kind === 'UpsertScope') {
      const address = absolute(command.scope);
      index.scopes.set(key(command.scope.value), Object.freeze(guardHandle({ id: address, remove: () => emitDeclaration({ kind: 'RetireScope', scope: address }) }, 'current.scope')));
    } else if (command.kind === 'UpsertExportMount' || command.kind === 'UpsertAnnotation') {
      const mount = command.kind === 'UpsertExportMount', field = mount ? 'mount' : 'annotation';
      const address = absolute(command[field]);
      const bindingKey = binding(command[field].value);
      index[mount ? 'exports' : 'annotations'].set(bindingKey, Object.freeze(guardHandle({
        [mount ? 'name' : 'id']: lookupName(nameParts(bindingKey)),
        remove: () => emitDeclaration({ kind: mount ? 'RetireExportMount' : 'RetireAnnotation', [field]: address }) }, mount ? 'current.export' : 'current.annotation')));
    }
  }
  for (const [name, handle] of index.actors) {
    const parts = nameParts(name);
    if (parts.length === 1) continue;
    const parent = index.actors.get(nameKey(parts.slice(0, -1)));
    const child = parts.at(-1);
    if (!parent || !Object.hasOwn(parent, 'actors') || Object.hasOwn(parent.actors, child)) fail('namespace-collision');
    Object.defineProperty(parent.actors, child, { enumerable: true, value: handle });
  }
  for (const handle of index.actors.values()) {
    if (Object.hasOwn(handle, 'actors')) Object.freeze(handle.actors);
    Object.freeze(handle);
  }
  return { snapshot, index, module: generateCurrentModule(index) };
}
