import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { identity, readFirstPage, domId } from './query.mjs';
import { readPreprocess, elementTag, preprocessReason } from './arrivals.mjs';
import { authoredName, projectJournal } from './journal.mjs';
import { recordValue, display } from './record-text.mjs';
import { inSpace } from './reasons.mjs';
import { kindText } from './record-words.mjs';

export const causeUnrecorded = 'APPROVAL_CAUSE_UNRECORDED';
export const causeUnread = 'APPROVAL_CAUSE_UNREAD';

export function approvalRows(page, held) {
  return page.items.map(r => {
    const { project, ...request } = r;
    const id = identity(r.item), requested = r.state === 1n;
    const answer = held.find(row => row.id === id && ['submitting', 'failed'].includes(row.state));
    const read = held.find(row => row.id === id)?.arrival;
    const emitter = Array.isArray(r.emitter) && r.emitter[0] === 1n
      ? actorIdentityFromValue({ scope: r.emitter[1], local: r.emitter[2] }) : undefined;
    return { id, item: r.item, project, approvalPath: r.approval_path, summary: r.summary, widenings: r.widenings,
      cause: r.cause, ...(read ? { arrival: read } : {}),
      emitter, actor: emitter && domId(identity(emitter)), actorName: emitter?.scope.some(segment => segment.of !== undefined) ? authoredName(emitter) : undefined,
      action: 'Approval', target: JSON.stringify(display(r.target_effect)), args: display(request),
      ...(requested ? { state: 'requested' } : { state: 'accepted', decision: 'approve' }),
      ...(requested && answer ? { state: answer.state, decision: answer.decision, code: answer.code, reason: answer.reason } : {}) };
  });
}

const callReadings = new WeakMap();
export async function readCause(session, cause) {
  const actor = identity(cause.actor);
  const first = await readFirstPage(session, 'actor.events', null, 1);
  const components = (first.cut?.components ?? []).map(component => identity(component.actor) === actor
    ? { actor: component.actor, index: cause.index } : component);
  if (!components.some(component => identity(component.actor) === actor)) components.push({ actor: cause.actor, index: cause.index });
  const page = await readFirstPage(session, 'actor.events', null, 1, { ...first.cut, components });
  const row = page.items.find(row => row.kind === 'actor_arrival' && identity(row.actor) === actor
    && row.index === cause.index) ?? null;
  return row ? { ...row, preprocessed: await readPreprocess(session, row, callReadings) } : null;
}

const isObject = value => value !== null && typeof value === 'object' && !Array.isArray(value)
  && !(value instanceof Uint8Array);
const utf8 = new TextEncoder();
const idBytes = id => id instanceof Uint8Array ? id : typeof id === 'string' ? utf8.encode(id) : null;
const sameBytes = (left, right) => left.length === right.length && left.every((byte, i) => byte === right[i]);
export function recordedCall(answer, call) {
  if (!answer) return { call: null, code: 'TOOL_CALL_PREPROCESSED' };
  if (answer.status !== 'accepted') return { call: null, code: inSpace('Query', answer.diagnostics[0].code) };
  const calls = answer.value.filter(element => elementTag(element) === 1n).map(element => element[1])
    .filter(body => isObject(body) && typeof body.tool === 'string');
  const named = call instanceof Uint8Array
    ? calls.filter(body => { const id = idBytes(body.id); return id !== null && sameBytes(id, call); }) : [];
  if (named.length === 1) return { call: named[0], code: null };
  if (calls.length === 1) return { call: calls[0], code: null };
  if (calls.length > 1) return { call: null, code: 'TOOL_CAUSE_SEVERAL_CALLS' };
  return { call: null, ...(preprocessReason(answer) ?? { code: 'TOOL_CAUSE_NOT_CALL' }) };
}

export function causeRecord(arrival, graph, toDomId) {
  if (arrival.body_unreadable) {
    return projectJournal({ items: [arrival] }, graph?.nodes ?? [], toDomId, recordValue)[0];
  }
  const id = identity(actorIdentityFromValue(arrival.actor));
  const node = graph?.nodes?.find(n => n.id === id);
  return { actor: toDomId(id), actorName: authoredName(node?.address), index: String(arrival.index),
    event: arrival.kind, eventName: kindText(arrival.kind), detail: arrival.port ?? '—', time: String(arrival.observed_at_ms ?? '—'),
    at: Number(arrival.observed_at_ms ?? 0) / 1000, value: recordValue(arrival.body) };
}
