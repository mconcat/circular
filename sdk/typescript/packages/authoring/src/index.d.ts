/** @packageDocumentation Client-side authoring and execution contracts. */

import type {
  NormalizedModulePath,
  SourceModuleBytes,
  SourceProgramBundle,
  AuthoringDiagnostic,
  SdkOperationResult,
} from "@circular/generator";

import type {
  EditAnswerMetadata,
  AnnotationId,
  AuthoringEnvironment,
  AuthoringSnapshotAnchor,
  CanonicalBindingName,
  CircularRecord,
  CircularValue,
  CommitId,
  CompactedDeclarationCommandList,
  CorrelationId,
  CurrentAuthoringRevision,
  DeclarationContentCommand,
  Diagnostic,
  EditRequest,
  Digest,
  EdgeAttributes,
  EdgeId,
  AbsoluteAddressDomain,
  ExportName,
  ActorDeclaration,
  ActorId,
  NonEmptyReadonlyArray,
  PortEndpoint,
  QueryPage,
  ReconstructiveDeclarationCommand,
  Rejected,
  RelativeAddressDomain,
  ScopeId,
  ScopeSegment,
  SourceSpan,
} from "@circular/protocol";
import type { EditResult } from "@circular/client";
import type {
  CurrentEdgeHandle,
  CurrentActorHandle,
  EdgeOptions,
  HandleMode,
  PublicActorSpelling,
  SourceEndpoint,
  TargetEndpoint,
} from "@circular/core";
import type {
  ConstructorExportName,
  ModuleSpecifierOrigin,
} from "@circular/specs";

declare const authoringNominal: unique symbol;
declare const preparedProgramBrand: unique symbol;
declare const expressionTermBrand: unique symbol;
declare const completeAuthoringSnapshotBrand: unique symbol;

type Nominal<Base, Name extends string> = Base & {
  readonly [authoringNominal]: Name;
};

/** Identifies the pinned semantic-prepass and canonical-authoring profile. */
export type AuthoringProfileId = Nominal<string, "AuthoringProfileId">;

/** A version of the semantic-prepass transform and recognition rules. */
export type SemanticPrepassVersion = Nominal<string, "SemanticPrepassVersion">;

/** A canonical authoring virtual module recognized by the client host. */
export type CanonicalVirtualModuleSpecifier = "circular:current";

/** An opaque expression term captured from an admitted dataflow callback. */
export interface SemanticExpressionTerm {
  /** Marks expression terms that have passed validation. */
  readonly [expressionTermBrand]: true;
}

/** A request to resolve one static dependency inside a source bundle. */
export interface BundleModuleRequest {
  /** The module containing the dependency reference. */
  readonly referrer: NormalizedModulePath;
  /** The literal module specifier recorded by the semantic prepass, relative to the manifest. */
  readonly specifier: string;
}

/** A dependency resolved without consulting a process working directory or server filesystem. */
export interface ResolvedBundleModule {
  /** The normalized module path selected inside the supplied bundle. */
  readonly path: NormalizedModulePath;
  /** The immutable module bytes selected at that path. */
  readonly bytes: SourceModuleBytes;
}

/** A bundle-only resolver used by the code execution host. */
export interface BundleModuleResolver {
  /** Resolves a static dependency within the supplied bundle or returns diagnostics. */
  resolve(
    bundle: SourceProgramBundle,
    request: BundleModuleRequest,
  ): SdkOperationResult<ResolvedBundleModule, AuthoringDiagnostic>;
}

/** One source-map segment linking generated code to its original range after the semantic prepass. */
export interface AuthoringSourceMapSegment {
  /** The range in the transformed module evaluated by a host. */
  readonly generated: SourceSpan;
  /** The corresponding range in the original submitted module. */
  readonly original: SourceSpan;
}

/** The immutable mapping from transformed authoring modules to original source ranges. */
export interface AuthoringSourceMap {
  /** All non-overlapping source-map segments in generated-range order. */
  readonly segments: readonly AuthoringSourceMapSegment[];
}

/** A pinned profile used to recognize and transform an authored TypeScript bundle. */
export interface SemanticPrepassProfile {
  /** The canonical authoring profile identity. */
  readonly id: AuthoringProfileId;
  /** The exact transform and semantic-recognition version. */
  readonly version: SemanticPrepassVersion;
  /** The environment whose specs and provider bindings interpret the program. */
  readonly environment: AuthoringEnvironment;
  /** The allowed canonical virtual modules for this profile. */
  readonly virtualModules: ReadonlySet<CanonicalVirtualModuleSpecifier>;
}

