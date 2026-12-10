import { inSpace, readFailureCode } from './reasons.mjs';
import { actorCreateInputs } from '@circular/client';
import { APPROVAL_VALUES, ConfigConstraint, CreateInputRelation, CreateInputState, Required } from '@circular/protocol/tables';
import { CircularUInt, PORT_BASE_SHAPES, decodePortShape, decodePortFlow, encodePortFlow, sameValue } from '@circular/protocol';
import { key, portShape } from './scene.mjs';
import { durationMs, durationUnitName } from './view-registry.mjs';
const record = value => value && [Object.prototype, null].includes(Object.getPrototypeOf(value));
export const noEditor = 'CONFIG_EDITOR_UNAVAILABLE';
export const anyKinds = ['string', 'integer', 'number', 'boolean', 'object', 'list'];
const bases = { int: 'integer', uint: 'integer', float: 'number', bool: 'boolean', string: 'string' };
const scalar = value => ({ bigint: 'integer', number: 'number', boolean: 'boolean', string: 'string' })[typeof value];
const uint = value => value instanceof CircularUInt;
const plain = value => record(value) && !uint(value);
const armName = (table, tag) => table.find(row => row.tag === Number(tag))?.name;
const ANY = Object.freeze({ kind: 'Any' });

export async function slotFromAnswer(slot) {
  const requirement = armName(Required, slot.requirement[0]);
  return {
    path: slot.path, key: slot.path.length === 1 && slot.path[0][0] === 1n ? slot.path[0][1] : null,
    label: slot.label, description: slot.description, group: slot.group,
    ...(Object.hasOwn(slot, 'start') ? { start: slot.start } : {}),
    shape: decodePortShape(slot.shape), constraint: slot.constraint ?? null,
    required: requirement === 'Mandatory', ...(requirement === 'Optional' ? { fallback: slot.requirement[1] } : {}),
    ...(requirement === 'Omittable' ? { absent: slot.requirement[1] === null ? null : decodePortFlow(slot.requirement[1]) } : {}),
    snippet: slot.snippet ?? null,
    ...(slot.policies ? { policies: await Promise.all(Object.entries(slot.policies).map(async ([name, inputs]) =>
      ({ name, inputs: await Promise.all(inputs.map(slotFromAnswer)) }))) } : {}),
  };
}

export async function readCreateInputs(session) {
  try {
    const result = await actorCreateInputs(session);
    if (result.status !== 'accepted') return { entries: new Map(), diagnostic: inSpace('Query', result.diagnostics?.[0]?.code ?? result.diagnostic?.code) ?? 'READ_UNAVAILABLE' };
    const entries = new Map();
    for (const { actor_type, state } of result.value.items) {
      if (!Array.isArray(state) && armName(CreateInputState, state) === 'NotRequired') entries.set(actor_type, { slots: [] });
      else entries.set(actor_type, { slots: await Promise.all(state[1].slots.map(slotFromAnswer)), relations: state[1].relations, draft: state[2], missing: state[3] });
    }
    return { entries, diagnostic: null };
  } catch (error) {
    return { entries: new Map(), diagnostic: readFailureCode(error) };
  }
}

const leafKind = (shape, value) => shape.kind === 'Base' ? bases[shape.base] : uint(value) ? undefined : scalar(value);
export const belowPath = (slot, path) => slot.length > path.length && path.every((key, i) => slot[i] === key);
const referencedObject = (shape, value, path, references) => value === undefined && shape.kind !== 'Base'
  && !!references?.some(ref => belowPath(ref.slot, path));
const structuredKind = (shape, value, path, references) => shape.kind === 'Array' || shape.kind === 'Object'
  || (shape.kind !== 'Base' && (Array.isArray(value) || plain(value))) || referencedObject(shape, value, path, references);
const itemShape = shape => shape.kind === 'Array' ? shape.item : ANY;
const fieldShape = (shape, key) => shape.kind === 'Object' ? shape.fields.find(f => f.name === key)?.shape ?? ANY : ANY;
const openObject = shape => shape.kind !== 'Object' || shape.open;
export const leafName = path => JSON.stringify(path.map(segment => typeof segment === 'number' ? segment : String(segment)));
export const configRefName = slot => `config-ref:${leafName(slot)}`;
export const configRefValue = from => JSON.stringify([key(from.actor), from.port]);
const refFields = fields => fields.flatMap(field => [{ ...field, slot: [field.key] },
  ...(field.rows ?? []).filter(row => row.referenceSlot).map(row => ({ ...row, slot: row.referenceSlot }))]);
