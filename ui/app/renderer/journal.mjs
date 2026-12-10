import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { envelopeResultReason } from '@circular/protocol';
import { reason, reasonText, detailText, deadLetterReasonParts, failureDetailCode, inSpace } from './reasons.mjs';
import { portCaption } from './card-size.mjs';
import { addressPath } from './scene.mjs';
import { domId, identity, journalRows, latestWindow, readFirstPage, readCompleteAnswer, actorKey } from './query.mjs';
import { isOwnOutcome, causingArrival, isReservedIngress, isEmission, isDataArrival, dataArrivalCount, wireSource } from './arrivals.mjs';
import { recordValue } from './record-text.mjs';
import { formatReading, formatTime } from './view-registry.mjs';
import { valueText } from './value-text.mjs';
import { kindText, outcomeFacts, causedBy, verbText, arrivalCountText, ingressWords, lifecycleDetail, interruptedOutcome } from './record-words.mjs';
import { ACTOR_KINDS, keysOf } from './verbs.mjs';

export const recordValueUnavailable = 'BODY_UNRECORDED';

export function observedWindow(page, spell) {
  const stamps = (page?.items ?? [])
    .map(row => row?.observed_at_ms ?? row?.at_ms)
    .filter(stamp => typeof stamp === 'bigint');
  if (!stamps.length) return null;
  const start = stamps.reduce((low, stamp) => stamp < low ? stamp : low);
  const from = formatTime(start, typeof spell === 'function' ? seconds => spell(seconds, true) : null).text;
  return `held from ${from}`;
}

export function journalCount(rows, rejected = false) {
  const count = rejected ? rows.length : Number(dataArrivalCount(rows));
  return { count, text: rejected ? `${count} rejected ${count === 1 ? 'input' : 'inputs'} in this window` : arrivalCountText(count) };
}
export const journalReason = page => Array.isArray(page?.terminal) && page.terminal[0] === 3n
  ? reason(inSpace('Query', page.terminal[1])).code : undefined;
export function journalStatus(page) {
  if (Array.isArray(page?.terminal) && page.terminal[0] === 3n) return `Partial · ${reason(inSpace('Query', page.terminal[1])).label}`;
  const span = observedWindow(page);
  if (page?.folded_from !== undefined) return [reason('folded_from').label, span].filter(Boolean).join(' · ');
  return span;
}

export const tallyCell = 0.25;
const cellOf = at => Math.floor((at - 0.000001) / tallyCell);
const deliveryEdge = row => Array.isArray(row?.edge) && row.edge[0] === 1n ? domId(identity(row.edge)) : null;
const cellKey = actor => domId(actorKey(actor));
export function arrivalTally() {
  const cells = new Map(), wires = new Map(), held = new Map();
  let from = Infinity;
  const since = actor => Math.max(from, ...(actor === undefined ? held.values() : [held.get(actor) ?? -Infinity]));
  const known = actor => { const at = since(actor); return at === Infinity ? Infinity : (cellOf(at) + 1) * tallyCell; };
  const add = (map, id, at) => {
    const key = `${id} ${cellOf(at)}`, cell = map.get(key);
    if (cell) { cell.count += 1; cell.at = Math.max(cell.at, at); }
    else map.set(key, {actor: id, at, count:1, event:'actor_arrival'});
  };
  const within = (map, id, start, end, floor) => {
    const lower = Math.max(start, floor);
    if (!(end > lower)) return null;
    let count = 0;
    const whole = Math.floor(end / tallyCell + 1e-9) - 1;
    for (let at = cellOf(lower) + 1; at <= whole; at += 1) count += map.get(`${id} ${at}`)?.count ?? 0;
    const partial = map.get(`${id} ${whole + 1}`);
    if (whole + 1 <= cellOf(end) && partial && partial.at <= end) count += partial.count;
    return {count, seconds:end - lower, whole:floor <= Math.max(start, 0)};
  };
  return {
    get from() { return from; },
    set from(value) { from = value; },
    hold(actor, at) { const key = cellKey(actor); held.set(key, Math.max(held.get(key) ?? -Infinity, at)); },
    cells: {[Symbol.iterator]: () => cells.values()},
    get size() { return cells.size; },
    count(row) {
      if (row?.kind !== 'actor_arrival' || typeof row.observed_at_ms !== 'bigint') return;
      const at = Number(row.observed_at_ms) / 1000, wire = deliveryEdge(row);
      if (!isReservedIngress(row)) add(cells, cellKey(row.actor), at);
      if (wire) add(wires, wire, at);
    },
    within(actor, start, end) { return within(cells, actor, start, end, known(actor)); },
    wireWithin(wire, start, end) { return within(wires, wire, start, end, known()); },
    series(actor, end, count) {
      const last = cellOf(end), first = cellOf(known(actor)) + 1;
      return Array.from({length: count}, (_, i) => {
        const at = last - count + 1 + i, cell = cells.get(`${actor} ${at}`);
        if (since(actor) === Infinity || at < first) return null;
        return at === last && cell && cell.at > end ? 0 : cell?.count ?? 0;
      });
    },
    prune(before) {
      if (!Number.isFinite(before)) return;
      for (const map of [cells, wires]) for (const [key, cell] of map) if (cell.at < before) map.delete(key);
      from = Math.max(from, before);
    },
  };
}

