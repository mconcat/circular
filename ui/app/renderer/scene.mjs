import { actorIdentityFromValue, scopeIdentityFromValue } from '@circular/protocol/establishment';
import { containerCardinality, systemBoundary } from './catalog.mjs';
import { sameValue, deriveBoundaryPortId } from '@circular/protocol';
import { resolveViewConfig } from '@circular/core';

import { healthLabel, inSpace, codeText, pauseLabel, readFailureCode, reasonText } from './reasons.mjs';
import { placed, footprint, boxes } from './layout.mjs';
import { identity, readFirstPage, journalRows, domId } from './query.mjs';
import { readProblems } from './wire-inspector.mjs';
import { readInstances } from './view-instances.mjs';
import { views } from './views.mjs';
import { size, noteSize, portCaption, UNMEASURED } from './card-size.mjs';
import { place } from './placement.mjs';
import { placedChips } from './combinators.mjs';
import { distribute, viewRecords } from './arrivals.mjs';
import { recordValue } from './record-text.mjs';
import { sceneFromSnapshot } from './fold.mjs';
import { actorCatalog, authoringActorPorts } from '@circular/client';
import { readSnapshot, readPipelineHealth } from './session.mjs';
import { meantConfig } from './config-fields.mjs';
export const key = identity;
const segment = s => s.name ?? `${s.of}[${String(s.key)}]`;
export const scopeLabel = scope => scope.map(segment).join(' / ') || 'Workspace';
export const addressPath = address => '/' + [...address.scope.map(segment), String(address.local)].join('/');
export function above(scopes, address) {
  for (let n = address.length - 1; n >= 0; n--) if (scopes.has(key(address.slice(0, n)))) return n;
  return null;
}
export function scopeSteps(graph, address) {
  const ids = new Set(graph.scopes.map(scope => scope.id)), root = graph.declared.root.length, steps = [];
  for (let at = address; at.length > root;) {
    const n = above(ids, at) ?? root;
    steps.unshift({ address: at, segments: at.slice(n) });
    at = at.slice(0, n);
  }
  return steps;
}
export function unstoodActorsText(actors) {
  if (!actors?.length) return null;
  return `${reasonText('PIPELINE_ACTORS_UNSTOOD')} · ${actors.map(actor => addressPath(actorIdentityFromValue(actor))).join(', ')}`;
}
export function accepted(result) {
  if (result.status !== 'accepted') {
    const error = new Error(result.diagnostic?.message ?? result.diagnostics?.[0]?.message ?? result.status);
    error.code = inSpace('Query', result.diagnostic?.code ?? result.diagnostics?.[0]?.code);
    throw error;
  }
  return result.value;
}
export const ORIGIN = Object.freeze({ x: 72, y: 72 });
const NOTHING = Object.freeze({});
function declaredView(view, actorType, typeDefault, config, code) {
  const viewOf = views.viewOf(view?.kind, actorType, config), kind = code && !viewOf.code ? { ...viewOf, code } : viewOf;
  try {
    return { kind, config: resolveViewConfig(view?.config, typeDefault) };
  } catch (error) {
    if (error?.code !== 'CIRCULAR_VIEW_CONFIG_INVALID') throw error;
    return { kind: kind.code ? kind : { ...kind, code: error.code }, config: {} };
  }
}
function choiceOf(createInputs, { actorType, config }, declared) {
  const entry = createInputs?.entries.get(actorType);
  if (entry?.slots) return { config: meantConfig(entry, config), code: null };
  const code = !createInputs ? 'CREATE_INPUTS_UNREAD' : createInputs.diagnostic ?? (entry?.code ? 'CREATE_INPUTS_UNAVAILABLE' : null);
  return { config, code: code && views.readsLeftOut(declared, actorType, config) ? code : null };
}
export const landing = (graph, scope, asked, leaving = new Set()) =>
  place(asked, boxes({ nodes: graph.nodes.filter(n => n.scope === scope && !leaving.has(n.id)),
    notes: graph.annotations.filter(n => n.scope === scope),
    edges: graph.edges.filter(e => graph.nodes.some(n => n.id === e.to && n.scope === scope)) }, graph.metrics ?? UNMEASURED));
