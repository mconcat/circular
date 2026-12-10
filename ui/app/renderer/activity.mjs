import { declarationAddressValue } from '@circular/protocol/declaration';
import { identity, actorKey, domId } from './query.mjs';
import { reasonText } from './reasons.mjs';

const recorded = page => (page?.items ?? []).filter(row => row.kind === 'actor_arrival'
  && typeof row.observed_at_ms === 'bigint');

const spelledEdges = new WeakMap();
export function declaredEdge(edge) {
  let id = spelledEdges.get(edge);
  if (id === undefined) spelledEdges.set(edge, id = identity(declarationAddressValue({ arm: 'relative', value: edge.address }, 'edge', 'snapshot')[1]));
  return id;
}

export const RATE_SECONDS = 60;
export const RATE_UNIT = '/min';
export function recordedPerSecond(tally, actor, t) {
  const counted = tally?.within?.(actor, t - 1, t);
  return counted?.seconds ? counted.count / counted.seconds : null;
}
export function recordedRate(tally, actor, head, seconds = RATE_SECONDS) {
  const counted = tally?.within?.(actor, head - seconds, head);
  return counted ? { ...counted, head } : null;
}
export function rateText(rate) {
  return rate?.whole && rate.count ? `${rate.count}${RATE_UNIT}` : null;
}
export const rateTitle = (rate, format = seconds => `${seconds.toFixed(3)} s`) => !rate ? null
  : rate.whole ? `${rate.count} ${rate.count === 1 ? 'arrival' : 'arrivals'} recorded in the last ${RATE_SECONDS} s of recorded time up to ${format(rate.head)}`
    : reasonText('DENSITY_UNREAD');

export const WIRE_RATE_SECONDS = 1;
export function wirePerSecond(tally, wire, t) {
  const counted = tally?.wireWithin?.(wire, t - WIRE_RATE_SECONDS, t);
  return counted?.seconds ? counted.count / counted.seconds : null;
}

const transitPages = new WeakMap();
function wireProjection(edge, page) {
  const items = page?.items;
  if (!items) return null;
  let projected = transitPages.get(items);
  if (!projected) {
    const arrivals = new Map(), emissions = new Map();
    for (const row of items) {
      if (typeof row.observed_at_ms !== 'bigint') continue;
      if (row.kind === 'actor_arrival' && row.origin && row.edge) {
        const wire = domId(identity(row.edge));
        if (!arrivals.has(wire)) arrivals.set(wire, new Map());
        arrivals.get(wire).set(identity(row.origin), Number(row.observed_at_ms) / 1000);
      } else if (row.kind === 'actor_emission' && row.at) {
        const outlet = JSON.stringify([domId(actorKey(row.actor)), row.port]);
        if (!emissions.has(outlet)) emissions.set(outlet, []);
        emissions.get(outlet).push({stamp:identity(row.at), departed:Number(row.observed_at_ms) / 1000});
      }
    }
    projected = {arrivals, emissions, wires:new Map()};
    transitPages.set(items, projected);
  }
  const key = JSON.stringify([edge.wire, edge.from, edge.out, edge.declaredDelay]);
  let wire = projected.wires.get(key);
  if (!wire) {
    const arrivals = projected.arrivals.get(edge.wire);
    const pairs = (projected.emissions.get(JSON.stringify([edge.from, edge.out])) ?? [])
      .map(row => ({stamp:row.stamp, departed:row.departed, arrived:arrivals?.get(row.stamp) ?? null}));
    const rows = pairs.map(pair => ({departed:pair.departed, arrived:pair.arrived}));
    const spans = rows.map(row => ({row, start:row.departed, end:row.arrived ?? row.departed + edge.declaredDelay / 1000}))
      .filter(span => edge.declaredDelay > 0 && span.end > span.start).sort((a, b) => a.start - b.start);
    const tree = (lo, hi) => {
      if (lo >= hi) return null;
      const mid = (lo + hi) >>> 1, span = spans[mid];
      const left = tree(lo, mid), right = tree(mid + 1, hi);
      return {...span, left, right, max:Math.max(span.end, left?.max ?? -Infinity, right?.max ?? -Infinity)};
    };
    wire = {pairs, rows, tree:tree(0, spans.length)};
    projected.wires.set(key, wire);
  }
  return wire;
}
export const wirePairs = (edge, page) => wireProjection(edge, page)?.pairs ?? [];
export function wireTransits(edge, page, seconds) {
  const wire = wireProjection(edge, page);
  if (!wire) return [];
  if (seconds === undefined) return wire.rows;
  const visible = [];
  const visit = node => {
    if (!node || node.max < seconds) return;
    visit(node.left);
    if (node.start > seconds) return;
    if (node.end >= seconds) visible.push(node.row);
    visit(node.right);
  };
  visit(wire.tree);
  return visible;
}

const newest = new WeakMap(), rowWires = new WeakMap();
const rowWire = row => {
  let id = rowWires.get(row);
  if (id === undefined) rowWires.set(row, id = identity(row.edge));
  return id;
};
function newestByWire(page) {
  let held = newest.get(page);
  if (!held) {
    held = new Map();
    for (const row of recorded(page)) if (row.edge !== undefined) held.set(rowWire(row), row);
    newest.set(page, held);
  }
  return held;
}
export function wireArrival(edge, page) {
  return page ? newestByWire(page).get(declaredEdge(edge)) : undefined;
}
