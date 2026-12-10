import { unexpectedResult } from '../../../protocol/src/internal/read-failure.js';

export async function exchangeLedgerTransition(session, verb, body, readAccepted) {
  const answer = await session.exchange('LedgerTransition', verb, body);
  if (answer?.kind?.partition !== 'LedgerTransition' || answer.kind.verb !== 'TransitionResult') {
    throw unexpectedResult('expected LedgerTransition.TransitionResult');
  }
  const result = answer.payload;
  if (!Array.isArray(result) || result.length !== 2) throw unexpectedResult('invalid TransitionResult');
  if (result[0] === 1n) {
    readAccepted(result[1]);
    return result;
  }
  if (result[0] !== 2n) throw unexpectedResult('unknown TransitionResult arm');
  const rejected = result[1];
  if (!rejected || typeof rejected.code !== 'bigint' || rejected.code < 0n
    || rejected.code > 0xffffffffn || typeof rejected.message !== 'string'
    || (Object.hasOwn(rejected, 'hint') && typeof rejected.hint !== 'string')
    || Object.keys(rejected).some(key => !['code', 'message', 'hint', 'at'].includes(key))) {
    throw unexpectedResult(`invalid ${verb} rejection`);
  }
  return result;
}