export function actorNode({ address, declaration, presentation = {} }, observation = NOTHING, registration, metrics, required = {in:[],out:[]}, createInputs) {
  const p = presentation, chosen = choiceOf(createInputs, declaration, p.view?.kind);
  const view = declaredView(p.view, declaration.actorType, registration?.view_config, chosen.config, chosen.code);
  const { ports, portsReason, boundaryCaption, boundary, ...seen } = observation;
  const title = p.label ?? boundaryCaption ?? address.local;
  const portLabel = (port, side, index) => port.label ?? port.display_label
    ?? (containerCardinality(registration) ? `${side === 'in' ? 'Input' : 'Output'} ${index + 1}` : null);
  const rows = {}, portsUnanswered = [];
  for (const side of ['in', 'out']) {
    rows[side] = (ports?.[side + '_ports'] ?? []).map((port, i) => {
      const row = [port.id, port.flow, undefined, portLabel(port, side, i)];
      return [...row, portCaption(row), port.primary, Boolean(port.injectable)];
    });
    for (const id of required[side]) {
      rows[side].push([id, { kind: 'Unavailable', reason: PORT_UNANSWERED }, undefined, id, id]);
      portsUnanswered.push(id);
    }
  }
  const box = size(views.of(view.kind.kind), { title, config: declaration.config, ...rows }, metrics, p.size);
  return { id: key(address), address, scope: key(address.scope), title,
    type: declaration.actorType, registration, declaration,
    presentation: p, viewKind: view.kind, viewConfig: view.config, meantConfig: chosen.config,
    ...(p.fixed ? { x: Number(p.fixed.x), y: Number(p.fixed.y) } : {}),
    ...box, ports: { in: box.in, out: box.out }, portsUnanswered,
    in: box.in.slice(0, ports?.in_ports?.length ?? 0), out: box.out.slice(0, ports?.out_ports?.length ?? 0),
    portsAvailable: Boolean(ports),
    portsUnavailableReason: ports ? null : codeText(portsReason ?? registration?.ports_unavailable_reason ?? 'PORTS_UNAVAILABLE'),
    health: null, arrivals: [], ...seen, activity: healthLabel(seen.health?.state),
    ...(boundary ? { boundary } : {}) };
}
export const PORT_UNANSWERED = 'PORT_UNANSWERED';
const shapeText = shape => ({
  Any: () => 'any', Base: () => shape.base, Variable: () => shape.name,
  Array: () => `array<${shapeText(shape.item)}>`,
  Object: () => `{${[...shape.fields.map(f => `${f.name}: ${shapeText(f.shape)}`), ...(shape.open ? ['…'] : [])].join(', ')}}`,
})[shape.kind]();
const rateText = rate => rate.kind === 'Period' ? `period ${rate.ticks}` : rate.name;
export const portShape = availability => availability.kind === 'Unavailable' ? availability.reason
  : availability.flow.kind === 'Signal'
    ? `signal<${shapeText(availability.flow.item)}> · ${rateText(availability.flow.rate)}`
    : `stream<${shapeText(availability.flow.item)}>`;
export function annotationNote({ address, declaration, presentation = {} }) {
  return { id: key(address), address, scope: key(address.scope), presentation,
    kind: declaration.kind, references: declaration.refs, body: declaration.body,
    ...(presentation.fixed ? { x: Number(presentation.fixed.x), y: Number(presentation.fixed.y) } : {}),
    ...noteSize(presentation.size) };
}
export function scopeEntry(address, declaration) {
  return { id: key(address), address, name: scopeLabel(address), ...(declaration ? { declaration } : {}) };
}
function edgeEntry({ address, declaration }) {
  return { id: key(address), address, from: key(declaration.from.actor), out: declaration.from.port,
    to: key(declaration.to.actor), in: declaration.to.port, attributes: declaration.attrs };
}

