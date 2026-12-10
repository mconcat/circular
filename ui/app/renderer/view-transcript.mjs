import { timeRows } from './recorded-time.mjs';
import { escape, words, writeWords, formatReading, formatTime, kicker, empty } from './view-registry.mjs';
import { viewRecords, isReceived, isEmission, receivedValues, receivedRows, receivedHistory } from './arrivals.mjs';
import { receivedLines, rowTone } from './value-text.mjs';
import { codeText, reasonText } from './reasons.mjs';
import { sideWords } from './record-words.mjs';
import transcriptFace from '../float/faces/transcript.mjs';
export const transcriptRows = 3;
const unobserved = 'ARRIVAL_UNOBSERVED';
const reasonAttribute = code => code ? ` data-reason="${escape(code)}"` : '';
const rowDescription = row => [row.localTitle, row.timeTitle, row.description].filter(Boolean).join(' · ');
const rowDetail = row => [rowDescription(row), row.whole, row.detail].filter(Boolean).join('\n');
const rowHTML = row => `<div class="viewer-table-row" data-has-kind="${Boolean(row.kind)}"${reasonAttribute(row.code)}>
  <span class="record-local" title="${escape(row.localTitle)}"${reasonAttribute(row.localCode)}>${escape(row.local)}</span>
  <span class="record-kind"${row.kind ? '' : ' hidden'}>${escape(row.kind)}</span>
  <small class="record-time" title="${escape(row.timeTitle)}"${reasonAttribute(row.timeCode)}>${escape(row.time)}</small>
  <span class="record-value" title="${escape(rowDetail(row))}"${reasonAttribute(row.valueCode)}>${words(row.whole ?? row.value)}</span></div>`;

function received(node, record, answer = receivedValues(node, record)) {
  const first = answer.values[0];
  const { text, whole, code } = receivedLines(node, record, answer);
  const kind = first?.failure ? null : first?.body?.kind;
  return { kind: typeof kind === 'string' && kind.length ? kind : null, passed: answer.values.length > 0,
    text, whole, code: code && codeText(code) };
}

export function transcriptRecords(node) {
  return viewRecords(node).filter(isReceived);
}
export function transcriptRow(node, record, display) {
    const index = formatReading(record.index), time = formatTime(record.observed_at_ms);
    const value = received(node, record), kind = value.kind;
    return {
      at: time ? Number(time.full) / 1000 : null,
      local: index ? `#${index.text}` : reasonText('LOCAL_INDEX_UNRECORDED'),
      localTitle: index ? `Actor-local index ${index.full}` : reasonText('LOCAL_INDEX_UNRECORDED'),
      localCode: index ? null : 'LOCAL_INDEX_UNRECORDED',
      time: time ? time.text : reasonText('TIME_UNRECORDED'),
      timeTitle: time ? `Recorded at ${time.detail}` : reasonText('TIME_UNRECORDED'),
      timeCode: time ? null : 'TIME_UNRECORDED',
      kind,
      passed: value.passed,
      value: value.text, whole: value.whole,
      valueCode: value.code,
      code: record.port == null ? 'PORT_UNRECORDED' : null,
      description: record.port == null ? reasonText('PORT_UNRECORDED')
        : `${isEmission(record) ? sideWords.out : sideWords.in}: ${record.port}`,
      detail: JSON.stringify(display({actor: record.actor, index: record.index, port: record.port,
        observed_at_ms: record.observed_at_ms, ...(record.body_unreadable ? { body_unreadable: record.body_unreadable } : { body: record.body })})),
    };
}

export function transcriptInput(node, { display }) {
  const transcriptArrivals = transcriptRecords(node).toReversed().map(record => transcriptRow(node, record, display));
  timeRows(transcriptArrivals).inOrder();
  return {
    transcriptArrivals,
    preview: {rows: transcriptArrivals.map(row => [row.local, row.kind ?? row.value])},
  };
}

export function transcriptFaceData(node) {
  const { head, tail, none } = receivedHistory(node, transcriptRecords(node).toReversed());
  return {
    sub: node.viewConfig?.heading ?? null, k: transcriptRows, none,
    declared: node.presentation?.size != null,
    rows: (head ? [head, ...tail] : tail).map(({ record, answer }) => {
      const value = received(node, record, answer);
      return { index: record.index ?? null, at: record.observed_at_ms ?? null, time: formatTime(record.observed_at_ms)?.text ?? null,
        port: record.port ?? null, side: 'in', kind: value.kind, tone: rowTone(node, record), title: null,
        value: value.text, whole: value.whole, code: value.passed ? null : answer.code, valueCode: value.passed ? value.code : null, fail: null };
    }),
  };
}