export function retainedConfigRefs(prior, before, after, references) {
  return (references ?? prior)?.filter(({ slot, from }) => {
    let previous = before ?? {}, next = after ?? {};
    for (const key of slot.slice(0, -1)) {
      const existed = plain(previous) && Object.hasOwn(previous, key);
      if (!plain(next) || !Object.hasOwn(next, key)) {
        if ((next !== undefined && !plain(next)) || existed) return false;
        previous = next = undefined;
        continue;
      }
      if (!plain(next[key])) return false;
      previous = existed ? previous[key] : undefined;
      next = next[key];
    }
    const key = slot.at(-1), existed = plain(previous) && Object.hasOwn(previous, key);
    if (!plain(next) || !Object.hasOwn(next, key)) return references !== undefined || !existed;
    if (references !== undefined && !prior?.some(ref => leafName(ref.slot) === leafName(slot) && sameValue(ref.from, from))) return true;
    return sameValue(next[key], existed ? previous[key] : undefined);
  });
}
export function readConfigRefs(references = [], form, fields = [], nodes = []) {
  let next = references;
  for (const { slot } of refFields(fields)) {
    const chosen = form.elements.namedItem(configRefName(slot))?.value;
    if (chosen === undefined) continue;
    next = next.filter(ref => leafName(ref.slot) !== leafName(slot));
    if (chosen !== '') {
      let id, port;
      try { [id, port] = JSON.parse(chosen); } catch { throw invalid(); }
      const actor = nodes.find(node => node.id === id)?.address
        ?? references.find(ref => configRefValue(ref.from) === chosen)?.from.actor;
      if (!actor || typeof port !== 'string') throw invalid();
      next = [...next, { slot, from: { actor, port } }];
    }
  }
  return next;
}
const shown = value => typeof value === 'bigint' ? String(value) : uint(value) ? String(value.value) : value === null ? '' : value;

function structureRows(shape, value, path, depth = 0, slots = [], references) {
  const rows = [];
  if (Array.isArray(value)) {
    value.forEach((item, i) => {
      const [first, ...members] = valueRows(itemShape(shape), item, [...path, i], depth, String(i), true, slots, references);
      rows.push({ ...first, item: true }, ...members);
    });
    rows.push({ row: 'insert', target: leafName(path), label: 'item', depth });
  } else {
    const declared = shape.kind === 'Object' ? shape.fields.map(f => f.name) : [];
    const children = slots.filter(slot => slot.path?.length === path.length + 1 && slot.path.slice(0, -1).every(([, key], i) => key === path[i]));
    const referenced = new Set(references?.filter(ref => belowPath(ref.slot, path)).map(ref => ref.slot[path.length]));
    const keys = new Set([...children.map(slot => slot.path.at(-1)[1]), ...Object.keys(value ?? {}), ...referenced]);
    const hasConstant = key => Object.hasOwn(value ?? {}, key);
    const present = key => hasConstant(key) || referenced.has(key);
    for (const key of keys) {
      if (present(key)) rows.push(...valueRows(fieldShape(shape, key), hasConstant(key) ? value[key] : undefined,
        [...path, key], depth, key, !declared.includes(key), slots, references));
    }
    for (const key of declared.filter(key => !present(key))) {
      const child = children.find(slot => slot.path.at(-1)[1] === key);
      const shapeOfChild = fieldShape(shape, key), kind = leafKind(shapeOfChild);
      rows.push({ row: 'insert', target: leafName(path), key, label: key, depth, ...(kind ? { kind } : {}),
        ...anyOf(shapeOfChild, undefined, [...path, key]), ...slotText(child ?? {}), ...slotNotes(child) });
    }
    if (openObject(shape)) rows.push({ row: 'insert', target: leafName(path), label: 'entry', keyName: leafName([...path, '']), depth });
  }
  return rows;
}
const heldKind = (shape, value, path, references) => Array.isArray(value) ? 'list' : plain(value) || referencedObject(shape, value, path, references) ? 'object' : leafKind(shape, value);
const anyOf = (shape, value, path, references) => {
  const held = shape.kind === 'Any' ? heldKind(shape, value, path, references) : undefined;
  return shape.kind === 'Any' && (held || value == null) ? { retype: leafName(path), held } : {};
};
function valueRows(shape, value, path, depth, label, removable = true, slots = [], references) {
  const remove = removable ? leafName(path) : undefined;
  const slot = slots.find(slot => slot.path?.length === path.length && slot.path.every(([, key], i) => key === path[i]));
  const reference = references && slot && path.every(key => typeof key === 'string')
    ? { referenceSlot: path, referenceShape: slot.shape } : {};
  const metadata = slot ? { key: label, ...slotNotes(slot), declared: slot.label != null, ...reference } : {};
  if (structuredKind(shape, value, path, references)) return [{ row: 'group', label, depth, remove, ...anyOf(shape, value, path, references), ...metadata },
    ...structureRows(shape, Array.isArray(value) || plain(value) ? value : shape.kind === 'Array' ? [] : {}, path, depth + 1, slots, references)];
  if (shape.kind === 'Any' && value == null)
    return [{ row: 'group', label, depth, remove, ...anyOf(shape, value, path, references), ...metadata }];
  const kind = leafKind(shape, value);
  return [kind ? { row: 'leaf', name: leafName(path), label, kind, value: shown(value), depth, remove, ...anyOf(shape, value, path, references), ...metadata }
    : { row: 'fixed', label, value, depth, remove, code: noEditor, ...metadata }];
}