const joinedActors = new WeakMap(), edgeOf = new WeakMap();
const ofFold = new WeakMap(), placedAt = new WeakMap();
const once = (memo, input, make) => memo.get(input) ?? memo.set(input, make()).get(input);
function foldReading(declared) {
  return once(ofFold, declared, () => {
    const scopes = new Map([...declared.scopes.values()].map(s => [key(s.address), scopeEntry(s.address, s.declaration)]));
    const annotations = [...declared.annotations.values()].map((a, index) => annotationNote({ ...a, index }));
    for (const n of [...declared.actors.values(), ...annotations]) {
      const scope = key(n.address.scope);
      if (!scopes.has(scope)) scopes.set(scope, scopeEntry(n.address.scope));
    }
    return { scopes: [...scopes.values()], annotations, exportMounts: [...declared.mounts.values()] };
  });
}
function placesOf(actors, edges, drawn, metrics, notes) {
  const shown = new Map((drawn ?? []).filter(n => !n.presentation?.fixed).map(n => [n.id, { x: n.x, y: n.y }]));
  return new Map(placed(actors, edges, ORIGIN, metrics, shown, notes).filter((n, i) => n !== actors[i]).map(n => [n.id, { x: n.x, y: n.y }]));
}
function placedNode(node, at) {
  if (!at) return node;
  const held = placedAt.get(node);
  if (held?.x === at.x && held.y === at.y) return held.node;
  const next = { ...node, ...at };
  placedAt.set(node, { ...at, node: next });
  return next;
}
const healthIndex = new WeakMap(), pendingIndex = new WeakMap(), NONE = new Map();
const healthRows = page => !page ? NONE : once(healthIndex, page, () => {
  const rows = new Map();
  for (const row of page.items ?? []) { const id = key(actorIdentityFromValue(row.actor)); if (!rows.has(id)) rows.set(id, row); }
  return rows;
});
const PENDING = ['requested', 'submitting', 'failed'];
const pendingRows = rows => !rows ? NONE : once(pendingIndex, rows, () => {
  const counts = new Map();
  for (const row of rows) if (row.actor && PENDING.includes(row.state)) counts.set(row.actor, (counts.get(row.actor) ?? 0) + 1);
  return counts;
});
function sceneFolds(graph) {
  const roots = [graph.prototypeRoot ?? { declared: graph.declared }, ...[...(graph.instances?.cells?.values() ?? [])].filter(cell => cell.declared)];
  return roots.flatMap(root => [root, ...templateScopes(root, graph)]);
}
function joinInputs(graph) {
  const folds = sceneFolds(graph);
  return { folds, observed: graph.observed, metrics: graph.metrics, createInputs: graph.createInputs,
    edges: folds.flatMap(({ declared }) => [...declared.edges.values()].map(entry => once(edgeOf, entry, () => edgeEntry(entry)))),
    registration: type => graph.catalog?.find(r => r.actor_type === type),
    health: healthRows(graph.healthPage), pending: pendingRows(graph.approvals) };
}
const entryId = entry => joinedActors.get(entry)?.id ?? key(entry.address);
export function actorBoundaryPort(ports, registration) {
  if (!ports || containerCardinality(registration)) return;
  for (const side of ['in', 'out']) {
    const port = ports[side + '_ports']?.find(p => p.label != null);
    if (port) return { side, port };
  }
}

