import { escape, kicker, empty, readViewPath, formatTime } from './view-registry.mjs';
import { viewRecords, isReceived, isEmission, receivedValues, receivedRows, receivedHistory } from './arrivals.mjs';
import { valueText, receivedText, reasonReading } from './value-text.mjs';
import { reasonText } from './reasons.mjs';
import transcriptFace from '../float/faces/transcript.mjs';
import { transcriptRows } from './view-transcript.mjs';

const at = row => typeof row.observed_at_ms === 'bigint' ? row.observed_at_ms : -1n;
export function feedEntries(node) {
  const events = viewRecords(node, 'both', { project: (row, via, side) => ({row, via, side}) })
    .map((event, i) => ({...event, i})).filter(({row, side}) => side !== 'arrivals' || isReceived(row))
    .sort((a, b) => at(a.row) === at(b.row) ? b.i - a.i : at(a.row) > at(b.row) ? -1 : 1);
  return events.flatMap(({row, via, side}) => feedRow(node, row, via, side, receivedValues(node, row)));
}

function feedRow(node, row, via, side, answer) {
  const { values, code } = answer;
  const fields = node.viewConfig?.fields;
  const cellOf = ({text, whole, code}) => code ? Object.freeze({reason: code, text, ...(whole && { whole })}) : text;
  const titleOf = body => {
    const reading = readViewPath(body, fields.title);
    return cellOf(reading.code ? { text: reasonText(reading.code), code: reading.code } : valueText(reading.value));
  };
  const entry = (title, cell, code = null, failure = null) => ({ index: row.index, at: row.observed_at_ms, side,
    port: via ?? null, title, cell, code, failure });
  const entries = values.map(value => entry(
    fields?.title === undefined || value.failure ? via ?? '—' : titleOf(value.body),
    cellOf(receivedText(node, row, value, side)), null, isEmission(row) ? value.failure : null));
  if (code) {
    const why = reasonReading(answer);
    entries.push(entry(via ?? '—', cellOf(why), why.code));
  }
  return entries;
}
export function feedInput(node) {
  const rows = feedEntries(node).map(e => [e.title, e.cell]);
  return {preview:rows.length ? {rows} : undefined,feedReason:rows.length ? null : 'ARRIVAL_UNOBSERVED'};
}

export function feedFaceData(node) {
  const titled = node.viewConfig?.fields?.title !== undefined;
  const { head, tail, none } = receivedHistory(node, viewRecords(node).filter(isReceived));
  const entries = ({ record, answer }) => feedRow(node, record, record.port, isEmission(record) ? 'emitted' : 'arrivals', answer);
  const events = [...tail, ...viewRecords(node, 'emitted').map(record => ({ record, answer: receivedValues(node, record) }))];
  events.reverse().sort((a, b) => at(a.record) === at(b.record) ? 0 : at(a.record) > at(b.record) ? -1 : 1);
  const webhookSub = node.type === 'webhook' && typeof node.declaration?.config?.listen === 'string'
    ? `http://${node.declaration.config.listen}${node.declaration.config.path ?? '/'}` : null;
  return {
    sub: webhookSub ?? node.viewConfig?.heading, k: transcriptRows, none,
    declared: node.presentation?.size != null,
    rows: (head ? [head, ...events] : events).flatMap(entries).map(e => ({ index: e.index ?? null, at: e.at ?? null, time: formatTime(e.at)?.text ?? null,
      port: e.port, side: e.side === 'emitted' ? 'out' : 'in', kind: null, title: titled && !e.code ? cellText(e.title) : null,
      value: cellText(e.cell), whole: e.cell?.whole, code: e.code, valueCode: e.code ? null : e.cell?.reason ?? null, fail: e.failure })),
  };
}

export function updateFeedView(card) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="feed"]');
  if (!viewer) return;
  const code = viewer.querySelector('.empty-state')?.getAttribute('data-reason') ?? null;
  viewer.setAttribute('aria-disabled',String(Boolean(code)));
  if (code) viewer.setAttribute('data-reason',code); else viewer.removeAttribute?.('data-reason');
  viewer.title = code ? reasonText(code) : '';
  const table = viewer.querySelector('.result-table');
  if (!table) return;
  const rows = [...table.querySelectorAll('[data-feed-row]')];
  for (const row of rows) row.style.display = '';
  const padding = parseFloat(table.ownerDocument.defaultView.getComputedStyle(table).paddingBottom) || 0;
  const bottom = table.clientHeight - padding;
  const firstHidden = rows.findIndex(row => row.offsetTop + row.offsetHeight > bottom);
  if (firstHidden >= 0) for (const row of rows.slice(firstHidden)) row.style.display = 'none';
}

const cellText = v => v?.reason ? v.text ?? reasonText(v.reason) : String(v ?? '');

export default {
  kind: 'feed',
  latestReceived: true,
  render: n => kicker(n.viewConfig?.heading) +
    (n.preview?.rows?.length
      ? `<div class="result-table" style="position:relative;min-height:0;overflow:hidden"><div><b>Source</b><b>Value</b></div>${n.preview.rows.map(r => `<div data-feed-row>${r.map(v => v?.reason
        ? `<span data-reason="${escape(v.reason)}">${escape(v.whole ?? v.text ?? reasonText(v.reason))}</span>`
        : `<span>${escape(v)}</span>`).join('')}</div>`).join('')}</div>`
      : empty(n.feedReason ?? 'ARRIVAL_UNOBSERVED')),
  glance: {
    cells: n => ({ rows: n.preview?.rows?.length
      ? { rows: n.preview.rows.map(([source, value]) => [cellText(value), cellText(source), value?.reason ?? null]) }
      : { reason: n.feedReason ?? 'ARRIVAL_UNOBSERVED' } }),
    reduced: ['rows'],
    names: ['rows'],
  },
  defaultFor: ['otlp', 'webhook', { actorType: 'file', config: [{ path: ['mode'], equals: 'tail' }] }],
  acceptsOutput: shape => shape != null,
  size: { height: 248, min: 174 },
  input: feedInput,
  inlets: receivedRows,
  update: updateFeedView,
  painter: false,
  floating: { input: null, face: transcriptFace, data: feedFaceData },
};
