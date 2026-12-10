/** Exact projections of the existing daemon queries; no local catalog or config fold. */
import { unexpectedResult } from './internal/read-failure.js';
import { declarationAddressValue, declarationAddressFromValue } from './declaration-address.js';
import { authoringSnapshotArgumentsValue } from './authoring-query.js';
import { createInputPathFromValue, createInputStateFromValue } from './observation-rows.js';
import { armName, CreateAdmission, GraphPresentationRole } from './internal/closed-tables.js';
import { portFlowAvailabilityFromValue } from './port-type.js';
import { rejectionFromValue } from './internal/result-values.js';

function fail(message) { throw unexpectedResult(`authoring.query.invalid-shape: ${message}`); }
function fields(value, names) {
  if (!value || typeof value !== 'object' || Array.isArray(value)
    || Object.keys(value).length !== names.length || !names.every(name => Object.hasOwn(value, name))) fail(names.join(','));
}
function injectionFields(port, names, inlet) {
  if (port != null && Object.hasOwn(port, 'injectable')) {
    if (!inlet || port.injectable !== true) fail('port.injectable');
    return [...names, 'injectable'];
  }
  return names;
}
function ports(value, { inlet = false, admission = false } = {}) {
  if (!Array.isArray(value)) fail('ports');
  for (const port of value) {
    const names = ['id', 'primary'];
    if (admission && port != null && Object.hasOwn(port, 'label')) {
      if (typeof port.label !== 'string' || !port.label.length) fail('port.label');
      names.push('label');
    }
    fields(port, injectionFields(port, names, inlet));
    if (typeof port.id !== 'string' || typeof port.primary !== 'boolean') fail('port');
  }
}
function flowPorts(value, inlet = false) {
  if (!Array.isArray(value)) fail('ports');
  const seen = new Set();
  return Object.freeze(value.map(port => {
    const names = ['id', 'flow', 'label', 'primary'];
    if (port != null && Object.hasOwn(port, 'display_label')) {
      if (typeof port.display_label !== 'string' || !port.display_label.length) fail('port.display_label');
      names.push('display_label');
    }
    fields(port, injectionFields(port, names, inlet));
    if (typeof port.id !== 'string' || !port.id.length || seen.has(port.id)) fail('port');
    if (port.label !== null && (typeof port.label !== 'string' || !port.label.length)) fail('port.label');
    if (typeof port.primary !== 'boolean') fail('port.primary');
    seen.add(port.id);
    return Object.freeze({ ...port, flow: portFlowAvailabilityFromValue(port.flow) });
  }));
}
export function actorCatalogItemFromValue(value) {
  const names = ['actor_type', 'label', 'description', 'presentation_role', 'source', 'view_config', 'config_schema',
    'creatable', 'template_config', 'in_ports', 'out_ports', 'ports_unavailable_reason', 'unavailable_reason'];
  if (value != null && Object.hasOwn(value, 'writable_boundary')) {
    if (value.writable_boundary !== true) fail('writable_boundary');
    names.push('writable_boundary');
  }
  fields(value, names);
  for (const key of ['actor_type', 'label', 'description']) if (typeof value[key] !== 'string') fail(key);
  for (const key of ['source', 'creatable']) if (typeof value[key] !== 'boolean') fail(key);
  for (const key of ['ports_unavailable_reason', 'unavailable_reason']) {
    if (value[key] !== null && typeof value[key] !== 'string') fail(key);
  }
  const role = value.presentation_role;
  if (!Array.isArray(role) || !GraphPresentationRole.some(({ tag, argument }) =>
    role[0] === BigInt(tag) && (argument === null ? role.length === 1
      : role.length === 2 && role[1] === argument))) fail('presentation_role');
  createInputStateFromValue(value.config_schema);
  ports(value.in_ports, { inlet: true }); ports(value.out_ports);
  return value;
}
export function actorCreateAdmissionArgumentsValue(actorType, config, authoredActor) {
  return { actor_type: actorType, config,
    authored_actor: declarationAddressValue({ arm: 'absolute', value: authoredActor }, 'actor', 'mutation')[1] };
}
export function actorCreateAdmissionItemFromValue(value) {
  if (!Array.isArray(value) || value.length !== 2) fail('create-admission item');
  const [tag, item] = value;
  switch (armName(CreateAdmission, tag)) {
    case 'Accepted':
      fields(item, ['authored_actor', 'config', 'in_ports', 'actor_type', 'out_ports']);
      ports(item.in_ports, { inlet: true, admission: true });
      ports(item.out_ports, { admission: true });
      break;
    case 'Missing':
      fields(item, ['authored_actor', 'actor_type', 'missing']);
      if (!Array.isArray(item.missing)) fail('expected an array in the "missing" field of the create-admission item');
      item.missing.forEach(createInputPathFromValue);
      break;
    default: fail('unknown create-admission tag');
  }
  if (typeof item.actor_type !== 'string') fail('actor_type');
  if (item.authored_actor !== null) declarationAddressFromValue([1n, item.authored_actor], 'actor', 'mutation');
  return value;
}
export function authoringActorPortsItemFromValue(value) {
  return actorPortsRow(value, 'acceptedHistory');
}
export { authoringSnapshotArgumentsValue as authoringActorPortsArgumentsValue };
export function actorQueryResultFromValue(value, itemDecoder) {
  if (!Array.isArray(value) || value.length !== 2) fail('QueryResult');
  if (value[0] === 2n) {
    const r = value[1];
    if (!r || typeof r !== 'object' || Array.isArray(r) || typeof r.code !== 'bigint' || typeof r.message !== 'string') fail('Rejected');
    const known = new Set(['code', 'message', 'hint', 'at']);
    if (Object.keys(r).some(key => !known.has(key))) fail('Rejected');
    return rejectionFromValue(r, "Query");
  }
  if (value[0] !== 1n) fail('QueryResult arm');
  const page = value[1];
  fields(page, ['anchor', 'items', 'terminal']);
  if (page.terminal !== 2n || !Array.isArray(page.items)) fail('complete unpaged query');
  return { status: 'accepted', value: { anchor: page.anchor, items: page.items.map(itemDecoder) } };
}

function actorPortsRow(value, context) {
  fields(value, ['actor', 'in_ports', 'out_ports']);
  declarationAddressFromValue(value.actor, 'actor', context);
  return Object.freeze({ actor: value.actor, in_ports: flowPorts(value.in_ports, true), out_ports: flowPorts(value.out_ports) });
}

/** Placed actors precede the root page's stored templates, each with its own address space. */
export function authoringPortsResultFromValue(value) {
  const page = actorQueryResultFromValue(value, item => item);
  if (page.status === 'rejected') return page;
  const items = [], templates = new Map();
  for (const item of page.value.items) {
    if (item == null || !Object.hasOwn(item, 'template')) {
      if (templates.size) fail('placed actor after template');
      items.push(authoringActorPortsItemFromValue(item));
      continue;
    }
    const name = item.template;
    if (typeof name !== 'string' || templates.has(name)) fail('template name');
    if (Object.hasOwn(item, 'ports')) {
      fields(item, ['template', 'ports']);
      if (!Array.isArray(item.ports)) fail('template ports');
      templates.set(name, { items: item.ports.map(row => actorPortsRow(row, 'snapshot')) });
    } else {
      fields(item, ['template', 'rejected']);
      fields(item.rejected, ['code', 'message']);
      templates.set(name, { rejected: rejectionFromValue(item.rejected, 'Query') });
    }
  }
  return { status: 'accepted', value: { anchor: page.value.anchor, items, templates } };
}
