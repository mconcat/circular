import { envelopeResultReason } from '@circular/protocol';
import { deadLetterReasonParts, detailText, reasonText } from './reasons.mjs';
import { escape, words, writeWords, kicker, formatTime, formatReading, readViewPath, places, PROSE } from './view-registry.mjs';
import { DETAIL, NAMES } from './tier.mjs';
import { rowText, valueText, rowShape, shapeAt, valueFields, rowTone, kindTone } from './value-text.mjs';
import { recordPort, primaryOutlet, drawnPorts, latestEmission } from './arrivals.mjs';
import { initialWord } from './record-words.mjs';
import valueFace from '../float/faces/value.mjs';

export const foldLines = 40;

function fold(text) {
  const lines = text.split('\n');
  return lines.length <= foldLines ? { text, folded: 0 }
    : { text: lines.slice(0, foldLines).join('\n'), folded: lines.length - foldLines };
}

export const valueRows = (node, ctx) => ctx.emitted(node);
export const valueRow = emitted => [...emitted].filter(row => typeof row.observed_at_ms === 'bigint')
    .reduce((a, b) => !a || b.observed_at_ms > a.observed_at_ms ? b : a, null);

function declaredSeed(config) {
  if (!config || typeof config !== 'object') return null;
  if (Object.hasOwn(config, 'initial')) return { value: config.initial };
  if (!Object.hasOwn(config, 'text')) return null;
  if (config.format === 'json' && typeof config.text === 'string') {
    try { return { value: JSON.parse(config.text) }; } catch {   }
  }
  return { value: config.text };
}

export function valueInput(node, ctx) {
  const last = valueRow(valueRows(node, ctx));
  if (last) {
    const { text, whole, code } = rowText(node, last, 'emitted');
    const value = { source: 'emitted', ...fold(text), whole, code, at: String(last.observed_at_ms) };
    return { storedValue: { ...value, caption: valueCaption(value) } };
  }
  const seed = declaredSeed(node.declaration?.config);
  const shown = seed ? fold(valueText(seed.value).text) : { text: '—', folded: 0 };
  const value = { source: seed ? 'initial' : 'undeclared', ...shown, at: null, code: 'EMISSION_UNOBSERVED' };
  return { storedValue: { ...value, caption: valueCaption(value) } };
}

export function valueCaption(value) {
  const folded = value.folded ? `${value.folded} more lines folded` : null;
  if (value.source === 'emitted') return [`Recorded ${formatTime(value.at)?.text ?? value.at}`, folded].filter(Boolean);
  const code = value.code ?? 'EMISSION_UNOBSERVED';
  return [value.source === 'initial' ? null : 'No initial value declared', { text: reasonText(code), code }, folded].filter(Boolean);
}

const captionTitle = value => value.source === 'emitted' ? `Recorded ${formatTime(value.at)?.title ?? value.at}` : '';
const write = (element, text) => { if (element && element.textContent !== text) element.textContent = text; };
const facts = list => list.map(fact => typeof fact === 'string' ? `<span>${escape(fact)}</span>`
  : `<span data-reason="${escape(fact.code)}">${escape(fact.text)}</span>`).join('');
const kickerLive = value => value?.source === 'emitted' ? 'Last emitted' : value?.source === 'initial' ? initialWord : '';

export function updateValueView(card, node, t, source, drawn) {
  if (!node?.storedValue) return;
  const viewer = card?.querySelector('.node-viewer[data-viewer="value"]');
  if (!viewer) return;
  const value = viewer.querySelector('.value-content');
  if (value) {
    writeWords(value, drawn?.tier === NAMES ? node.storedValue.text : node.storedValue.whole ?? node.storedValue.text);
    if (node.storedValue.source === 'emitted' && node.storedValue.code) value.setAttribute?.('data-reason', node.storedValue.code);
    else value.removeAttribute?.('data-reason');
  }
  write(viewer.querySelector('.viewer-kicker > span'), kickerLive(node.storedValue));
  const caption = viewer.querySelector('[data-value-caption]');
  const shown = facts(valueCaption(node.storedValue));
  if (caption && caption.innerHTML !== shown) caption.innerHTML = shown;
  if (caption && node.storedValue.source !== 'emitted') {
    const label = reasonText(node.storedValue.code ?? 'EMISSION_UNOBSERVED');
    if (caption.title !== label) caption.title = label;
    caption.setAttribute?.('data-reason', node.storedValue.code ?? 'EMISSION_UNOBSERVED');
  } else if (caption) { caption.title = captionTitle(node.storedValue); caption.removeAttribute?.('data-reason'); }
}