export function arrivalWindow(session, rows = journalRows, perActor = 0, lens) {
  let answer, items = [];
  const reached = new Map();
  let focused = new Set();
  const addressOf = actor => identity(actorIdentityFromValue(actor));
  const note = row => {
    const actor = identity(row.actor), next = row.index + 1n;
    if (!(reached.get(actor) >= next)) reached.set(actor, next);
  };
  let answered = new Set();
  const held = all => {
    const kept = [], seen = new Map();
    for (let at = all.length - 1; at >= 0; at -= 1) {
      const actor = actorKey(all[at].actor), side = `${isEmission(all[at])} ${actor} ${all[at].port ?? ''}`, count = seen.get(side) ?? 0;
      const depth = focused.size && focused.has(actor) ? rows : perActor;
      if (all.length - at <= rows || count < depth) kept.push(all[at]);
      seen.set(side, count + 1);
    }
    return kept.reverse();
  };
  const page = () => ({ ...answer, items });
  return {
    get page() { return answer === undefined ? undefined : page(); },
    async selection(ids) {
      focused = new Set(ids);
      const first = await readFirstPage(session, 'actor.events', null, 1, undefined, lens);
      const depth = BigInt(rows);
      const components = (first.cut?.components ?? []).map(component => focused.has(addressOf(component.actor))
        ? { actor: component.actor, index: component.index > depth ? component.index - depth : 0n } : component);
      const read = components.length
        ? await readCompleteAnswer(session, 'actor.events', null, rows * Math.max(1, focused.size), lens, { ...first.cut, components })
        : first;
      return read.items.filter(row => row?.actor && focused.has(addressOf(row.actor)));
    },
    async read() {
      if (answer !== undefined) return page();
      const first = await readFirstPage(session, 'actor.events', null, rows, undefined, lens);
      const latest = latestWindow(first.cut, rows, perActor);
      const read = latest === null ? first
        : await readCompleteAnswer(session, 'actor.events', null, latest.limit, lens, latest.since);
      for (const row of read.items) if (!isEmission(row) && typeof row?.index === 'bigint') note(row);
      answered = new Set(read.items.filter(isEmission).map(row => identity(row.at)));
      answer = read;
      items = held(read.items);
      return page();
    },
    append(arrived) {
      const fresh = arrived.filter(row => isEmission(row) ? !answered.has(identity(row.at))
        : typeof row?.index === 'bigint' && !(reached.get(identity(row.actor)) > row.index));
      for (const row of fresh) {
        if (isEmission(row)) continue;
        note(row);
      }
      if (fresh.length) items = held([...items, ...fresh]);
      return { page: page(), added: fresh.length, fresh };
    },
  };
}

export const authoredName = address => address === undefined ? undefined
  : [String(address.local), ...(address.scope.length ? [addressPath({...address, local:''}).slice(0, -1)] : [])].join(' · ');

const ownKind = body => body !== null && typeof body === 'object' && !Array.isArray(body) && !(body instanceof Uint8Array)
  && typeof body.kind === 'string' && body.kind ? body.kind : null;
