import { exchangeLedgerTransition } from './internal/ledger-transition.js';
import { unexpectedResult } from '../../protocol/src/internal/read-failure.js';
import { rejectionCode } from '../../protocol/src/internal/closed-tables.js';
import {
  createPipelineAcceptedFromValue,
  pipelineTransitionAcceptedFromValue,
} from '../../protocol/src/internal/observation-values.js';

const SITE = /^[0-9a-f]{64}$/;

export async function createPipeline(session) {
  const result = await exchangeLedgerTransition(session, 'CreatePipeline', null, createPipelineAcceptedFromValue);
  if (result[0] === 1n) return result;
  const rejected = result[1];
  if (rejected.code === BigInt(rejectionCode('CreationOutcomeUnknown', 'LedgerTransition'))) {
    if (typeof rejected.at !== 'string' || !SITE.test(rejected.at)) {
      throw unexpectedResult('CreatePipeline reported an unknown outcome without a valid site');
    }
    return Object.freeze({ status: 'unknown', code: rejected.code, site: rejected.at, message: rejected.message });
  }
  return result;
}

export async function renamePipeline(session, name) {
  if (name !== null && typeof name !== 'string') throw new TypeError('invalid pipeline name');
  return exchangeLedgerTransition(session, 'RenamePipeline', { name }, pipelineTransitionAcceptedFromValue);
}

export async function retirePipeline(session) {
  return exchangeLedgerTransition(session, 'RetirePipeline', null, pipelineTransitionAcceptedFromValue);
}
