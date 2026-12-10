import { unexpectedResult } from './read-failure.js';
import { approvalSummaryFromValue, isApprovalUnavailable } from './approval-summary.js';
import { scopeIdentityFromValue, actorIdentityFromValue } from '../establishment.js';
import { PREPROCESS_KINDS, currentAuthoringRevisionFromValue } from '../declaration-values.js';
import { declarationAddressFromValue } from '../declaration-address.js';
import {
  recordQueryPageFromValue, recordsItemFromValue, actorEventPageItemFromValue,
  effectKey as key, approvalEmitter as emitter, approvalCause,
  daemonHealthAnchorFromValue, pipelineRootItemFromValue, recordRegistrations,
  pipelineHealthAnchorFromValue, pipelineHealthItemFromValue, deadLetterRegistration,
} from './record-values.js';
import { createInputPathFromValue, deadLetterItemFromValue, instanceTransitionFromValue } from '../observation-rows.js';
import { CircularUInt } from '../value.js';
import { sameValue } from './value-equal.js';
import {
  HarnessLoginReason, HarnessLoginStatus, HarnessRotation, HarnessVersionStatus,
  ProductCapabilityCondition, ProductCapabilityAuthority,
  ProductCapabilityDecision, ProductCapabilitySubject,
} from '../tables.generated.js';
import { QueryId, registeredQuery } from './closed-tables.js';

function fail(field) { throw unexpectedResult(`invalid observation value: ${field}`); }
function fields(value, names, reject = fail) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || value instanceof Uint8Array
    || names.some(key => !Object.hasOwn(value, key))
    || Object.keys(value).some(key => !names.includes(key))) reject(names.join(','));
}
function fieldsWithOptional(value, required, optional, reject = fail) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || value instanceof Uint8Array
    || required.some(key => !Object.hasOwn(value, key))
    || Object.keys(value).some(key => !required.includes(key) && !optional.includes(key))) reject(required.join(','));
}
function tuple(value, tag, length) { return Array.isArray(value) && value.length === length && value[0] === tag; }
function unavailable(value) { return tuple(value, 2n, 2) && value[1] === 1n; }

export function pipelineHealthPageFromValue(value) {
  recordQueryPageFromValue(value, pipelineHealthItemFromValue);
  pipelineHealthAnchorFromValue(value.anchor);
  if (value.terminal !== 2n) fail('pipeline.health terminal');
  return value;
}
export function daemonHealthPageFromValue(value) {
  recordQueryPageFromValue(value, () => fail('daemon.health has no actor rows'));
  daemonHealthAnchorFromValue(value.anchor);
  if (value.terminal !== 2n) fail('daemon.health terminal');
  return value;
}
export const pipelineRoots = recordRegistrations['pipeline.roots'].query;
export const pipelineRootsSubscription = recordRegistrations['pipeline.roots'].subscription;
export function pipelineRootsPageFromValue(value) {
  recordQueryPageFromValue(value, pipelineRootItemFromValue);
  if (value.anchor !== null || value.terminal !== 2n) fail('pipeline.roots page');
  return value;
}
export function recordsPageFromValue(value) {
  const items = [];
  const page = recordQueryPageFromValue(value, item => items.push(recordsItemFromValue(item)));
  return { ...page, items };
}
export function actorEventsPageFromValue(value) {
  return recordQueryPageFromValue(value, actorEventPageItemFromValue);
}

function approvalState(value, approvedTag, emptyTag) {
  if (value === emptyTag) return;
  if (!tuple(value, approvedTag, 3)) fail('approval state');
  key(value[1], 'ledger_item'); key(value[2], 'target_effect');
}