export const constraintOf = slot => armName(ConfigConstraint, slot?.constraint?.[0]);
const choices = slot => constraintOf(slot) === 'ClosedTags' ? [...slot.constraint[1]] : undefined;
const stringList = shape => shape.kind === 'Array' && shape.item.kind === 'Base' && shape.item.base === 'string';
const payloadPath = 'payload path — text items are object keys, whole numbers ≥ 0 are list indices, no items is the whole payload';
const SLOT_TEXT = ['label', 'description', 'group'];
const slotText = slot => Object.fromEntries(SLOT_TEXT.filter(name => typeof slot[name] === 'string').map(name => [name, slot[name]]));
export function slotNotes(slot) {
  if (!slot || !('required' in slot)) return {};
  const c = slot.constraint, tag = constraintOf(slot), options = choices(slot), defaulted = !slot.required && 'fallback' in slot;
  const absent = slot.absent != null ? portShape({ kind: 'Known', flow: slot.absent }) : undefined;
  const words = [
    tag === 'IntegerCount' && (c[2] == null ? `whole number ≥ ${c[1]}` : `whole number ${c[1]}–${c[2]}`),
    tag === 'FiniteNumber' && 'finite number', tag === 'ClosedUnitInterval' && 'between 0 and 1',
    tag === 'CanonicalText' && c[1].replaceAll('_', ' '), tag === 'CanonicalTypeExpr' && 'type expression', tag === 'ExactPayloadPath' && payloadPath,
    tag === 'CanonicalBaseStream' && 'one base type', tag === 'TextWithSuggestions' && 'other text accepted', absent !== undefined && `blank means ${absent}`,
    slot.snippet && `CEL ${slot.snippet.mode} · reads ${slot.snippet.inlets.join(', ')}`,
  ].filter(Boolean);
  return { ...slotText(slot), ...(options ? { options } : {}), ...(tag === 'Interval' ? { duration: true } : {}),
    ...(tag === 'IntervalList' ? { durations: true } : {}), ...(tag === 'TextWithSuggestions' ? { suggestions: [...c[1]] } : {}), ...(tag === 'CanonicalText' ? { domain: c[1] } : {}),
    ...(defaulted ? { fallback: slot.fallback } : {}),
    ...(absent !== undefined ? { absent } : {}),
    ...(slot.snippet || tag === 'CanonicalTypeExpr' || tag === 'ExactPayloadPath' ? { expression: true } : {}),
    hint: words.join(' · '), required: slot.required };
}
export const GRANT_APPROVAL = Object.freeze({ key: 'approval', all: APPROVAL_VALUES[1], none: APPROVAL_VALUES[0] });
function grantInput(key, policy, input, value) {
  const name = input.path.at(-1)[1];
  const held = value?.[name];
  const { options, ...notes } = slotNotes(input);
  const kind = options ? 'choice' : stringList(input.shape) ? 'lines' : leafKind(input.shape, held);
  const approval = name === GRANT_APPROVAL.key && APPROVAL_VALUES.every(v => options?.includes(v));
  return { key: name, name: leafName([key, policy, name]), kind, options, shape: input.shape, ...(approval ? { approval } : {}),
    value: kind === 'lines' ? (Array.isArray(held) ? held.join('\n') : '') : held === undefined ? '' : shown(held), ...notes };
}

