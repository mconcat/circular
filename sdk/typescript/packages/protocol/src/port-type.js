/**
 * The closed, lossless port Flow/Shape carrier — the TypeScript spelling of
 * `crates/protocol/src/port_type.rs` (`decode_port_shape` · `decode_port_flow`).
 *
 * This is the one TypeScript reader of that carrier. `authoring.actor-ports`
 * answers each port with it, the authoring type hints render from its decoded
 * value, and a view reads the same decoded value. Nothing else re-reads the tags.
 * It is also the one TypeScript writer (`encodePortFlow`): the SDK's
 * config lowering and the canvas's type controls write a type expression through it.
 *
 * Decoding does not judge connectability: that is the daemon's Shape layer. It
 * only refuses what the Rust decoder refuses, with the same ceilings.
 */
import { unexpectedResult } from './internal/read-failure.js';
import { BaseShape, PORT_SHAPE_MAX_DEPTH, PORT_OBJECT_MAX_FIELDS } from './internal/closed-tables.js';

/** Rust `circular_core::BaseShape` spellings, from `@circular/protocol/tables`. */
export const PORT_BASE_SHAPES = BaseShape;
const BASE_SHAPES = new Set(PORT_BASE_SHAPES);

function fail(detail, code = 'CONFIG_VALUE_INVALID') {
  throw Object.assign(new TypeError(`port-type: ${detail}`), { code });
}
const isPlainObject = value => value !== null && typeof value === 'object' && !Array.isArray(value)
  && !(value instanceof Uint8Array);

function shapeAt(value, depth, reject) {
  if (depth > PORT_SHAPE_MAX_DEPTH) reject(`port shape depth exceeds ${PORT_SHAPE_MAX_DEPTH}`);
  if (!Array.isArray(value)) reject('port shape is not an Array');
  const [tag] = value;
  if (tag === 1n) {
    if (value.length !== 1) reject('Any shape takes no arguments');
    return Object.freeze({ kind: 'Any' });
  }
  if (tag === 2n) {
    if (value.length !== 2 || typeof value[1] !== 'string') reject('Base shape requires one string argument');
    if (!BASE_SHAPES.has(value[1])) reject(`port shape has unknown base ${JSON.stringify(value[1])}`);
    return Object.freeze({ kind: 'Base', base: value[1] });
  }
  if (tag === 3n) {
    if (value.length !== 2) reject('Array shape requires one item shape');
    return Object.freeze({ kind: 'Array', item: shapeAt(value[1], depth + 1, reject) });
  }
  if (tag === 4n) {
    if (value.length !== 3 || !Array.isArray(value[1]) || typeof value[2] !== 'boolean') {
      reject('Object shape requires a field array and a boolean open flag');
    }
    if (value[1].length > PORT_OBJECT_MAX_FIELDS) {
      reject(`port object shape has ${value[1].length} fields; maximum is ${PORT_OBJECT_MAX_FIELDS}`, 'FIELD_LIMIT_REACHED');
    }
    const seen = new Set();
    const fields = value[1].map(raw => {
      if (!isPlainObject(raw)) reject('port shape field is not an Object');
      const extra = Object.keys(raw).find(key => key !== 'name' && key !== 'shape');
      if (extra !== undefined) reject(`unknown field ${JSON.stringify(extra)} in a port shape field`);
      if (!Object.hasOwn(raw, 'name')) reject('port shape field has no "name"', 'FIELD_NAME_INVALID');
      if (typeof raw.name !== 'string') reject('field name is not a String', 'FIELD_NAME_INVALID');
      if (raw.name.length === 0) reject('port object shape has an empty field name', 'FIELD_NAME_INVALID');
      if (!Object.hasOwn(raw, 'shape')) reject('port shape field has no "shape"');
      const shape = shapeAt(raw.shape, depth + 1, reject);
      if (seen.has(raw.name)) reject(`port object shape repeats field ${JSON.stringify(raw.name)}`, 'FIELD_NAME_INVALID');
      seen.add(raw.name);
      return Object.freeze({ name: raw.name, shape });
    });
    return Object.freeze({ kind: 'Object', fields: Object.freeze(fields), open: value[2] });
  }
  if (tag === 5n) {
    if (value.length !== 2 || typeof value[1] !== 'string' || value[1].length === 0) {
      reject('Variable shape requires one nonempty string name');
    }
    return Object.freeze({ kind: 'Variable', name: value[1] });
  }
  return reject('port shape has an unknown tag');
}

