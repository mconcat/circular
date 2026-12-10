import { rejectionCode } from '../../protocol/src/internal/closed-tables.js';
import { openSubscription } from './subscription.js';

const OUTCOMES = new Set(['ActivationOutcome', 'RevisionAdoptionOutcome', 'RecoveryOutcome']);

/** Reads the first runtime outcome at or after the revision in the accepted edit's metadata. */
export async function waitForAdoption(session, commit) {
  let subscription;
  const closed = (code, reason) => {
    code = typeof code === 'bigint' ? Number(code) : code;
    if (code === rejectionCode('ArrivalRecorderStopped', 'Subscription') || code === rejectionCode('PipelineUnavailable', 'Subscription')) {
      return { status: 'failed', revision: commit.cursor, code };
    }
    return { status: 'closed', revision: commit.cursor, code, reason };
  };
  try {
    subscription = await openSubscription(session, {
      target: 'records', args: { scope: [], since: commit.recordsCursor }, initialCredit: 1,
    });
    if (subscription.ack !== 1n) {
      const rejection = subscription.ack[1];
      return closed(rejection.code, rejection.message);
    }
    for (;;) {
      const frame = await subscription.receive(Infinity);
      if (frame === null) {
        return closed(subscription.ended?.code ?? 'SUBSCRIPTION_UNANSWERED',
          subscription.ended?.reason ?? 'records subscription ended without an outcome');
      }
      const system = frame.payload?.system;
      if (OUTCOMES.has(system?.kind) && system.revision.value >= commit.cursor) {
        return { status: system.code === null ? 'adopted' : 'failed', revision: system.revision.value, code: system.code };
      }
      const answer = await subscription.credit(1);
      if (Array.isArray(answer) && answer[0] === 2n) {
        return closed(answer[1].code, answer[1].message);
      }
    }
  } catch (error) {
    return closed(error.code ?? 'ADOPTION_SUBSCRIPTION_FAILED', error.message);
  } finally {
    subscription?.release();
  }
}