class TypeFieldsDraft {
  constructor(fields) { this.fields = fields; }
}
function typeFields(value) {
  if (value instanceof TypeFieldsDraft) return value.fields;
  if (value === undefined) return [];
  try {
    const flow = decodePortFlow(value);
    if (flow.kind === 'Stream' && flow.item.kind === 'Object' && !flow.item.open
      && flow.item.fields.every(f => f.shape.kind === 'Base'))
      return flow.item.fields;
  } catch {   }
}
const recordType = fields => encodePortFlow({ kind: 'Stream', item: { kind: 'Object', fields, open: false } });
const baseField = (name, base) => ({ name, shape: { kind: 'Base', base } });
const baseStream = base => encodePortFlow({ kind: 'Stream', item: { kind: 'Base', base } });
export function streamBase(value) {
  try {
    const flow = decodePortFlow(value);
    if (flow.kind === 'Stream' && flow.item.kind === 'Base') return flow.item.base;
  } catch {   }
}

export function portDraft(entry, availability) {
  const flow = availability?.kind === 'Known' ? availability.flow : undefined;
  if (flow?.kind !== 'Stream' || flow.item.kind !== 'Base') return {};
  return Object.fromEntries((entry?.slots ?? []).filter(slot => slot.key !== null && constraintOf(slot) === 'CanonicalBaseStream')
    .map(slot => [slot.key, baseStream(flow.item.base)]));
}

const samePath = (a, b) => a?.length === b?.length && a.every((part, i) => part[0] === b[i][0] && part[1] === b[i][1]);
const presentAt = (value, path) => {
  for (const [, key] of path) {
    if (value == null || !Object.hasOwn(value, key)) return false;
    value = value[key];
  }
  return true;
};
export const unwritten = (paths, config) => (paths ?? []).filter(path => !presentAt(config, path));
export const valueOnPath = (value, path) => path.reduce((value, [, key]) => value?.[key], value);
export function withValueOnPath(value, [[, key], ...rest], replacement) {
  const copy = Array.isArray(value) ? [...value] : { ...value };
  if (rest.length) {
    if (replacement !== undefined || Object.hasOwn(copy, key))
      copy[key] = withValueOnPath(copy[key], rest, replacement);
  } else if (replacement === undefined) delete copy[key];
  else copy[key] = replacement;
  return copy;
}
export const configPath = at => Array.isArray(at) && at.length && at.every(s => Array.isArray(s) && s.length === 2)
  ? at.map(([arm, segment]) => arm === 2n ? Number(segment) : String(segment)) : undefined;
export function controlName(at) {
  const path = configPath(at);
  return path && (path.length === 1 ? path[0] : leafName(path));
}
const forbiddenAt = (relations, path, config) =>
  relations.some(([arm, at, present]) => armName(CreateInputRelation, arm) === 'ForbiddenWhenPresent' && samePath(at, path) && presentAt(config, present));
const touchedAt = (touched, at) => touched.some(path => samePath(path, at));
function startRelations(entry) {
  return (entry?.relations ?? []).filter(([arm]) => armName(CreateInputRelation, arm) === 'StartsWhen')
    .map(([, at, start, when, values]) => ({ at, start, when, values }));
}
const followed = (entry, config, touched) => startRelations(entry)
  .filter(({ at }) => !touchedAt(touched, at) && !forbiddenAt(entry.relations, at, config));