const stringList = value => Array.isArray(value) && value.every(item => typeof item === 'string');
function approvalWidenings(value) {
  if (value === null || isApprovalUnavailable(value)) return;
  if (!tuple(value, 4n, 2) || !Array.isArray(value[1])) fail('widenings');
  for (const row of value[1]) {
    fields(row, ['command', 'actor', 'template', 'capability', 'at', 'range']);
    if (!(row.command instanceof CircularUInt)) fail('command');
    if (typeof row.actor !== 'string') fail('actor');
    if (row.template !== null && typeof row.template !== 'string') fail('template');
    if (typeof row.capability !== 'string') fail('capability');
    createInputPathFromValue(row.at);
    const { range } = row;
    if (range === null || typeof range === 'string' || stringList(range) || isApprovalUnavailable(range)) continue;
    fields(range, ['targets', 'egress']);
    if (!stringList(range.targets) || !stringList(range.egress)) fail('range');
  }
}
export function runtimeApprovalsPageFromValue(value) {
  recordQueryPageFromValue(value, row => {
    fields(row, ['item', 'project', 'emitter', 'target_effect', 'state', 'summary', 'widenings', 'cause', 'approval_path']);
    key(row.item, 'item'); key(row.target_effect, 'target_effect'); emitter(row.emitter);
    if (!(row.project instanceof Uint8Array) || row.project.length !== 32) fail('project');
    approvalState(row.state, 2n, 1n);
    approvalSummaryFromValue(row.summary);
    approvalWidenings(row.widenings);
    approvalCause(row.cause);
    if (row.approval_path !== null) createInputPathFromValue(row.approval_path);
  });
  fields(value.anchor, ['producer', 'persistence']);
  if (value.anchor.producer !== 1n && !unavailable(value.anchor.producer)) fail('producer');
  if (!tuple(value.anchor.persistence, 3n, 1) && !unavailable(value.anchor.persistence)) fail('persistence');
  return value;
}
export function approvalDecisionReceiptFromValue(value) {
  fields(value, ['item', 'outcome']);
  key(value.item, 'item');
  approvalState(value.outcome, 1n, 2n);
  return value;
}

function streamPage(value, readItem, name) {
  recordQueryPageFromValue(value, readItem);
  if (value.anchor !== null) fail(`${name} anchor`);
  return value;
}
export function deadLettersPageFromValue(value) {
  const items = [];
  const page = streamPage(value, item => items.push(deadLetterItemFromValue(item)), 'dead.letters');
  return { ...page, items };
}
export function instanceTransitionsPageFromValue(value) {
  return streamPage(value, instanceTransitionFromValue, 'instance.transitions');
}
export const deadLetters = deadLetterRegistration.query;
export const instanceTransitions = registeredQuery(QueryId.Transitions);

export const runtimeApprovals = registeredQuery(QueryId.RuntimeApprovals);

export const queryCatalog = registeredQuery(QueryId.Catalog, 'QueryCatalog');
export function queryCatalogPageFromValue(value) {
  recordQueryPageFromValue(value, () => {});
  if (value.terminal !== 2n) fail('query.catalog terminal');
  fields(value.anchor, ['preprocess', 'queries']);
  const { preprocess, queries } = value.anchor;
  if (!Array.isArray(queries) || queries.some(name => typeof name !== 'string')) fail('query.catalog queries');
  if (!Array.isArray(preprocess)) fail('query.catalog preprocess');
  for (const entry of preprocess) {
    fields(entry, ['kind', 'slots', 'draft']);
    if (!PREPROCESS_KINDS.includes(entry.kind)) fail('query.catalog preprocess kind');
    if (!Array.isArray(entry.slots)) fail('query.catalog preprocess slots');
    const draft = entry.draft;
    if (draft === null || typeof draft !== 'object' || Array.isArray(draft)
      || ![null, Object.prototype].includes(Object.getPrototypeOf(draft))) fail('query.catalog preprocess draft');
  }
  return value;
}

function harnessLoginsFromValue(rows, where) {
  if (!Array.isArray(rows)) fail(`${where} login`);
  for (const row of rows) {
    fields(row, ['account', 'home', 'status', 'reason', 'sign_in']);
    if (row.sign_in !== null && typeof row.sign_in !== 'string') fail(`${where} login sign_in`);
    if (row.account !== null && (typeof row.account !== 'string' || row.account === '')) fail(`${where} login account`);
    if (row.home !== null && (typeof row.home !== 'string' || !row.home.startsWith('/'))) fail(`${where} login home`);
    if (!HarnessLoginStatus.includes(row.status) || !HarnessLoginReason.includes(row.reason)) fail(`${where} login status`);
  }
  return rows;
}

