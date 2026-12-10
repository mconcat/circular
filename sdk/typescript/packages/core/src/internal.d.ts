import type {
  AuthoringRevision,
  CircularValue,
  DeclarationContentCommand,
  EdgeId,
  EdgeAttributes,
  EdgeDeclaration,
  AbsoluteAddressDomain,
  ActorDeclaration,
  ActorId,
  PortEndpoint,
  PortId,
} from "@circular/protocol";
import type { PublicActorSpelling } from "./config.js";
import type {
  CurrentActorHandle,
  ActorHandle,
} from "./handles.js";
import type { CurrentEdgeHandle } from "./wiring.js";

/** The declaration families for which the evaluator returns an absolute address. */
export type ExecutionReferenceKind = "actor" | "edge" | "scope" | "export" | "annotation";

/**
 * Maps each declaration family to the absolute address that `address()` builds from its identity.
 * `allocateReference` rejects any other form, including a bare identity.
 */
export interface ExecutionReferenceMap {
  readonly actor: AbsoluteAddressDomain["actor"];
  readonly edge: AbsoluteAddressDomain["edge"];
  readonly scope: AbsoluteAddressDomain["scope"];
  readonly export: AbsoluteAddressDomain["exportMount"];
  readonly annotation: AbsoluteAddressDomain["annotation"];
}

/** Port lookup returned by the pinned provider/spec resolver. */
export interface ResolvedActorPorts {
  readonly defaultInput?: PortId | null;
  readonly defaultOutput?: PortId | null;
  readonly inputs: readonly { readonly id: PortId; readonly label?: string | null; readonly primary: boolean; readonly injectable?: true; readonly flow?: CircularValue }[];
  readonly outputs: readonly { readonly id: PortId; readonly label?: string | null; readonly primary: boolean; readonly flow?: CircularValue }[];
  readonly input?: (name: string) => PortId | undefined;
  readonly output?: (name: string) => PortId | undefined;
}

/** Complete result of resolving one public constructor under the pinned environment. */
export interface ResolvedAuthoredActor {
  readonly declaration: ActorDeclaration;
  readonly ports: ResolvedActorPorts;
}

/** Snapshot-bound metadata needed to create a current actor handle without an RPC read. */
export interface CurrentActorDescriptor<Name extends PublicActorSpelling = PublicActorSpelling> {
  readonly actor: ActorId;
  readonly spelling: Name;
  readonly declaration: ActorDeclaration;
  readonly ports: ResolvedActorPorts;
  readonly revision: AuthoringRevision;
  readonly writable?: boolean;
}

/** Snapshot metadata for creating a current wire handle without an RPC read. */
export interface CurrentEdgeDescriptor {
  readonly edge: EdgeId;
  readonly declaration: EdgeDeclaration<AbsoluteAddressDomain>;
}

/**
 * Host-only synchronous lowering context. It is not part of the `@circular/core`
 * public package entry point and must be installed by an execution adapter.
 */
export interface CircularExecutionContext {
  /** Returns the absolute address of a declaration. `declaration` supplies the information that identifies it within its family. */
  allocateReference<Kind extends ExecutionReferenceKind>(
    kind: Kind,
    declaration?: unknown,
  ): ExecutionReferenceMap[Kind];
  emit(command: DeclarationContentCommand<AbsoluteAddressDomain>): void;
  resolveActor(
    spelling: PublicActorSpelling,
    authoredConfig: unknown,
  ): ResolvedAuthoredActor;
  resolveEdge(
    from: PortEndpoint<AbsoluteAddressDomain>,
    to: PortEndpoint<AbsoluteAddressDomain>,
    options: unknown,
    existingOrdinal?: number,
  ): { readonly ordinal: number; readonly attrs: EdgeAttributes };
  /** Collects a role binding for a roles-only mount. The host emits the complete Export values when the program finishes. */
  declareExportMount?(binding: {
    readonly name: string;
    readonly role: "request" | "progress" | "result" | "error";
    readonly endpoint: PortEndpoint<AbsoluteAddressDomain>;
  }): void;
  declareExportSurface?(binding: { readonly name: string; readonly surface: import("@circular/protocol").CircularValue }): void;
  /** Resolves shorthand only when a semantic prepass supplied stable mount identity. */
  claimFixedExportRole?(claim: {
    readonly role: "request" | "progress" | "result" | "error";
    readonly endpoint: PortEndpoint<AbsoluteAddressDomain>;
    readonly actor: AbsoluteAddressDomain["actor"];
  }):
    | DeclarationContentCommand<AbsoluteAddressDomain>
    | readonly DeclarationContentCommand<AbsoluteAddressDomain>[];
  resolveCurrentActor?(
    address: unknown,
    spelling?: PublicActorSpelling,
  ): CurrentActorDescriptor | undefined;
  resolveCurrentEdge?(address: unknown): CurrentEdgeDescriptor | undefined;
}