export function followStarts(entry, config, touched = []) {
  let next = { ...config };
  for (const { at, start, when, values } of followed(entry, config, touched)) {
    const matches = presentAt(config, when)
      && values.some(value => sameValue(value, valueOnPath(config, when)));
    next = withValueOnPath(next, at, matches ? start : undefined);
  }
  return next;
}
const withoutAt = (value, [[, key], ...rest]) => {
  if (value === null || typeof value !== 'object' || !Object.hasOwn(value, key)) return value;
  const copy = Array.isArray(value) ? [...value] : { ...value };
  if (rest.length) copy[key] = withoutAt(copy[key], rest);
  else delete copy[key];
  return copy;
};
export function givenAt(entry, config, keys, starts = true) {
  const at = keys.map(key => [1n, key]);
  if (startRelations(entry).some(relation => samePath(relation.at, at))) {
    const next = followStarts(entry, withoutAt(config, at));
    return presentAt(next, at) ? valueOnPath(next, at) : undefined;
  }
  const slot = entry?.slots?.find(one => samePath(one.path, at));
  return slot && ('fallback' in slot ? slot.fallback : starts ? slot.start : undefined);
}
export function meantConfig(entry, config) {
  let next = config;
  for (const { key, path } of entry?.slots ?? []) {
    if (key === null || Object.hasOwn(config ?? {}, key) || forbiddenAt(entry.relations ?? [], path, config ?? {})) continue;
    const value = givenAt(entry, config ?? {}, [key], false);
    if (value !== undefined) next = { ...next, [key]: value };
  }
  return next;
}
export function slotAt(entry, keys) {
  const at = keys.map(key => [1n, key]);
  return entry?.slots?.find(slot => samePath(slot.path, at));
}
export function touchedStarts(entry, control, touched) {
  const at = startRelations(entry).find(({ at }) => control?.name === controlName(at))?.at;
  return at && !touchedAt(touched, at) ? [...touched, at] : touched;
}
export function followCondition(entry, { config, raw, fields, form, control, touched }) {
  if (!startRelations(entry).some(({ when }) => control?.name === controlName(when))) return undefined;
  const name = control.name, unit = durationUnitName(name);
  raw = draftControls(raw, fields, form);
  config = readConfigForm(config, rawForm({ [name]: raw[name],
    ...(Object.hasOwn(raw, unit) ? { [unit]: raw[unit] } : {}) }), fields);
  for (const { at } of followed(entry, config, touched)) raw = removeControls(raw, configPath(at));
  return { config: followStarts(entry, config, touched), raw };
}
export function configFieldList(config, declared, entry, readCode = 'READ_UNAVAILABLE', references) {
  if (!declared) return { declared: false, fields: [] };
  if (!entry || entry.code) return { declared: true, fields: [], code: entry?.code ?? readCode };
  if (config != null && !plain(config)) return { declared: true, fields: [], code: noEditor };
  const relations = entry.relations ?? [];
  const visible = slot => !forbiddenAt(relations, slot.path, config);
  return { declared: true, fields: entry.slots.filter(slot => slot.key !== null && visible(slot)).map(slot => {
    const { key, shape } = slot, value = config?.[key], { options, ...notes } = slotNotes(slot);
    const excludes = relations.filter(([arm, , present]) => armName(CreateInputRelation, arm) === 'ForbiddenWhenPresent' && samePath(present, slot.path)).map(([, at]) => at);
    if (slot.policies) return { key, kind: 'grants', shape, ...notes, policies: slot.policies.map(policy => ({
      name: policy.name, grant: leafName([key, policy.name]), granted: Boolean(plain(value?.[policy.name])),
      inputs: policy.inputs.map(input => grantInput(key, policy.name, input, plain(value?.[policy.name]) ? value[policy.name] : undefined)) })) };
    if (constraintOf(slot) === 'CanonicalTypeExpr') {
      const fields = typeFields(value);
      if (fields) return { key, kind: 'type-fields', shape, ...notes, options: PORT_BASE_SHAPES,
        insert: leafName([key, 1, 1]), rows: fields.map((field, i) => ({
          name: field.name, base: field.shape.base, nameInput: leafName([key, 1, 1, i, 'name']),
          typeInput: leafName([key, 1, 1, i, 'shape', 1]), remove: leafName([key, 1, 1, i]),
        })) };
      notes.hint += ' · This type expression cannot be shown as a field list; use the value editor.';
    }
    if (constraintOf(slot) === 'CanonicalBaseStream') {
      const base = value === undefined ? '' : streamBase(value);
      if (base !== undefined) return { key, kind: 'base-stream', shape, ...notes, options: PORT_BASE_SHAPES, base };
      notes.hint += ' · This type cannot be shown as one base type; use the value editor.';
    }
    if (options && (value === undefined || typeof value === 'string')) return { key, kind: 'choice', shape, options, ...notes };
    if (structuredKind(shape, value, [key], references)) {
      const rows = structureRows(shape, Array.isArray(value) || plain(value) ? value : shape.kind === 'Array' ? [] : {}, [key], 0, entry.slots, references);
      return { key, kind: 'structured', shape, ...notes, ...anyOf(shape, value, [key], references),
        ...(shape.kind === 'Object' && !slot.required && 'absent' in slot ? { presence: leafName([key]), enabled: value !== undefined || referencedObject(shape, value, [key], references), excludes, slots: entry.slots } : {}),
        rows: notes.durations ? rows.map(row => row.item && row.row === 'leaf' ? { ...row, duration: true } : row) : rows };
    }
    const kind = leafKind(shape, value);
    return kind ? { key, kind, shape, ...notes, ...(shape.kind === 'Any' ? { retype: leafName([key]), held: kind } : {}) }
      : { key, kind: 'fixed', shape, ...(shape.kind === 'Any' && value == null ? anyOf(shape, value, [key]) : { code: noEditor }), ...notes };
  }) };
}