export function faceValue(value, shape) {
  const { text: s, code } = valueText(value, { shape });
  if (value === undefined) return { t: 'none', s, code };
  if (value === null) return { t: 'null', s };
  if (typeof value === 'boolean') return { t: 'bool', s };
  if (typeof value === 'string') return { t: value === '' ? 'empty' : 'text', s };
  if (typeof value === 'number' || typeof value === 'bigint' || formatReading(value)?.full === s) return { t: 'num', s };
  if (value instanceof Uint8Array) return code ? { t: 'bytes', s, code } : { t: value.length ? 'text' : 'empty', s };
  if (Array.isArray(value)) return value.length
    ? { t: 'list', s, items: value.map((item, i) => faceValue(item, shapeAt(shape, [BigInt(i)]))) } : { t: 'empty', s };
  const fields = valueFields(value, shape);
  if (!fields) return { t: 'text', s };
  if (!fields.length) return { t: 'empty', s };
  const named = fields.map(field => ({ name: field.name, m: faceValue(field.value, field.shape) }));
  return { t: 'rec', s, fields: named, flat: named.flatMap(f => f.m.t === 'rec'
    ? f.m.fields.map(g => ({ path: `${f.name} · ${g.name}`, name: g.name, m: g.m })) : [{ path: f.name, name: f.name, m: f.m }]) };
}
export function faceRecordValue(node, row, side) {
  const fields = node.viewConfig?.fields, shape = rowShape(node, row, side);
  if (row?.body_unreadable) return { t: 'none', s: detailText(row.body_unreadable), code: row.body_unreadable.code };
  if (row?.body === undefined || fields?.value === undefined) return faceValue(row?.body, shape);
  const reading = readViewPath(row.body, fields.value);
  return reading.code ? { t: 'none', s: reasonText(reading.code), code: reading.code }
    : faceValue(reading.value, shapeAt(shape, fields.value));
}
function changedPaths(now, before) {
  if (now.t === 'rec' && before.t === 'rec') {
    const spelled = new Map(before.flat.map(x => [x.path, x.m.s]));
    return now.flat.filter(x => spelled.get(x.path) !== x.m.s).map(x => x.path);
  }
  return now.s !== before.s ? [''] : [];
}
const rolePath = path => path.map(segment => String(segment)).join(' · ');
export function valueFaceReading(node, { side, row = null, previous = null, none = null, initial, roles = [], heads = {}, failure }) {
  const records = side === 'in' ? 'arrivals' : 'emitted', fields = node.viewConfig?.fields;
  const port = row ? recordPort(node, row) : side === 'in' ? drawnPorts(node, 'in')?.[0]?.[0] : primaryOutlet(node);
  const portShape = rowShape(node, row ?? { port }, records);
  const shape = fields?.value === undefined ? portShape : shapeAt(portShape, fields.value);
  const d = { side, port: port ?? null, none: row ? null : none, initial,
    declared: shape?.kind === 'Object' ? shape.fields.map(field => field.name) : [],
    roles: Object.fromEntries(roles.filter(role => fields?.[role] !== undefined).map(role => [role, rolePath(fields[role])])),
    heads: {}, value: undefined, changed: [], fail: null, seq: null, at: null, sub: node.viewConfig?.heading ?? null,
    tone: null, statusTone: null };
  if (!row) return d;
  d.seq = formatReading(row.index)?.text ?? null;
  d.at = formatTime(row.observed_at_ms)?.text ?? null;
  const failed = failure !== undefined ? failure : envelopeResultReason(row.result);
  if (failed) { d.fail = deadLetterReasonParts(failed); return d; }
  const shown = faceRecordValue(node, row, records);
  if (shown.t === 'none') { d.none = shown.code; d.noneText = shown.s; return d; }
  d.value = shown;
  for (const [role, reading] of Object.entries(heads)) if (d.roles[role] !== undefined && reading.code !== 'READ_UNAVAILABLE') d.heads[role] = reading.text;
  if (side === 'in') { d.tone = rowTone(node, row); d.statusTone = kindTone(node, d.heads.status); }
  const before = previous && !envelopeResultReason(previous.result) ? faceRecordValue(node, previous, records) : null;
  if (before && before.t !== 'none') d.changed = changedPaths(shown, before);
  return d;
}
export function valueFaceData(node) {
  const reading = latestEmission(node);
  const seed = declaredSeed(node.declaration?.config);
  return valueFaceReading(node, { ...reading, side: 'out',
    initial: reading.none === 'EMISSION_UNOBSERVED' && seed ? faceValue(seed.value) : undefined });
}

export default {
  kind: 'value',
  render: (n, own, tier, accepts = true) => {
    const lineAt = tier => `;overflow-wrap:normal${tier === NAMES ? ';white-space:nowrap;overflow:hidden' : ';overflow-x:hidden'};text-overflow:ellipsis`;
    const value = (form = '') => `<pre class="value-content"${n.storedValue?.source === 'emitted' && n.storedValue.code ? ` data-reason="${escape(n.storedValue.code)}"` : ''} style="${PROSE}${form}"${tier === NAMES ? ` title="${escape(n.storedValue?.whole ?? n.storedValue?.text ?? '—')}"` : ''}>${tier === NAMES ? escape(n.storedValue?.text ?? '—') : words(n.storedValue?.whole ?? n.storedValue?.text ?? '—')}</pre>`;
    const edit = face => `<button class="viewer-action" data-edit-value="${n.id}"${face}</button>`;
    return tier === DETAIL
      ? kicker(n.viewConfig?.heading, kickerLive(n.storedValue)) + value() +
        `<p class="viewer-message facts" data-value-caption${n.storedValue?.source === 'emitted' ? ` title="${escape(captionTitle(n.storedValue))}"` : ''}>${facts(n.storedValue?.caption ?? [])}</p>` + edit('>Edit initial value')
      : accepts ? places(value(lineAt(tier)) + edit(' aria-label="Edit initial value">✎'), true)
        : value(`;flex:1 1 auto;min-height:0;margin:0${lineAt(tier)}`);
  },
  defaultFor: ['text'],
  traits: { inlineSettings: false },
  reads: ['text'],
  size: { height: 248, min: 174 },
  input: valueInput,
  update: updateValueView,
  floating: { input: null, face: valueFace, data: valueFaceData },
};
