/** Type-only export of the runtime UInt wrapper used in PortFlow type hints. */
export type { CircularUInt } from "./value.js";
import type { ActorCreateInputPath, ActorCreateInputState, Result, CircularValue, PortFlowAvailability } from './index.js';
/** Preserves the field names and values from the daemon’s catalog row. */
export interface ActorCatalogItem {
  readonly actor_type: string;
  readonly label: string;
  readonly description: string;
  readonly presentation_role: readonly CircularValue[];
  /**
   * Opaque view defaults for this actor type, or null if none are declared. Resolve them with
   * `resolveViewConfig` from `@circular/core`.
   */
  readonly view_config: CircularValue;
  readonly source: boolean;
  /** Present when writes to the boundary reach its primary outlet inside the scope. */
  readonly writable_boundary?: true;
  readonly config_schema: ActorCreateInputState;
  readonly creatable: boolean;
  readonly template_config: CircularValue;
  readonly in_ports: readonly (ActorQueryPort & { readonly injectable?: true })[];
  readonly out_ports: readonly ActorQueryPort[];
  readonly ports_unavailable_reason: string | null;
  readonly unavailable_reason: string | null;
}
export interface ActorQueryPort { readonly id: string; readonly primary: boolean }
type AdmissionPort = ActorQueryPort & { readonly label?: string };
export type ActorCreateAdmissionItem = readonly [1n, {
  readonly authored_actor: CircularValue;
  readonly config: CircularValue;
  readonly in_ports: readonly (AdmissionPort & { readonly injectable?: true })[];
  readonly out_ports: readonly AdmissionPort[];
  readonly actor_type: string;
}] | readonly [2n, {
  readonly actor_type: string;
  readonly authored_actor: CircularValue;
  readonly missing: readonly ActorCreateInputPath[];
}];
type AuthoringPort = ActorQueryPort & {
  readonly flow: PortFlowAvailability;
  readonly label: string | null;
  /** Name supplied by the registration for a derived port. */
  readonly display_label?: string;
};
export interface AuthoringActorPortsItem {
  readonly actor: CircularValue;
  readonly in_ports: readonly (AuthoringPort & { readonly injectable?: true })[];
  readonly out_ports: readonly AuthoringPort[];
}
export declare function actorCatalogItemFromValue(value: unknown): ActorCatalogItem;
export declare function actorCreateAdmissionItemFromValue(value: unknown): ActorCreateAdmissionItem;
export declare function authoringActorPortsItemFromValue(value: unknown): AuthoringActorPortsItem;
export declare function actorCreateAdmissionArgumentsValue(actorType: string, config: unknown, authoredActor: unknown): unknown;
export declare function authoringActorPortsArgumentsValue(scope: unknown, declarationRevision?: bigint): unknown;
export declare function actorQueryResultFromValue<T>(value: unknown, decoder: (item: unknown) => T): Result<{ readonly anchor: unknown; readonly items: readonly T[] }>;

export declare function authoringPortsResultFromValue(value: unknown): Result<{
  readonly anchor: unknown;
  readonly items: readonly AuthoringActorPortsItem[];
  readonly templates: ReadonlyMap<string, { readonly items: readonly AuthoringActorPortsItem[] } | { readonly rejected: import('./index.js').Rejected }>;
}>;
