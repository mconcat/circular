import { kicker, resultRows, reasonCell, formatReading, formatTime, escape, empty } from './view-registry.mjs';
import { viewRecords, recordPort, drawnPorts, outletReading, faceOutletReading } from './arrivals.mjs';
import { identity } from './query.mjs';
import { reasonText } from './reasons.mjs';
import routeFace from '../float/faces/route.mjs';
import { arrivalIndex } from '../float/faces/_glyph.mjs';

const coverage = 'Distinct emissions in the records held by this screen';

export function routingInput(node, ctx, readOutlet = outletReading) {
  const ports = drawnPorts(node).map(([port]) => port);
  const stamps = new Map(ports.map(port => [port, new Set()]));
  for (const row of viewRecords(node, 'emitted')) stamps.get(recordPort(node, row))?.add(identity(row.at));
  const routingRows = ports.map(port => {
    const reading = readOutlet(node, port, ctx.graph.edges);
    return [port, reading.code, reading.code ? null : String(stamps.get(port).size),
      reading.latest?.observed_at_ms == null ? null : String(reading.latest.observed_at_ms)];
  });
  return { routingRows, routingReason: node.portsUnavailableReason,
    routingObserved: [coverage, ...routingRows.map(([port, code, count, ms]) => code
      ? `${port}: ${reasonText(code)}`
      : `${port}: ${formatReading(count).text} ${count === '1' ? 'emission' : 'emissions'}${ms == null ? '' : `; last recorded arrival ${formatTime(ms).detail}`}`)].join(' · ') };
}

export const routingCell = ([, code, count]) => code ? reasonCell(code)
  : formatReading(count)?.text ?? reasonCell('READ_UNAVAILABLE');

const routingReason = node => node.routingReason ?? (node.routingRows ? null : 'READ_UNAVAILABLE');
const routingCode = node => routingReason(node) ?? (node.routingRows.length ? null : 'OUTLETS_UNDECLARED');

export function routingFaceData(node, ctx) {
  const input = routingInput(node, ctx, faceOutletReading);
  const code = routingCode(input);
  const rows = code ? [] : input.routingRows;
  const newest = rows.reduce((top, row) => row[3] != null && (top === null || BigInt(row[3]) > top) ? BigInt(row[3]) : top, null);
  return { type: node.type, seq: arrivalIndex(node), code,
    outlets: rows.map(row => {
      const cell = routingCell(row);
      return { port: row[0], count: row[2] === null ? null : Number(row[2]), cell: typeof cell === 'string' ? cell : null, reason: cell.reason,
        newest: row[3] != null && BigInt(row[3]) === newest };
    }) };
}

export function updateRoutingView(card, node) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="routing"]');
  if (!viewer) return;
  const code = routingReason(node);
  viewer.setAttribute('aria-disabled', String(Boolean(code)));
  if (code) viewer.setAttribute('data-reason', code);
  else viewer.removeAttribute?.('data-reason');
  viewer.title = code ? reasonText(code) : node.routingObserved ?? coverage;
}

export default {
  kind: 'routing',
  render: n => {
    const code = routingReason(n), none = routingCode(n);
    const body = code
      ? `<div class="viewer-message" data-reason="${escape(code)}" title="${escape(reasonText(code))}">${escape(reasonText(code))}</div>`
      : none ? empty(none) : resultRows(['Destination', 'Emissions'], n.routingRows.map(row => [row[0], routingCell(row)]));
    return kicker(n.viewConfig?.heading) + body;
  },
  glance: {
    cells: n => {
      const code = routingCode(n);
      return { destinations: code ? { reason: code }
        : { rows: n.routingRows.map(([port, reason, count]) => [port, reason ? '—' : formatReading(count)?.text ?? '—', reason]),
          title: n.routingObserved ?? coverage } };
    },
    reduced: ['destinations'],
    names: ['destinations'],
  },
  defaultFor: ['match', 'route'],
  size: { height: 248, min: 174 },
  input: routingInput,
  update: updateRoutingView,
  painter: false,
  floating: { input: null, face: routeFace, data: routingFaceData },
};
