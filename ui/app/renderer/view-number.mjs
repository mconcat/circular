import { timeRows, latestAt } from './recorded-time.mjs';
import { escape, kicker, formatReading, formatTime, writeFacts } from './view-registry.mjs';
import { viewRecords, recordPort, drawnPorts, latestRow, observedDataArrivals, isDataArrival, latestEmission } from './arrivals.mjs';
import { identity } from './query.mjs';
import { arrivalCountText } from './record-words.mjs';
import { valueReading, declaredMembers, numericOutput } from './view-trend.mjs';
import { reasonText } from './reasons.mjs';
import { rowFailure, valueText, valueFields, rowShape } from './value-text.mjs';
import numberFace from '../float/faces/number.mjs';

export function acceptedArrivals(node) {
  const rows = viewRecords(node, 'arrivals', { sided: true });
  const newest = latestRow(rows.filter(isDataArrival));
  return {count: observedDataArrivals({ recordedArrivals: node.recordedArrivals, arrivals: rows }),
    newest: typeof newest?.observed_at_ms === 'bigint' ? String(newest.observed_at_ms) : null};
}

export const emissionUnobserved = 'EMISSION_UNOBSERVED';
export const emissionNotNumeric = 'EMISSION_NOT_NUMERIC';
const byTime = (a, b) => a.observed_at_ms === b.observed_at_ms ? 0 : a.observed_at_ms < b.observed_at_ms ? -1 : 1;
const declaredPort = (node, id) => drawnPorts(node)?.find(([port]) => port === id) ?? null;

export const numberRows = node => [...viewRecords(node, 'emitted')].filter(row => typeof row.observed_at_ms === 'bigint').sort(byTime);
export function numberRowReading(node, row, declared = declaredPort(node, recordPort(node, row))) {
  const at = {at: Number(row.observed_at_ms) / 1000, ms: String(row.observed_at_ms)};
  const failure = rowFailure(row);
  if (failure) return {...at, ...failure};
  const value = valueReading(row.body, declaredMembers(declared?.[1]));
  return value === null ? {...at, code: emissionNotNumeric} : {...at, value: value.value, member: value.member};
}
export function numberInput(node) {
  const emissions = numberRows(node).map(row => numberRowReading(node, row));
  timeRows(emissions);
  return {acceptedArrivals: acceptedArrivals(node), emittedValue: {emissions}};
}

export function numberReading(emitted, t = Infinity) {
  if (!emitted) return {code: 'READ_UNAVAILABLE'};
  const latest = latestAt(emitted.emissions, t);
  if (latest) return latest;
  return {code: emissionUnobserved};
}

const factSlots = 2;
export function updateNumberView(card, node, t = Infinity) {
  if (!node) return;
  const viewer = card?.querySelector('.node-viewer[data-viewer="number"]');
  if (!viewer) return;
  const observed = node.acceptedArrivals, shown = numberReading(node.emittedValue, t);
  const formatted = !shown.code && formatReading(shown.value, { label: shown.member });
  const arrivals = observed?.count == null ? reasonText('READ_UNAVAILABLE') : arrivalCountText(observed.count);
  const page = observed?.count == null ? reasonText('READ_UNAVAILABLE')
    : `${arrivals} · ${observed.newest == null ? 'newest unobserved' : `newest recorded ${formatTime(observed.newest).detail}`}`;
  const reason = shown.code && (shown.whole ?? shown.text ?? reasonText(shown.code));
  const detail = shown.code ? `${reason} · ${page}` : `last emission ${formatTime(shown.ms).detail} · value ${formatted.full} · ${page}`;
  viewer.setAttribute('aria-disabled', String(Boolean(shown.code)));
  if (shown.code) viewer.setAttribute('data-reason', shown.code); else viewer.removeAttribute?.('data-reason');
  viewer.title = detail;
  const value = viewer.querySelector('[data-product-live="number"]');
  if (value) {
    value.textContent = shown.code ? '—' : formatted.text;
    value.title = shown.code ? reason : formatted.title;
  }
  const label = viewer.querySelector('.number-content > span');
  if (label) {
    const counted = observed?.count == null ? (shown.code === 'READ_UNAVAILABLE' ? null : [arrivals, 'READ_UNAVAILABLE']) : [arrivals, null];
    writeFacts(label, [shown.code ? [reason, shown.code] : [node.viewConfig?.count_label ?? shown.member, null], counted ?? [null]]);
    label.title = detail;
  }
}