export function createStart(entry, dragged) {
  return { ...entry?.draft, ...portDraft(entry, dragged) };
}
export const firstConfig = (registration, entry, availability, dragged) =>
  availability?.settings ? createStart(entry, dragged) : registration.template_config;
export const requiredLeafKinds = Object.freeze(['string', 'number', 'integer', 'choice', 'base-stream', 'boolean']);
export const rawForm = raw => ({ elements: { namedItem: name => Object.hasOwn(raw ?? {}, name) ? { value: raw[name] } : null } });
export function structureOp(control, form) {
  if (control.dataset.configKind !== undefined) return { retype: control.dataset.configKind, kind: control.value };
  const keyName = control.dataset.configKeyName;
  return { insert: control.dataset.configInsert, remove: control.dataset.configRemove,
    key: control.dataset.configKey ?? (keyName ? form.elements.namedItem(keyName)?.value : undefined) };
}

const invalid = name => Object.assign(new Error(), { code: 'CONFIG_VALUE_INVALID', ...(name === undefined ? {} : { name }) });
const unsigned = shape => shape?.kind === 'Base' && shape.base === 'uint';
function readLeaf(kind, input, shape, name) {
  if (unsigned(shape)) { if (!/^\d+$/.test(input)) throw invalid(name); try { return new CircularUInt(BigInt(input)); } catch { throw invalid(name); } }
  if (kind === 'integer') { if (!/^-?\d+$/.test(input)) throw invalid(name); return BigInt(input); }
  if (kind === 'number') { const n = Number(input); if (!input.trim() || !Number.isFinite(n)) throw invalid(name); return n; }
  if (kind === 'boolean') { if (!['true', 'false'].includes(input)) throw invalid(name); return input === 'true'; }
  return input;
}
const unchanged = (text, value) => text === String(shown(value));
function durationText(form, name) {
  const text = form.elements.namedItem(name)?.value;
  if (text === undefined) return undefined;
  const ms = durationMs(text, form.elements.namedItem(durationUnitName(name))?.value);
  if (ms === null) throw invalid(name);
  return ms;
}

export function readConfigForm(config, form, fields) {
  const walk = (shape, value, path, rows, durations) => {
    if (Array.isArray(value)) return value.map((item, i) => walk(itemShape(shape), item, [...path, i], rows, durations));
    if (plain(value) && structuredKind(shape, value)) {
      const entries = Object.entries(value).flatMap(([key, child]) => {
        const childPath = [...path, key];
        if (form.elements.namedItem(configRefName(childPath))?.value) return [];
        const read = walk(fieldShape(shape, key), child, childPath, rows, durations);
        return read === undefined ? [] : [[key, read]];
      });
      return Object.setPrototypeOf(Object.fromEntries(entries), Object.getPrototypeOf(value));
    }
    const name = leafName(path), control = form.elements.namedItem(name);
    if (!control) return value;
    const row = rows.find(row => row.name === name), kind = leafKind(shape, value);
    const text = durations || row?.duration ? durationText(form, name) : control.value;
    if (unchanged(text, value)) return value;
    if (row?.required === false && control.value === '') return undefined;
    return kind ? readLeaf(kind, text, shape, name) : value;
  };
  const next = { ...config };
  for (const { key, kind, shape, policies, rows, required, duration, durations, fallback } of fields) {
    if (form.elements.namedItem(configRefName([key]))?.value) { delete next[key]; continue; }
    if (kind === 'base-stream') {
      const chosen = form.elements.namedItem(key)?.value;
      if (chosen === '') delete next[key];
      else if (chosen !== undefined && chosen !== streamBase(next[key])) next[key] = baseStream(chosen);
      continue;
    }
    if (kind === 'type-fields') {
      const members = rows.map(row => baseField(
        form.elements.namedItem(row.nameInput)?.value ?? row.name,
        form.elements.namedItem(row.typeInput)?.value ?? row.base));
      if (key in next || rows.length) next[key] = recordType(members);
      continue;
    }
    if (kind === 'structured') { if (key in next) next[key] = walk(shape, next[key], [key], rows, durations); continue; }
    if (kind === 'grants') { readGrants(next, key, policies, form); continue; }
    if (kind === 'choice' && form.elements.namedItem(key)?.value === '') { delete next[key]; continue; }
    const field = form.elements.namedItem(key);
    if (!field || kind === 'fixed') continue;
    const text = duration ? durationText(form, key) : field.value;
    if (key in next && unchanged(text, next[key])) continue;
    if (required === false && field.value === '') { delete next[key]; continue; }
    if (!(key in next)) {
      if (text !== '' && (fallback === undefined || !unchanged(text, fallback))) next[key] = readLeaf(kind, text, shape, key);
      continue;
    }
    next[key] = readLeaf(kind, text, shape, key);
  }
  return Object.setPrototypeOf(next, Object.getPrototypeOf(config ?? {}));
}

