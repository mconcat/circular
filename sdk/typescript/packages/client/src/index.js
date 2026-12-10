/** Established-session client for Circular's stable owner-local byte wire. */

export { establish } from "./owner-local-session.js";
export { OWNER_LOCAL_SOCKET_NAME, OWNER_LOCAL_RESOURCE_CEILINGS } from './connection-defaults.js';

/** Protocol-owned descriptor for reconstructing current authored state. */
export const authoringSnapshot = registeredQuery(QueryId.AuthoringSnapshot, 'AuthoringSnapshot');

/** Protocol-owned credit-controlled continuation stream after an authoring snapshot. */
export const authoringCommits = recordRegistrations['authoring-commits'].subscription;

export { actorCatalog, actorCreateAdmission, actorCreateInputs, authoringActorPorts, authoringEditAdmission } from "./authoring-adapter.js";

import { recordRegistrations } from '../../protocol/src/internal/record-values.js';
/** actor.events query (non-durable QueryId 21). */
export const actorEvents = recordRegistrations['actor.events'].query;
/** Last recorded emission per actor, within the answer's actor.events cut. */
export const actorLatestEmissions = recordRegistrations['actor.latest-emissions'].query;
export { actorLatestEmissionsPageFromValue } from '../../protocol/src/internal/record-values.js';
export const actorEventsSubscription = recordRegistrations['actor.events'].subscription;
/** records query (non-durable QueryId 22). */
export const records = recordRegistrations.records.query;
/** Credit subscription continuing the records query's last applied cursor. */
export const recordsSubscription = recordRegistrations.records.subscription;
/** Credit subscription asking every standing actor its inlet depths now — one frame per
 * row as each actor answers, `Complete` once every asked actor answered or ended. */
export const edgeDepths = recordRegistrations['edge.depths'].subscription;
export { edgeDepthsItemFromValue } from '../../protocol/src/internal/record-values.js';

export { pipelineHealthPageFromValue } from './pipeline-health.js';
export { recordsPageFromValue,
  actorEventsPageFromValue, runtimeApprovalsPageFromValue, runtimeApprovals,
  queryCatalogPageFromValue, queryCatalog,
  deadLettersPageFromValue, deadLetters, instanceTransitionsPageFromValue, instanceTransitions,
  agentHarnessCandidatesPageFromValue, agentHarnessCandidates,
  agentHarnessesPageFromValue, agentHarnesses,
  authoringActorAccessPageFromValue, authoringActorAccess,
  agentTerminalsPageFromValue, agentTerminals,
  daemonHealthPageFromValue, daemonHarnesses, daemonHarnessesPageFromValue,
  pipelineRoots, pipelineRootsSubscription, pipelineRootsPageFromValue,
} from '../../protocol/src/internal/observation-values.js';
import { daemonHealthRegistration, pipelineHealthRegistration } from '../../protocol/src/internal/record-values.js';
import { QueryId, registeredQuery, rejectionCode } from '../../protocol/src/internal/closed-tables.js';
export const daemonHealth = daemonHealthRegistration.query;
export const pipelineHealth = pipelineHealthRegistration.query;
export { decideApproval } from './approval.js';
export { setAgentHarness } from './harness.js';
export { setAgentTerminal } from './terminal.js';
export { createPipeline, renamePipeline, retirePipeline } from './pipeline.js';
export { edit } from './edit.js';
export { waitForAdoption } from './adoption.js';
export { actorEventParents } from './actor-event-parents.js';

/** Rejection numbers for declaration answers. */
export const reasons = Object.freeze({
  RevisionConflict: rejectionCode('RevisionConflict', 'Declaration'),
});

import { actorQueryResultFromValue } from '@circular/protocol/actor-query';
import { preprocessElementsFromValue } from '@circular/protocol';
import { declarationAddressFromValue } from '../../protocol/src/declaration-address.js';
import { unexpectedResult } from '../../protocol/src/internal/read-failure.js';
import { uint } from '../../protocol/src/value.js';
/** Read one recorded arrival's inlet outcomes with the replay input shape. */
export async function arrivalPreprocess(session, actor, index) {
  declarationAddressFromValue([1n, actor], 'actor', 'acceptedHistory');
  const args = { actor, index: uint(index) };
  const answer = await session.exchange('Query', 'Query', { name: 'arrival.preprocess', args });
  if (answer?.kind?.verb !== 'QueryResult') throw unexpectedResult('arrival.preprocess.unexpected-result');
  const result = actorQueryResultFromValue(answer.payload, preprocessElementsFromValue);
  if (result.status !== 'accepted') return result;
  if (result.value.anchor !== null || result.value.items.length !== 1) throw unexpectedResult('arrival.preprocess.invalid-result');
  return { status: 'accepted', value: result.value.items[0] };
}

/** Read the last passed arrival and the recorded arrival index on each declared inlet wire. */
export async function actorLatestReceived(session, actor) {
  const registration = recordRegistrations['actor.latest-received'];
  const { name } = registration.query;
  const answer = await session.exchange('Query', 'Query', { name, args: registration.args({ actor }) });
  if (answer?.kind?.verb !== 'QueryResult') throw unexpectedResult(`${name}.unexpected-result`);
  const result = actorQueryResultFromValue(answer.payload, registration.item);
  if (result.status !== 'accepted') return result;
  const { anchor, items } = result.value;
  if (anchor !== null || items.length !== 1) throw unexpectedResult(`${name}.invalid-result`);
  return { status: 'accepted', value: items[0] };
}
