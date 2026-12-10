import { sameValue } from '@circular/protocol';
import { key, joined } from './scene.mjs';
import { foldEdit, foldChangeCursors } from './fold.mjs';
import { LENS, keysOf } from './verbs.mjs';
import { accepted, credited } from './records.mjs';
import { openCommits } from './session.mjs';
import { inSpace, readFailureCode } from './reasons.mjs';

export async function readCommit(session, anchor, cursor) {
  let subscription;
  try {
    subscription = await openCommits(session, anchor, cursor - 1n, 1n);
    accepted(subscription.ack);
    for (;;) {
      const frame = await subscription.receive();
      if (subscription.ended || !frame) return undefined;
      if (frame.arm === 'RetentionComplete') continue;
      return frame.payload.metadata.cursor === cursor ? frame.payload : undefined;
    }
  } catch { return undefined; }
  finally { subscription?.release(); }
}

export function followCommits(session, anchor, after, onCommit, onStatus, onObserving, onReset, { catchUpTo = after } = {}) {
  let stopping = false, observing = false, subscription;
  const release = () => { subscription?.release(); subscription = undefined; };
  const done = (async () => {
    let reset;
    do {
      reset = false;
      try {
        subscription = await openCommits(session, anchor, after, catchUpTo > after ? catchUpTo - after : 1n);
        if (stopping) break;
        accepted(subscription.ack);
        observing = true;
        onObserving?.();
        while (!stopping) {
          const receiving = subscription;
          const result = { frame: await receiving.receive(), ended: receiving.ended };
          if (stopping) break;
          if (result.ended) {
            observing = false;
            if (result.ended.reason === 'ResetRequired') {
              const bytes = result.ended.argument;
              if (!(bytes instanceof Uint8Array) || bytes.length !== 8) throw {code:'ENDING_SHAPE'};
              const floor = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getBigUint64(0);
              if (await onReset?.(floor) !== false) {
                after = floor - 1n;
                reset = true;
                break;
              }
            }
            if (!stopping) onStatus(inSpace('Subscription', result.ended.code), 'SubscriptionEnded');
            break;
          }
          if (!result.frame || result.frame.arm === 'RetentionComplete') continue;
          await onCommit(result.frame.payload);
          if (!stopping && result.frame.payload.metadata.cursor >= catchUpTo) await credited(subscription, 1n);
        }
      } catch (error) {
        observing = false;
        if (!stopping) onStatus(readFailureCode(error));
      } finally {
        observing = false;
        release();
      }
    } while (reset && !stopping);
  })();
  return { done, get observing() { return observing; },
    stop() { stopping = true; observing = false; release(); return done; } };
}

export const revisionShort = revision => revision?.kind === 'At'
  ? Array.from(revision.revision.slice(0, 6), b => b.toString(16).padStart(2, '0')).join('')
  : revision?.kind;

export function applyCommit(graph, commit, { own = false, declarations = true } = {}) {
  graph = {...graph, changeCursors:foldChangeCursors(graph.changeCursors, commit)};
  if (!declarations) return {graph, changed:false, replaced:[]};
  const before = scope => [...commit.metadata.revisions].find(([s]) => key(s) === key(scope))?.[1]?.authoringBefore;
  const declared = foldEdit(graph.declared, commit);
  const replaced = own ? [] : commit.edit.commands.flatMap(keysOf)
    .filter(([kind, actor, value]) => {
      if (kind !== 'actor' || value === undefined) return false;
      const held = LENS.actor.view(graph.declared, actor);
      return held !== undefined && !sameValue(held, LENS.actor.view(declared, actor));
    })
    .map(([, actor]) => ({ actor, before: before(actor.scope) }));
  const changed = declared !== graph.declared;
  const transition = [...commit.metadata.revisions].find(([scope]) => key(scope) === key(graph.anchor.scope))?.[1];
  const anchor = { ...graph.anchor, cursor: commit.metadata.cursor,
    environment: commit.metadata.afterEnvironment,
    ...(transition ? { authoringRevision: transition.authoringAfter } : {}) };
  return { graph: changed ? joined({ ...graph, anchor, declared }) : { ...graph, anchor }, changed, replaced };
}
