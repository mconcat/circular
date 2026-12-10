import { RESULT_UNEXPECTED } from '../../protocol/src/internal/read-failure.js';
import { declarationPayloadValue, declarationResultFromValue } from '@circular/protocol/declaration';
import { ValueBetaError } from '../../protocol/src/value.js';
import { WireError } from '../../protocol/src/wire.js';
import { CorrelationPoolError } from './correlation.js';

const REQUEST_KEYS = ['scope', 'commitId', 'expectedRevision', 'expectedEnvironment', 'commands'];

function checked(request) {
  if (!request || typeof request !== 'object' || Array.isArray(request)
    || Object.keys(request).some(key => !REQUEST_KEYS.includes(key))
    || !Array.isArray(request.scope) || !(request.commitId instanceof Uint8Array)
    || !request.expectedEnvironment || typeof request.expectedEnvironment !== 'object'
    || !Array.isArray(request.commands)) {
    throw new TypeError('invalid Edit request');
  }
  if (request.commands.some(command => !command || typeof command !== 'object' || typeof command.kind !== 'string')) {
    throw new TypeError('invalid Edit commands');
  }
  return request;
}

/** An error the request was refused with before it left this side: the codecs' and the slot pool's. */
const refusedBeforeSending = error => error instanceof TypeError || error instanceof ValueBetaError
  || error instanceof WireError || error instanceof CorrelationPoolError;

/**
 * Sends the Edit once: `{ answer }` is the envelope that answered it, `{ refused }` the refusal that
 * kept it on this side, and `{ lost }` the error that lost its answer.
 */
async function send(session, body) {
  try { return { answer: await session.exchange('Declaration', 'Edit', body) }; }
  catch (error) { return refusedBeforeSending(error) ? { refused: error } : { lost: error }; }
}

/** The cause's own text, with its code once (a SessionError message already starts with it). */
function reasonOf(cause) {
  const message = String(cause?.message ?? cause);
  return cause?.code && !message.startsWith(`${cause.code}:`) ? `${cause.code}: ${message}` : message;
}

/** The answering envelope read as the Edit's result: `{ result }`, or `{ unreadable }` saying why it is not one. */
function read(answer) {
  if (answer?.kind?.verb !== 'CommandResult') return { unreadable: `${RESULT_UNEXPECTED}: Edit was answered with ${String(answer?.kind?.verb)}` };
  try { return { result: declarationResultFromValue(answer.payload, 'Edit') }; }
  catch (error) { return { unreadable: `${RESULT_UNEXPECTED}: could not decode the CommandResult for Edit (${reasonOf(error)})` }; }
}

/**
 * What a lost answer says of its send. The request timer runs only once the Edit has been handed to
 * the transport; any other loss (the session ended, its transport failed) may have come before the
 * Edit left.
 */
const lostAnswer = lost => lost?.code === 'REQUEST_TIMED_OUT'
  ? `was sent but its answer did not arrive (${reasonOf(lost)})`
  : `received no answer (${reasonOf(lost)}), and the SDK cannot tell whether it was sent`;

const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');

/**
 * The answer to an edit whose outcome this side could not read. `fact` says what became of its sends.
 * The daemon remembers only an accepted key, so a refusal whose answer was lost, or could not be read,
 * is judged again when the key is resent: an unknown edit may have been refused as well as committed.
 */
function unknown(commitId, fact) {
  return Object.freeze({
    status: 'unknown',
    commitId,
    diagnostics: Object.freeze([Object.freeze({
      code: 0,
      message: fact
        + 'The SDK cannot tell whether the edit was committed or refused. '
        + `Before sending it again, look for CommitId ${hex(commitId)} in the authoring-commits feed, `
        + 'or read the authoring snapshot. Its revision changes when the edit is committed.',
      hint: null,
      at: null,
    })]),
  });
}

/**
 * Sends one edit of the authored state under `request.scope` as one `Edit` message and returns the
 * daemon's answer.
 *
 * The answer is a value: `accepted` carries the commit metadata, and a refusal is the daemon's
 * `Rejected`, each diagnostic's `at` spelled `{command?, at?}` — `command` is the refused command's
 * index in `request.commands`, `at` the place the daemon named.
 *
 * When the answer is lost, the same body is sent once more under the same `commitId`: after the
 * request timer, on the same session; after any other loss (the session ended, its transport failed),
 * on the session `options.openSession()` opens. The daemon answers a key it has already committed with
 * that commit's first answer, before it applies anything or compares the precondition.
 * Resending a rejected edit with the same body and `commitId` returns the same rejection.
 * Reusing a `commitId` with different content is rejected with code 43 (`IdempotencyConflict`). The answer is
 * `unknown` when that one resend brings no readable answer either — its answer is lost too, it is
 * refused on this side before it leaves, or there is no session to send it on — and when an answer
 * arrives that is not the Edit's `CommandResult`; it is not resent then. Its one diagnostic says which.
 * `edit` neither opens nor closes a session it was given; a session `openSession` opened belongs to
 * whoever gave that function.
 *
 * Without `expectedRevision` the edit carries no precondition. A malformed request, or a value the codec
 * or the slot pool refuses, throws before anything is sent.
 * To wait for adoption, call `waitForAdoption(session, result.value.metadata)` with the accepted result.
 */
export async function edit(session, request, options = {}) {
  const { scope, commitId, expectedRevision, expectedEnvironment, commands } = checked(request);
  const body = declarationPayloadValue({
    kind: 'Edit', scope, commitId, expectedEnvironment, commands,
    ...(expectedRevision === undefined ? {} : { expectedRevision }),
  });
  const first = await send(session, body);
  if ('refused' in first) throw first.refused;
  if ('answer' in first) {
    const answer = read(first.answer);
    return 'result' in answer ? answer.result
      : unknown(commitId, `Edit was sent, but the SDK could not read the answer (${answer.unreadable}). It did not resend the edit. `);
  }
  const lost = `Edit ${lostAnswer(first.lost)}; `;
  let again = session;
  if (first.lost?.code !== 'REQUEST_TIMED_OUT') {
    try { again = await options.openSession?.() ?? null; }
    catch (error) { return unknown(commitId, `${lost}the SDK could not open a session to resend the edit (${reasonOf(error)}). `); }
  }
  if (again === null) return unknown(commitId, `${lost}no session was available to resend the edit. `);
  const second = await send(again, body);
  if ('refused' in second) {
    return unknown(commitId, `${lost}the retry with the same CommitId was refused before it was sent (${reasonOf(second.refused)}). `);
  }
  if ('lost' in second) return unknown(commitId, `${lost}on retry with the same CommitId, the edit ${lostAnswer(second.lost)}. `);
  const answer = read(second.answer);
  return 'result' in answer ? answer.result
    : unknown(commitId, `${lost}the SDK resent the edit with the same CommitId but could not read the answer (${answer.unreadable}). `);
}