/** A static module dependency discovered by semantic prepass. */
export interface PreparedModuleDependency {
  /** The module containing the dependency. */
  readonly referrer: NormalizedModulePath;
  /** The original source range of the module specifier. */
  readonly origin: SourceSpan;
  /** The normalized bundle-local module selected by the resolver. */
  readonly resolved: NormalizedModulePath;
}

/** An executable bundle prepared by the semantic prepass. Callers cannot supply their own semantic metadata. */
export interface PreparedProgram {
  /** The original submitted source bundle. */
  readonly source: SourceProgramBundle;
  /** The transformed module bundle evaluated by the code execution host. */
  readonly executable: SourceProgramBundle;
  /** The exact semantic-prepass profile applied to the source. */
  readonly profile: SemanticPrepassProfile;
  /** The transformed-to-original diagnostic source map. */
  readonly sourceMap: AuthoringSourceMap;
  /** All validated nested-scope and template dependencies. */
  readonly dependencies: readonly PreparedModuleDependency[];
  /** Prevents callers from constructing a prepared program without semantic prepass. */
  readonly [preparedProgramBrand]: true;
}

/** Options that constrain semantic prepass to a supplied bundle resolver. */
export interface SemanticPrepassOptions {
  /** The bundle-only resolver used for nested scope and template module references. */
  readonly moduleResolver?: BundleModuleResolver;
  /** Maximum nesting depth for child scopes. Defaults to 64. */
  readonly maximumDepth?: number;
}

/** Runs the semantic prepass on the entire module bundle without executing it or sending an edit. */
export declare function semanticPrepass(
  bundle: SourceProgramBundle,
  profile: SemanticPrepassProfile,
  options: SemanticPrepassOptions,
): SdkOperationResult<PreparedProgram, AuthoringDiagnostic>;

/** One declaration command used to reconstruct a snapshot, encoded with the protocol's declaration-command codec. */
export type AuthoringSnapshotItem = ReconstructiveDeclarationCommand<RelativeAddressDomain>;

/** One anchored page of protocol query results containing the declaration commands used to reconstruct a snapshot. */
export type AuthoringSnapshotPage = QueryPage<AuthoringSnapshotItem, AuthoringSnapshotAnchor>;

/** The complete current authored state in a form the client can fold directly. */
export interface CompleteAuthoringSnapshot {
  /** The queried scope, revision, topology, cursor, and environment for the same point in the snapshot. */
  readonly anchor: AuthoringSnapshotAnchor;
  /** The ordered declaration commands that remain after compaction and reconstruct the authored state. */
  readonly commands: CompactedDeclarationCommandList;
  /** Distinguishes complete snapshots from partial pages and unchecked command arrays. */
  readonly [completeAuthoringSnapshotBrand]: true;
}

/** A handle for a scope in the current snapshot. Calling `remove()` adds `RetireScope` to the edit. */
export interface CurrentScopeHandle {
  /** The stable current scope identity bound to one snapshot anchor. */
  readonly id: ScopeId;
  /** Adds the request to remove this scope to the program's edit. */
  remove(): void;
}

/** A handle for an export mount in the current snapshot. Calling `remove()` adds `RetireExportMount` to the edit. */
export interface CurrentExportHandle {
  /** Snapshot-relative name accepted by `current.export(name)` for this mount. */
  readonly name: ExportName;
  /** Adds the request to remove this export mount to the program's edit. */
  remove(): void;
}

/** A handle for an annotation in the current snapshot. Calling `remove()` adds `RetireAnnotation` to the edit. */
export interface CurrentAnnotationHandle {
  /** Snapshot-relative name accepted by `current.annotation(id)` for this annotation. */
  readonly id: AnnotationId;
  /** Adds the request to remove this annotation to the program's edit. */
  remove(): void;
}

/**
 * To look up a wire by key, serialize the snapshot-relative `UpsertEdge.edge.value` as compact JSON
 * with object keys sorted at every level. For example, a key for two actors in this scope is
 * `'{"from":{"actor":{"local":"a","scope":[]},"port":"<outlet id>"},"ordinal":0,"to":{"actor":{"local":"b","scope":[]},"port":"<inlet id>"}}'`.
 * Use the port IDs returned by `authoring.actor-ports`, including derived boundary port IDs.
 * To look up the wire by its endpoints, use
 * `current.edge(source, target, { ordinal })`.
 */
