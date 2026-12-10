import { readFailureCode } from '../renderer/reasons.mjs';
import { attachmentIssuer, frameRelay } from './frames.mjs';

/**
 * `deliver(attachment, bytes)` is handed each frame and end, as frameRelay hands them. `open(start)` is the
 * host's transport for its state: through the public daemon start (`start`), or attach-only. One `issue`
 * numbers both relays' attachments, so a frame's attachment names its socket; a host serving several
 * documents passes one issuer to all of them.
 */
export function documentSockets({ deliver, open, issue = attachmentIssuer() }) {
  const owner = frameRelay(deliver, issue), rootOwner = frameRelay(deliver, issue);
  const relayOf = attachment => rootOwner.attachment === attachment ? rootOwner : owner;
  let evidence;
  return {
    get attached() { return owner.attached; },
    async attach(start) {
      evidence = undefined;
      try { await owner.attach(() => open(start)); return undefined; }
      catch (error) { evidence = error.evidence; return readFailureCode(error); }
    },
    async connection() {
      const answer = await owner.connection();
      return answer.connection !== 'connected' && evidence ? { ...answer, evidence } : answer;
    },
    async pipeline() {
      await rootOwner.attach(() => open(false)).catch(() => {});
      return rootOwner.connection();
    },
    send: (attachment, bytes) => relayOf(attachment).send(attachment, bytes),
    close: attachment => relayOf(attachment).close(attachment),
    endPipeline: () => rootOwner.end().catch(error => console.error('frames-end', readFailureCode(error))),
    end: () => Promise.all([rootOwner.end(), owner.end()].map(ending => ending.catch(error => console.error('session-end', readFailureCode(error))))),
  };
}