function readGrants(next, key, policies, form) {
  const grants = plain(next[key]) ? { ...next[key] } : {};
  let drawn = false;
  for (const policy of policies) {
    const grant = form.elements.namedItem(policy.grant)?.value;
    if (grant === undefined) continue;
    drawn = true;
    if (grant !== 'granted') { delete grants[policy.name]; continue; }
    const was = plain(grants[policy.name]) ? grants[policy.name] : {}, out = { ...was };
    for (const input of policy.inputs) {
      const text = input.duration ? durationText(form, input.name) : form.elements.namedItem(input.name)?.value;
      if (text === undefined || !input.kind) continue;
      if (input.kind === 'lines') {
        const lines = text.split('\n').map(line => line.trim()).filter(Boolean);
        if (lines.length) out[input.key] = lines; else delete out[input.key];
      } else if (text === '') delete out[input.key];
      else if (!(input.key in was) || !unchanged(text, was[input.key])) out[input.key] = readLeaf(input.kind, text, input.shape, input.name);
    }
    grants[policy.name] = out;
  }
  if (drawn && (Object.keys(grants).length || key in next)) next[key] = grants;
}

const fresh = shape => shape.kind === 'Array' ? [] : shape.kind === 'Object' ? {}
  : shape.kind === 'Base' ? ({ int: 0n, uint: new CircularUInt(0n), float: 0, bool: false, string: '', null: null, bytes: new Uint8Array() })[shape.base] : null;
const startingValue = (shape, path, slots) => {
  const slot = slots.find(slot => samePath(slot.path, path.map(key => [1n, key])));
  if (slot && Object.hasOwn(slot, 'start')) return slot.start;
  return shape.kind === 'Object'
    ? Object.fromEntries(shape.fields.map(child => [child.name, startingValue(child.shape, [...path, child.name], slots)]))
    : fresh(shape);
};
function retyped(value, kind) {
  if (kind === 'object') return plain(value) ? value : {};
  if (kind === 'list') return Array.isArray(value) ? value : [];
  const text = Array.isArray(value) || plain(value) || value == null ? '' : String(shown(value));
  try { return readLeaf(kind, text); } catch { return fresh(ANY_BASE[kind]); }
}
const ANY_BASE = { string: { kind: 'Base', base: 'string' }, integer: { kind: 'Base', base: 'int' },
  number: { kind: 'Base', base: 'float' }, boolean: { kind: 'Base', base: 'bool' } };