export type CurrentEdgeKey = string | EdgeId;

/** The string `current.scope` uses to look up a scope handle in the snapshot. */
export type CurrentScopeKey = string | ScopeId;

/** The name `current.export` uses to look up an export handle in the snapshot. */
export type CurrentExportKey = string | ExportName;

/** The name `current.annotation` uses to look up an annotation handle in the snapshot. */
export type CurrentAnnotationKey = string | AnnotationId;

/** Complete snapshot-bound lookups shared by the named exports and `current` namespace. */
export interface CurrentLookupNamespace {
  /** Resolves one exact canonical binding or snapshot-relative actor address. */
  actor(binding: string | CanonicalBindingName): CurrentActorHandle<PublicActorSpelling>;
  /** Looks up a wire in the current snapshot so you can disconnect it or change its delay or policy.
   * To change its preprocessing steps, redeclare the wire. */
  edge(id: CurrentEdgeKey): CurrentEdgeHandle;
  /** Resolves one exact current edge by its endpoints: `source` is an
   * outlet (`handle.out.x`, or a handle with a primary outlet), `target` an inlet (`handle.in.x`, or a
   * handle with a primary inlet), and an omitted ordinal is 0 — the same identity an omitted ordinal
   * declares. Derived port ids (an `input` actor's outlet, a container boundary) come from the
   * handles, so the author never spells them. A missing edge is `authoring.current.lookup-missing`
   * with the searched key; an option other than `ordinal` is `authoring.current.edge-options-invalid`. */
  edge<SourceValue, SourceMode extends HandleMode, TargetValue, TargetMode extends HandleMode>(
    source: SourceEndpoint<SourceValue, SourceMode>,
    target: TargetEndpoint<TargetValue, TargetMode>,
    options?: { readonly ordinal?: number },
  ): CurrentEdgeHandle;
  /** Resolves one exact current authored scope for explicit removal. */
  scope(id: CurrentScopeKey): CurrentScopeHandle;
  /** Resolves one exact current export mount for explicit removal. */
  export(name: CurrentExportKey): CurrentExportHandle;
  /** Resolves one exact current annotation for explicit removal. */
  annotation(id: CurrentAnnotationKey): CurrentAnnotationHandle;
}

/** The host record behind one anchor-specific `circular:current` ESM module. */
export interface CurrentProjectModule {
  /** The exact complete snapshot anchor to which every exported handle is bound. */
  readonly anchor: AuthoringSnapshotAnchor;
  /** The stable lookup namespace accompanying the generated named actor exports. */
  readonly current: CurrentLookupNamespace;
}

/** A request to bind the current-state virtual module to one complete snapshot. */
export interface CurrentProjectResolutionRequest {
  /** The only canonical current-state virtual specifier. */
  readonly specifier: "circular:current";
  /** The complete snapshot whose exact revision and environment bind every handle. */
  readonly snapshot: CompleteAuthoringSnapshot;
}

/** Resolves the fixed current-state virtual module without consulting labels or runtime actors. */
export interface CurrentProjectResolver {
  /** Produces one anchor-bound lookup namespace from a complete immutable snapshot. */
  resolve(
    request: CurrentProjectResolutionRequest,
  ): SdkOperationResult<CurrentProjectModule, AuthoringDiagnostic>;
}

/** An in-memory lookup index built from the complete snapshot. The index is derived from the snapshot and
 * is never serialized or sent over RPC. */
export interface CurrentSnapshotIndex {
  /** The exact snapshot anchor used to build every handle. */
  readonly anchor: AuthoringSnapshotAnchor;
  /** Exact canonical-binding or relative-address actor lookups. */
  readonly actors: ReadonlyMap<string, CurrentActorHandle<PublicActorSpelling>>;
  /** Wire lookups by exact key. */
  readonly edges: ReadonlyMap<string, CurrentEdgeHandle>;
  /** Exact scope lookups. */
  readonly scopes: ReadonlyMap<string, CurrentScopeHandle>;
  /** Exact export mount lookups. */
  readonly exports: ReadonlyMap<string, CurrentExportHandle>;
  /** Exact annotation lookups. */
  readonly annotations: ReadonlyMap<string, CurrentAnnotationHandle>;
}