function joinActor(entry, cell, inputs) {
  const held = joinedActors.get(entry), id = entryId(entry), dom = held?.dom ?? domId(id);
  const observation = inputs.observed.actors.get(id) ?? NOTHING, row = inputs.registration(entry.declaration.actorType);
  const ports = cell.ports?.get(id) ?? observation.ports;
  const required = Object.fromEntries(['in','out'].map(side => [side, !ports ? []
    : [...new Set(inputs.edges.filter(e => (side === 'in' ? e.to : e.from) === id).map(e => e[side]))]
      .filter(port => !ports[side + '_ports'].some(p => p.id === port))]));
  const labelled = cell.declared.scopes.has(key(entry.address.scope)) ? actorBoundaryPort(ports, row)?.port : undefined;
  const read = { health: inputs.health.get(id) ?? null, approvalCount: inputs.pending.get(dom) ?? 0,
    boundaryCaption: labelled?.label, boundary: entry.address.scope.length ? systemBoundary(row) : undefined, ports };
  if (held && held.read.health !== read.health && sameValue(held.read.health, read.health)) read.health = held.read.health;
  if (held?.observation === observation && held.registration === row && held.metrics === inputs.metrics && held.createInputs === inputs.createInputs
    && sameValue(held.required, required)
    && held.read.health === read.health && held.read.approvalCount === read.approvalCount
    && held.read.boundaryCaption === read.boundaryCaption && held.read.ports === read.ports) return held.node;
  const node = actorNode(entry, { ...observation, ...read }, row, inputs.metrics, required, inputs.createInputs);
  joinedActors.set(entry, { id, dom, observation, registration: row, metrics: inputs.metrics, createInputs: inputs.createInputs, required, read, node });
  return node;
}
export function observedNodes(graph, only) {
  const nodes = graph.nodes ?? [];
  return only ? nodes.filter(node => only.has(node.id)) : nodes;
}
export function joined({ drawn: carried, ...graph }) {
  const drawn = carried ?? graph.nodes, inputs = joinInputs(graph), { folds, edges } = inputs;
  const actors = [];
  for (const cell of folds) for (const entry of cell.declared.actors.values()) {
    if (entry.declaration) actors.push(joinActor(entry, cell, inputs));
  }
  if (drawn) {
    const rank = new Map(drawn.map((n, i) => [n.id, i]));
    const at = (node, i) => rank.get(node.id) ?? rank.size + i;
    const order = new Map(actors.map((node, i) => [node, at(node, i)]));
    actors.sort((a, b) => order.get(a) - order.get(b));
  }
  const metrics = graph.metrics ?? UNMEASURED;
  const readings = folds.map(({ declared, template }) => {
    const reading = foldReading(declared);
    return template ? { ...reading, scopes: reading.scopes.map(scope => ({ ...scope, template: true })) } : reading;
  });
  const fold = { scopes: [...new Map(readings.flatMap(f => f.scopes.map(s => [s.id, s]))).values()],
    annotations: readings.flatMap(f => f.annotations), exportMounts: readings[0].exportMounts };
  const places = placesOf(actors, edges, drawn, metrics, fold.annotations);
  const nodes = actors.map(node => placedNode(node, places.get(node.id)));
  const annotations = [], wires = new Map();
  for (const scope of fold.scopes) {
    const held = nodes.filter(n => n.scope === scope.id);
    const notes = fold.annotations.filter(n => n.scope === scope.id), fixed = notes.filter(n => n.presentation?.fixed);
    const chips = placedChips({ nodes: held, notes: fixed,
      edges: edges.filter(e => held.some(n => n.id === e.to)).map(e => ({ ...e, combinators: e.attributes.preprocess ?? [] })) }, metrics);
    const standing = boxes({ nodes: held, notes: fixed, edges: chips }, metrics);
    for (const note of notes) {
      const at = note.presentation?.fixed ? note : { ...note, ...place([footprint(note, ORIGIN)], standing)[0] };
      annotations.push(at);
      if (!note.presentation?.fixed) standing.push(footprint(at));
    }
    for (const edge of chips) wires.set(edge.id, edge);
  }
  return { ...graph, nodes, edges: edges.map(e => wires.get(e.id) ?? e), scopes: fold.scopes, annotations, exportMounts: fold.exportMounts };
}
const same = (held, patch) => Object.keys(patch).every(name => held[name] === patch[name]);
function observing(graph, patchOf, only) {
  let actors;
  const changed = new Set();
  for (const node of observedNodes(graph, only)) {
    const patch = patchOf(node);
    const held = (actors ?? graph.observed.actors).get(node.id) ?? NOTHING;
    if (!patch || same(held, patch)) continue;
    (actors ??= new Map(graph.observed.actors)).set(node.id, { ...held, ...patch });
    changed.add(node.id);
  }
  return actors && { graph: { ...graph, observed: { ...graph.observed, actors } }, changed };
}
export function observeActors(graph, patchOf, only) {
  const seen = observing(graph, patchOf, only);
  return seen ? rejoined(seen.graph, seen.changed) : graph;
}
function rejoined(graph, only) {
  const inputs = joinInputs(graph), fresh = new Map();
  for (const cell of inputs.folds) for (const entry of cell.declared.actors.values()) {
    if (!entry.declaration) continue;
    const id = entryId(entry);
    if (!only || only.has(id)) fresh.set(id, joinActor(entry, cell, inputs));
  }
  if (!fresh.size) return graph;
  const nodes = graph.nodes.map(shown => {
    const node = fresh.get(shown.id);
    return !node ? shown : node.presentation?.fixed ? node : placedNode(node, { x: shown.x, y: shown.y });
  });
  return nodes.every((node, i) => node === graph.nodes[i]) ? graph : { ...graph, nodes };
}
const readModel = (declared, fields = {}, actors = new Map()) =>
  joined({ ...fields, declared, observed: { actors } });

