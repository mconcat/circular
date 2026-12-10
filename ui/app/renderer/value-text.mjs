import { envelopeResultReason } from '@circular/protocol';
import { formatReading, readViewPath } from './view-registry.mjs';
import { codeText, deadLetterReasonParts, detailText, reasonName, reasonText } from './reasons.mjs';
import { drawnPorts, latestReading, recordPort, resultValue, hasInletIssue } from './arrivals.mjs';

export const valueNotText = 'VALUE_NOT_TEXT';
const utf8 = new TextDecoder('utf-8', { fatal: true });
const record = value => value !== null && typeof value === 'object' && !Array.isArray(value)
  && !(value instanceof Uint8Array) && !(value instanceof Map);
const carrier = value => record(value) && Object.isFrozen(value) && typeof value.value === 'bigint'
  && Object.keys(value).length === 1;
const composite = value => (Array.isArray(value) && value.length > 0) || value instanceof Map && value.size > 0
  || record(value) && !carrier(value) && Object.keys(value).length > 0;

export function shapeAt(shape, path) {
  let at = shape;
  for (const segment of path) {
    if (at?.kind === 'Object' && typeof segment === 'string') at = at.fields.find(field => field.name === segment)?.shape;
    else if (at?.kind === 'Array' && typeof segment === 'bigint') at = at.item;
    else return undefined;
  }
  return at;
}

function spell(value, shape, codes) {
  if (value === null) return 'null';
  if (typeof value === 'boolean') return String(value);
  if (typeof value === 'string') return value === '' ? 'Empty text' : value;
  if (typeof value === 'number' || typeof value === 'bigint' || carrier(value))
    return formatReading(value)?.full ?? String(carrier(value) ? value.value : value);
  if (value instanceof Uint8Array) {
    try { return spell(utf8.decode(value), shape, codes); }
    catch { codes.push(valueNotText); return `${value.length} ${value.length === 1 ? 'byte' : 'bytes'}`; }
  }
  const nested = (item, itemShape, inRecord) => {
    const text = spell(item, itemShape, codes);
    return composite(item) && !(inRecord && Array.isArray(item)) ? `(${text})` : text;
  };
  if (Array.isArray(value)) return value.length
    ? value.map(item => nested(item, shape?.kind === 'Array' ? shape.item : undefined, false)).join(', ') : 'Empty list';
  const fields = valueFields(value, shape);
  if (!fields) return String(value);
  return fields.length ? fields.map(field => `${field.name}: ${nested(field.value, field.shape, true)}`).join(' · ')
    : 'Empty object';
}

export function valueFields(value, shape) {
  const entries = value instanceof Map ? [...value].map(([name, item]) => [String(name), item])
    : record(value) ? Object.entries(value) : null;
  if (!entries) return null;
  const declared = shape?.kind === 'Object' ? shape.fields : [];
  const names = [...new Set([...declared.map(field => field.name), ...entries.map(([name]) => name)])];
  const of = new Map(entries);
  return names.filter(name => of.has(name) && of.get(name) !== undefined)
    .map(name => ({ name, value: of.get(name), shape: declared.find(field => field.name === name)?.shape }));
}

export function valueText(value, { shape, fields } = {}) {
  if (value === undefined) return { text: reasonText('BODY_UNRECORDED'), code: 'BODY_UNRECORDED' };
  let shown = value, at = shape;
  if (fields?.value !== undefined) {
    const reading = readViewPath(value, fields.value);
    if (reading.code) return { text: reasonText(reading.code), code: reading.code };
    shown = reading.value;
    at = shapeAt(shape, fields.value);
  }
  const codes = [];
  const text = spell(shown, at, codes);
  return { text, code: codes[0] ?? null };
}

const reading = ({ text, whole, code }) => ({ text, whole, code });
export function reasonReading({ code, failure, detail }, present = reading) {
  if (detail) {
    const text = detailText(detail);
    return { code: detail.code, text, whole: text };
  }
  return failure ? present(deadLetterReasonParts(failure)) : { text: reasonName(code), whole: reasonText(code), code: codeText(code) };
}
export const rowFailure = row => {
  if (row?.body_unreadable) return reasonReading({ detail: row.body_unreadable });
  const failure = row && envelopeResultReason(row.result);
  return failure && reasonReading({ failure });
};

export function latestResultRow(rows, readBody) {
  return latestReading(rows, row => {
    const failure = rowFailure(row);
    if (failure) return { row, failure };
    const value = readBody(row.body);
    return value == null ? null : { row, value };
  });
}

export function rowText(node, row, side = 'arrivals', fields = node.viewConfig?.fields) {
  return receivedText(node, row, resultValue(row.body, row.result), side, fields);
}
export function receivedText(node, row, { body, failure }, side = 'arrivals', fields = node.viewConfig?.fields) {
  if (row.body_unreadable) return reasonReading({ detail: row.body_unreadable });
  return failure ? reasonReading({ failure }) : valueText(body, { shape: rowShape(node, row, side), fields });
}
export function receivedLines(node, row, answer) {
  const { values, code } = answer;
  const lines = values.map(value => receivedText(node, row, value));
  const inletCode = !lines.length || hasInletIssue(answer) ? code : null;
  const inlet = inletCode && reasonReading(answer);
  if (inlet) lines.push(inlet);
  const text = lines.map(line => line.text).join('\n');
  const whole = lines.some(line => line.whole !== undefined && line.whole !== line.text) ? lines.map(line => line.whole ?? line.text).join('\n') : undefined;
  return { text, whole,
    code: inletCode ?? lines.find(line => line.code)?.code ?? null };
}
export function kindTone(node, text) {
  const kinds = node?.viewConfig?.tones?.kinds;
  return typeof text === 'string' && kinds && Object.hasOwn(kinds, text) ? kinds[text] : null;
}
export function rowTone(node, row) {
  const at = node?.viewConfig?.tones?.at;
  if (!at || row?.body === undefined) return null;
  const reading = readViewPath(row.body, at);
  return reading.code ? null : kindTone(node, reading.value);
}
export function rowShape(node, row, side = 'arrivals') {
  const port = recordPort(node, row);
  const flow = drawnPorts(node, side === 'arrivals' ? 'in' : 'out')?.find(([id]) => id === port)?.[1];
  return flow?.kind === 'Known' ? flow.flow.item : undefined;
}