function harnessVersionFromValue(version, where) {
  fieldsWithOptional(version, ['status'], ['installed', 'minimum', 'update']);
  if (!HarnessVersionStatus.includes(version.status)) fail(`${where} version status`);
  for (const key of ['installed', 'minimum', 'update']) {
    if (Object.hasOwn(version, key) && (typeof version[key] !== 'string' || version[key] === '')) {
      fail(`${where} version ${key}`);
    }
  }
  return version;
}

export const agentHarnessCandidates = registeredQuery(QueryId.AgentHarnessCandidates);
export function agentHarnessCandidatesPageFromValue(value) {
  recordQueryPageFromValue(value, row => {
    fieldsWithOptional(row, ['name', 'found', 'transports', 'config_keys', 'settings', 'login'], ['version']);
    if (Object.hasOwn(row, 'version')) harnessVersionFromValue(row.version, 'agent.harness-candidates');
    if (typeof row.name !== 'string' || row.name === '') fail('agent.harness-candidates name');
    if (row.found !== null && (typeof row.found !== 'string' || !row.found.startsWith('/'))) {
      fail('agent.harness-candidates found');
    }
    for (const key of ['transports', 'config_keys']) {
      if (!Array.isArray(row[key]) || row[key].some(value => typeof value !== 'string')) {
        fail(`agent.harness-candidates ${key}`);
      }
    }
    if (!Array.isArray(row.settings)) fail('agent.harness-candidates settings');
    for (const setting of row.settings) {
      fields(setting, ['name', 'default', 'choices']);
      if (typeof setting.name !== 'string' || typeof setting.default !== 'string' || !Array.isArray(setting.choices)) {
        fail('agent.harness-candidates setting');
      }
      for (const choice of setting.choices) {
        fields(choice, ['value', 'path']);
        if (typeof choice.value !== 'string' || (choice.path !== null && typeof choice.path !== 'string')) {
          fail('agent.harness-candidates choice');
        }
      }
    }
    harnessLoginsFromValue(row.login, 'agent.harness-candidates');
  });
  if (value.terminal !== 2n) fail('agent.harness-candidates terminal');
  if (value.anchor !== null) fail('agent.harness-candidates anchor');
  return value;
}