export function snapshotToScene(result, portsResult, catalogResult, health, events, metrics) {
  const { anchor, commands, terminal } = accepted(result);
  const catalogObservation = accepted(catalogResult);
  const declared = sceneFromSnapshot({ anchor, commands }), seen = portsSeen(portsResult);
  const graph = readModel(declared, { anchor, catalog: catalogObservation.items,
    catalogObservation, snapshotPage: { terminal }, journalPage: events, metrics, portsAnswer: portsResult },
    new Map([...declared.actors.keys()].map(id => [id, seen(id)])));
  return distribute(applyHealth(graph, { page: health ?? null }), events);
}

export const viewContext = graph => ({display:recordValue, graph, pause:runPause(graph.healthPage),
  emitted:n => viewRecords(n, 'emitted'),
  configEntry:n => graph.createInputs?.entries.get(n.type), configCode:graph.createInputs?.diagnostic || undefined,
  mounts:graph.exportMounts, instances:graph.instances, page:graph.journalPage});

export function runPause(page) {
  return page?.anchor?.pause != null
    ? { code: 'pause', label: pauseLabel, text: pauseLabel, force: page.anchor.pause.force === true } : null;
}

export async function readPorts(session, scope = [], declarationRevision) {
  try { return await authoringActorPorts(session, scope, declarationRevision); }
  catch (error) { return {status:'rejected', diagnostic:{code:error.code ?? 'PORTS_UNAVAILABLE'}}; }
}
export function applyPorts(graph, portsResult) {
  graph = { ...graph, portsAnswer: portsResult };
  const answer = portsSeen(portsResult);
  const seen = observing(graph, node => {
    const held = graph.observed.actors.get(node.id), patch = answer(node.id);
    if (held && held.portsReason === patch.portsReason && sameValue(held.ports, patch.ports)) return null;
    return patch;
  }, new Set(graph.declared.actors.keys()));
  return seen || graph.declared.templates.size ? joined(seen?.graph ?? graph) : graph;
}
const portIndexes = new WeakMap();
const portIndex = answer => !answer ? NONE : once(portIndexes, answer, () => {
  const rows = new Map();
  for (const row of answer.status === 'accepted' ? answer.value.items : []) {
    const id = key(actorIdentityFromValue(row.actor[1]));
    if (!rows.has(id)) rows.set(id, row);
  }
  return rows;
});
const portsReasonOf = answer => inSpace('Query', answer?.diagnostic?.code ?? answer?.diagnostics?.[0]?.code);
function portsSeen(portsResult) {
  const rows = portIndex(portsResult), portsReason = portsReasonOf(portsResult);
  return id => ({ ports: rows.get(id), portsReason });
}