/** Eagerly binds a complete snapshot through the host's relative-to-live identity binder. */
export interface CurrentSnapshotIndexer {
  /** Builds all lookup entries before user code starts. This method must not fetch individual fields lazily over RPC. */
  index(snapshot: CompleteAuthoringSnapshot): SdkOperationResult<CurrentSnapshotIndex, AuthoringDiagnostic>;
}

/** Creates the resolver that `circular:current` uses with a complete snapshot. */
export declare function createCurrentProjectResolver(indexer: CurrentSnapshotIndexer): CurrentProjectResolver;

/** All host-supplied inputs required to execute one authored program and send it as one edit. */
export interface CodeExecutionOptions {
  /** The user-authored scope for relative declarations, given as a list of segments from the root. Use `[]` for the root. */
  readonly targetScope: readonly ScopeSegment[];
  /** The authoring revision required for the edit to proceed. */
  readonly expectedRevision: CurrentAuthoringRevision;
  /** The authoring environment used to lower the commands. */
  readonly expectedEnvironment: AuthoringEnvironment;
  /** The client-chosen key recorded with this edit's commit. Resending the same edit with this key returns its original response. */
  readonly commitId: CommitId;
  /**
   * The complete snapshot that constrains the edit, or null before the first commit. Imported
   * `circular:current` handles bind to this snapshot. Any presentation setting the program omits
   * keeps its snapshot value. With null, an actor's presentation starts from the defaults.
   */
  readonly currentSnapshot: CompleteAuthoringSnapshot | null;
}

/** A program whose commit has been durably recorded. Before injecting, call `waitForAdoption(session, result.commit)`. */
export interface CodeExecutionCommitted {
  readonly status: "committed";
  /** The metadata from the accepted edit reply. */
  readonly commit: EditAnswerMetadata;
  /** Existing declaration content commands emitted for optimistic inspection. */
  readonly commands: readonly DeclarationContentCommand<AbsoluteAddressDomain>[];
  /** Stable ordered host and admission warnings. */
  readonly diagnostics: readonly AuthoringDiagnostic[];
}

/** A rejected or aborted execution that never exposes a partial committed state. */
export interface CodeExecutionRejected {
  readonly status: "rejected";
  /** The structured protocol rejection when the failure reached an RPC boundary. */
  readonly protocol: Rejected | null;
  /** Every stable ordered host, lowering, admission, and terminal diagnostic. */
  readonly diagnostics: NonEmptyReadonlyArray<AuthoringDiagnostic>;
}

/**
 * The outcome is `unknown`, as in `edit` from `@circular/client`. This happens if a response is not
 * the Edit's `CommandResult`, or if the first response was lost and a single retry with the same
 * `commitId` produced no readable response. The retry may also have lost its response, failed
 * before sending, or had no session available. The diagnostics give the reason. The daemon may have
 * committed or refused the edit. Before sending it again, check the authoring snapshot for a
 * revision change or look for `commitId` in the authoring-commits feed.
 */
export interface CodeExecutionUnknown {
  readonly status: "unknown";
  /** The key used to send this edit. */
  readonly commitId: CommitId;
  /** Existing declaration content commands that were submitted. */
  readonly commands: readonly DeclarationContentCommand<AbsoluteAddressDomain>[];
  /** Why the edit's outcome is unknown and how to check it. */
  readonly diagnostics: NonEmptyReadonlyArray<AuthoringDiagnostic>;
}

/** The normal terminal result of one code execution. */
export type CodeExecutionResult = CodeExecutionCommitted | CodeExecutionRejected | CodeExecutionUnknown;

/**
 * The installed host's `judge` lowered the program and submitted its commands to the
 * `authoring.edit-admission` read query. The daemon admitted the edit without committing or recording
 * it. The admission query omits the baseline. At commit time, the daemon checks the expected authoring
 * revision and environment against its current values.
 */
export interface CodeExecutionAdmitted {
  readonly status: "admitted";
  /** The declaration content commands the program emitted, as they would appear in an edit. */
  readonly commands: readonly DeclarationContentCommand<AbsoluteAddressDomain>[];
  /** Stable ordered host and admission warnings. */
  readonly diagnostics: readonly AuthoringDiagnostic[];
}