export const agentHarnesses = registeredQuery(QueryId.AgentHarnesses);
export function harnessPoolFromValue(pool, allowPolicyOmission = false) {
  const reject = allowPolicyOmission ? field => { throw new TypeError(`invalid observation value: ${field}`); } : fail;
  const policyRequired = !allowPolicyOmission || Object.hasOwn(pool ?? {}, 'policy');
  fields(pool, policyRequired ? ['policy', 'accounts'] : ['accounts'], reject);
  if ((policyRequired && !HarnessRotation.includes(pool.policy)) || !Array.isArray(pool.accounts)) reject('harness pool');
  for (const account of pool.accounts) {
    fields(account, ['id', 'home'], reject);
    if (typeof account.id !== 'string' || !account.id || typeof account.home !== 'string' || !account.home.startsWith('/')) reject('harness account');
  }
  return pool;
}
function agentHarnessItemFromValue(row) {
  fieldsWithOptional(row, ['name', 'program', 'saved', 'settings', 'saved_settings', 'pool', 'saved_pool', 'application', 'login', 'saved_login'], ['version']);
  if (Object.hasOwn(row, 'version')) harnessVersionFromValue(row.version, 'agent.harnesses');
  if (row.login !== null) harnessLoginsFromValue(row.login, 'agent.harnesses');
  if (row.saved_login !== null) harnessLoginsFromValue(row.saved_login, 'agent.harnesses saved');
  for (const column of ['pool', 'saved_pool']) {
    if (row[column] !== null) harnessPoolFromValue(row[column]);
  }
  for (const column of ['settings', 'saved_settings']) {
    const settings = row[column];
    if (!settings || typeof settings !== 'object' || Array.isArray(settings)
      || Object.values(settings).some(value => typeof value !== 'string')) fail(`agent.harnesses ${column}`);
  }
  if (typeof row.name !== 'string' || row.name === '') fail('agent.harnesses name');
  for (const column of ['program', 'saved']) {
    if (row[column] !== null && (typeof row[column] !== 'string' || !row[column].startsWith('/'))) {
      fail(`agent.harnesses ${column}`);
    }
  }
  if (row.application !== null) {
    const a = row.application;
    fields(a, ['state', 'reason', 'detail', 'request']);
    if (!['pending', 'applied', 'failed', 'unavailable'].includes(a.state)) fail('agent.harnesses application state');
    if (a.reason !== null && !(a.reason instanceof CircularUInt)) fail('agent.harnesses application reason');
    if (a.detail !== null) {
      fields(a.detail, ['code', 'slot']);
      if (typeof a.detail.code !== 'string' || a.detail.slot !== null) fail('agent.harnesses application detail');
    }
    if (a.request !== null) {
      fields(a.request, ['correlation', 'program', 'settings', 'pool']);
      if (!(a.request.correlation instanceof CircularUInt) || a.request.correlation.value > 0xffffffffn) fail('agent.harnesses application correlation');
      if (a.request.program !== null && typeof a.request.program !== 'string') fail('agent.harnesses application program');
      settingsFromValue(a.request.settings);
      if (a.request.pool !== null) harnessPoolFromValue(a.request.pool);
    }
  }
  if (row.program === null && row.saved === null && row.application === null) fail('agent.harnesses row without binding or application');
}
export function agentHarnessesPageFromValue(value) {
  recordQueryPageFromValue(value, agentHarnessItemFromValue);
  if (value.terminal !== 2n) fail('agent.harnesses terminal');
  if (!Array.isArray(value.anchor) || value.anchor.length !== value.items.length) fail('agent.harnesses anchor');
  value.anchor.forEach((row, index) => {
    agentHarnessItemFromValue(row);
    if (!sameValue(row, value.items[index])) fail('agent.harnesses anchor');
  });
  return value;
}

export const authoringActorAccess = registeredQuery(QueryId.AuthoringActorAccess, 'AuthoringSnapshot');
function productCapabilityArmName(table, tag, field) {
  const arm = table.find(row => BigInt(row.tag) === tag);
  if (!arm) fail(`authoring.actor-access ${field}`);
  return arm.name;
}
function productCapabilityDecisionFromValue(value) {
  if (!Array.isArray(value)) fail('authoring.actor-access decision');
  const kind = productCapabilityArmName(ProductCapabilityDecision, value[0], 'decision');
  switch (kind) {
    case 'Allowed':
      if (value.length !== 1) fail('authoring.actor-access decision');
      return { kind };
    case 'Denied':
      if (value.length !== 2 || typeof value[1] !== 'string' || value[1] === '') {
        fail('authoring.actor-access decision');
      }
      return { kind, reason: value[1] };
    default: fail('authoring.actor-access decision');
  }
}
function productCapabilitySubjectFromValue(value) {
  if (value === null) return null;
  if (!Array.isArray(value) || value.length !== 2) fail('authoring.actor-access subject');
  const kind = productCapabilityArmName(ProductCapabilitySubject, value[0], 'subject');
  switch (kind) {
    case 'AgentHarness':
      if (typeof value[1] !== 'string' || value[1] === '') fail('authoring.actor-access subject');
      return { kind, harness: value[1] };
    default: fail('authoring.actor-access subject');
  }
}
function actorAccessRequirementFromValue(row) {
  fields(row, ['capability', 'condition', 'authority', 'decision', 'subject', 'rule_index']);
  if (typeof row.capability !== 'string' || row.capability === '') fail('authoring.actor-access capability');
  if (!(row.rule_index instanceof CircularUInt)) fail('authoring.actor-access rule_index');
  return {
    capability: row.capability,
    condition: productCapabilityArmName(ProductCapabilityCondition, row.condition, 'condition'),
    authority: productCapabilityArmName(ProductCapabilityAuthority, row.authority, 'authority'),
    decision: productCapabilityDecisionFromValue(row.decision),
    subject: productCapabilitySubjectFromValue(row.subject),
    rule_index: row.rule_index,
  };
}
export function authoringActorAccessPageFromValue(value) {
  const items = [];
  let page;
  try {
    page = recordQueryPageFromValue(value, row => {
      fields(row, ['actor', 'requirements']);
      let actor;
      try { actor = declarationAddressFromValue(row.actor, 'actor', 'acceptedHistory'); }
      catch { fail('authoring.actor-access actor'); }
      if (!Array.isArray(row.requirements)) fail('authoring.actor-access requirements');
      items.push({ actor, requirements: row.requirements.map(actorAccessRequirementFromValue) });
    });
  } catch (error) {
    if (error instanceof TypeError && error.code !== undefined) throw error;
    fail('authoring.actor-access page');
  }
  if (page.terminal !== 2n) fail('authoring.actor-access terminal');
  try { currentAuthoringRevisionFromValue(page.anchor); }
  catch { fail('authoring.actor-access anchor'); }
  return { ...page, items };
}

