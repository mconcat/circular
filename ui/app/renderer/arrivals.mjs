import { arrivalPreprocess } from '@circular/client';
import { envelopeResultReason, preprocessFailurePoint } from '@circular/protocol';
import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { identity, actorKey } from './query.mjs';
import { observedNodes, observeActors } from './scene.mjs';
import { deadLetterReasonParts, inSpace, readFailureCode, reasonText } from './reasons.mjs';
import { arrivalCountText } from './record-words.mjs';

export const preprocessKey = row => identity([row.actor, row.index]);
const ask = (answers, key, session, row) => {
  if (!answers.has(key)) answers.set(key, arrivalPreprocess(session, row.actor, row.index));
  return answers.get(key);
};
export async function readPreprocess(session, row, readings) {
  if (!readings.has(session)) readings.set(session, new Map());
  return ask(readings.get(session), preprocessKey(row), session, row);
}
export const elementTag = element => element[0]?.value ?? element[0];
export function preprocessReason(answer) {
  return answer?.status === 'accepted' ? elementsReason(answer.value) : null;
}
function judgedElement(elements) {
  return elements.find(element => elementTag(element) === 3n) ?? elements.find(element => elementTag(element) === 2n);
}
function elementsReason(elements) {
  const element = judgedElement(elements);
  if (!element) return null;
  if (elementTag(element) === 2n) return { code: 'TURN_SUPPRESSED', failure: null };
  const failure = element[1];
  return { code: deadLetterReasonParts(failure).code, failure };
}
export function preprocessStep(answer) {
  const element = answer?.status === 'accepted' && judgedElement(answer.value);
  if (!element) return { step: null, held: false, failure: null };
  if (elementTag(element) === 2n) {
    const { index, kind } = element[1].step;
    return { step: { index: index.value, kind }, held: true, failure: null };
  }
  const point = preprocessFailurePoint(element[1].detail);
  return { step: point && { index: point.index, kind: point.kind }, held: false, failure: element[1] };
}
const inletAnswers = new WeakMap();
export async function readInlets(session, nodes, rowsOf, columns, wireRows) {
  const held = inletAnswers.get(session) ?? new Map(), kept = columns ? held : new Map(), patches = new Map();
  inletAnswers.set(session, kept);
  await Promise.all(nodes.map(async node => {
    const before = held.get(node.id), wanted = rowsOf?.(node), wires = wireRows?.(node);
    const answers = new Map();
    for (const row of wires ?? []) {
      const reading = before?.get(row.index) ?? ask(answers, row.index, session, row);
      answers.set(row.index, reading.catch(error => ({
        status: 'unavailable', diagnostics: [{ code: readFailureCode(error) }],
      })));
    }
    for (const row of wanted ?? []) {
      if (answers.has(row.index)) continue;
      if (before?.has(row.index)) answers.set(row.index, before.get(row.index));
      else ask(answers, row.index, session, row);
    }
    for (const row of columns?.get(node.id) ?? []) {
      if (row.kind === 'actor_arrival' && !answers.has(row.index) && before?.has(row.index))
        answers.set(row.index, before.get(row.index));
    }
    if (answers.size) kept.set(node.id, answers);
    else kept.delete(node.id);
    if (!wanted && !wires?.length && !before) return;
    const preprocessed = new Map(await Promise.all([...answers].map(async ([index, answer]) => [index, await answer])));
    patches.set(node.id, { preprocessed });
  }));
  return patches;
}