/** Ports resolved for one constructor under the pinned authoring environment. */
export interface ResolvedActorPorts {
  /** Default input port, or null for a source-only actor. */
  readonly defaultInput: import("@circular/protocol").PortId | null;
  /** Default output port, or null for a sink-only actor. */
  readonly defaultOutput: import("@circular/protocol").PortId | null;
  /** Returns the input port ID or `undefined` for an unknown name. Connecting to that name raises `authoring.port.unknown`. */
  input(name: string): import("@circular/protocol").PortId | undefined;
  /** Returns the output port ID or `undefined` for an unknown name. Connecting from that name raises `authoring.port.unknown`. */
  output(name: string): import("@circular/protocol").PortId | undefined;
}

/** The normalized declaration and resolved ports for a constructor, supplied by the specs and catalog bindings. */
export interface ResolvedActorConstructor {
  /** The actor declaration in protocol format. */
  readonly declaration: ActorDeclaration;
  /** Direction-safe resolved port identities. */
  readonly ports: ResolvedActorPorts;
}

/** Resolves authored constructor spelling without exposing provider package effects to the engine. */
export interface AuthoringActorResolver {
  /** Resolves and normalizes one constructor invocation under the pinned environment. */
  resolve(spelling: PublicActorSpelling, config: unknown): ResolvedActorConstructor;
}

/**
 * Resolves wire attributes for one execution. The ordinal comes from the declaration, then from the
 * existing handle if it has one, and otherwise defaults to 0. The current graph does not affect it.
 * Redeclaring a wire with the same identity updates it.
 */
export interface AuthoringEdgeResolver {
  /** Resolves a wire's attributes. Two new declarations with the same (from, to, ordinal) throw
   * `CIRCULAR_EDGE_ORDINAL_CONFLICT`. An existing handle can update its own wire options. */
  resolve(
    from: PortEndpoint<AbsoluteAddressDomain>,
    to: PortEndpoint<AbsoluteAddressDomain>,
    options: EdgeOptions,
    existingOrdinal?: number,
  ): { readonly ordinal: number; readonly attrs: EdgeAttributes };
  /** Releases a retired wire's key so the program can declare the same (from, to, ordinal) again.
   * The host calls this method for each `RetireEdge` it emits. */
  release?(edge: AbsoluteAddressDomain["edge"]): void;
}

/** Creates a separate resolver for each execution so programs do not share reservations. */
export interface AuthoringEdgeResolverFactory {
  /** Binds the wire defaults for one execution. */
  create(options: CodeExecutionOptions): AuthoringEdgeResolver;
}

/** Interprets authored options under the pinned policy and returns the full protocol attribute payload. */
export interface AuthoringEdgePolicyResolver {
  /** Resolves omitted and explicit options without relying on core hard-coded defaults. */
  resolve(options: EdgeOptions): EdgeAttributes;
}

/** Options for resolving wires in one execution. */
export interface AuthoringEdgeResolverFactoryOptions {
  /** Interprets defaults and explicit options for the pinned environment. */
  readonly policies: AuthoringEdgePolicyResolver;
}

/** Creates a wire resolver for each execution using the supplied policy interpreter.
 * If the ordinal is omitted, the resolver uses the existing handle's ordinal or 0 for a new wire. */
export declare function createAuthoringEdgeResolverFactory(
  options: AuthoringEdgeResolverFactoryOptions,
): AuthoringEdgeResolverFactory;

/** Fixed virtual-module values supplied while one prepared program is evaluated. */
export interface AuthoringVirtualModules {
  /** Complete snapshot-backed lookup, or null when the program did not request current state. */
  readonly current: CurrentLookupNamespace | null;
}

/** Synchronous evaluator implemented by an outer CLI, MCP code tool, or embedded V8 adapter. */
export interface AuthoringProgramEvaluator {
  /** Evaluates one prepared module. Top-level await and SDK calls after the module returns are forbidden. */
  evaluate(program: PreparedProgram, modules: AuthoringVirtualModules): void;
  /**
   * Returns the absolute address of a declaration in the program. The evaluator resolves the
   * program's names. The host does not allocate its own addresses.
   */
  allocateReference<Kind extends import("@circular/core/internal").ExecutionReferenceKind>(
    kind: Kind,
    declaration?: unknown,
  ): import("@circular/core/internal").ExecutionReferenceMap[Kind];
}

