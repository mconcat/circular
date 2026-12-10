import { preprocessElementsFromValue } from '../observation-rows.js';
import { envelopeResultFromValue } from './envelope-result.js';
import { approvalSummaryFromValue } from './approval-summary.js';
import { unexpectedResult } from './read-failure.js';
import { sameValue } from './value-equal.js';
import { authoringCommitArgumentsValue, authoringCommitFrameFromValue } from '../authoring-query.js';
import { CircularUInt } from '../value.js';
import { scopeIdentityFromValue, scopeIdentityValue, actorIdentityFromValue } from '../establishment.js';
import { logCutFromValue } from '../replay-values.js';
import { currentAuthoringRevisionFromValue, edgeKeyFromValue } from '../declaration-values.js';
import { acceptedCommitMetadataFromValue } from '../declaration.js';
import { commandResultFromValue, rejectionFromValue } from './result-values.js';
import {
  ActorHealthState, ActorHealthReasonCode, ApprovalDecisionKind, BuiltinObservationName, LifecycleWord, QueryId, SystemFactKind,
  SubscriptionTarget, registeredQuery, rejectionCode,
} from './closed-tables.js';

function fail(place) {
  const code = 'RECORD_VALUE_INVALID';
  throw Object.assign(new TypeError(`${code}: invalid record value: ${place}`), { code });
}
function fields(value, required, optional=[]) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || value instanceof Uint8Array
    || required.some(key=>!Object.hasOwn(value,key))
    || Object.keys(value).some(key=>![...required,...optional].includes(key))) fail(required.join(','));
}
function scope(value) {
  const decoded=scopeIdentityFromValue(value);
  if (!sameValue(scopeIdentityValue(decoded),value)) fail('scope');
}
export function recordStampFromValue(value) {
  if (!Array.isArray(value) || value.length!==5
    || [0,1,3,4].some(index=>!(value[index] instanceof CircularUInt))
    || value[4].value===0n) fail('origin Stamp');
  if (value[2]!==1n && value[2]!==2n && value[2]!==3n) actorIdentityFromValue(value[2]);
  return value;
}
function isEffectOutcome(value) {
  return value.kind === 'actor_arrival' && value.port === undefined && value.edge === undefined
    && value.actor !== undefined && value.origin !== undefined && sameValue(value.origin[2], value.actor);
}
export function effectOutcomeFromValue(value) {
  fields(value, ['ok', 'kind', 'value'], ['failure_progress']);
  if (typeof value.ok !== 'boolean' || typeof value.kind !== 'string') fail('effect outcome');
  if (value.ok) {
    if (Object.hasOwn(value, 'failure_progress')) fail('successful effect failure_progress');
  } else {
    fields(value.value, ['tag', 'detail']);
    if (!(value.value.tag instanceof CircularUInt)) fail('effect failure tag');
    if (!Array.isArray(value.failure_progress) || value.failure_progress.some(record =>
      !record || typeof record !== 'object' || Array.isArray(record)
      || record instanceof Uint8Array || record instanceof CircularUInt)) fail('effect failure_progress');
  }
  return value;
}
const EFFECT_OUTCOME_ARRIVAL_KIND = 3n;
export function arrivalScanItemFromValue(value) {
  fields(value, ['role', 'kind', 'origin', 'at', 'causal_parents', 'actor', 'index', 'observed_at_ms', 'result'],
    ['body', 'body_unreadable', 'port', 'edge', 'occasion', 'approval', 'ticket']);
  envelopeResultFromValue(value.result);
  if (!Object.hasOwn(value, 'body') && !Object.hasOwn(value, 'body_unreadable')) fail('arrival.scan body');
  recordedRowFieldsFromValue(value, value.kind === EFFECT_OUTCOME_ARRIVAL_KIND);
  return value;
}
export function actorEventsItemFromValue(value) {
  if (!value || typeof value!=='object' || Array.isArray(value) || Object.hasOwn(value,'retired')) fail('actor.events item');
  if (value.kind === 'actor_emission' || value.kind === 'actor_arrival') envelopeResultFromValue(value.result);
  else if (Object.hasOwn(value, 'body_unreadable')) fail('body_unreadable');
  if (Object.hasOwn(value,'origin')) recordStampFromValue(value.origin);
  recordedRowFieldsFromValue(value, isEffectOutcome(value));
  return value;
}
export function actorEventPageItemFromValue(value) {
  const row = actorEventsItemFromValue(value);
  actorIdentityFromValue(row.actor);
  for (const field of ['index', 'observed_at_ms']) {
    const n = row[field];
    if (typeof n !== 'bigint' || n < 0n || n > 0x7fffffffffffffffn)
      throw unexpectedResult(`invalid observation value: actor.events ${field}`);
  }
  if (!Object.hasOwn(row, 'body') && !Object.hasOwn(row, 'body_unreadable'))
    throw unexpectedResult('invalid observation value: actor.events body');
  return row;
}