export const emissionKind = 'actor_emission';
export const isEmission = row => row?.kind === emissionKind;
export const edgeTag = row => Array.isArray(row?.edge) ? row.edge[0] : null;
export const wireSource = row => edgeTag(row) === 1n ? row.edge[1] : null;
export const isReservedIngress = row => edgeTag(row) === 2n;
export const producerStamp = row => {
  const stamp = row?.origin?.[2];
  return stamp && typeof stamp === 'object' && !Array.isArray(stamp) ? stamp : null;
};
const ownRecord = row => {
  const stamp = producerStamp(row);
  return stamp !== null && row.edge === undefined && row.actor !== undefined
    && actorKey(stamp) === actorKey(row.actor);
};
export const isOwnOutcome = row => row?.kind === 'actor_arrival' && ownRecord(row) && row.port === undefined;
export const isReadableOutcome = row => isOwnOutcome(row) && row.body_unreadable === undefined;
export const isReceived = row => !isReservedIngress(row) && !ownRecord(row);
export const isDataArrival = row => row?.dataArrival ?? (row?.kind === 'actor_arrival' && isReceived(row));
export const dataArrivalCount = rows => BigInt((rows ?? []).filter(isDataArrival).length);
export const observedDataArrivals = node => {
  const rows = viewRecords(node, 'arrivals', { sided: true });
  return node?.recordedArrivals != null || rows.length ? dataArrivalCount(rows) : null;
};

export const resultValue = (body, result) => ({ body, failure: envelopeResultReason(result) });
export function receivedValues(node, row) {
  const inlet = isEmission(row) ? null : inletValues(node.preprocessed?.get(row.index));
  if (inlet && (!row.body_unreadable || (inlet.suppressed !== null && !inlet.values.length))) return inlet;
  if (row.body_unreadable) return { values: [], suppressed: null, failure: null, code: row.body_unreadable.code, detail: row.body_unreadable };
  return { values: [resultValue(row.body, row.result)], suppressed: 0, failure: null, code: null };
}
export function inletValues(answer) {
  if (!answer) return { values: [], suppressed: null, failure: null, code: 'TURN_PREPROCESSED' };
  if (answer.status !== 'accepted') return { values: [], suppressed: null, failure: null, code: inSpace('Query', answer.diagnostics[0].code) };
  return passedElements(answer.value);
}
export function passedElements(elements) {
  const values = elements.filter(element => elementTag(element) === 1n).map(([, body, result]) => resultValue(body, result));
  return { values, suppressed: elements.filter(element => elementTag(element) === 2n).length,
    ...(elementsReason(elements) ?? { code: values.length ? null : 'TURN_EMPTY', failure: null }) };
}
export const hasInletIssue = ({ values, suppressed, failure }) =>
  failure != null || (values.length === 0 && suppressed == null);
export function latestEmission(node) {
  const latest = node.latest, row = latest?.emission;
  const none = latest?.emissionCode ?? (row === undefined ? 'VALUE_READING' : row === null ? 'EMISSION_UNOBSERVED' : null);
  return { row: none ? null : row, previous: latest?.previousEmission, none };
}

function passedRow(item) {
  if (!item) return null;
  const [, body, result] = item.elements.findLast(element => elementTag(element) === 1n);
  return { ...item.arrival, body, result };
}
export function latestReceived(node) {
  const latest = node.latest, item = latest?.received;
  const none = latest?.receivedCode ?? (item === undefined ? 'VALUE_READING' : item === null ? 'VALUE_UNRECEIVED' : null);
  const previous = passedRow(latest?.previousReceived);
  if (item === null && latest.receivedCode == null) {
    for (let i = (node.arrivals?.length ?? 0) - 1; i >= 0; i--) {
      const row = node.arrivals[i];
      if (!isReceived(row)) continue;
      const failure = envelopeResultReason(row.result);
      if (failure) return { row, previous, none: null, failure };
      const verdict = preprocessReason(node.preprocessed?.get(row.index));
      if (verdict?.failure) return { row, previous, none: verdict.code, failure: verdict.failure };
      break;
    }
  }
  return { row: none ? null : passedRow(item), previous, none };
}

