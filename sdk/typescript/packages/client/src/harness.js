import { exchangeLedgerTransition } from './internal/ledger-transition.js';
import { CircularUInt } from '@circular/protocol';
import { setAgentHarnessAcceptedFromValue, harnessPoolFromValue } from '../../protocol/src/internal/observation-values.js';

function harnessPayload(request) {
  if (request && Object.hasOwn(request, 'harnessPath')) {
    const path = request.harnessPath;
    if (Object.keys(request).length !== 1 || !path || !Object.hasOwn(path, 'budgetMs')
      || Object.keys(path).length !== 1
      || !(typeof path.budgetMs === 'bigint' || Number.isSafeInteger(path.budgetMs)) || path.budgetMs <= 0) {
      throw new TypeError('invalid SetAgentHarness harnessPath');
    }
    return { harness_path: { budget_ms: new CircularUInt(BigInt(path.budgetMs)) } };
  }
  if (!request || typeof request !== 'object' || Object.keys(request).some(key => !['name', 'program', 'settings', 'pool'].includes(key))
    || typeof request.name !== 'string' || request.name === ''
    || !Object.hasOwn(request, 'program') || (request.program !== null && typeof request.program !== 'string')) {
    throw new TypeError('invalid SetAgentHarness request');
  }
  if (Object.hasOwn(request, 'settings') && (request.program === null || request.settings === null
    || typeof request.settings !== 'object' || Array.isArray(request.settings)
    || Object.values(request.settings).some(value => typeof value !== 'string'))) {
    throw new TypeError('invalid SetAgentHarness settings');
  }
  if (Object.hasOwn(request, 'pool')) {
    if (request.program === null) throw new TypeError('pool requires program');
    harnessPoolFromValue(request.pool, true);
  }
  return {
    name: request.name,
    program: request.program,
    ...(Object.hasOwn(request, "pool") ? { pool: request.pool } : {}),
    ...(Object.hasOwn(request, "settings") ? { settings: request.settings } : {}),
  };
}

export async function setAgentHarness(session, request) {
  return exchangeLedgerTransition(session, 'SetAgentHarness', harnessPayload(request), setAgentHarnessAcceptedFromValue);
}