export function setAgentHarnessAcceptedFromValue(value) {
  fields(value, ['at', 'changed']);
  if (value.at !== null) fail('SetAgentHarness at');
  if (typeof value.changed !== 'boolean') fail('SetAgentHarness changed');
  return value;
}

export function createPipelineAcceptedFromValue(value) {
  fields(value, ['project', 'at']);
  if (!(value.project instanceof Uint8Array) || value.project.length !== 32) fail('CreatePipeline project');
  if (!(value.at instanceof CircularUInt)) fail('CreatePipeline at');
  return value;
}

export function pipelineTransitionAcceptedFromValue(value) {
  fields(value, ['at']);
  if (!(value.at instanceof CircularUInt)) fail('pipeline transition at');
  return value;
}

function settingsFromValue(value, where = 'harness settings') {
  if (!value || typeof value !== 'object' || Array.isArray(value) || value instanceof Uint8Array
    || Object.values(value).some(item => typeof item !== 'string')) fail(where);
}
export const daemonHarnesses = registeredQuery(QueryId.DaemonHarnesses);
export function daemonHarnessesPageFromValue(value) {
  recordQueryPageFromValue(value, row => {
    fieldsWithOptional(row, ['name', 'saved', 'saved_settings', 'saved_pool', 'saved_login'], ['version']);
    if (Object.hasOwn(row, 'version')) harnessVersionFromValue(row.version, 'daemon.harnesses');
    if (typeof row.name !== 'string' || row.name === '') fail('daemon.harnesses name');
    harnessLoginsFromValue(row.saved_login, 'daemon.harnesses');
    if (typeof row.saved !== 'string' || !row.saved.startsWith('/')) fail('daemon.harnesses saved');
    settingsFromValue(row.saved_settings);
    if (row.saved_pool !== null) harnessPoolFromValue(row.saved_pool);
  });
  fields(value.anchor, ['harness_path']);
  if (value.anchor.harness_path !== null && typeof value.anchor.harness_path !== 'string') fail('daemon.harnesses harness_path');
  if (value.terminal !== 2n) fail('daemon.harnesses page');
  return value;
}

export const agentTerminals = registeredQuery(QueryId.AgentTerminals);
export function agentTerminalsPageFromValue(value) {
  recordQueryPageFromValue(value, row => {
    fields(row, ['name', 'program', 'settings', 'egress']);
    if (typeof row.name !== 'string') fail('agent.terminals name');
    if (typeof row.program !== 'string') fail('agent.terminals program');
    settingsFromValue(row.settings, 'agent.terminals settings');
    if (!Array.isArray(row.egress) || row.egress.some(item => typeof item !== 'string')) fail('agent.terminals egress');
  });
  if (value.terminal !== 2n || !sameValue(value.anchor, value.items)) fail('agent.terminals page');
  return value;
}