function emissionFromValue(value) {
  const row = actorEventPageItemFromValue(value);
  if (row.kind !== 'actor_emission') fail('actor.latest-emissions emission');
  return row;
}

function latestEmissionItemFromValue(value) {
  const row = emissionFromValue(value);
  if (!Array.isArray(row.turn_emissions)) fail('actor.latest-emissions turn_emissions');
  row.turn_emissions.forEach(emissionFromValue);
  return row;
}

export function actorLatestEmissionsPageFromValue(value) {
  return recordQueryPageFromValue(value, latestEmissionItemFromValue);
}
function recordedRowFieldsFromValue(value, outcome) {
  if (Object.hasOwn(value, 'body_unreadable')) {
    if (['body', 'approval', 'ticket'].some(key => Object.hasOwn(value, key))) fail('body_unreadable');
    failureDetailFromValue(value.body_unreadable, 'body_unreadable');
  } else if (outcome) {
    if (!Object.hasOwn(value, 'body')) fail('effect outcome body');
    effectOutcomeFromValue(value.body);
  }
  if (Object.hasOwn(value,'at')) recordStampFromValue(value.at);
  if (Object.hasOwn(value,'causal_parents')) {
    if (!Array.isArray(value.causal_parents)) fail('actor.events causal_parents');
    for (const parent of value.causal_parents) recordStampFromValue(parent);
  }
  if (Object.hasOwn(value,'occasion')) {
    fields(value.occasion,['origin'],['edge']);
    recordStampFromValue(value.occasion.origin);
  }
  if (Object.hasOwn(value,'port') && typeof value.port !== 'string') fail('actor.events port');
  if (Object.hasOwn(value,'approval')) {
    const approval = value.approval;
    fields(approval,['item','decision','summary'],['target_effect']);
    approvalSummaryFromValue(approval.summary);
    effectKey(approval.item,'approval item');
    if (!ApprovalDecisionKind.includes(approval.decision)) fail('approval decision');
    if (Object.hasOwn(approval,'target_effect') !== (approval.decision === 'approved')) fail('approval target_effect');
    if (Object.hasOwn(approval,'target_effect')) effectKey(approval.target_effect,'approval target_effect');
  }
  if (Object.hasOwn(value,'ticket')) {
    fields(value.ticket,['item']);
    effectKey(value.ticket.item,'ticket item');
  }
}
export function effectKey(value, place) { if (!Array.isArray(value) || value.length!==4) fail(place); }
export function approvalEmitter(value) {
  if (value === 3n || value === 4n) return;
  if (!Array.isArray(value) || value.length !== 3) fail('emitter');
  scopeIdentityFromValue(value[1]);
  if (value[0] === 1n && typeof value[2] === 'string') return;
  if (value[0] === 2n && value[2] instanceof Uint8Array && value[2].length === 16) return;
  fail('emitter');
}
export function approvalCause(value) {
  if (value === null) return;
  fields(value, ['actor', 'index']);
  actorIdentityFromValue(value.actor);
  if (typeof value.index !== 'bigint' || value.index < 0n || value.index > 0x7fffffffffffffffn) fail('cause.index');
}
export function reachedFromValue(value) {
  fields(value,['revision_epoch','cut']);
  if (!(value.revision_epoch instanceof CircularUInt)) fail('reached revision');
  logCutFromValue(value.cut);
  return value;
}
export function recordsCursorFromValue(value) {
  fields(value,['anchor','domain','position']);
  if (value.domain!=='records' || !(value.position instanceof Uint8Array)) fail('records cursor');
  if (value.position.length === 0) fail('records cursor position');
  if (!Array.isArray(value.anchor) || value.anchor.length!==2
    || !(value.anchor[0] instanceof Uint8Array) || value.anchor[0].length!==32) fail('records anchor');
  scope(value.anchor[1]);
  return value;
}
export function recordsArgumentsValue(value) {
  fields(value,['scope'],['since']);
  scope(value.scope);
  if (Object.hasOwn(value,'since')) {
    recordsCursorFromValue(value.since);
    if (!sameValue(value.scope,value.since.anchor[1])) fail('records since scope');
  }
  return value;
}
export function recordsSubscriptionArgumentsValue(value) {
  fields(value,['scope'],['since','live']);
  if (!Object.hasOwn(value,'live')) return recordsArgumentsValue(value);
  if (value.live!==true) fail('records live');
  if (Object.hasOwn(value,'since')) fail('records live takes no since');
  scope(value.scope);
  return value;
}
const SYSTEM_KINDS = Object.freeze(Object.fromEntries(
  BuiltinObservationName.filter(row => row.as_str.startsWith('system_'))
    .map(row => [row.as_str.slice('system_'.length), row.name.slice('System'.length)]),
));
function editTransitionFromValue(value) {
  fields(value, ['scope', 'authoring_before', 'authoring_after', 'topology_before', 'topology_after']);
  const revision = value => {
    const decoded = currentAuthoringRevisionFromValue(value);
    return Object.freeze(decoded === null ? { kind: 'Absent' } : { kind: 'At', revision: decoded });
  };
  return Object.freeze({
    scope: Object.freeze(scopeIdentityFromValue(value.scope)),
    authoringBefore: revision(value.authoring_before),
    authoringAfter: revision(value.authoring_after),
    topologyBefore: revision(value.topology_before),
    topologyAfter: revision(value.topology_after),
  });
}
function systemFromValue(value) {
  if (value?.producer && typeof value.producer === 'object' && value.kind === 'answer') {
    fields(value, ['producer', 'kind', 'arrival', 'question', 'correlation', 'result']);
    if (!(value.arrival instanceof CircularUInt) || !(value.question instanceof Uint8Array)
      || (value.correlation !== null && !(value.correlation instanceof CircularUInt))) fail('member edit answer');
    return { ...value, producer: Object.freeze(actorIdentityFromValue(value.producer)), kind: 'Answer',
      result: commandResultFromValue(value.result, acceptedCommitMetadataFromValue) };
  }
  if (value?.producer === 'edit') {
    switch (value.kind) {
      case 'request':
        if (Object.hasOwn(value, 'actor')) {
          fields(value, ['producer', 'kind', 'arrival', 'actor', 'question']);
          if (!(value.arrival instanceof CircularUInt) || !(value.question instanceof Uint8Array)) fail('member edit request');
          return { ...value, producer: 'Edit', kind: 'Request', actor: Object.freeze(actorIdentityFromValue(value.actor)) };
        }
        fields(value, ['producer', 'kind', 'arrival', 'scope', 'question']);
        if (!(value.arrival instanceof CircularUInt)
          || !(value.question instanceof Uint8Array || value.question instanceof CircularUInt)) fail('edit request');
        return { ...value, producer: 'Edit', kind: 'Request', scope: Object.freeze(scopeIdentityFromValue(value.scope)) };
      case 'answer':
        if (Object.hasOwn(value, 'question')) {
          fields(value, ['producer', 'kind', 'arrival', 'question', 'correlation', 'result']);
          if (!(value.arrival instanceof CircularUInt) || !(value.question instanceof Uint8Array)
            || !(value.correlation instanceof CircularUInt)) fail('edit approval answer');
          return { ...value, producer: 'Edit', kind: 'Answer', result: commandResultFromValue(value.result) };
        }
        fields(value, ['producer', 'kind', 'arrival', 'revision', 'correlation', 'applied']);
        if (['arrival', 'revision', 'correlation'].some(key => !(value[key] instanceof CircularUInt))
          || (value.applied !== null && !(value.applied instanceof CircularUInt))) fail('edit answer');
        return { ...value, producer: 'Edit', kind: 'Answer' };
      case 'accepted':
        fields(value, ['producer', 'kind', 'request', 'revision', 'transitions', 'terminal']);
        if (!(value.request instanceof CircularUInt)
          || (value.revision !== null && !(value.revision instanceof CircularUInt))
          || (value.transitions !== null && !Array.isArray(value.transitions))) fail('edit accepted');
        return { ...value, producer: 'Edit', kind: 'Accepted',
          transitions: value.transitions === null ? null : Object.freeze(value.transitions.map(editTransitionFromValue)) };
      case 'rejected':
        fields(value, ['producer', 'kind', 'request', 'rejection']);
        if (!(value.request instanceof CircularUInt)) fail('edit rejected request');
        fields(value.rejection, ['code', 'message'], ['hint', 'at']);
        return { ...value, producer: 'Edit', kind: 'Rejected', rejection: rejectionFromValue(value.rejection, 'Declaration') };
      default: fail('edit kind');
    }
  }
  if (value?.producer === 'pipeline' && value.kind === 'question') {
    fields(value, ['producer', 'kind', 'arrival', 'revision']);
    if (!(value.arrival instanceof CircularUInt) || !(value.revision instanceof CircularUInt)) fail('system question');
    return { ...value, producer: 'Pipeline', kind: 'Question' };
  }
  const kind = Object.hasOwn(SYSTEM_KINDS, value?.kind) ? SYSTEM_KINDS[value.kind] : undefined;
  if (!kind) fail('system kind');
  const extra = kind === 'PauseAccepted' ? ['force'] : kind === 'ResumeAccepted' ? [] : kind === 'RecordRejected' ? ['record'] : ['code'];
  fields(value, ['producer', 'kind', 'revision', ...extra]);
  if (value.producer !== 'pipeline') fail('system producer');
  if (!(value.revision instanceof CircularUInt)) fail('system revision');
  const system = { producer: 'Pipeline', kind, revision: value.revision };
  if (extra[0] === 'force') {
    if (typeof value.force !== 'boolean') fail('system force');
    system.force = value.force;
  } else if (extra[0] === 'record') {
    if (!SystemFactKind.some(row => row.as_str === value.record)) fail('system rejected record');
    system.record = value.record;
  } else if (extra[0] === 'code') {
    if (value.code !== null && (!(value.code instanceof CircularUInt) || value.code.value > 0xffffffffn)) {
      fail('system code');
    }
    system.code = value.code === null ? null : Number(value.code.value);
  }
  return system;
}
function recordedMillis(value, what) {
  if (!(value instanceof CircularUInt) || value.value > BigInt(Number.MAX_SAFE_INTEGER)) fail(what);
  return Number(value.value);
}
export function recordsItemFromValue(value) {
  fields(value, ['cursor'], ['fact', 'approval', 'reached', 'system', 'observation_bucket', 'wall_clock', 'actor_event', 'dead_letter']);
  if (Object.hasOwn(value, 'fact') === Object.hasOwn(value, 'approval')) fail('records fact or approval');
  recordsCursorFromValue(value.cursor);
  if (Object.hasOwn(value, 'actor_event')) actorEventsItemFromValue(value.actor_event);
  if (Object.hasOwn(value, 'approval')) {
    fields(value, ['cursor', 'approval']);
    fields(value.approval, ['item', 'emitter', 'target_effect', 'cause']);
    effectKey(value.approval.item, 'item');
    effectKey(value.approval.target_effect, 'target_effect');
    approvalEmitter(value.approval.emitter);
    approvalCause(value.approval.cause);
    return value;
  }
  if (!(value.fact instanceof Uint8Array)) fail('ProductRecordCodec Bytes');
  if (Object.hasOwn(value, 'reached')) reachedFromValue(value.reached);
  const decoded = Object.hasOwn(value, 'system') ? { ...value, system: systemFromValue(value.system) } : value;
  if (!Object.hasOwn(decoded, 'observation_bucket') && !Object.hasOwn(decoded, 'wall_clock') && !Object.hasOwn(decoded, 'dead_letter')) return decoded;
  const { observation_bucket, wall_clock, dead_letter, ...item } = decoded;
  if (Object.hasOwn(decoded, 'dead_letter')) item.dead_letter = deadLetterItemFromValue(dead_letter);
  if (Object.hasOwn(decoded, 'observation_bucket')) item.observationBucket = recordedMillis(observation_bucket, 'observation_bucket');
  if (Object.hasOwn(decoded, 'wall_clock')) {
    fields(wall_clock, ['at_ms', 'wall_ms']);
    item.wallClock = { atMs: recordedMillis(wall_clock.at_ms, 'wall_clock at_ms'), wallMs: recordedMillis(wall_clock.wall_ms, 'wall_clock wall_ms') };
  }
  return item;
}
export function recordQueryPageFromValue(value, readItem) {
  fields(value,['anchor','items','terminal'],['reached','cut','folded_from']);
  if (Object.hasOwn(value,'cut')) logCutFromValue(value.cut);
  if (Object.hasOwn(value,'folded_from')) logCutFromValue(value.folded_from);
  if (!Array.isArray(value.items)) fail('page items');
  value.items.forEach(readItem);
  const terminal=value.terminal;
  if (terminal!==2n && (!Array.isArray(terminal) || terminal.length!==2
    || ![1n,3n].includes(terminal[0]))) fail('page terminal');
  if (Array.isArray(terminal) && terminal[0]===3n
    && (typeof terminal[1]!=='bigint' || terminal[1]<0n || terminal[1]>0xffffffffn)) fail('page diagnostic');
  if (Object.hasOwn(value,'reached')) reachedFromValue(value.reached);
  return value;
}

