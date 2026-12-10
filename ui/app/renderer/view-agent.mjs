import { timeRows } from './recorded-time.mjs';
import { escape, spark, formatRate, kicker, formatTime } from './view-registry.mjs';
import { reasonText } from './reasons.mjs';
import { viewRecords, distribute, isReceived } from './arrivals.mjs';
import { rowText } from './value-text.mjs';
import { readActorEvents } from './session.mjs';
import { RATE_UNIT } from './activity.mjs';
import transcriptFace from '../float/faces/transcript.mjs';
import { transcriptRows } from './view-transcript.mjs';

export function agentRecords(node) {
  return viewRecords(node).filter(isReceived);
}
export function agentInput(node) {
  const agentArrivals = agentRecords(node).map(r => {
    const { text, whole } = rowText(node, r, 'arrivals');
    return { at: Number(r.observed_at_ms) / 1000, index: r.index, body: text, whole };
  });
  agentReadings(agentArrivals);
  return {agentArrivals};
}

export function agentFaceData(node) {
  return {
    sub: node.viewConfig?.heading ?? null, k: transcriptRows,
    declared: node.presentation?.size != null,
    rows: agentRecords(node).toReversed().map(r => {
      const { text, whole, code } = rowText(node, r, 'arrivals');
      return { index: r.index ?? null, at: r.observed_at_ms ?? null, time: formatTime(r.observed_at_ms)?.text ?? null,
        port: r.port ?? null, side: 'in', kind: null, title: null, value: text, whole, code: null, valueCode: code, fail: null };
    }),
  };
}

const readings = new WeakMap();
const noArrivals = [];
function agentReadings(arrivals = noArrivals) {
  let held = readings.get(arrivals);
  if (held) return held;
  let latest = null;
  const points = timeRows(arrivals).through().map(row => {
    if (!latest || row.index > latest.index) latest = row;
    return {at:row.at, latest};
  });
  held = timeRows(points);
  readings.set(arrivals, held);
  return held;
}

export async function readAgentArrivals(session, graph, observedPage, mine) {
  const drawn = new Set(graph.nodes.filter(mine).map(node => node.id));
  if (observedPage || !drawn.size) return graph;
  return distribute(graph, await readActorEvents(session), drawn);
}

export function updateAgentView(element, node, t = 0) {
  if (!element) return;
  const set = (selector, text, title = '', code) => {
    const target = element.querySelector(selector);
    if (!target) return;
    target.textContent = text;
    target.setAttribute('aria-disabled', 'false');
    target.title = title;
    if (code) target.setAttribute('data-reason', code); else target.removeAttribute?.('data-reason');
  };
  const latest = agentReadings(node.agentArrivals).latest(t)?.latest;
  set('.viewer-message', latest?.body ?? reasonText('ARRIVAL_UNOBSERVED'), latest?.whole ?? latest?.body ?? '', latest ? undefined : 'ARRIVAL_UNOBSERVED');
  element.querySelector('.viewer-message')?.toggleAttribute?.('data-recorded', Boolean(latest));
  const canvas = element.querySelector('.viewer-spark');
  if (canvas) {
    canvas.setAttribute('aria-disabled', 'false');
    canvas.title = '';
  }
}

export default {
  kind: 'agent',
  render: n => {
    const rate = formatRate(null, 'READ_UNAVAILABLE');
    return `${kicker(n.viewConfig?.heading)}<div class="viewer-reading"><strong data-live="rate" title="${escape(rate.title)}">${rate.text}</strong><span>${RATE_UNIT}</span></div>${spark}${n.agentArrivals || n.preview?.text ? `<div class="viewer-message">${escape(n.agentArrivals ? '' : n.preview.text)}</div>`
      : `<div class="viewer-message" data-reason="ARRIVAL_UNOBSERVED">${escape(reasonText('ARRIVAL_UNOBSERVED'))}</div>`}`;
  },
  glance: {
    cells: () => ({ rate: { count: '—', unit: RATE_UNIT, live: 'rate' }, spark: { spark: 'Recent arrival density' } }),
    reduced: ['rate', 'spark'],
    names: ['rate'],
  },
  defaultFor: [],
  size: { height: 318, min: 244 },
  input: agentInput,
  update: updateAgentView,
  read: readAgentArrivals,
  floating: { face: transcriptFace, data: agentFaceData },
};
