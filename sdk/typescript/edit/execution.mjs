/** Execute or judge a program through the installed SDK host and a daemon session. */
import { randomBytes } from 'node:crypto';
import { createCodeExecutionHost, semanticPrepass } from '@circular/authoring';
import { establish, waitForAdoption, OWNER_LOCAL_RESOURCE_CEILINGS as ceilings } from '@circular/client';
import { pipelineTarget } from '../cli/common.mjs';
import { connectOwnerLocal } from '@circular/client/owner-local';
import { refusal } from './program.mjs';
import { acceptedSnapshot } from './current.mjs';

export async function openAuthoringSession(state, pipeline) {
  const transport = await connectOwnerLocal({ root: state, socketName: 'daemon.sock' });
  try { return await establish(transport, { hello: { target: pipelineTarget(pipeline), requestedRoles: [1n, 4n, [2n, []]] }, resourceCeilings: ceilings, requestTimeoutMs: Infinity }); }
  catch (error) { await transport.close(); throw error; }
}

function fencedBy(program, result) {
  const snapshot = acceptedSnapshot(result);
  const prepared = semanticPrepass(program);
  if (prepared.status !== 'complete') throw refusal(prepared.diagnostics);
  return {
    prepared: prepared.value,
    fence: {
      targetScope: [],
      expectedRevision: snapshot.anchor.authoringRevision,
      expectedEnvironment: snapshot.anchor.environment,
      currentSnapshot: snapshot,
    },
  };
}

const EMPTY_EDIT = Symbol('EMPTY_EDIT');

function guardEmptyEdit(session, onEmpty) {
  return new Proxy({}, {
    get(_dummy, prop) {
      if (prop === 'exchange') {
        return (partition, verb, body) => {
          if (partition === 'Declaration' && verb === 'Edit'
            && Array.isArray(body?.commands) && body.commands.length === 0) {
            onEmpty();
            throw Object.assign(new TypeError('EMPTY_EDIT'), { [EMPTY_EDIT]: true });
          }
          return session.exchange(partition, verb, body);
        };
      }
      if (prop === 'edit' && typeof session.edit === 'function') {
        return request => {
          if (Array.isArray(request?.commands) && request.commands.length === 0) {
            onEmpty();
            throw Object.assign(new TypeError('EMPTY_EDIT'), { [EMPTY_EDIT]: true });
          }
          return session.edit(request);
        };
      }
      const value = Reflect.get(session, prop, session);
      return typeof value === 'function' ? value.bind(session) : value;
    },
    has(_dummy, prop) {
      return prop in session;
    },
  });
}

/**
 * Executes one program as one edit fenced by `snapshot` and waits for its adoption.
 *
 * `openSession`, when given, is the hand `edit` uses for its one resend after the session ended with
 * the edit's answer lost. The session it opened last is the one the edit was answered on: adoption is
 * awaited there, and the result carries the session the edit ended on as `session`. Whoever gave
 * `openSession` closes what it opened. Without it the result is the host's, with adoption added.
 */
export async function executeProgram(session, program, snapshot, { openSession, skipEmpty = false } = {}) {
  const { prepared, fence } = fencedBy(program, snapshot);
  let last = session, skippedEmpty = false;
  const reopen = openSession && (async () => (last = await openSession()));
  const hostSession = skipEmpty ? guardEmptyEdit(session, () => { skippedEmpty = true; }) : session;
  const result = await createCodeExecutionHost({ session: hostSession, ...(reopen ? { openSession: reopen } : {}) }).execute(prepared, {
    ...fence, commitId: randomBytes(16),
  });
  if (skippedEmpty) return { status: 'unchanged' };
  const answered = reopen ? { session: last } : {};
  if (result.status !== 'committed') return { ...result, ...answered };
  return { ...result, ...answered, adoption: await waitForAdoption(last, result.commit) };
}

/**
 * Judges one program the way `executeProgram` would commit it, and records nothing: the host lowers it
 * the same way and the daemon judges its commands with `authoring.edit-admission`. The result is the
 * host's `admitted` or `rejected`.
 */
export async function judgeProgram(session, program, snapshot) {
  const { prepared, fence } = fencedBy(program, snapshot);
  return createCodeExecutionHost({ session }).judge(prepared, fence);
}