const EDGE_DEPTH_ENDED = BigInt(rejectionCode('EndedBeforeAnswering', 'Subscription'));
export function edgeDepthsItemFromValue(value) {
  if (value && typeof value === 'object' && Object.hasOwn(value, 'actor')) {
    fields(value, ['actor', 'code']);
    try { actorIdentityFromValue(value.actor); } catch { fail('edge.depths actor'); }
    if (!(value.code instanceof CircularUInt) || value.code.value !== EDGE_DEPTH_ENDED) fail('edge.depths code');
    return value;
  }
  fields(value, ['edge', 'depth', 'queued', 'capacity']);
  try { edgeKeyFromValue(value.edge); } catch { fail('edge.depths edge'); }
  if (!(value.depth instanceof CircularUInt)) fail('edge.depths depth');
  if (!(value.queued instanceof CircularUInt)) fail('edge.depths queued');
  if (!(value.capacity instanceof CircularUInt) || value.capacity.value === 0n) fail('edge.depths capacity');
  return value;
}

function registeredSubscription(row) {
  return Object.freeze({ name: row.name, discipline: row.delivery.toLowerCase() });
}
export const recordRegistrations=Object.freeze({
  [QueryId.ArrivalScan.name]: Object.freeze({
    query: registeredQuery(QueryId.ArrivalScan),
    item: arrivalScanItemFromValue,
    args(value) { if (typeof value !== 'string') fail('arrival.scan mount'); return value; },
  }),
  [QueryId.PipelineRoots.name]: Object.freeze({
    query: registeredQuery(QueryId.PipelineRoots),
    subscription: registeredSubscription(SubscriptionTarget.PipelineRoots),
    item: pipelineRootItemFromValue,
    args(value) { if (value !== null) fail('pipeline.roots Null args'); return value; },
  }),
  [SubscriptionTarget.AuthoringCommits.name]: Object.freeze({
    subscription: registeredSubscription(SubscriptionTarget.AuthoringCommits),
    item: authoringCommitFrameFromValue,
    args(value) {
      fields(value, ['after', 'project', 'scope']);
      authoringCommitArgumentsValue(scopeIdentityFromValue(value.scope),
        { cursor: value.after, project: value.project });
      return value;
    },
  }),
  [QueryId.ActorEvents.name]:Object.freeze({
    query:registeredQuery(QueryId.ActorEvents),
    subscription:registeredSubscription(SubscriptionTarget.ActorEvents),
    item:actorEventsItemFromValue,
    args(value) { if(value!==null)fail('actor.events Null args');return value; },
  }),
  [QueryId.ActorLatestEmissions.name]: Object.freeze({
    query: registeredQuery(QueryId.ActorLatestEmissions),
    item: latestEmissionItemFromValue,
    args(value) { if (value !== null) fail('actor.latest-emissions Null args'); return value; },
  }),
  [QueryId.ActorLatestReceived.name]: Object.freeze({
    query: registeredQuery(QueryId.ActorLatestReceived),
    args(value) {
      fields(value, ['actor']);
      actorIdentityFromValue(value.actor);
      return value;
    },
    item(value) {
      fields(value, ['arrival', 'elements', 'edge_arrivals']);
      const arrival = value.arrival === null ? null : actorEventsItemFromValue(value.arrival);
      if (arrival !== null && arrival.kind !== 'actor_arrival') fail('actor.latest-received arrival');
      const elements = preprocessElementsFromValue(value.elements);
      if (arrival === null && elements.length) fail('actor.latest-received elements');
      if (!Array.isArray(value.edge_arrivals)) fail('actor.latest-received edge_arrivals');
      const edge_arrivals = value.edge_arrivals.map(pair => {
        if (!Array.isArray(pair) || pair.length !== 2 || !(pair[1] instanceof CircularUInt)) fail('actor.latest-received edge_arrivals');
        edgeKeyFromValue(pair[0]);
        return [pair[0], pair[1].value];
      });
      return { arrival, elements, edge_arrivals };
    },
  }),
  [SubscriptionTarget.EdgeDepths.name]: Object.freeze({
    subscription: registeredSubscription(SubscriptionTarget.EdgeDepths),
    item: edgeDepthsItemFromValue,
    args(value) { if (value !== null) fail('edge.depths Null args'); return value; },
  }),
  [QueryId.Records.name]:Object.freeze({
    query:registeredQuery(QueryId.Records),
    subscription:registeredSubscription(SubscriptionTarget.Records),
    item:recordsItemFromValue,
    subscriptionItem:recordsItemFromValue,
    args:recordsArgumentsValue,
    subscriptionArgs:recordsSubscriptionArgumentsValue,
  }),
});

