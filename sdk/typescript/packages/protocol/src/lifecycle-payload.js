/** Pause/ForcePause control one pipeline per state directory.
 * Request codecs are internal; `lifecycleResultFromValue` is public.
 */
import { unexpectedResult } from './internal/read-failure.js';
import { decodeValueBeta, encodeValueBeta, CircularUInt } from './value.js';
import { rejectionFromValue } from './internal/result-values.js';
import { LifecycleAccepted, PauseMode } from './internal/closed-tables.js';

const fail = message => { throw new TypeError(message); };
const object = value => value !== null && typeof value === 'object'
  && !Array.isArray(value) && !(value instanceof Uint8Array) && !(value instanceof CircularUInt);
function fields(value, required, optional = []) {
  if (!object(value)) fail('payload is not an object');
  for (const key of required) if (!Object.hasOwn(value, key)) fail(`payload lacks ${key}`);
  for (const key of Object.keys(value)) if (!required.includes(key) && !optional.includes(key)) fail(`unknown field ${key}`);
}
function resumeValue(request) {
  fields(request, []);
  return {};
}
export function encodeResume(request, ceilings) {
  return encodeValueBeta(resumeValue(request), ceilings);
}
/** Owner-local exchange also accepts canonical wire Values, as before. */
export function lifecyclePayloadValue(verb, request) {
  if (verb === 'Resume') {
    return resumeValue(request);
  }
  if (verb === 'Pause' && object(request) && typeof request.mode === 'string') {
    return pauseValue(request);
  }
  return request;
}
function pauseValue(request) {
  fields(request, [], ['mode']);
  const value = {};
  if (request.mode !== undefined) {
    const mode = PauseMode.find(row => row.name === request.mode);
    if (mode === undefined) fail('MalformedValue');
    value.mode = BigInt(mode.tag);
  }
  return value;
}
export function encodePause(request, ceilings) {
  return encodeValueBeta(pauseValue(request), ceilings);
}
export function decodePause(bytes, ceilings) {
  const value = decodeValueBeta(bytes, ceilings);
  fields(value, [], ['mode']);
  if (!Object.hasOwn(value, 'mode')) return {};
  const mode = PauseMode.find(row => BigInt(row.tag) === value.mode);
  if (mode === undefined) fail('MalformedValue');
  return { mode: mode.name };
}

/** Accepted lifecycle unit arms: [1, 1] is Resumed and [1, 2] is Paused.
 * A state directory serves one pipeline; replies carry no run number.
 */
export function lifecycleResultFromValue(value) {
  if (!Array.isArray(value) || value.length !== 2) throw unexpectedResult('InvalidResult');
  if (value[0] === 2n) return rejectionFromValue(value[1], "Lifecycle");
  if (value[0] !== 1n) throw unexpectedResult('InvalidResult');
  const accepted = LifecycleAccepted.find(row => BigInt(row.tag) === value[1]);
  if (accepted === undefined) throw unexpectedResult('InvalidResult');
  return Object.freeze({ status: 'accepted',
    value: Object.freeze({ kind: accepted.name }) });
}