export const sameArrival = (a, b) => a.index === b.index && actorKey(a.actor) === actorKey(b.actor);
export function receivedHistory(node, rows) {
  const { row, none, failure } = latestReceived(node);
  const tail = rows.flatMap(record => {
    if (row && sameArrival(record, row)) return [];
    const answer = receivedValues(node, record);
    const newer = row && record.index > row.index;
    if ((!answer.values.length || newer) && !hasInletIssue(answer)) return [];
    if (newer) {
      return [{ record, answer: { ...answer, values: [] } }];
    }
    return [{ record, answer }];
  });
  if (failure) {
    const answer = { values: [], code: none ?? deadLetterReasonParts(failure).code, failure };
    return { head: { record: row, answer }, none: null, tail };
  }
  const elements = row ? node.latest.received.elements : [];
  const head = row && { record: row, answer: passedElements(elements) };
  return { head, none, tail };
}
export const receivedRows = (node, page) => (page?.items ?? []).filter(row => row?.kind === 'actor_arrival'
  && actorKey(row.actor) === node.id && isReceived(row) && typeof row.index === 'bigint');

export function viewRecords(node, direction = 'arrivals', { sided = false, project } = {}) {
  const read = (rows, side) => project ? rows.map(row => project(row, recordPort(node, row, side), side)) : rows;
  if (node.portRecords) return sided && direction !== node.portRecords.direction ? []
    : read(node.portRecords.rows, node.portRecords.direction);
  if (direction === 'both') return [...read(node.arrivals ?? [], 'arrivals'), ...read(node.emitted ?? [], 'emitted')];
  return read(node[direction] ?? [], direction);
}

export const recordPort = (node, row) => node.portRecords?.port ?? row.port;
export const drawnSide = (node, side = 'emitted') => node.portRecords?.direction ?? side;
export const drawnPorts = (node, side = 'out') => node.portRecords
  ? (node.portRecords.direction === 'arrivals' ? node.in : node.out) : node[side];

export const stampSequence = row => {
  const sequence = row?.at?.[3];
  return typeof sequence === 'bigint' ? sequence : typeof sequence?.value === 'bigint' ? sequence.value : null;
};
const most = (map, id, value) => { if (value !== null && !(map.get(id) >= value)) map.set(id, value); };
export function columnEnds(page, ends = new Map()) {
  for (const component of page?.cut?.components ?? []) most(ends, actorKey(component.actor), component.index);
  for (const row of page?.items ?? [])
    if (row?.kind === 'actor_arrival' && typeof row.index === 'bigint') most(ends, actorKey(row.actor), row.index + 1n);
  return ends;
}
export function actorColumns(page, only) {
  const columns = new Map();
  for (const row of page?.items ?? []) {
    if (row.kind !== 'actor_arrival' && !isEmission(row)) continue;
    const id = actorKey(row.actor);
    if (only && !only.has(id)) continue;
    if (!columns.has(id)) columns.set(id, []);
    columns.get(id).push(row);
  }
  return columns;
}
export function distribute(graph, page, only, liveColumns) {
  const columns = liveColumns ?? actorColumns(page, only);
  const known = page?.cut !== undefined || page?.terminal === 2n;
  const ends = new Map();
  if (liveColumns) {
    const nodes = observedNodes(graph, only);
    if (page?.cut === graph.journalPage?.cut) for (const node of nodes) most(ends, node.id, node.recordedArrivals ?? null);
    columnEnds({ cut: ends.size === nodes.length ? undefined : page?.cut, items: [...columns.values()].flat() }, ends);
  } else columnEnds(page, ends);
  return observeActors(graph, node => {
    const rows = columns.get(node.id) ?? [];
    const arrivals = rows.filter(row => !isEmission(row)), emitted = rows.filter(isEmission);
    let sequence = null;
    for (const row of emitted) {
      const at = stampSequence(row);
      if (at !== null && !(sequence >= at + 1n)) sequence = at + 1n;
    }
    return { arrivals, emitted, recordedArrivals: ends.get(node.id) ?? (known ? 0n : null), recordedEmissions: sequence };
  }, only);
}

export const recordedArrivalsText = node => {
  const count = observedDataArrivals(node);
  return count === null ? reasonText('READ_UNAVAILABLE') : arrivalCountText(count);
};