export function updateTranscriptView(card, node, t = Infinity, source, drawn) {
  if (!node) return;
  const viewer = card?.querySelector('.node-viewer[data-viewer="transcript"]');
  if (!viewer) return;
  viewer.setAttribute('aria-disabled', 'false');
  viewer.title = '';
  const table = viewer.querySelector('.records-table');
  table?.setAttribute('aria-label', 'actor-local arrival records');
  const head = viewer.querySelector('.viewer-table-head span');
  if (head) head.title = 'Receiving actor-local index';
  const arrivals = arrivalsAt(node, t);
  const reference = Number.isFinite(t) ? t : timeRows(node.transcriptArrivals).latest()?.at ?? 0;
  const layout = `${node.width}|${node.height}|${drawn?.tier}`;
  const previous = fitted.get(viewer);
  const same = previous?.arrivals === arrivals && previous.layout === layout;
  const rows = same ? previous.visible : [...viewer.querySelectorAll('.records-table .viewer-table-row')];
  const shown = Math.min(rows.length, arrivals.length);
  if (table) {
    const none = !arrivals.length, line = viewer.querySelector(':scope > .empty-state');
    table.hidden = none;
    if (none && !line) table.insertAdjacentHTML('afterend', empty(unobserved));
    if (!none) line?.remove();
  }
  for (const [i, row] of rows.entries()) {
    const arrival = arrivals[i];
    row.style.display = i < shown ? '' : 'none';
    if (!arrival) { row.setAttribute('data-hf-08-age', 'none'); continue; }
    for (const [element, value, title, code, asWords] of [
      [row.firstElementChild, arrival.local, arrival.localTitle, arrival.localCode],
      [row.querySelector('.record-time'), arrival.time, arrival.timeTitle, arrival.timeCode],
      [row.lastElementChild, arrival.whole ?? arrival.value, arrival.detail, arrival.valueCode, true],
    ]) {
      if (!element) continue;
      if (asWords) writeWords(element, value ?? ''); else element.textContent = value ?? '';
      element.title = title ?? '';
      if (code) element.setAttribute('data-reason', code); else element.removeAttribute('data-reason');
    }
    const kind = row.querySelector('.record-kind');
    if (kind) { kind.textContent = arrival.kind ?? ''; kind.hidden = !arrival.kind; }
    row.setAttribute('data-has-kind', String(Boolean(arrival.kind)));
    if (arrival.code) row.setAttribute('data-reason', arrival.code); else row.removeAttribute('data-reason');
    row.lastElementChild.title = rowDetail(arrival);
    row.title = arrival.detail ?? '';
    row.setAttribute('aria-label', arrival.detail ?? '');
    row.setAttribute('aria-description', rowDescription(arrival));
    const age = arrival.at != null ? Math.max(0, reference - arrival.at) : null;
    row.setAttribute('data-hf-08-age', age === null ? 'none' : age < 1 ? '0' : age < 5 ? '1' : age < 30 ? '2' : '3');
  }
  if (!same) {
    const bottom = viewer.getBoundingClientRect().bottom;
    const firstHidden = rows.findIndex(row => row.style.display !== 'none' && row.getBoundingClientRect().bottom > bottom);
    if (firstHidden >= 0) for (const row of rows.slice(firstHidden)) row.style.display = 'none';
    fitted.set(viewer, {arrivals, layout, visible:rows.slice(0, Math.min(shown, firstHidden < 0 ? rows.length : firstHidden))});
  }
}
const fitted = new WeakMap();

const arrivalsAt = (n, t) => timeRows(n.transcriptArrivals).inOrder(t);
const summaries = new WeakMap();
function transcriptFacts(n, t = Infinity) {
  const arrivals = arrivalsAt(n, t);
  let facts = summaries.get(arrivals);
  if (!facts) {
    facts = !arrivals.length ? {rows:{reason:unobserved}, latest:{reason:unobserved}}
      : {rows:{rows:arrivals.map(row => [row.kind ?? row.value, '', row.valueCode, rowDetail(row)])},
        latest:{words:arrivals[0].kind ?? arrivals[0].value, title:rowDetail(arrivals[0])}};
    summaries.set(arrivals, facts);
  }
  return facts;
}

export default {
  kind: 'transcript',
  latestReceived: true,
  render: n => {
    const rows = n.transcriptArrivals ?? (n.preview?.rows ?? []).map(([local, value]) => ({local, value}));
    const table = rows.length ? `<div class="viewer-table records-table" aria-label="actor-local arrival records"><div class="viewer-table-head"><span>LOCAL</span><span>KIND / VALUE</span></div>${rows.map(rowHTML).join('')}</div>` : '';
    return `${kicker(n.viewConfig?.heading, '\u00a0')}${table || empty(unobserved)}`;
  },
  glance: {
    cells: transcriptFacts,
    reduced: ['rows'],
    names: ['latest'],
  },
  defaultFor: ['tap'],
  acceptsOutput: shape => shape?.kind === 'Base' && shape.base === 'string',
  size: { height: 236, min: 200 },
  rows: transcriptRows,
  input: transcriptInput,
  inlets: receivedRows,
  update: updateTranscriptView,
  painter: false,
  floating: { input: null, face: transcriptFace, data: transcriptFaceData },
};
