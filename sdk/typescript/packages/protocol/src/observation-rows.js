import { unexpectedResult } from './internal/read-failure.js';
import { sameValue } from './internal/value-equal.js';
import { CircularUInt } from './value.js';
import { actorIdentityFromValue, scopeIdentityFromValue } from './establishment.js';
import { recordStampFromValue } from './internal/record-values.js';
import { armName, ConfigConstraint, CreateInputRelation, CreateInputState, EvalMode, IntervalDomain, LifecyclePhase, Required, TextDomain } from './internal/closed-tables.js';
import { portFlowFromAnswer, portShapeFromAnswer } from './port-type.js';
import { DEAD_LETTER_REASONS, deadLetterReasonFromValue, deadLetterTargetFromValue,
  preprocessFailurePoint, readStepLocation, envelopeResultFromValue, envelopeResultReason } from './internal/envelope-result.js';
export { DEAD_LETTER_REASONS, deadLetterReasonFromValue, deadLetterTargetFromValue, preprocessFailurePoint,
  envelopeResultReason };

function fail(place) { throw unexpectedResult(`invalid observation row: ${place}`); }
function record(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    && !(value instanceof Uint8Array) && !(value instanceof CircularUInt);
}
function fields(value, required, optional, place) {
  if (!record(value) || required.some(key => !Object.hasOwn(value, key))
    || Object.keys(value).some(key => !required.includes(key) && !optional.includes(key))) fail(place);
}
const text = value => typeof value === 'string';
const int = value => typeof value === 'bigint';
const uintValue = (value, place) => {
  if (!(value instanceof CircularUInt)) fail(place);
  return value.value;
};

function readDeadLetterItem(value, bucketField) {
  fields(value, ['at', 'dropped', 'origin', 'reason', 'scope', 'subject'], ['target', bucketField], 'rejected input item');
  recordStampFromValue(value.at);
  recordStampFromValue(value.dropped);
  fields(value.origin, ['actor', 'port'], [], 'rejected input origin');
  actorIdentityFromValue(value.origin.actor);
  if (value.origin.port !== null && !text(value.origin.port)) fail('rejected input origin port');
  deadLetterReasonFromValue(value.reason);
  scopeIdentityFromValue(value.scope);
  fields(value.subject, ['shape', 'value'], [], 'rejected input subject');
  if (Object.hasOwn(value, 'target')) deadLetterTargetFromValue(value.target);
  if (!Object.hasOwn(value, bucketField)) return value;
  const bucket = value[bucketField];
  if (bucketField === 'observationBucket') {
    if (!Number.isSafeInteger(bucket) || bucket < 0) fail('observationBucket');
    return value;
  }
  if (!(bucket instanceof CircularUInt) || bucket.value > BigInt(Number.MAX_SAFE_INTEGER)) fail('observation_bucket');
  const { observation_bucket, ...item } = value;
  return { ...item, observationBucket: Number(observation_bucket.value) };
}
/** One recorded dead letter, with its optional recorded millisecond bucket decoded. */
export function deadLetterItemFromValue(value) {
  return readDeadLetterItem(value, 'observation_bucket');
}
/** Ordered inlet outcomes: [UInt 1, body, result], [UInt 2, {edge, step}], [UInt 3, reason]. */
export function preprocessElementsFromValue(value) {
  if (!Array.isArray(value)) fail('preprocess elements');
  for (const element of value) {
    if (!Array.isArray(element)) fail('preprocess element');
    const tag = uintValue(element[0], 'preprocess element tag');
    if (tag === 1n && element.length === 3 && Object.hasOwn(element, 1)) {
      envelopeResultFromValue(element[2]);
    } else if (tag === 2n && element.length === 2) {
      readStepLocation(element[1]);
    } else if (tag === 3n && element.length === 2) {
      if (deadLetterReasonFromValue(element[1]).code !== 'processing') fail('preprocess failure');
    } else fail('preprocess element');
  }
  return value;
}
function streamAnchor(anchor, query) {
  if (anchor !== null) fail(`${query} anchor is not Null`);
  return anchor;
}
/** `decode_dead_letters`: one complete stream answer as ordinal-stable rows. */
export function decodeDeadLetters(anchor, items) {
  streamAnchor(anchor, 'dead.letters');
  if (!Array.isArray(items)) fail('dead.letters items');
  const rows = items.map((item, index) => {
    item = readDeadLetterItem(item, record(item) && Object.hasOwn(item, 'observationBucket')
      ? 'observationBucket' : 'observation_bucket');
    return Object.freeze({
      ordinal: BigInt(index),
      at: item.at,
      dropped: item.dropped,
      actor: item.origin.actor,
      port: item.origin.port,
      target: Object.hasOwn(item, 'target') ? item.target : null,
      reason: item.reason,
      scope: item.scope,
      subject_shape: item.subject.shape,
      subject: item.subject.value,
      ...(Object.hasOwn(item, 'observationBucket') ? { observationBucket: item.observationBucket } : {}),
    });
  });
  return Object.freeze({ rows: Object.freeze(rows) });
}