export const latestRow = rows => latestReading(rows, row => row);
export function latestReading(rows, read) {
  let last = null, reading = null;
  for (const row of rows ?? []) {
    if (last && (typeof row.observed_at_ms !== 'bigint' || row.observed_at_ms < last.observed_at_ms)) continue;
    const candidate = read(row);
    if (candidate == null) continue;
    last = row;
    reading = candidate;
  }
  return reading;
}
export function outletReading(node, port, edges = []) {
  const rows = outletRows(node, port);
  const wired = edges.some(edge => edge.from === node.id && edge.out === port);
  const latest = latestRow(rows);
  return { port, wired, unwired: !wired, count: rows.length, latest,
    failure: isEmission(latest) ? envelopeResultReason(latest.result) : null, code: latest ? null : 'EMISSION_UNOBSERVED' };
}
export function turnOutletReading(node, port) {
  const { row, previous, none } = latestEmission(node);
  const onPort = head => head?.port === port ? head : head?.otherOutlets?.find(item => item.port === port);
  const latest = onPort(row);
  const prior = onPort(previous);
  return { port, latest, previous: prior && (!latest || identity(prior.at) !== identity(latest.at)) ? prior : null,
    code: none ?? (latest ? null : 'EMISSION_UNOBSERVED'),
    failure: latest && envelopeResultReason(latest.result) };
}
export function faceOutletReading(node, port, edges) {
  if (node.portRecords || (!node.latest && node.out?.length !== 1)) return outletReading(node, port, edges);
  return turnOutletReading(node, port);
}
export const outletRows = (node, port) => viewRecords(node, 'emitted').filter(row => recordPort(node, row) === port);
export const primaryOutlet = node => node.portRecords?.port ?? node.out?.find(row => row[5])?.[0];
export function primaryOutletReading(node, edges = [], read = outletReading) {
  const port = primaryOutlet(node);
  if (port !== undefined) return read(node, port, edges);
  return node.out?.length ? { code: 'CIRCULAR_NO_DEFAULT_OUTPUT' } : null;
}
export function outletReadings(node, edges = []) {
  if (node.portRecords) return [outletReading(node, node.portRecords.port, edges)];
  const declared = (node.out ?? []).map(([port]) => port);
  const recorded = viewRecords(node, 'emitted').map(row => row.port).filter(port => port != null);
  return [...new Set([...declared, ...recorded])].map(port => outletReading(node, port, edges));
}
export function instanceContainers(row) {
  const { scope } = actorIdentityFromValue(row.actor);
  return scope.flatMap((segment, n) => segment.of === undefined ? []
    : [identity({ scope: scope.slice(0, n), local: segment.of })]);
}

export const causeUnrecorded = 'OUTCOME_CAUSE_UNRECORDED';
export const causeUnread = 'OUTCOME_CAUSE_UNREAD';
export const causeAmbiguous = 'OUTCOME_CAUSE_AMBIGUOUS';
export function causingArrival(outcome, column) {
  const occasion = outcome?.occasion;
  if (!occasion || typeof occasion !== 'object' || occasion.origin === undefined) return { code: causeUnrecorded };
  const origin = identity(occasion.origin);
  const edge = occasion.edge === undefined ? null : identity(occasion.edge);
  const actor = identity(outcome.actor);
  const rows = (column ?? []).filter(row => identity(row.actor) === actor
    && row.origin !== undefined && identity(row.origin) === origin
    && (edge === null || row.edge === undefined || identity(row.edge) === edge));
  return rows.length === 1 ? { row: rows[0] } : { code: rows.length ? causeAmbiguous : causeUnread };
}
export function outcomePairs(node, column = viewRecords(node)) {
  const outcomes = column.filter(isReadableOutcome).map(outcome => ({ outcome, cause: causingArrival(outcome, column) }));
  return {
    pairs: column.filter(isReceived).map(arrival =>
      ({ arrival, outcome: outcomes.filter(({ cause }) => cause.row === arrival).at(-1)?.outcome ?? null })),
    loose: outcomes.filter(({ cause }) => !cause.row).map(({ outcome, cause }) => ({ outcome, code: cause.code })),
  };
}