export async function readHealth(session, lens) {
  try { return { page: await readPipelineHealth(session, lens), diagnostic: null }; }
  catch (error) { return { page: null, diagnostic: readFailureCode(error) }; }
}
export function applyHealth(graph, observation) {
  if (!observation.page && graph.healthPage) return { ...graph, healthDiagnostic: observation.diagnostic };
  const page = observation.page;
  return rejoined({ ...graph, health: page?.anchor ?? null, healthPage: page, healthDiagnostic: observation.diagnostic });
}

export async function readScene(session, scope = [], catalogObservation,
  readEvents = () => readFirstPage(session, 'actor.events', null, journalRows), anchored = async () => {}, lens, upto, metrics, read = (_name, task) => task(), createInputs) {
  const snapshot = await read('authoring-snapshot', () => readSnapshot(session, scope, 256, upto));
  const anchor = accepted(snapshot).anchor;
  await read('records', () => anchored(anchor));
  const catalog = catalogObservation === undefined ? await read('actor.catalog', () => actorCatalog(session))
    : {status:'accepted', value:catalogObservation};
  const ports = await read('authoring.actor-ports', () => readPorts(session, scope, upto ? anchor.cursor : undefined));
  const health = await read('pipeline.health', () => readHealth(session, lens));
  const runtime = await read('runtime', async () => {
    const problems = await readProblems(session, journalRows, lens);
    return readRuntime(session, lens, problems, anchor.cursor);
  });
  let events, journalDiagnostic;
  try { events = await read('actor.events', readEvents); }
  catch (error) { events = error.page; journalDiagnostic = readFailureCode(error); }
  return { ...distribute(applyHealth(joined({ ...snapshotToScene(snapshot, ports, catalog, null, events, metrics), ...runtime, createInputs }), health), events), declarationCut: upto,
    ...(journalDiagnostic === undefined ? {} : { journalDiagnostic }) };
}
const cellsRead = new WeakMap();
export async function readRuntime(session, lens, problems, revision) {
  const instances = await readInstances(session, journalRows, lens);
  const cells = await instanceCells(session, instances, revision, lens);
  return { problems, instances: { ...instances, cells } };
}

export async function instanceCells(session, instances, revision, lens) {
  const mints = identity([...instances.tables.values()].flat().map(mint => [mint.container, mint.key, mint.at[4]]));
  const held = lens === undefined ? cellsRead.get(session) : undefined;
  if (held?.mints === mints && held.revision === revision && ![...held.cells.values()].some(cell => cell.code))
    return held.cells;
  const cells = await readCells(session, instances, revision);
  if (lens === undefined) cellsRead.set(session, { mints, revision, cells });
  return cells;
}

async function readCells(session, instances, revision) {
  const revisions = new Map(), cells = new Map();
  const read = revision => {
    if (!revisions.has(revision)) revisions.set(revision, (async () => {
      const snapshot = accepted(await readSnapshot(session, [], 256, undefined, revision));
      const answer = await readPorts(session, [], revision);
      accepted(answer);
      return { declared: sceneFromSnapshot(snapshot), ports: portIndex(answer) };
    })());
    return revisions.get(revision);
  };
  for (const mint of [...instances.tables.values()].flat()) {
    const prototype = scopeIdentityFromValue(mint.container), parent = prototype.slice(0, -1), local = prototype.at(-1).name;
    const scope = [...parent, { of: local, key: mint.key }];
    try {
      const project = async at => {
        const owner = ownerOf(await read(at), prototype);
        return owner && prototypeIn(owner, prototype, scope);
      };
      let cell = revision > 0n && await project(revision);
      if (!cell?.declared && mint.at[4].value !== revision) cell = await project(mint.at[4].value);
      cells.set(key(scope), cell || { code: 'INSTANCE_SCOPE_UNAVAILABLE' });
    } catch (error) {
      if (error.code === undefined) throw error;
      cells.set(key(scope), { code: error.code });
    }
  }
  return cells;
}
const actorAt = address => key({ scope: address.slice(0, -1), local: address.at(-1).name });

