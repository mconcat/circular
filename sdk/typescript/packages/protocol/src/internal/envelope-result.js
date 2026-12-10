import { unexpectedResult } from './read-failure.js';
import { CircularUInt } from '../value.js';
import { actorIdentityFromValue } from '../establishment.js';
import { DeadLetterReasonKind } from './closed-tables.js';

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

/** `DeadLetterReasonKind` spellings in declaration order, from `@circular/protocol/tables`. */
export const DEAD_LETTER_REASONS = DeadLetterReasonKind;
const PROCESSING = 'processing';
const ACTOR_DECLARED = 'actor_declared';
const UNIT_REASONS = Object.freeze(DEAD_LETTER_REASONS.filter(code => code !== PROCESSING && code !== ACTOR_DECLARED));

/** `decode_dead_letter_reason`: `{code, detail}` with the arm's own detail. */
export function deadLetterReasonFromValue(value) {
  fields(value, ['code', 'detail'], [], 'rejected input reason');
  if (!DEAD_LETTER_REASONS.includes(value.code)) fail('rejected input reason code');
  if (UNIT_REASONS.includes(value.code) && value.detail !== null) fail('rejected input detail for a reason with no argument');
  if (value.code === ACTOR_DECLARED && !text(value.detail)) fail('rejected input actor_declared name');
  if (value.code === PROCESSING) {
    if (!Array.isArray(value.detail)) fail('processing detail');
    let cause = value.detail;
    if (record(cause.at(-1))) {
      failureMetadata(cause.at(-1));
      cause = cause.slice(0, -1);
    }
    if (!text(cause[0])) fail('processing cause');
    if (cause[0] === 'effect_failed') {
      const failure = cause[1];
      if (cause.length !== 2 || !Array.isArray(failure) || failure.length !== 2
        || !text(failure[0]) || !Object.hasOwn(failure, 1)) fail('effect failure');
    } else if (cause.length !== 1) fail('processing cause');
  }
  return value;
}
function deadLetterEndpoint(value) {
  fields(value, ['actor', 'port'], [], 'rejected input endpoint');
  actorIdentityFromValue(value.actor);
  if (!text(value.port)) fail('rejected input endpoint port');
}
export function deadLetterTargetFromValue(value) {
  const tag = Array.isArray(value) ? value[0] : undefined;
  if (tag === 1n && value.length === 4) {
    deadLetterEndpoint(value[1]);
    deadLetterEndpoint(value[2]);
    if (!int(value[3]) || value[3] < 0n || value[3] > 0xffffffffn) fail('rejected input wire ordinal');
  } else if (tag === 2n && value.length === 2) {
    actorIdentityFromValue(value[1]);
  } else if (tag === 3n && value.length === 5) {
    deadLetterEndpoint(value[1]);
    actorIdentityFromValue(value[2]);
    if (!Array.isArray(value[3]) || !value[3].every(key => typeof key === 'string')) fail('config reference slot');
    uintValue(value[4], 'config reference installation');
  } else fail('rejected input target');
  return value;
}
export function preprocessFailurePoint(detail) {
  if (!Array.isArray(detail) || detail[0] !== 'input_out_of_domain' || detail.length === 1) return null;
  if (detail.length !== 2) fail('preprocess failure detail');
  return failureMetadata(detail[1]);
}
function failureMetadata(meta) {
  fields(meta, ['failure_point'], ['code'], 'preprocess failure metadata');
  const code = Object.hasOwn(meta, 'code') ? meta.code : null;
  if (Object.hasOwn(meta, 'code') && !failureCode(code)) fail('preprocess failure code');
  const point = readStepLocation(meta.failure_point);
  return Object.freeze({ edge: point.edge, index: point.step.index.value, kind: point.step.kind, code });
}
export function readStepLocation(point) {
  fields(point, ['edge', 'step'], [], 'preprocess failure point');
  fields(point.step, ['index', 'kind'], [], 'preprocess failure step');
  deadLetterTargetFromValue(point.edge);
  uintValue(point.step.index, 'preprocess failure index');
  if (!text(point.step.kind)) fail('preprocess failure kind');
  return point;
}
function failureCode(value) {
  return typeof value === 'string' && /^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$/.test(value);
}

const RESULT_OK = 1n;
const RESULT_ERR = 2n;
/** Existing envelope spelling: [UInt 1] or [UInt 2, reason]. */
export function envelopeResultFromValue(value) {
  if (!Array.isArray(value)) fail('envelope result');
  const tag = uintValue(value[0], 'envelope result tag');
  if (tag === RESULT_OK && value.length === 1) return value;
  if (tag !== RESULT_ERR || value.length !== 2) fail('envelope result');
  deadLetterReasonFromValue(value[1]);
  return value;
}
/** The reason of an Err result that `envelopeResultFromValue` read; `null` for Ok. */
export function envelopeResultReason(result) {
  return result[0].value === RESULT_ERR ? result[1] : null;
}
