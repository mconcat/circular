import { unexpectedResult } from '../../protocol/src/internal/read-failure.js';
import { actorCatalogItemFromValue, actorCreateAdmissionItemFromValue, actorCreateAdmissionArgumentsValue,
  authoringPortsResultFromValue, authoringActorPortsArgumentsValue, actorQueryResultFromValue,
} from '@circular/protocol/actor-query';
import { authoringEditAdmissionArgumentsValue } from '../../protocol/src/internal/edit-admission.js';
import { decodeActorCreateInputs } from '@circular/protocol';

async function queryPayload(session, name, args) {
  const answer = await session.exchange('Query', 'Query', { name, args });
  if (answer?.kind?.verb !== 'QueryResult') throw unexpectedResult('authoring.query.unexpected-result');
  return answer.payload;
}
async function query(session, name, args, decode) {
  return actorQueryResultFromValue(await queryPayload(session, name, args), decode);
}
const catalogs = new WeakMap();
/** One catalog read per established session, including across host executions. */
export function actorCatalog(session) {
  if (!catalogs.has(session)) catalogs.set(session, query(session, 'actor.catalog', null, actorCatalogItemFromValue));
  return catalogs.get(session);
}
/** An accepted query carries the daemon's Accepted or Missing item. */
export function actorCreateAdmission(session, actorType, config, authoredActor) {
  return query(session, 'actor.create-admission', actorCreateAdmissionArgumentsValue(actorType, config, authoredActor), actorCreateAdmissionItemFromValue);
}
export async function actorCreateInputs(session) {
  const result = await query(session, 'actor.create-inputs', null, item => item);
  if (result.status === 'accepted') decodeActorCreateInputs(result.value.anchor, result.value.items);
  return result;
}
export async function authoringActorPorts(session, scope, declarationRevision) {
  return authoringPortsResultFromValue(await queryPayload(session, 'authoring.actor-ports', authoringActorPortsArgumentsValue(scope, declarationRevision)));
}
/**
 * `authoring.edit-admission` — judges one edit of `scope` without committing or recording it.
 * A Reader can ask without a baseline. A refusal carries the query code and message and may
 * identify the command index and location.
 */
export async function authoringEditAdmission(session, scope, commands) {
  return authoringPortsResultFromValue(await queryPayload(session, 'authoring.edit-admission', authoringEditAdmissionArgumentsValue(scope, commands)));
}