/** Dependencies that give a code host its only live authored-state write path. */
export interface CodeExecutionHostDependencies {
  /** Sends the program's commands as a single edit. The installed host binds `edit(session, request)` here. */
  readonly session: { edit(request: EditRequest): Promise<EditResult> };
  /** The resolver used only when a prepared program imports the current virtual module. */
  readonly currentProjectResolver: CurrentProjectResolver;
  /** Catalog constructor resolver used by the core package. */
  readonly actors: AuthoringActorResolver;
  /** Resolves wire defaults and ordinals for the core package during one execution. */
  readonly edges: AuthoringEdgeResolverFactory;
  /** Outer sandbox or loader that evaluates the submitted prepared program exactly once. */
  readonly evaluator: AuthoringProgramEvaluator;
}

/** Executes each submitted program and sends what it emitted as one edit. */
export interface CodeExecutionHost {
  /**
   * Evaluates the program once and collects its commands. When evaluation finishes, the host sends
   * them as one edit. If the program throws, the host sends nothing. If the daemon refuses the
   * edit, the result is a rejection with an `Admission` diagnostic.
   */
  execute(
    program: PreparedProgram,
    options: CodeExecutionOptions,
  ): Promise<CodeExecutionResult>;
}

/** Creates the host adapter used outside authored code by a CLI, MCP code tool, or embedded runtime. */
export declare function createCodeExecutionHost(
  dependencies: CodeExecutionHostDependencies,
): CodeExecutionHost;

/** A logical reference to an artifact by content. The contract version determines its encoding. */
export interface ContentAddressedRef<Kind extends string> {
  /** The referenced artifact family. */
  readonly kind: Kind;
  /** The verified content digest of the referenced artifact bytes. */
  readonly digest: Digest;
}

/** Dependencies for the installed host. If you omit `policies`, the host uses the product default. */
export interface InstalledCodeExecutionHostDependencies {
  readonly session: import('@circular/client').OwnerLocalSession;
  /**
   * Opens a new session for `edit`'s single retry if the response was lost for a reason other than
   * a request timeout, such as `session` ending. See `EditOptions.openSession` in
   * `@circular/client`. The caller owns each session it opens. If this option is omitted, the
   * edit's outcome in that case is `unknown`.
   */
  readonly openSession?: () => Promise<import('@circular/client').OwnerLocalSession>;
  readonly policies?: AuthoringEdgePolicyResolver;
  readonly profile: SemanticPrepassProfile;
  readonly pageLimit?: number;
}
/** The authored and admitted configurations. For a replicator checked by `actor.create-admission`,
 * `admissionPath` names that query. */
export interface AdmissionConfigPair {
  readonly module: string;
  readonly binding: string;
  readonly actorType: string;
  readonly authored: unknown;
  readonly admitted: unknown;
  readonly equal: boolean;
  readonly admissionPath?: 'actor.create-admission' | 'catalog';
  readonly diagnostics?: readonly Diagnostic[];
}
/**
 * Creates a host whose `execute` method evaluates the program and sends its commands as one edit. Its
 * `judge` method uses the same preparation and lowering, then checks the commands through
 * `authoring.edit-admission` without committing or recording them. A refusal carries the same code,
 * message, and source location as an edit refusal.
 */
export declare function createCodeExecutionHost(dependencies: InstalledCodeExecutionHostDependencies): {
  execute(program: SourceProgramBundle | PreparedProgram, options: CodeExecutionOptions): Promise<CodeExecutionResult & { readonly admissionPairs?: readonly AdmissionConfigPair[]; readonly declarations?: { readonly path: string; readonly text: string; readonly modules?: ReadonlyMap<string, string> } }>;
  judge(program: SourceProgramBundle | PreparedProgram, options: Omit<CodeExecutionOptions, "commitId">): Promise<(CodeExecutionAdmitted | CodeExecutionRejected) & { readonly admissionPairs?: readonly AdmissionConfigPair[]; readonly declarations?: { readonly path: string; readonly text: string; readonly modules?: ReadonlyMap<string, string> } }>;
};
/** Generates named exports for the snapshot. The `turn` and `keys` inputs on an `agent` have
 * specific type hints. Other ports use the known flow's item shape or fall back to `CircularValue`.
 * The daemon checks whether ports can connect. */
export declare function generateCurrentModule(index: CurrentSnapshotIndex): CurrentProjectModule & {
  readonly text: string;
  readonly declarations: string;
  readonly exports: Readonly<Record<string, unknown>>;
};