function draftControls(previous, fields, form) {
  const raw = { ...previous };
  const read = name => {
    if (name === undefined) return;
    for (const key of [name, durationUnitName(name)]) {
      const control = form?.elements.namedItem(key);
      if (control) raw[key] = control.value;
    }
  };
  for (const field of fields) {
    read(field.key);
    read(configRefName([field.key]));
    for (const row of field.rows ?? []) {
      if (row.referenceSlot) read(configRefName(row.referenceSlot));
      if (row.row === 'leaf') read(row.name);
      read(row.nameInput); read(row.typeInput); read(row.keyName);
    }
    for (const policy of field.policies ?? []) {
      read(policy.grant);
      for (const input of policy.inputs) read(input.name);
    }
  }
  return raw;
}
function removeControls(raw, path, arrayItem = false) {
  const next = {};
  for (const [name, value] of Object.entries(raw)) {
    const unit = name.endsWith(':unit'), control = unit ? name.slice(0, -5) : name;
    const reference = control.startsWith('config-ref:');
    const at = reference ? JSON.parse(control.slice('config-ref:'.length)) : control.startsWith('[') ? JSON.parse(control) : [control];
    const parent = path.slice(0, -1);
    if (parent.every((part, i) => part === at[i])) {
      if (at[parent.length] === path.at(-1)) {
        if (reference) next[name] = '';
        continue;
      }
      if (arrayItem && typeof at[parent.length] === 'number' && at[parent.length] > path.at(-1)) at[parent.length]--;
    }
    const moved = reference ? configRefName(at) : control.startsWith('[') ? leafName(at) : at[0];
    next[unit ? durationUnitName(moved) : moved] = value;
  }
  return next;
}
export function changeStructure(config, previousRaw, fields, { insert, remove, key, retype, kind, reference, from }, form) {
  let raw = draftControls(previousRaw, fields, form);
  const path = JSON.parse(insert ?? remove ?? retype ?? reference), field = fields.find(f => f.key === path[0]);
  const finish = next => ({ config: next, raw });
  if (!field) return finish(config);
  if (reference !== undefined) {
    raw = removeControls(raw, path);
    raw[configRefName(path)] = from;
    const shape = path.length === 1 ? field.shape
      : field.rows.find(row => leafName(row.referenceSlot ?? []) === leafName(path))?.referenceShape;
    const put = (value, [head, ...tail]) => {
      const next = { ...value };
      if (tail.length) next[head] = put(value?.[head], tail);
      else if (from) delete next[head];
      else next[head] = fresh(shape);
      return next;
    };
    return finish(put(config, path));
  }
  if (path.length === 1 && field.presence && insert !== undefined && config[path[0]] === undefined) {
    const next = { ...config, [path[0]]: startingValue(field.shape, path, field.slots) };
    for (const at of field.excludes ?? []) {
      const parent = valueOnPath(next, at.slice(0, -1));
      if (parent != null) delete parent[at.at(-1)[1]];
      raw = removeControls(raw, configPath(at));
    }
    return finish(next);
  }
  if (path.length === 1 && field.presence && remove !== undefined) {
    raw = removeControls(raw, path);
    return finish(Object.fromEntries(Object.entries(config).filter(([name]) => name !== path[0])));
  }
  if (field.kind === 'type-fields') {
    const rows = field.rows.map(row => baseField(raw[row.nameInput] ?? row.name, raw[row.typeInput] ?? row.base));
    let next;
    if (insert) {
      let n = 1;
      while (rows.some(row => row.name === `field_${n}`)) n++;
      next = [...rows, baseField(`field_${n}`, 'string')];
    } else next = rows.filter((_, i) => i !== path.at(-1));
    raw = removeControls(raw, [field.key]);
    return finish({ ...config, [field.key]: new TypeFieldsDraft(next) });
  }
  const shapeAt = (shape, rest, value) => rest.reduce(([s, v], segment) =>
    [Array.isArray(v) ? itemShape(s) : fieldShape(s, segment), v?.[segment]], [shape, value]);
  if (retype !== undefined) {
    const [shape] = shapeAt(field.shape, path.slice(1), config[path[0]]);
    if (shape.kind !== 'Any' || !anyKinds.includes(kind)) throw invalid();
    const text = raw[retype] ?? (path.length === 1 ? raw[path[0]] : undefined);
    raw = removeControls(raw, path);
    const put = (value, rest) => rest.length === 0 ? retyped(text ?? value, kind)
      : Array.isArray(value) ? value.map((item, i) => i === rest[0] ? put(item, rest.slice(1)) : item)
        : { ...value, [rest[0]]: put(value?.[rest[0]], rest.slice(1)) };
    return finish({ ...config, [path[0]]: put(config[path[0]], path.slice(1)) });
  }
  if (remove !== undefined) {
    const parent = path.slice(0, -1).reduce((value, segment) => value?.[segment], config);
    raw = removeControls(raw, path, Array.isArray(parent));
    if (parent == null || !Object.hasOwn(parent, path.at(-1))) return finish(config);
  }
  const edit = (value, rest, at) => {
    if (rest.length === (remove ? 1 : 0)) {
      if (remove) return Array.isArray(value) ? value.filter((_, i) => i !== rest[0]) : Object.fromEntries(Object.entries(value).filter(([k]) => k !== rest[0]));
      const [shape] = shapeAt(field.shape, path.slice(1), config[path[0]]);
      if (Array.isArray(value)) return [...value, fresh(itemShape(shape))];
      if (!key || Object.hasOwn(value ?? {}, key)) throw invalid();
      delete raw[leafName([...path, ''])];
      return { ...value, [key]: fresh(fieldShape(shape, key)) };
    }
    const [head, ...tail] = rest;
    return Array.isArray(value) ? value.map((item, i) => i === head ? edit(item, tail) : item)
      : { ...value, [head]: edit(value?.[head], tail) };
  };
  const container = config[path[0]] ?? (field.shape.kind === 'Array' ? [] : {});
  return finish({ ...config, [path[0]]: edit(container, path.slice(1)) });
}