/** Creates a refusal carrying its owning SDK code. */
export declare function circularError(code: string, message: string): Error & { code: string };

/** The actor subject used by port and member refusals. */
export declare function actorSubject(spelling: string, actor?: unknown): string;
/** Refuses absent SDK members while preserving JavaScript protocol reads. */
export declare function guardHandle<Handle extends object>(handle: Handle, subject: string): Handle;
/** Lowers only the constructor's configuration arguments. */
export declare function constructorConfig(spelling: string, args: readonly unknown[]): { config: unknown; configRefs: readonly unknown[] };
/** Lowers and validates an inlet preprocessing configuration. */
export declare function combinatorConfig(spelling: string, args: readonly unknown[]): { config: unknown; configRefs: readonly unknown[] };
/** Returns a canonical export mount name or its owning SDK refusal. */
export declare function exportMountName(name: unknown): string;

/** Runs a strictly synchronous authored callback inside one nested-safe execution context. */
export declare function runWithExecutionContext<Result>(
  context: CircularExecutionContext,
  callback: () => Result,
): Result;

/** Returns the active host-only lowering context. */
export declare function getExecutionContext(): CircularExecutionContext;

/** Synchronously forwards one existing declaration content command. */
export declare function emitDeclaration(
  command: DeclarationContentCommand<AbsoluteAddressDomain>,
): void;

/** Requests the absolute address of a declaration in the running program from the active execution context. */
export declare function allocateReference<Kind extends ExecutionReferenceKind>(
  kind: Kind,
  declaration?: unknown,
): ExecutionReferenceMap[Kind];

/** Returns the exact protocol endpoint represented by a core handle. */
export declare function endpointOf(
  endpoint: unknown,
  direction?: "source" | "target" | "writable",
): PortEndpoint<AbsoluteAddressDomain>;

/** Returns the absolute actor address represented by a handle. */
export declare function actorOf(handle: ActorHandle): AbsoluteAddressDomain["actor"];

/** Creates a snapshot-bound current actor handle. */
export declare function createCurrentActorHandle<Name extends PublicActorSpelling>(
  address: unknown | CurrentActorDescriptor<Name>,
  spelling?: Name,
): CurrentActorHandle<Name>;

/** Creates a handle for a wire in the current snapshot. */
export declare function createCurrentEdgeHandle(
  address: unknown | CurrentEdgeDescriptor,
): CurrentEdgeHandle;

/** The preprocessing step names exported by the protocol. */
export declare const COMBINATOR_NAMES: typeof import("@circular/protocol/tables").PreprocessKind;
export declare function constructorSpelling(value: unknown): string | undefined;
/** The camelCase SDK name for a spelling. The original spelling remains the actor type key. */
export declare function publicName(spelling: string): string;

/** SDK argument grammar shared with the canvas editor. */
export declare function constructorSyntax(spelling: string): { readonly configCount: number; readonly expressionKey?: string };
/** Container membership from the generated actor catalog surface. */
export declare function isContainerSpelling(spelling: string): boolean;

/** The fold row written by a keyed content verb and the field that identifies it. Returns null if the verb writes no row. */
export declare function declarationRow(kind: string): { readonly table: string; readonly field: string } | null;
