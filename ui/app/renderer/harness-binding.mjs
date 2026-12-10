import { authoringSnapshotArgumentsValue } from '@circular/protocol/authoring-query';
import { CircularUInt, sameValue } from '@circular/protocol';
import { agentHarnessCandidates, agentHarnessCandidatesPageFromValue, agentHarnesses, agentHarnessesPageFromValue,
  authoringActorAccess, authoringActorAccessPageFromValue } from '@circular/client';
import { readFirstPage } from './query.mjs';
import { readFailureCode } from './reasons.mjs';
import { accessByKey } from './inspect-tab.mjs';

export const boundProgram = row => row.saved ?? row.program;

export async function readHarnesses(session) {
  const page = await readFirstPage(session, agentHarnesses.name);
  return agentHarnessesPageFromValue(page).items
    .filter(row => boundProgram(row) != null)
    .map(row => ({ name: row.name, program: boundProgram(row), saved: row.saved, savedSettings: row.saved_settings,
      savedPool: row.saved_pool, held: row.program, application: row.application, version: row.version }));
}

const needsOf = item => (item?.requirements ?? [])
  .filter(r => r.capability === 'agent_harness' && r.subject?.kind === 'AgentHarness')
  .map(r => ({ name: r.subject.harness, allowed: r.decision.kind === 'Allowed' }));

export function harnessNeeds(page, node) {
  return needsOf(accessByKey(page).get(node.id));
}

export const readAccess = sdk => readFirstPage(sdk, authoringActorAccess.name, authoringSnapshotArgumentsValue([]))
  .then(authoringActorAccessPageFromValue);
export const readCandidates = daemon => readFirstPage(daemon, agentHarnessCandidates.name)
  .then(page => agentHarnessCandidatesPageFromValue(page).items);
export function forgetReading() { checked = undefined; }

export const LOGIN_BUDGET_MS = 5000;
const loginArgs = () => ({ login: { budget_ms: new CircularUInt(BigInt(LOGIN_BUDGET_MS)) } });
let checked;
export function loginReading({ pipeline: sdk, daemon }) {
  if (checked && checked.sdk === sdk && checked.daemon === daemon) return checked;
  const next = { sdk, daemon };
  const read = (session, name, decode) => readFirstPage(session, name, loginArgs(), undefined, undefined, undefined, LOGIN_BUDGET_MS + 5000)
    .then(page => ({ rows: decode(page).items })).catch(error => ({ error: readFailureCode(error) }));
  next.done = Promise.all([
    read(daemon, agentHarnessCandidates.name, agentHarnessCandidatesPageFromValue).then(value => next.candidatesValue = value),
    read(sdk, agentHarnesses.name, agentHarnessesPageFromValue).then(value => next.boundValue = value),
  ]).then(() => next);
  checked = next;
  return next;
}
export function loginRows(login, name, { binding, found }) {
  if (binding) {
    const row = login.boundValue?.rows?.find(r => r.name === name);
    if (!row) return [];
    if (binding.saved !== null) {
      const matches = row.saved === binding.saved && sameValue(row.saved_settings, binding.savedSettings)
        && sameValue(row.saved_pool, binding.savedPool);
      return matches ? row.saved_login ?? [] : [];
    }
    return row.program === binding.program ? row.login ?? [] : [];
  }
  if (!found) return [];
  const row = login.candidatesValue?.rows?.find(r => r.name === name);
  return row?.found === found ? row.login : [];
}

export function versionOf(login, foundRows, name, { binding, found }) {
  if (binding) {
    const row = login?.boundValue?.rows?.find(r => r.name === name);
    if (row && (binding.saved !== null ? row.saved === binding.saved : row.program === binding.program) && row.version) {
      return row.version;
    }
    return binding.version ?? null;
  }
  if (!found) return null;
  const row = login?.candidatesValue?.rows?.find(r => r.name === name);
  if (row?.found === found && row.version) return row.version;
  return foundRows?.find(r => r.name === name && r.found === found)?.version ?? null;
}
