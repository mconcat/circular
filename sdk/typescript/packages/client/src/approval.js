import { exchangeLedgerTransition } from './internal/ledger-transition.js';
import { unexpectedResult } from '../../protocol/src/internal/read-failure.js';
import { encodeValueBeta } from '../../protocol/src/value.js';
import { approvalDecisionReceiptFromValue } from '../../protocol/src/internal/observation-values.js';
import { sameBytes } from '../../protocol/src/internal/value-equal.js';
import { OWNER_LOCAL_RESOURCE_CEILINGS } from './connection-defaults.js';

export async function decideApproval(session, request) {
  if (!request || Object.keys(request).some(key => !['item', 'project', 'decision'].includes(key))
    || !['Approve', 'Deny'].includes(request.decision)
    || !Array.isArray(request.item) || request.item.length !== 4
    || !(request.project instanceof Uint8Array) || request.project.length !== 32) throw new TypeError('invalid ApprovalDecide request');
  const { decision } = request;
  const itemBytes = encodeValueBeta(request.item, OWNER_LOCAL_RESOURCE_CEILINGS);
  const sameItem = value => sameBytes(encodeValueBeta(value, OWNER_LOCAL_RESOURCE_CEILINGS), itemBytes);
  return exchangeLedgerTransition(session, 'ApprovalDecide', {
    item: request.item,
    project: request.project,
    decision: decision === 'Approve' ? 1n : 2n,
  }, accepted => {
    const receipt = approvalDecisionReceiptFromValue(accepted);
    if (!sameItem(receipt.item)
      || (decision === 'Approve' ? !Array.isArray(receipt.outcome)
        || !sameItem(receipt.outcome[1]) : receipt.outcome !== 2n)) {
      throw unexpectedResult('approval receipt does not match request');
    }
  });
}