function outcomeDetail(item, column) {
  const cause = causingArrival(item, column);
  return [...outcomeFacts(item.body), cause.row ? causedBy(formatReading(cause.row.index)?.text ?? cause.row.index) : null]
    .filter(Boolean).join(' · ');
}
function arrivalDetail(body, kind) {
  if (kind === null) return valueText(body).text;
  const { kind: _named, ...fields } = body;
  return Object.keys(fields).length ? valueText(fields).text : '';
}
export const deadLetterRows = (rows, nodes, toDomId, show) => rows.map(row => {
  const code = row.reason.code;
  const node = nodes.find(node => node.id === actorKey(row.actor));
  const port = node?.in?.find(port => port[0] === row.port);
  const portLabel = port && !node.portsUnanswered?.includes(row.port)
    ? portCaption(port) || node.title : node?.title ?? row.port ?? null;
  const why = deadLetterReasonParts(row.reason);
  const describe = words => [words,
    row.point && `step ${row.point.index} (${row.point.kind})`, portLabel,
    !row.point && typeof row.subject === 'string' ? row.subject : null].filter(Boolean).join(' · ');
  const detail = describe(why.whole), line = describe(why.text);
  const detailCode = failureDetailCode(row.reason);
  const eventName = kindText('dead_letter');
  return { actor: toDomId(actorKey(row.actor)), actorName: authoredName(actorIdentityFromValue(row.actor)), index: `dead-letter-${row.ordinal}`,
    recordLabel: `${eventName} #${row.ordinal}`, event: 'dead_letter', eventName,
    rejected: true, code, ...(detailCode ? { detailCode } : {}), detail, line, detailTitle: [detail, row.port].filter(Boolean).join(' · '), port: row.port, portLabel, value: show(row.subject), record: show(row),
    time: row.observationBucket === undefined ? '—' : String(row.observationBucket),
    at: row.observationBucket === undefined ? undefined : row.observationBucket / 1000,
    ...(row.observationBucket === undefined ? { timeReason: 'TIME_UNRECORDED' } : {}) };
});
export function projectDeadLetters(problems, nodes, toDomId, show = value => value) {
  const actors = new Set(nodes.map(node => node.id));
  return deadLetterRows((problems?.rows ?? []).filter(row => actors.has(actorKey(row.actor))), nodes, toDomId, show);
}
export function journalProjection(nodes, toDomId, show = value => value, problems, toScope = () => undefined) {
  const names = new Map(nodes.map(node => [node.id, node.title ?? authoredName(node.address)]));
  const rejectionRows = new Map(deadLetterRows(problems?.rows ?? [], nodes, toDomId, show).map(row => [row.index, row]));
  const drops = new Map();
  for (const row of problems?.rows ?? []) {
    const key = `${actorKey(row.actor)} ${identity(row.dropped)}`;
    const held = drops.get(key) ?? [];
    held.push(row); drops.set(key, held);
  }
  const project = (item, outcome, page) => {
    const emission = isEmission(item);
    if (item.kind !== 'actor_arrival' && !emission) return [];
    const failure = emission ? envelopeResultReason(item.result) : null;
    const detailCode = failureDetailCode(failure);
    const id = actorKey(item.actor), address = actorIdentityFromValue(item.actor);
    const matches = !emission && !outcome && item.origin ? drops.get(`${id} ${identity(item.origin)}`) : undefined;
    const linked = (matches ?? []).filter(row => {
      const edge = row.point?.edge ?? row.target;
      return edge ? item.edge !== undefined && identity(edge) === identity(item.edge)
        : row.port === null || row.port === item.port;
    }).map(row => rejectionRows.get(`dead-letter-${row.ordinal}`));
    const unreadable = item.body_unreadable;
    const kind = ownKind(item.body);
    const why = item.body !== undefined && failure ? deadLetterReasonParts(failure) : null;
    const emitted = words => [words, item.port, causedBy(item.index)].filter(Boolean).join(' · ');
    const detail = unreadable ? detailText(unreadable)
      : item.body === undefined ? item.port ?? reasonText('BODY_UNRECORDED')
      : emission ? emitted(why?.whole ?? 'OK')
      : outcome ? outcomeDetail(item, page.items)
        : (isReservedIngress(item) ? lifecycleDetail(item.body) : null) ?? arrivalDetail(item.body, kind);
    const sender = wireSource(item)?.actor;
    return [{ actor: toDomId(id), actorName: names.get(id) ?? authoredName(address), scope: toScope(address.scope),
      index: emission ? `emission-${identity(item.at)}` : formatReading(item.index)?.text ?? '—', event: item.kind,
      ...(emission ? { recordLabel: 'Emission', emission: true, failed: Boolean(failure), code: failure?.code,
        ...(detailCode ? { detailCode } : {}) } : {}),
      dataArrival: isDataArrival(item), ...(sender ? { from: authoredName(actorIdentityFromValue(sender)) } : {}),
      eventName: emission ? kindText(item.kind) : isReservedIngress(item) ? ingressWords.reserved : outcome || kind === null ? kindText(kind ?? item.kind) : kind,
      ...(unreadable ? { outcome, code: unreadable.code, line: detail }
        : outcome ? { outcome: true, failed: item.body.ok === false && !interruptedOutcome(item.body), code: kind } : {}),
      ...(linked.length ? {rejected:true, code:linked[0].code, ...(linked[0].detailCode ? {detailCode:linked[0].detailCode} : {}),
        rejections:linked, portLabel:linked[0].portLabel,
        line: [detail, ...linked.map(row => `${row.eventName} · ${row.line}`)].filter(Boolean).join(' · '),
        detailTitle: [detail, ...linked.map(row => `${row.eventName} · ${row.detailTitle}`)].filter(Boolean).join(' · ')} : {}),
      ...(why && { line: emitted(why.text) }),
      detail: [detail, ...linked.map(row => `${row.eventName} · ${row.detail}`)].filter(Boolean).join(' · '),
      port: item.port, record: linked.length ? {arrival:show(item), deadLetters:linked.map(row => row.record)} : show(item),
      time: String(item.observed_at_ms ?? '—'),
      ...(item.observed_at_ms === undefined ? {timeReason:'TIME_UNRECORDED'} : {}),
      at: Number(item.observed_at_ms ?? 0) / 1000,
      ...(item.body === undefined ? { value: '—', valueTitle: unreadable?.code ?? recordValueUnavailable } : { value: show(item.body) }) }];
  };
  const projected = new WeakMap();
  const once = (item, page) => {
    let rows = item !== null && typeof item === 'object' ? projected.get(item) : undefined;
    if (rows) return rows;
    const outcome = item?.kind === 'actor_arrival' && isOwnOutcome(item);
    rows = project(item, outcome, page);
    if (!outcome && item !== null && typeof item === 'object') projected.set(item, rows);
    return rows;
  };
  return page => page.items.flatMap(item => once(item, page)).slice(-journalRows);
}
export const projectJournal = (page, nodes, toDomId, show, problems, toScope) => journalProjection(nodes, toDomId, show, problems, toScope)(page);