export function numberFaceData(node, { label = node.viewConfig?.count_label ?? null, memberName = member => member, spark = false } = {}) {
  const { row, previous, none } = latestEmission(node), observed = acceptedArrivals(node);
  const entryOf = row => {
    const entry = { seq: typeof row.index === 'bigint' ? formatReading(row.index).text : null, at: formatTime(row.observed_at_ms)?.text ?? '' };
    const port = recordPort(node, row), declared = declaredPort(node, port);
    const reading = numberRowReading(node, row, declared);
    if (reading.text !== undefined) return { ...entry, fail: { code: reading.code, text: reading.text, whole: reading.whole } };
    const shape = rowShape(node, row, 'emitted');
    if (reading.code) return { ...entry, code: reading.code, text: valueText(row.body, { shape }).text };
    const formatted = formatReading(reading.value, { label: reading.member });
    const num = Number(formatted.full);
    return { ...entry, v: formatted.text, num: Number.isFinite(num) ? num : null, member: memberName(reading.member, declared, port),
      detail: (valueFields(row.body, shape) ?? []).flatMap(field => {
        const detail = field.name !== reading.member && formatReading(field.value);
        return detail ? [[field.name, detail.text]] : [];
      }) };
  };
  const current = row && entryOf(row), code = none ?? current?.code ?? null;
  const at = row && identity(row.at);
  const history = numberRows(node).filter(record => !row || identity(record.at) !== at).map(entryOf);
  const prior = previous && entryOf(previous);
  const before = (prior ?? history.at(-1))?.num;
  const difference = current?.num != null && before != null ? current.num - before : null;
  const delta = Number.isFinite(difference) ? {
    text: (difference > 0 ? '+' : '') + formatReading(difference).text,
    dir: difference > 0 ? 'up' : difference < 0 ? 'dn' : 'eq',
  } : null;
  return { label, em: history, current, previous: prior, code, spark, delta,
    arrivals: observed?.count != null ? { count: String(observed.count), text: arrivalCountText(observed.count) }
      : { text: reasonText('READ_UNAVAILABLE'), code: 'READ_UNAVAILABLE' },
    newest: observed?.newest == null ? null : formatTime(observed.newest)?.text ?? null,
    sub: node.viewConfig?.heading ?? null };
}

export function numberFacts(n, t = Infinity) {
  const shown = numberReading(n.emittedValue, t), formatted = !shown.code && formatReading(shown.value, { label: shown.member });
  const label = n.viewConfig?.count_label ?? shown.member ?? n.viewConfig?.heading ?? null;
  if (shown.text !== undefined) {
    const fact = { words: shown.text, whole: shown.whole, code: shown.code };
    return { value: fact, label: label ? { words: label } : null, reading: fact };
  }
  return { value: shown.code ? { reason: shown.code } : { reading: formatted.text, lead: true, title: formatted.title },
    label: label ? { words: label } : null,
    reading: shown.code ? (label ? { count: '—', noun: label, code: shown.code, title: reasonText(shown.code) } : { reason: shown.code })
      : label ? { count: formatted.text, noun: label, title: formatted.title } : { reading: formatted.text, title: formatted.title } };
}

export default {
  kind: 'number',
  render: n => {
    const value = formatReading(n.preview?.value, { label: n.preview?.label });
    return kicker(n.viewConfig?.heading) +
      `<div class="number-content"><strong data-product-live="number"${value ? ` title="${escape(value.title)}"` : ''}>${escape(value?.text ?? '—')}</strong><span class="facts"><span data-fact>${escape(n.viewConfig?.count_label ?? n.preview?.label ?? '')}</span>${'<span data-fact></span>'.repeat(factSlots - 1)}</span></div>`;
  },
  glance: { cells: numberFacts, reduced: ['value', 'label'], names: ['reading'] },
  defaultFor: [],
  floating: { input: null, face: numberFace, data: node => numberFaceData(node) },
  acceptsOutput: numericOutput,
  size: { height: 248, min: 174 },
  input: numberInput,
  update: updateNumberView,
  painter: false,
};
