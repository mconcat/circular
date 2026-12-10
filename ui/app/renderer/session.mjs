import { establish, OWNER_LOCAL_RESOURCE_CEILINGS, daemonHealth, daemonHealthPageFromValue, pipelineHealth,
  pipelineHealthPageFromValue, actorEvents,
  actorEventsPageFromValue, runtimeApprovals, runtimeApprovalsPageFromValue,
  queryCatalog, queryCatalogPageFromValue, deadLetters, deadLettersPageFromValue, instanceTransitions,
  instanceTransitionsPageFromValue, recordsSubscription, actorEventsSubscription,
  authoringCommits } from '@circular/client';
import { TIMELINE_BINS_QUERY, TIMELINE_AT_QUERY, timelineBinsArgsValue, timelineAtArgsValue, timelineBinsFromValue,
  timelineAtFromValue, lifecycleResultFromValue } from '@circular/protocol';
import { openSubscription } from '@circular/client/subscription';
import { sessionRoleValue, scopeIdentityValue } from '@circular/protocol/establishment';
import { authoringCommitArgumentsValue, authoringCommitFrameFromValue } from '@circular/protocol/authoring-query';
import { fault, readFirstPage, readCompleteAnswer, journalRows, queryPage, identity, actorKey } from './query.mjs';
import { inSpace } from './reasons.mjs';

const routes = new WeakMap();
function route(frames) {
  let takes = routes.get(frames);
  if (!takes) {
    takes = new Map();
    frames.onFrame((attachment, bytes) => takes.get(attachment)?.(bytes));
    routes.set(frames, takes);
  }
  return takes;
}

/**
 * The `{incoming, send, close}` transport `establish` takes, over the shell's frames bridge
 * (`preload.mjs` `circularFrames`: `send(attachment, bytes)`, `onFrame(handler)`, `close(attachment)`)
 * on one attachment — the one the shell's connection answer named. Its frames are that attachment's
 * alone, both ways. The shell hands `null` when that attachment's socket ended, or `{code}` when
 * reading failed. The incoming frames end or throw that code after all earlier bytes.
 */
export function framesTransport(frames, attachment) {
  const takes = route(frames), ready = [];
  let ended = false, failure, waiting = null;
  const take = bytes => {
    if (bytes === null || bytes?.code != null) {
      ended = true;
      failure ??= bytes?.code;
      if (takes.get(attachment) === take) takes.delete(attachment);
    } else ready.push(bytes);
    const resume = waiting;
    waiting = null;
    resume?.();
  };
  takes.set(attachment, take);
  return {
    incoming: {
      async *[Symbol.asyncIterator]() {
        for (;;) {
          while (ready.length) yield ready.shift();
          if (ended) {
            if (failure != null) throw fault(failure);
            return;
          }
          await new Promise(resolve => { waiting = resolve; });
        }
      },
    },
    async send(bytes) {
      const refused = await frames.send(attachment, bytes);
      if (refused?.code) throw fault(refused.code);
    },
    async close() {
      take(null);
      await frames.close(attachment);
    },
  };
}

export const canvasHello = target => ({ target, requestedRoles: target.kind === 'Daemon'
  ? [sessionRoleValue('Reader'), sessionRoleValue('Operator')]
  : [sessionRoleValue('Reader'), sessionRoleValue('Operator'), sessionRoleValue('Writer', scopeIdentityValue([]))] });

/** One session of this document over `attachment`, the one the shell's connection answer named, for `target`. */
export async function openSession(frames, attachment, { target, hello = canvasHello(target) } = {}) {
  const transport = framesTransport(frames, attachment);
  try {
    return await establish(transport, { hello, resourceCeilings: OWNER_LOCAL_RESOURCE_CEILINGS });
  } catch (error) {
    await transport.close().catch(() => {});
    throw error;
  }
}

const page = async (session, name, reader, lens) => {
  const value = await readFirstPage(session, name, null, undefined, undefined, lens);
  return reader(value);
};
const complete = async (session, name, reader, limit, lens) => {
  const value = await readCompleteAnswer(session, name, null, limit, lens);
  return reader(value);
};