/** Rust `decode_port_shape`. */
export function decodePortShape(value) { return shapeAt(value, 0, fail); }

function decodePortRate(value, reject) {
  if (!Array.isArray(value)) reject('port rate is not an Array');
  if (value[0] === 1n) {
    const ticks = value[1];
    if (value.length !== 2 || typeof ticks !== 'bigint' || ticks <= 0n || ticks >= 2n ** 63n) {
      reject('Period rate requires one positive integer tick count');
    }
    return Object.freeze({ kind: 'Period', ticks });
  }
  if (value[0] === 2n) {
    if (value.length !== 2 || typeof value[1] !== 'string') reject('Variable rate requires one string name');
    return Object.freeze({ kind: 'Variable', name: value[1] });
  }
  return reject('port rate has an unknown tag');
}

/** Rust `decode_port_flow`. */
function flowAt(value, reject) {
  if (!Array.isArray(value)) reject('port flow is not an Array');
  if (value[0] === 1n) {
    if (value.length !== 2) reject('Stream flow requires one item shape');
    return Object.freeze({ kind: 'Stream', item: shapeAt(value[1], 0, reject) });
  }
  if (value[0] === 2n) {
    if (value.length !== 3) reject('Signal flow requires an item shape and a rate');
    return Object.freeze({ kind: 'Signal', item: shapeAt(value[1], 0, reject), rate: decodePortRate(value[2], reject) });
  }
  return reject('port flow has an unknown tag');
}

export function decodePortFlow(value) { return flowAt(value, fail); }

function failAnswer(detail) { throw unexpectedResult(`port-type: ${detail}`); }

export function portShapeFromAnswer(value) { return shapeAt(value, 0, failAnswer); }
export function portFlowFromAnswer(value) { return flowAt(value, failAnswer); }

function encodeShape(shape) {
  switch (shape?.kind) {
    case 'Any': return [1n];
    case 'Base': return [2n, shape.base];
    case 'Array': return [3n, encodeShape(shape.item)];
    case 'Object': {
      if (!Array.isArray(shape.fields)) fail('port shape fields must be an Array');
      return [4n, shape.fields.map(field => {
        if (!isPlainObject(field)) fail('port shape field is not an Object');
        return { name: field.name, shape: encodeShape(field.shape) };
      }), shape.open];
    }
    case 'Variable': return [5n, shape.name];
    default: return fail('port shape has an unknown kind');
  }
}

function encodeRate(rate) {
  if (rate?.kind === 'Period') return [1n, rate.ticks];
  if (rate?.kind === 'Variable') return [2n, rate.name];
  return fail('port rate has an unknown kind');
}

/**
 * Rust `encode_port_flow`: a decoded Flow as its wire carrier. Like the Rust encoder it refuses a
 * value its decoder would refuse — the value written is read back by `decodePortFlow` before it is
 * returned, so the two directions keep one set of rules and ceilings.
 */
export function encodePortFlow(flow) {
  const value = flow?.kind === 'Stream' ? [1n, encodeShape(flow.item)]
    : flow?.kind === 'Signal' ? [2n, encodeShape(flow.item), encodeRate(flow.rate)]
      : fail('port flow has an unknown kind');
  decodePortFlow(value);
  return value;
}

/**
 * The `flow` member of one `authoring.actor-ports` port row — the app reader's
 * `PortFlowAvailability`. `[1, PortFlow]` is
 * a known Flow; `[2, reason]` is the producer's non-empty reason, carried as a
 * value rather than dropped.
 */
export function portFlowAvailabilityFromValue(value) {
  if (!Array.isArray(value) || value.length !== 2) failAnswer('port Flow availability is not a two-member Array');
  if (value[0] === 1n) return Object.freeze({ kind: 'Known', flow: portFlowFromAnswer(value[1]) });
  if (value[0] === 2n) {
    if (typeof value[1] !== 'string' || value[1].length === 0) {
      failAnswer('Unavailable flow requires a nonempty reason string');
    }
    return Object.freeze({ kind: 'Unavailable', reason: value[1] });
  }
  return failAnswer('port Flow availability has an unknown tag');
}