const INSTANCE_TRANSITION_KINDS = Object.freeze({ 1: 'Minted', 2: 'Retired' });
/** `incarnation_transition.rs` LIFECYCLE_CARRIER — the first cell of an incarnation transition. */
const LIFECYCLE_CARRIER = 'daemon-actor-lifecycle-v2';
/** `LifecyclePhase` names in declaration order, from `@circular/protocol/tables`. */
export const INCARNATION_PHASES = Object.freeze(LifecyclePhase.map(({ name }) => name));
const PHASE_BY_TAG = new Map(LifecyclePhase.map(({ name, tag }) => [BigInt(tag), name]));
const INCARNATION_FIELDS = Object.freeze([
  'generation', 'declaration_revision', 'config_revision', 'at',
  'retired', 'prepared', 'remaining', 'next_recovery',
]);
const scalarKey = value => text(value) || int(value) || typeof value === 'boolean';
function instanceKey(value) {
  if (Array.isArray(value) ? !value.every(scalarKey) : !scalarKey(value)) fail('instance key scalar');
  return value;
}
/**
 * One `instance.transitions` row. An instance-set transition reads as `InstanceTransition`
 * `{kind, container, key, at}` (Minted) or `{kind, container, key}` (Retired); an incarnation transition reads as `IncarnationTransition`
 * `{phase, actor, generation, …}` (`LifecycleIdentity` + `LifecycleProjection`).
 */
export function instanceTransitionFromValue(value) {
  if (!Array.isArray(value)) fail('instance transition row');
  if (value[0] === LIFECYCLE_CARRIER) {
    if (value.length !== 11) fail('incarnation transition arity');
    const phase = PHASE_BY_TAG.get(uintValue(value[1], 'incarnation phase'));
    if (phase === undefined) fail('incarnation phase');
    actorIdentityFromValue(value[2]);
    const row = { phase, actor: value[2] };
    INCARNATION_FIELDS.forEach((name, index) => { row[name] = uintValue(value[3 + index], `incarnation ${name}`); });
    return Object.freeze(row);
  }
  const kind = int(value[0]) ? INSTANCE_TRANSITION_KINDS[value[0]] : undefined;
  if (kind === undefined) fail('instance transition kind');
  if (value.length !== (kind === 'Minted' ? 4 : 3)) fail('instance transition arity');
  scopeIdentityFromValue(value[1]);
  return Object.freeze({ kind, container: value[1], key: instanceKey(value[2]),
    ...(kind === 'Minted' ? { at: recordStampFromValue(value[3]) } : {}) });
}
export function decodeInstanceTransitions(items) {
  if (!Array.isArray(items)) fail('instance.transitions items');
  return Object.freeze(items.map(instanceTransitionFromValue));
}
/**
 * `project_active_instance_facts`: fold one complete stream answer into the live
 * instance set of one exact container. Re-mint after a recorded retirement is valid; a
 * duplicate mint while live and a retirement while absent refuse the answer.
 */
export function projectActiveInstanceFacts(anchor, items, container) {
  streamAnchor(anchor, 'instance.transitions');
  const live = [];
  decodeInstanceTransitions(items).forEach((row, index) => {
    if (!Object.hasOwn(row, 'kind') || !sameValue(row.container, container)) return;
    const at = live.findIndex(key => sameValue(key, row.key));
    if (row.kind === 'Minted') {
      if (at !== -1) fail(`instance.transitions row ${index} mints an already-live key`);
      live.push(row.key);
    } else {
      if (at === -1) fail(`instance.transitions row ${index} retires a non-live key`);
      live.splice(at, 1);
    }
  });
  return Object.freeze({ container, rows: Object.freeze(live.map(key => Object.freeze({ key }))) });
}

const nonempty = (value, place) => { if (!text(value) || !value.length) fail(place); };