const PIPELINE_HEALTH_BODY_VERSION = 1n;
const PIPELINE_HEALTH_LIFECYCLES = Object.freeze(Object.fromEntries(
  LifecycleWord.map(word => [word.as_str, word.pipeline_stands]),
));
const PIPELINE_HEALTH_STORAGE_CODES = Object.freeze(['ArrivalRecorderStopped', 'PipelineUnavailable'].map(name => BigInt(rejectionCode(name, 'Query'))));
const PIPELINE_ROOT_FAILURE_CODES = Object.freeze(['ArrivalRecorderStopped', 'PipelineUnavailable',
  'JournalFormatRejected', 'CreationOutcomeUnknown'].map(name => BigInt(rejectionCode(name, 'Query'))));
const SITE_NAME = /^[0-9a-f]{64}$/;
const PIPELINE_HEALTH_STATES = ActorHealthState;
export const PIPELINE_HEALTH_REASONS = Object.freeze(ActorHealthReasonCode.map(reason => reason.as_str));
const PIPELINE_HEALTH_WAITING = Object.freeze(ActorHealthReasonCode.filter(reason => reason.waits).map(reason => reason.as_str));
const PIPELINE_HEALTH_JOURNAL_USAGE = Object.freeze(['arrivals_max_bytes', 'arrivals_max_records', 'bytes', 'file_bytes', 'records', 'total_max_bytes']);
function pipelineHealthJournalFromValue(value) {
  fields(value, ['ceiling', 'usage']);
  if (value.ceiling !== null) {
    fields(value.ceiling, ['code', 'record', 'since_ms']);
    if (typeof value.ceiling.code !== 'string' || !/^journal\.[a-z][a-z0-9_]*$/.test(value.ceiling.code)) {
      fail('pipeline health journal ceiling code');
    }
    if (!(value.ceiling.record instanceof CircularUInt) || value.ceiling.record.value === 0n) fail('pipeline health journal ceiling record');
    if (!(value.ceiling.since_ms instanceof CircularUInt)) fail('pipeline health journal ceiling since_ms');
  }
  if (value.usage !== null) {
    fields(value.usage, PIPELINE_HEALTH_JOURNAL_USAGE);
    if (PIPELINE_HEALTH_JOURNAL_USAGE.some(key => !(value.usage[key] instanceof CircularUInt))) fail('pipeline health journal usage');
  }
}
function pauseFromValue(value, place) {
  if (value === null) return;
  fields(value, ['force']);
  if (typeof value.force !== 'boolean') fail(`${place} force`);
}
export function pipelineHealthAnchorFromValue(value) {
  fields(value, ['project', 'execution', 'dead_letter', 'journal', 'lifecycle', 'pause', 'plan_revision', 'storage', 'storage_detail', 'version', 'wall_clocks']);
  projectFromValue(value.project);
  executionFromValue(value.execution);
  pipelineHealthJournalFromValue(value.journal);
  pauseFromValue(value.pause, 'pipeline health pause');
  if (value.plan_revision !== null && !(value.plan_revision instanceof CircularUInt)) fail('pipeline.health anchor.plan_revision');
  if (!(value.version instanceof CircularUInt) || value.version.value !== PIPELINE_HEALTH_BODY_VERSION) {
    fail('pipeline health body version');
  }
  if (value.lifecycle !== null && !Object.hasOwn(PIPELINE_HEALTH_LIFECYCLES, value.lifecycle)) {
    fail('pipeline health lifecycle');
  }
  if (value.storage !== null && (!(value.storage instanceof CircularUInt)
    || !PIPELINE_HEALTH_STORAGE_CODES.includes(value.storage.value))) {
    fail('pipeline health storage code');
  }
  if (value.storage_detail === null) {
    if (value.storage !== null) fail('pipeline health missing storage detail');
  } else {
    fields(value.storage_detail, ['code', 'slot']);
    if (value.storage === null || typeof value.storage_detail.code !== 'string'
      || !FAILURE_CODE.test(value.storage_detail.code) || value.storage_detail.slot !== null) {
      fail('pipeline health storage detail');
    }
  }
  if (value.dead_letter !== null) recordStampFromValue(value.dead_letter);
  if (!Array.isArray(value.wall_clocks)) fail('pipeline health wall clocks');
  for (const pair of value.wall_clocks) {
    fields(pair, ['at_ms', 'wall_ms']);
    if (!(pair.at_ms instanceof CircularUInt) || !(pair.wall_ms instanceof CircularUInt)) {
      fail('pipeline health wall clock');
    }
  }
  return value;
}
const FAILURE_CODE = /^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$/;
function failureDetailFromValue(detail, field) {
  fields(detail, ['code', 'slot']);
  if (typeof detail.code !== 'string' || !FAILURE_CODE.test(detail.code)) fail(`${field} code`);
  if (detail.slot !== null && (typeof detail.slot !== 'string' || detail.slot === '')) fail(`${field} slot`);
}
export function pipelineHealthItemFromValue(value) {
  fields(value, ['actor', 'detail', 'reason', 'record', 'since_ms', 'state'], ['mailbox_depths']);
  if (Object.hasOwn(value, 'mailbox_depths')) {
    if (!Array.isArray(value.mailbox_depths)) fail('pipeline health mailbox_depths');
    for (const row of value.mailbox_depths) {
      fields(row, ['edge', 'depth']);
      deadLetterTargetFromValue(row.edge);
      if (!(row.depth instanceof CircularUInt)) fail('pipeline health mailbox depth');
    }
  }
  actorIdentityFromValue(value.actor);
  if (!PIPELINE_HEALTH_STATES.includes(value.state)) fail('pipeline health state');
  if (value.state === 'failed' || value.state === 'backpressure') {
    if (!PIPELINE_HEALTH_REASONS.includes(value.reason) || PIPELINE_HEALTH_WAITING.includes(value.reason)) {
      fail('pipeline health reason code');
    }
  } else if (value.reason !== null && !(value.state === 'waiting' && PIPELINE_HEALTH_WAITING.includes(value.reason))) {
    fail('pipeline health unexpected reason');
  }
  if (value.detail !== null) {
    if (value.reason === null) fail('pipeline health detail without a reason');
    failureDetailFromValue(value.detail, 'pipeline health detail');
  }
  if (!(value.record instanceof CircularUInt) || value.record.value === 0n) fail('pipeline health record');
  if (!(value.since_ms instanceof CircularUInt)) fail('pipeline health since_ms');
  return value;
}
/// Registered `pipeline.health`: Null args, no page cursor, and no standing run
/// requirement — "no run is standing" is an answer, not an unavailability.
export const pipelineHealthRegistration = Object.freeze({
  query: registeredQuery(QueryId.PipelineHealth, 'PipelineHealth'),
  anchor: pipelineHealthAnchorFromValue,
  item: pipelineHealthItemFromValue,
  args(value) { if (value !== null) fail('pipeline.health Null args'); return value; },
});