export async function readSnapshot(session, scope, limit, upto, declarationRevision) {
  const selection = declarationRevision === undefined ? (upto === undefined ? [] : [upto]) : [upto, declarationRevision];
  const result = await session.authoringSnapshot(scope, limit, ...selection);
  if (result.status !== 'accepted') return result;
  return { status: 'accepted', value: { anchor: result.value.anchor, commands: result.value.commands, terminal: 'Complete' } };
}
export const readPipelineHealth = (session, lens) => page(session, pipelineHealth.name, pipelineHealthPageFromValue, lens);
export const readDaemonHealth = daemon => page(daemon, daemonHealth.name, daemonHealthPageFromValue);
export const readApprovalQueue = session => complete(session, runtimeApprovals.name, runtimeApprovalsPageFromValue, journalRows);
export const readDeadLetters = (session, limit, lens) => complete(session, deadLetters.name, deadLettersPageFromValue, limit, lens);
export const readInstanceTransitions = (session, limit, lens) => complete(session, instanceTransitions.name, instanceTransitionsPageFromValue, limit, lens);
export const readQueryCatalog = session => page(session, queryCatalog.name, queryCatalogPageFromValue);

export async function readActorEvents(session, limit = journalRows, since) {
  const events = actorEventsPageFromValue(await readFirstPage(session, actorEvents.name, null, limit, since));
  if (Array.isArray(events.terminal) && events.terminal[0] === 3n) throw fault(inSpace('Query', events.terminal[1]));
  return events;
}
export async function readActorEventState(session, actor, cut, fold, initial, lens) {
  cut ??= (await readFirstPage(session, actorEvents.name, null, 1, undefined, lens)).cut;
  const since = cut && { ...cut, components: cut.components.map(c => actorKey(c.actor) === actor ? { ...c, index: 0n } : c) };
  const stream = session.hold(actorEvents.name);
  let state = initial, cursor, anchor;
  try {
    for (;;) {
      await stream.send('Query', 'Query', { name: actorEvents.name, args: null,
        ...(since ? { since } : {}), ...(lens ? { lens: BigInt(lens.correlation) } : {}),
        page: { limit: BigInt(journalRows), ...(cursor === undefined ? {} : { cursor }) } });
      const page = queryPage(await stream.next(), false);
      anchor ??= identity(page.anchor);
      if (identity(page.anchor) !== anchor) throw fault('QUERY_PAGE_INVALID');
      const decoded = actorEventsPageFromValue(page);
      state = fold(state, decoded.items.filter(row => row.actor && actorKey(row.actor) === actor));
      if (page.terminal === 2n) return state;
      if (Array.isArray(page.terminal) && page.terminal[0] === 3n) throw fault(inSpace('Query', page.terminal[1]));
      if (!Array.isArray(page.terminal) || page.terminal[0] !== 1n) throw fault('QUERY_PAGE_INVALID');
      cursor = page.terminal[1];
    }
  } finally { stream.release(); }
}
export async function readTimelineBins(session, args) {
  const page = await readFirstPage(session, TIMELINE_BINS_QUERY, timelineBinsArgsValue(args));
  return timelineBinsFromValue(page.anchor);
}
export async function readTimelineAt(session, atMs) {
  const page = await readFirstPage(session, TIMELINE_AT_QUERY, timelineAtArgsValue({ at_ms: atMs }));
  return timelineAtFromValue(page.anchor);
}

export const transitionAnswer = answer => answer[0] === 1n ? true
  : { refusal: { ...answer[1], code: inSpace('LedgerTransition', answer[1].code) } };

export async function exchangeLifecycle(session, verb, request) {
  const answer = await session.exchange('Lifecycle', verb, request);
  const result = lifecycleResultFromValue(answer.payload);
  if (result.status !== 'accepted') return { refusal: { ...result.diagnostics[0], code: inSpace('Lifecycle', result.diagnostics[0].code) } };
  return { accepted: result.value.kind };
}

export function openRecords(session, scope, initialCredit, target = recordsSubscription.name, lens, live) {
  return openSubscription(session, { target, initialCredit,
    args: target === actorEventsSubscription.name ? null : { scope: scopeIdentityValue(scope),
      ...(live === undefined ? {} : { live }) },
    ...(lens === undefined ? {} : { lens }) });
}
export async function openCommits(session, anchor, after, initialCredit) {
  const subscription = await openSubscription(session, { target: authoringCommits.name,
    args: authoringCommitArgumentsValue(anchor.scope, { cursor: after, project: anchor.project }), initialCredit });
  return {
    get ack() { return subscription.ack; },
    get ended() { return subscription.ended; },
    credit: frames => subscription.credit(frames),
    async receive(...wait) {
      const frame = await subscription.receive(...wait);
      return frame && frame.arm !== 'RetentionComplete' ? { ...frame, payload: authoringCommitFrameFromValue(frame.payload) } : frame;
    },
    close: () => subscription.close(),
    release: () => subscription.release(),
  };
}