export function createInputReaders({ integer, unsigned, shape, flow }) {
  const nameOf = (table, value) => armName(table, value, integer);
  const tuple = (value, length) => Array.isArray(value) && value.length === length;

  function path(value) {
    if (!Array.isArray(value) || !value.length) fail('create-input path');
    for (const segment of value) {
      if (!tuple(segment, 2)) fail('create-input path segment');
      if (segment[0] === integer(1) && text(segment[1])) continue;
      if (segment[0] === integer(2) && unsigned(segment[1])) continue;
      fail('create-input path segment');
    }
    return value;
  }

  function constraint(value) {
    if (value === null) return null;
    if (!Array.isArray(value)) fail('create-input constraint');
    const name = nameOf(ConfigConstraint, value[0]);
    switch (name) {
      case 'Interval':
      case 'IntervalList':
        if (tuple(value, 2) && IntervalDomain.includes(value[1])) return name;
        break;
      case 'IntegerCount':
        if (tuple(value, 3) && [integer(0), integer(1)].includes(value[1])
          && (value[2] === null || unsigned(value[2]))) return name;
        break;
      case 'ClosedTags':
      case 'TextWithSuggestions':
        if (tuple(value, 2) && Array.isArray(value[1]) && value[1].every(text)) return name;
        break;
      case 'CanonicalText':
        if (tuple(value, 2) && TextDomain.includes(value[1])) return name;
        break;
      case 'FiniteNumber':
      case 'ClosedUnitInterval':
      case 'CanonicalTypeExpr':
      case 'ExactPayloadPath':
      case 'CanonicalBaseStream':
        if (tuple(value, 1)) return name;
    }
    fail('create-input constraint has an unknown tag or invalid arguments');
  }

  function slot(value) {
    fields(value, ['constraint', 'path', 'requirement', 'shape', 'snippet', 'label', 'description', 'group'],
      ['policies', 'start'], 'create-input slot');
    for (const key of ['label', 'description', 'group']) {
      if (value[key] !== null && !text(value[key])) fail(`the ${key} field of the create-input slot must be text or null`);
    }
    path(value.path);
    shape(value.shape);
    constraint(value.constraint);
    const req = value.requirement;
    const requirement = Array.isArray(req) && nameOf(Required, req[0]);
    switch (requirement) {
      case 'Mandatory':
        if (!tuple(req, 1)) fail('create-input requirement');
        break;
      case 'Optional':
      case 'Omittable':
        if (!tuple(req, 2)) fail('create-input requirement');
        if (requirement === 'Omittable' && req[1] !== null) flow(req[1]);
        break;
      default: fail('create-input requirement');
    }
    if (value.snippet !== null) {
      fields(value.snippet, ['inlets', 'mode'], [], 'create-input snippet');
      if (!EvalMode.includes(value.snippet.mode)) fail('create-input snippet mode');
      if (!Array.isArray(value.snippet.inlets) || !value.snippet.inlets.every(text)) fail('create-input snippet inlets');
    }
    if (Object.hasOwn(value, 'policies')) {
      if (!record(value.policies)) fail('capability policies');
      for (const inputs of Object.values(value.policies)) {
        if (!Array.isArray(inputs)) fail('capability policy inputs');
        inputs.forEach(slot);
      }
    }
    return value;
  }

  function relation(value) {
    if (!Array.isArray(value)) fail('create-input relation');
    path(value[1]);
    switch (nameOf(CreateInputRelation, value[0])) {
      case 'UniqueObjectValues':
        if (tuple(value, 2)) return;
        break;
      case 'ForbiddenWhenPresent':
        if (tuple(value, 3)) { path(value[2]); return; }
        break;
      case 'RequiresValue':
        if (tuple(value, 4) && text(value[3])) { path(value[2]); return; }
        break;
      case 'StartsWhen':
        if (tuple(value, 5) && Array.isArray(value[4])) { path(value[3]); return; }
    }
    fail('create-input relation has an unknown tag or invalid arguments');
  }

  function state(value) {
    if (nameOf(CreateInputState, value) === 'NotRequired') return value;
    if (!tuple(value, 4) || nameOf(CreateInputState, value[0]) !== 'Authoring') fail('expected the NotRequired tag or a four-item Authoring array for the create-input state');
    const [, schema, draft, missing] = value;
    fields(schema, ['relations', 'slots'], [], 'create-input schema');
    if (!record(draft) || !Array.isArray(schema.slots) || !Array.isArray(schema.relations)
      || !Array.isArray(missing)) fail('expected a create-input draft object and arrays for slots, relations, and missing paths');
    schema.slots.forEach(slot);
    schema.relations.forEach(relation);
    missing.forEach(path);
    return value;
  }
  return { slot, state, path, constraint, nameOf };
}

export const { slot: actorCreateInputSlotFromValue, state: createInputStateFromValue,
  path: createInputPathFromValue } = createInputReaders({
  integer: BigInt, unsigned: value => int(value) && value >= 0n,
  shape: portShapeFromAnswer, flow: portFlowFromAnswer,
});

export function actorCreateInputCatalogEntryFromValue(value) {
  fields(value, ['actor_type', 'state'], [], 'create-input item');
  nonempty(value.actor_type, 'create-input actor_type');
  createInputStateFromValue(value.state);
  return value;
}
/** `decode_actor_create_inputs`: the anchor names every entry, in order, once. */
export function decodeActorCreateInputs(anchor, items) {
  if (!Array.isArray(anchor) || !Array.isArray(items)) fail('actor.create-inputs page');
  anchor.forEach(name => nonempty(name, 'create-input anchor identity'));
  if (new Set(anchor).size !== anchor.length) fail('create-input anchor repeats identity');
  if (anchor.length !== items.length) fail('create-input anchor and items differ in length');
  items.forEach((item, index) => {
    actorCreateInputCatalogEntryFromValue(item);
    if (item.actor_type !== anchor[index]) fail('create-input anchor identity does not match item');
  });
  return Object.freeze([...items]);
}
