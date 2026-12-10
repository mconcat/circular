import type { PipelineSession } from './owner-local-session.js';
import type { DeclarationContentCommand, AbsoluteAddressDomain, Result } from '@circular/protocol';
import type { ActorCatalogItem, ActorCreateAdmissionItem, authoringPortsResultFromValue } from '@circular/protocol/actor-query';
export declare function actorCatalog(session: PipelineSession): Promise<Result<{ readonly anchor: unknown; readonly items: readonly ActorCatalogItem[] }>>;
export declare function actorCreateAdmission(session: PipelineSession, actorType: string, config: unknown, authoredActor: unknown): Promise<Result<{ readonly anchor: unknown; readonly items: readonly ActorCreateAdmissionItem[] }>>;
export declare function actorCreateInputs(session: PipelineSession): Promise<Result<{ readonly anchor: readonly string[]; readonly items: readonly import('@circular/protocol').ActorCreateInputCatalogEntry[] }>>;
type PortsPage = Extract<ReturnType<typeof authoringPortsResultFromValue>, { status: 'accepted' }>['value'];
export declare function authoringActorPorts(session: PipelineSession, scope: unknown, declarationRevision?: bigint): Promise<Result<PortsPage>>;
/**
 * `authoring.edit-admission` checks one edit without committing or recording it. Pass `scope` as a
 * list of segments. The query omits the baseline. A refusal includes the query code and message and
 * may include the command index and location in `at`.
 */
export declare function authoringEditAdmission(session: PipelineSession, scope: unknown, commands: readonly DeclarationContentCommand<AbsoluteAddressDomain>[]): Promise<Result<PortsPage & { readonly anchor: null }>>;