import { deadLetterItemFromValue, deadLetterTargetFromValue } from '../observation-rows.js';
export { deadLetterItemFromValue, deadLetterTargetFromValue } from '../observation-rows.js';
export const deadLetterRegistration = Object.freeze({
  query: registeredQuery(QueryId.DeadLetters),
  item: deadLetterItemFromValue,
  args(value) { if (value !== null) fail('dead.letters Null args'); return value; },
});

function projectFromValue(value) {
  if (!(value instanceof Uint8Array) || value.length !== 32) fail('pipeline project');
}
const RETIRED_EXECUTIONS = ['retiring', 'retired'];
function executionFromValue(value) {
  if (!['standing', 'failed', ...RETIRED_EXECUTIONS].includes(value)) fail('pipeline execution');
}
export function pipelineRootItemFromValue(value) {
  fields(value, ['project', 'site', 'name', 'execution', 'lifecycle', 'pause', 'failure', 'failure_detail', 'unstood']);
  if (value.unstood !== null) {
    if (!Array.isArray(value.unstood)) fail('pipeline unstood');
    for (const actor of value.unstood) actorIdentityFromValue(actor);
  }
  if (!['opening', 'standing', 'failed', ...RETIRED_EXECUTIONS].includes(value.execution)) fail('pipeline execution');
  if (value.execution === 'opening' && (value.lifecycle !== null || value.failure !== null)) fail('pipeline opening row');
  if (value.name !== null && typeof value.name !== 'string') fail('pipeline name');
  if (RETIRED_EXECUTIONS.includes(value.execution) && (value.project === null || value.failure === null)) {
    fail('pipeline retired row');
  }
  if (value.project === null) {
    if (value.name !== null) fail('pipeline site row name');
    if (typeof value.site !== 'string' || !SITE_NAME.test(value.site)) fail('pipeline site');
    if (value.lifecycle !== null || (value.execution !== 'opening'
      && (value.execution !== 'failed' || value.failure === null))) fail('pipeline site row');
  } else {
    projectFromValue(value.project);
    if (value.site !== null) fail('pipeline row names both project and site');
  }
  if (value.lifecycle !== null && !Object.hasOwn(PIPELINE_HEALTH_LIFECYCLES, value.lifecycle)) fail('pipeline lifecycle');
  pauseFromValue(value.pause, 'pipeline pause');
  if (value.pause !== null && value.lifecycle === null) fail('pipeline pause without lifecycle');
  if (value.failure !== null && (!(value.failure instanceof CircularUInt)
    || !PIPELINE_ROOT_FAILURE_CODES.includes(value.failure.value))) fail('pipeline failure');
  if (value.failure_detail !== null) {
    fields(value.failure_detail, ['code', 'slot']);
    if (value.failure === null || typeof value.failure_detail.code !== 'string'
      || !FAILURE_CODE.test(value.failure_detail.code) || value.failure_detail.slot !== null) fail('pipeline failure detail');
  } else if (value.failure !== null) fail('pipeline missing failure detail');
  return value;
}
export function daemonHealthAnchorFromValue(value) {
  fields(value, ['config_defaults', 'version']);
  if (!(value.version instanceof CircularUInt) || value.version.value !== 1n) fail('daemon health version');
  if (!Array.isArray(value.config_defaults)) fail('daemon health config defaults');
  for (const entry of value.config_defaults) {
    fields(entry, ['key', 'value']);
    if (typeof entry.key !== 'string' || entry.key === '' || !(entry.value instanceof CircularUInt)) {
      fail('daemon health config default');
    }
  }
  return value;
}
/// Registered `daemon.health`: the daemon's own operating values. Pipeline rows are `pipeline.health`'s.
export const daemonHealthRegistration = Object.freeze({
  query: registeredQuery(QueryId.DaemonHealth, 'DaemonHealth'),
  anchor: daemonHealthAnchorFromValue,
  item() { fail('daemon.health has no actor rows'); },
  args(value) { if (value !== null) fail('daemon.health Null args'); return value; },
});