export function projectAcceptedCommit(commit) {
  const commitId = Array.from(commit.edit.commitId, byte => byte.toString(16).padStart(2, '0')).join('');
  const shown = recordValue(commit);
  return commit.edit.commands.map((command, index) => {
    const keys = keysOf(command);
    const addresses = keys.flatMap(([kind, at]) => ACTOR_KINDS.includes(kind)
      ? kind === 'presentation' ? [at.actor].filter(Boolean) : [at]
      : kind === 'edge' ? [at.from.actor, at.to.actor] : []);
    const actors = [...new Map(addresses.map(at => [domId(identity(at)), at])).entries()];
    const scopes = [...actors.map(([, at]) => at.scope),
      ...keys.flatMap(([kind, at]) => kind === 'scope' ? [at] : at?.scope ? [at.scope] : [])];
    return { id: `${commitId}:${index}`, commitId, event: command.kind, eventName: verbText(command.kind),
      actorName: actors.map(([, at]) => authoredName(at)).join(' → ') || 'Authoring',
      actors: actors.map(([id]) => id),
      scopes: (scopes.length ? scopes : [commit.metadata.targetScope]).map(identity),
      detail: 'Accepted', time: '—', timeReason: 'TIME_UNRECORDED',
      command: shown.edit.commands[index], commit: shown };
  });
}

export function journalAt(rows, t, actors, count = Infinity, event) {
  const ordered = rows.map((row, order) => ({ row, order, at: row.at }))
    .filter(({ row }) => (!actors || actors.has(row.actor)) && (event === undefined || row.event === event))
    .sort((a, b) => a.at - b.at || b.order - a.order);
  let lo = 0, hi = ordered.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (ordered[mid].at < t || ordered[mid].at === t) lo = mid + 1;
    else hi = mid;
  }
  return ordered.slice(Math.max(0, lo - count), lo).reverse().slice(0, count).map(entry => entry.row);
}

export function applyJournal(app, rows) {
  const selected = app.state.selectedRecord;
  if (selected) app.state.selectedRecord = rows.find(row =>
    row.actor === selected.actor && row.index === selected.index) ?? null;
  app.renderJournal();
}