function ownerOf({ declared, ports }, target) {
  let owner = { declared, sourcePorts: ports };
  for (let n = declared.root.length; n < target.length; n++) {
    if (owner.declared.actors.has(actorAt(target))) return owner;
    const segment = target[n], scope = target.slice(0, n + 1);
    const binding = [...target.slice(0, n), { name: segment.name ?? segment.of }];
    const next = prototypeIn(owner, binding, scope);
    if (next.declared) owner = next;
  }
}
function prototypeIn(owner, address, scope) {
  const { declared, sourcePorts, templates = declared.templates } = owner;
  const binding = declared.actors.get(actorAt(address))?.declaration?.config?.template;
  const commands = binding == null ? undefined : templates.get(key(binding))?.declaration;
  if (!commands) return { code: 'INSTANCE_SCOPE_UNAVAILABLE' };
  const prototype = [...(owner.sourceScope ?? declared.root), ...address.slice(declared.root.length)];
  const relative = sceneFromSnapshot({ anchor: { scope: [] }, commands }), rows = new Map(), names = new Map();
  for (const { address } of relative.actors.values()) {
    const original = { ...address, scope: [...prototype, ...address.scope] };
    const row = sourcePorts.get(key(original));
    if (row) rows.set(key({ ...address, scope: [...scope, ...address.scope] }), row);
    for (const direction of ['inlet', 'outlet']) {
      const port = deriveBoundaryPortId(direction, original, 0n);
      if (row && [...row.in_ports, ...row.out_ports].some(p => p.id === port))
        names.set(key({ actor: address, port: deriveBoundaryPortId(direction, address, 0n) }), port);
    }
  }
  return { declared: sceneFromSnapshot({ anchor: { scope }, commands }, names), ports: rows, templates, sourceScope: prototype, sourcePorts };
}
const boundFolds = new WeakMap();
function templateScopes(root, graph) {
  const templates = root.templates ?? graph.declared.templates;
  if (!templates?.size || !graph.catalog) return [];
  const prior = boundFolds.get(root.declared);
  if (prior?.templates === templates && prior.catalog === graph.catalog && prior.ports === graph.portsAnswer) return prior.folds;
  const folds = [];
  function expand(owner, ancestors) {
    for (const { address, declaration } of owner.declared.actors.values()) {
      const name = declaration?.config?.template;
      if (name == null || ancestors.includes(name)) continue;
      const registration = graph.catalog.find(row => row.actor_type === declaration.actorType);
      if (containerCardinality(registration) !== 'one') continue;
      const scope = [...address.scope, { name: address.local }];
      const next = prototypeIn(owner, scope, scope);
      if (!next.declared) continue;
      next.template = true;
      folds.push(next);
      expand(next, [...ancestors, name]);
    }
  }
  expand({ sourcePorts: portIndex(graph.portsAnswer), ...root }, []);
  boundFolds.set(root.declared, { templates, catalog: graph.catalog, ports: graph.portsAnswer, folds });
  return folds;
}
const replicatorAt = (graph, address) => {
  const local = address.at(-1)?.name;
  if (local === undefined) return false;
  const id = key({ scope: address.slice(0, -1), local });
  return containerCardinality(graph.nodes.find(node => node.id === id)?.registration) === 'keyed_many';
};
const prototypes = new WeakMap();
export function prototypeScene(graph, address) {
  if (!replicatorAt(graph, address)) return null;
  const owner = sceneFolds(graph).find(fold => fold.declared.actors.has(actorAt(address)));
  if (!owner) return null;
  const sourcePorts = owner.sourcePorts ?? portIndex(graph.portsAnswer);
  const byAnswer = once(prototypes, owner.declared, () => new WeakMap());
  const byAddress = once(byAnswer, sourcePorts, () => new Map());
  return once(byAddress, key(address), () => {
    const read = prototypeIn({ ...owner, sourcePorts }, address, address);
    if (read.code) return read;
    const portsReason = portsReasonOf(graph.portsAnswer);
    return readModel(read.declared, { catalog: graph.catalog, metrics: graph.metrics, createInputs: graph.createInputs, prototypeRoot: read },
      new Map([...read.declared.actors.keys()].map(id => [id, { ports: read.ports.get(id), portsReason }])));
  });
}
