import type { RecordsCursor } from "./internal/record-values.js";
import type { CircularUInt } from "./value.js";
/** @packageDocumentation Circular RPC values and transport-independent protocol interfaces. */

import type * as ClosedTables from "./tables.generated.js";

/** Codes specific to an unreadable daemon answer. */
export declare const READ_FAILURE_CODES: readonly string[];

declare const circularNominal: unique symbol;
declare const queryArguments: unique symbol;
declare const queryItems: unique symbol;
declare const queryAnchors: unique symbol;
declare const subscriptionArguments: unique symbol;
declare const subscriptionFrames: unique symbol;
declare const subscriptionAnchors: unique symbol;

type Nominal<Base, Name extends string> = Base & {
  readonly [circularNominal]: Name;
};

/** The direction used to derive a child pipeline’s projected boundary port. */
export type BoundaryPortDirection = "inlet" | "outlet";

/** A JavaScript scope segment used to derive a boundary port. */
export type BoundaryPortScopeSegment =
  | { readonly name: string }
  | { readonly of: string; readonly key: InstanceScalarKey | readonly InstanceScalarKey[] };

/** The authored actor key used to derive a boundary port. */
export interface BoundaryPortActorKey {
  readonly local: string;
  readonly scope: readonly BoundaryPortScopeSegment[];
}

/** The codec version for physical boundary port IDs, as defined by the Rust protocol crate. */
export declare const BOUNDARY_PORT_ID_VERSION: 1;

/** The Rust protocol crate’s codec version for the local name of a synthesized boundary actor. */
export declare const SYNTH_BOUNDARY_LOCAL_VERSION: 1;

/** Derives the reserved physical port ID the daemon expects for a boundary port. */
export declare function deriveBoundaryPortId(
  direction: BoundaryPortDirection,
  actorKey: BoundaryPortActorKey,
  generation: bigint | number,
): string;

/** Derives the reserved local name for a synthesized boundary actor. */
export declare function deriveSynthBoundaryLocal(
  direction: BoundaryPortDirection,
  innerLocal: string,
  innerPort: PortId,
): string;

/** A non-empty readonly sequence. */
export type NonEmptyReadonlyArray<T> = readonly [T, ...T[]];

/** A finite unordered string-keyed object in Circular's first-order value domain. */
export interface CircularRecord {
  readonly [key: string]: CircularValue;
}

/** The closed first-order value domain carried by declarations, events, queries, and observations. */
export type CircularValue =
  | null
  | boolean
  | bigint
  | number
  | string
  | Uint8Array
  | CircularUInt
  | readonly CircularValue[]
  | CircularRecord;

/** Canonical codec bytes as lowercase hexadecimal for Map keys. Throws for unencodable values. */
export declare function valueKey(value: unknown): string;

/**
 * Compares values by their canonical bytes. Two undefined values compare equal. Any other value that
 * cannot be encoded compares unequal to every value, including itself.
 */
export declare function sameValue(a: unknown, b: unknown): boolean;

/** An opaque content digest; its algorithm, width, and external encoding are not fixed here. */
export type Digest = Nominal<string, "Digest">;

/** The content revision of a canonical executable program bundle. */
export type ProgramContentRevision = Nominal<string, "ProgramContentRevision">;

/** A stable authored actor identity, distinct from a runtime incarnation. */
export type ActorId = Nominal<string, "ActorId">;

/** A stable wire ID derived from both endpoints and the wire’s ordinal. */
export type EdgeId = Nominal<string, "EdgeId">;

/** A stable authored scope identity. */
export type ScopeId = Nominal<string, "ScopeId">;

/** An actor-local port identity supplied by an actor specification. */
export type PortId = Nominal<string, "PortId">;

/** A stable export-surface name in its project context. */
export type ExportName = Nominal<string, "ExportName">;

/** A stable annotation identity in its authored scope. */
export type AnnotationId = Nominal<string, "AnnotationId">;

/** The canonical top-level source binding that identifies the authored actor to the user. */
export type CanonicalBindingName = Nominal<string, "CanonicalBindingName">;

/** A client-chosen declaration commit identity used for durable deduplication. */
export type CommitId = Nominal<Uint8Array, "CommitId">;

/** A request ID that must be unique among active requests in the same session. */
export type CorrelationId = Nominal<string, "CorrelationId">;

/** A digest of authored state and its authoring environment. */
export type AuthoringRevision = Nominal<string, "AuthoringRevision">;

/** A digest of executable topology and its revision-scoped authored-handle dictionary. */
export type TopologyRevision = Nominal<string, "TopologyRevision">;

/** A project-wide cursor that increases with each accepted authoring commit. */
export type StructureCursor = Nominal<string, "StructureCursor">;

/** The declaration schema and spec set used to interpret an edit. */
export type AuthoringEnvironment = {
  readonly declarationSchema: Uint8Array;
  readonly specSet: Uint8Array;
};

/** A stable project identity. */
export type ProjectId = Nominal<Uint8Array, "ProjectId">;

/** A stable protocol-session identity used by records, not by envelope routing. */
export type SessionId = Nominal<string, "SessionId">;

/** Opaque 32-byte token issued in `HelloAck`. */
export type SessionToken = Nominal<Uint8Array, "SessionToken">;

/** A runtime actor incarnation identity, never interchangeable with an authored actor identity. */
export type Incarnation = Nominal<string, "Incarnation">;

/** A runtime generation component used by incarnation-scoped facts. */
export type Generation = Nominal<number, "Generation">;

/** A stable identity for one externally mediated effect. */
export type EffectId = Nominal<string, "EffectId">;

/** An opaque, optional hosted-actor lease token. */
export type LeaseToken = Nominal<string, "LeaseToken">;

/** A logical event stamp in one execution domain. */
export type Stamp = Nominal<string, "Stamp">;

/** A positive integer. The contract that uses it sets the upper bound. */
export type PositiveInteger = Nominal<number, "PositiveInteger">;

/** A non-negative integer. The contract that uses it sets the upper bound. */
export type NonNegativeInteger = Nominal<number, "NonNegativeInteger">;

/** A positive dimensionless replay-speed ratio. */
export type PositiveRatio = Nominal<number, "PositiveRatio">;

/** A closed current-revision value that distinguishes absence from a live digest. */
export type CurrentRevision<R> =
  | { readonly kind: "Absent" }
  | { readonly kind: "At"; readonly revision: R };

/** The current authoring revision of a scope, or the one an edit expects. */
export type CurrentAuthoringRevision = CurrentRevision<AuthoringRevision>;

/** The current topology revision, including the absence created by scope retirement. */
export type CurrentTopologyRevision = CurrentRevision<TopologyRevision>;

/** Identifies the consistent snapshot used to reconstruct the scope’s current authored state. */
export interface AuthoringSnapshotAnchor {
  /** The authoring scope represented by the snapshot. */
  readonly scope: ScopeId;
  /** The authored-state revision used for compare-and-swap updates and canonical reification. */
  readonly authoringRevision: CurrentAuthoringRevision;
  /** The executable topology revision at the same consistency cut. */
  readonly topologyRevision: CurrentTopologyRevision;
  /** The subscription handoff cursor at the same consistency cut. */
  readonly cursor: StructureCursor;
  /**
   * The 32-byte project ID of the pipeline that returned the snapshot. The `cursor` is local to that
   * pipeline. Pass this project ID with the cursor to `authoring-commits`. A session for another
   * pipeline rejects it with code 42.
   */
  readonly project: Uint8Array;
  /** The exact environment required to interpret every returned command. */
  readonly environment: AuthoringEnvironment;
}

/** A machine-readable diagnostic code allocated by one declared emission site. */
export type DiagnosticCode = Nominal<number, "DiagnosticCode">;

/** Local validation reasons and daemon reasons from the generated closed table. */
export type RejectionReason =
  | (typeof ClosedTables.RejectionReason)[number]["name"]
  | "Malformed"
  | "Unnegotiated"
  | "RoleInsufficient"
  | "TrustInsufficient"
  | "Unresolved"
  | "Invalid"
  | "Stale"
  | "Conflict"
  | "Exhausted"
  | "Unavailable";

/** A source span reported by the authoring host without exposing an engine stack. */
export interface SourceSpan {
  /** The canonical bundle source identifier. */
  readonly source: string;
  /** The inclusive one-based start line. */
  readonly startLine: number;
  /** The inclusive one-based start column. */
  readonly startColumn: number;
  /** The exclusive one-based end line. */
  readonly endLine: number;
  /** The exclusive one-based end column. */
  readonly endColumn: number;
}

/** One typed path component inside a decoded envelope. */
export type EnvelopePathSegment = string | number;

/** A non-empty structural path inside an envelope payload. */
export interface EnvelopePath {
  /** The path components from envelope root to the rejected field. */
  readonly segments: NonEmptyReadonlyArray<EnvelopePathSegment>;
}

/** A plan target that a diagnostic may safely reveal. */
export type PlanTarget =
  | { readonly kind: "Actor"; readonly actor: ActorId }
  | { readonly kind: "Edge"; readonly edge: EdgeId }
  | { readonly kind: "Export"; readonly exportName: ExportName }
  | { readonly kind: "Annotation"; readonly annotation: AnnotationId };

/** A diagnostic location. The allowed locations exclude internal indexes and stack frames. */
export type DiagnosticSite =
  | { readonly kind: "SourceSpan"; readonly span: SourceSpan }
  | { readonly kind: "EnvelopePath"; readonly path: EnvelopePath }
  | { readonly kind: "PlanTarget"; readonly target: PlanTarget };

/** One deterministic, machine-addressable protocol diagnostic. */
export interface Diagnostic {
  /** The stable diagnostic code. */
  readonly code: DiagnosticCode;
  /** Human-readable explanatory text that is not used for machine decisions. */
  readonly message: string;
  /** Optional human guidance that is not used for machine decisions. */
  readonly hint: string | null;
  /** Optional public source, envelope, or plan location. */
  readonly at: DiagnosticSite | null;
}

/** The result of a successful protocol operation. */
export interface Accepted<T> {
  /** The success discriminant. */
  readonly status: "accepted";
  /** The partition-specific accepted value. */
  readonly value: T;
}

/** A protocol rejection returned as a result. Callers can inspect its reason and diagnostics. */
export interface Rejected {
  /** The rejection discriminant. */
  readonly status: "rejected";
  /** A local validation reason, or the daemon reason named in the answering partition. */
  readonly reason: RejectionReason;
  /** Every diagnostic emitted at the first failing validation stage. */
  readonly diagnostics: NonEmptyReadonlyArray<Diagnostic>;
}

/** The accepted or rejected result of a protocol operation. */
export type Result<T, R extends Rejected = Rejected> = Accepted<T> | R;

/** The nine protocol partitions. */
export type Partition = (typeof ClosedTables.Partition)[number]["name"];

/** The complete stable verb union, excluding dynamically negotiated experimental verbs. */
export type StableVerb = (typeof ClosedTables.StableVerb)[number]["name"];

/** The closed verb subset owned by each stable partition. */
export type PartitionVerb<P extends Partition> = P extends "Experimental" ? string
  : Extract<(typeof ClosedTables.StableVerb)[number], { readonly partition: P }>["name"];

/** A transport-independent envelope with no embedded session, time, or sender field. */
export interface Envelope<
  P extends Partition = Partition,
  V extends PartitionVerb<P> = PartitionVerb<P>,
  Payload = unknown,
> {
  /** The partition and verb pair that determines the payload schema. */
  readonly kind: { readonly partition: P; readonly verb: V };
  /** The originating request's session-local correlation identity. */
  readonly correlation: CorrelationId;
  /** The verb-specific first-order payload. */
  readonly payload: Payload;
}

/** The trust level established from the transport channel at session creation. */
export type TransportTrust = "Remote" | "LocalUser" | "LocalOwner";

/** A protocol major version whose exact numeric representation is a wire-format decision. */
export type ProtocolVersion = Nominal<number, "ProtocolVersion">;

/** A negotiated partition minor version. */
export type ProtocolMinor = Nominal<number, "ProtocolMinor">;

/**
 * The caller’s proposed minor versions by partition, or the versions agreed during negotiation. Each
 * shared partition uses the lower of the two supported versions.
 */
export type FeatureSet = ReadonlyMap<Partition, ProtocolMinor>;

/** The closed set of roles that may be requested and then independently established. */
export type SessionRole =
  | { readonly kind: "Reader" }
  | { readonly kind: "Writer"; readonly scope: ScopeId }
  | { readonly kind: "Operator" };

/** The fixed authority target selected when a session opens. */
export type SessionTarget =
  | { readonly kind: 'Daemon' }
  | { readonly kind: 'Pipeline'; readonly project: Uint8Array };

/** The only request payload for opening a session. Session resumption is unsupported. */
export interface Hello {
  readonly target: SessionTarget;
  /** The non-negotiated protocol major version. */
  readonly protocolVersion: ProtocolVersion;
  /** The caller's per-partition feature proposal. */
  readonly features: FeatureSet;
  /** Roles requested but not yet established. */
  readonly requestedRoles: ReadonlySet<SessionRole>;
}

/** The response to a successful session establishment request. */
export interface Established {
  readonly target: SessionTarget;
  /** The agreed protocol major version. */
  readonly protocolVersion: ProtocolVersion;
  /** The lower of the two proposed minor versions for each partition supported by both sides. */
  readonly features: FeatureSet;
  /** Roles actually established by the engine. */
  readonly roles: ReadonlySet<SessionRole>;
  /** Trust derived from the selected transport channel. */
  readonly trust: TransportTrust;
  /** A new authority-neutral session token. */
  readonly token: SessionToken;
}

/** A request to close the session gracefully. It does not implicitly cancel operations. */
export interface Goodbye {
  /** The session-mechanics verb discriminant. */
  readonly kind: "Goodbye";
}

/** The canonical local source key of a child authored scope. */
export type ScopeName = Nominal<string, "ScopeName">;

/**
 * A scalar instance key excludes floating-point values, including `NaN` and signed zero, so that each
 * identity has a unique byte encoding.
 */
export type InstanceScalarKey = string | bigint | boolean;

/**
 * A scope segment identifies a name or an instance. Its wire representation is `[1, name]` or
 * `[2, of, key]`, respectively.
 */
export type ScopeSegment = BoundaryPortScopeSegment;

/**
 * A concrete scope is instantiated when declared. A `Template` is instantiated only when a
 * `ScopeSegment` names an instance of it.
 */
export type ScopeRole = "Concrete" | "Template";

/**
 * The scope declaration carried by `UpsertScope`. Actors, wires and child scopes have their own
 * declarations with addresses under this scope.
 */
export interface ScopeDeclaration {
  /** When the scope’s contents are instantiated. */
  readonly role: ScopeRole;
}

/** A daemon catalog actor type name. */
export type ActorTypeId = Nominal<string, "ActorTypeId">;

/** The three runtime flags stored on each authored actor. */
export interface ActorFlags {
  /** Whether actor computation is bypassed. */
  readonly bypass: boolean;
  /** Whether the actor suppresses ordinary emissions. Error emissions still pass through. */
  readonly mute: boolean;
  /** Whether the actor stops consuming inputs. */
  readonly pause: boolean;
}

/** The complete normalized declaration supplied when an actor is upserted. */
export interface ActorDeclaration {
  /** The daemon catalog actor type name. */
  readonly actorType: ActorTypeId;
  /** The normalized first-order configuration value. */
  readonly config: CircularValue;
  /** Slots holding the last emission from a declared outlet. */
  readonly configRefs?: readonly {
    readonly slot: readonly string[];
    readonly from: { readonly actor: { readonly scope: readonly ScopeSegment[]; readonly local: string }; readonly port: string };
  }[];
}

/** Which delivery to drop when a best-effort wire reaches capacity. */
export type ShedPolicy = "DropNewest" | "DropOldest";

/** The delivery policies available for a wire. */
export type DeliveryPolicy =
  | { readonly mode: "BestEffort"; readonly onFull: ShedPolicy }
  | "Lossless"
  | "Durable";

/** The delivery policy and capacity for a declared wire. */
export interface WirePolicy {
  /** The delivery behavior used when accepted work reaches capacity. */
  readonly delivery: DeliveryPolicy;
  /** An optional positive limit on the number of outstanding deliveries. */
  readonly capacity?: bigint;
}

/** The declared delay in seconds, expressed as a fraction. The daemon checks that the fraction is in lowest terms. */
export interface DeclaredDelay {
  readonly num: bigint;
  readonly den: bigint;
}

/** The kind and configuration of one wire preprocessing step. */
export interface PreprocessStep {
  /** The closed table `PreprocessKind` from `@circular/protocol/tables`. */
  readonly kind: (typeof ClosedTables.PreprocessKind)[number];
  readonly config: CircularValue;
}

export interface EdgeAttributes {
  /** The inlet’s preprocessing steps, in order. Omitting this field gives an empty chain. */
  readonly preprocess?: readonly PreprocessStep[];
  /** Declared physical delay in rational seconds, including zero. */
  readonly delay: DeclaredDelay;
  /** The delivery policy and capacity the receiving inlet applies to this wire. */
  readonly policy: WirePolicy;
}

/** Addressed declaration targets and embedded identities. */
export interface DeclarationAddressDomain {
  /** The embedded actor identity. */
  readonly actorKey: BoundaryPortActorKey;
  /** The representation of an actor address in this domain. */
  readonly actor: unknown;
  /** The representation of a wire address in this domain. */
  readonly edge: unknown;
  /** The representation of a scope address in this domain. */
  readonly scope: unknown;
  /** The representation of an export mount address in this domain. */
  readonly exportMount: unknown;
  /** The representation of an annotation address in this domain. */
  readonly annotation: unknown;
  /** The representation of a presentation owner address in this domain. */
  readonly presentationOwner: unknown;
}

/** An absolute export-mount identity that includes its authored scope. */
export type AbsoluteExportAddress = AbsoluteAddressDomain["exportMount"];

/** An absolute annotation identity that includes its authored scope. */
export type AbsoluteAnnotationAddress = AbsoluteAddressDomain["annotation"];

/** An address for an actor, relative to the snapshot’s synthetic root. */
export type RelativeActorAddress = RelativeAddressDomain["actor"];

/** An address for a wire, relative to the snapshot’s synthetic root. */
export type RelativeEdgeAddress = RelativeAddressDomain["edge"];

/** An address for a scope, relative to the snapshot’s synthetic root. */
export type RelativeScopeAddress = RelativeAddressDomain["scope"];

/** An address for an export mount, relative to the snapshot’s synthetic root. */
export type RelativeExportAddress = RelativeAddressDomain["exportMount"];

/** An address for an annotation, relative to the snapshot’s synthetic root. */
export type RelativeAnnotationAddress = RelativeAddressDomain["annotation"];

export type PresentationOwner<A, N> = { readonly actor: A; readonly annotation?: never } | { readonly annotation: N; readonly actor?: never };

type Address<Arm, Key> = { readonly arm: Arm; readonly value: Key };
type EdgeKey = {
  readonly from: PortEndpoint<DeclarationAddressDomain>;
  readonly to: PortEndpoint<DeclarationAddressDomain>;
  readonly ordinal: number;
};

interface AddressDomain<Arm extends "absolute" | "relative"> extends DeclarationAddressDomain {
  readonly actor: Address<Arm, BoundaryPortActorKey>;
  readonly edge: Address<Arm, EdgeKey>;
  readonly scope: Address<Arm, BoundaryPortActorKey["scope"]>;
  readonly exportMount: Address<Arm, BoundaryPortActorKey>;
  readonly annotation: Address<Arm, BoundaryPortActorKey>;
  readonly presentationOwner: PresentationOwner<this["actor"], this["annotation"]>;
}

/** Mutation and accepted-history targets carry their full identity. */
export interface AbsoluteAddressDomain extends AddressDomain<"absolute"> {}

/** Snapshot targets are relative to the queried scope. */
export interface RelativeAddressDomain extends AddressDomain<"relative"> {}

/** A typed actor port endpoint in one declaration address domain. */
export interface PortEndpoint<D extends DeclarationAddressDomain> {
  /** The embedded actor identity. */
  readonly actor: D["actorKey"];
  /** The specification-owned port identity. */
  readonly port: string;
}

/** A declared wire and its attributes. Both endpoints and the ordinal determine its key. */
export interface EdgeDeclaration<D extends DeclarationAddressDomain> {
  /** The source endpoint. */
  readonly from: PortEndpoint<D>;
  /** The target endpoint. */
  readonly to: PortEndpoint<D>;
  /** The ordinal that distinguishes parallel wires with the same endpoints. */
  readonly ordinal: NonNegativeInteger;
  /** The complete normalized wire attributes, encoded under the key `attrs`. */
  readonly attrs: EdgeAttributes;
}

/** A write-capable child input boundary reference used only by an export request role. */
export interface BoundaryPortReference<D extends DeclarationAddressDomain> {
  /** The child boundary actor. */
  readonly actor: D["actorKey"];
  /** The exact child input's internal outlet. */
  readonly port: string;
}

/** A read-only observed port reference used by non-request export roles. */
export interface ObservedPortReference<D extends DeclarationAddressDomain> {
  /** The observed authored actor. */
  readonly actor: D["actorKey"];
  /** The observed output port. */
  readonly port: string;
}

/** An opaque registered operation declaration attached to one export surface. */
export type OperationDeclaration = Nominal<string, "OperationDeclaration">;

/** The fixed set of roles for an export surface. Each binding is optional. */
export interface ExportRoleBindings<D extends DeclarationAddressDomain> {
  /** Optional writable child input boundary. */
  readonly request: BoundaryPortReference<D> | null;
  /** Optional read-only progress output. */
  readonly progress: ObservedPortReference<D> | null;
  /** Optional read-only result output. */
  readonly result: ObservedPortReference<D> | null;
  /** Optional read-only error output. */
  readonly error: ObservedPortReference<D> | null;
}

/** The full export value replaced by one export-mount upsert. */
export interface ExportMountDeclaration<D extends DeclarationAddressDomain> {
  /** The closed fixed-role bindings. */
  readonly roles: ExportRoleBindings<D>;
  /** Optional operations declared for the surface as a whole. */
  readonly operations: OperationDeclaration | null;
  /** The complete builder tree as a core Value. Omit this field to remove the tree. An explicit Null is preserved. */
  readonly surface?: CircularValue;
}

/** A signed integer layout coordinate: one wire integer is one layout unit. */
export type LayoutCoordinate = Nominal<number, "LayoutCoordinate">;

/** An absolute authored point in a parent scope's coordinate system, in layout units. */
export interface Point {
  /** Horizontal coordinate, positive to the right. */
  readonly x: LayoutCoordinate;
  /** Vertical coordinate, positive downward. */
  readonly y: LayoutCoordinate;
}

/** A non-negative authored size in logical layout units. */
export interface Size {
  /** Width in logical layout units. */
  readonly w: NonNegativeInteger;
  /** Height in logical layout units. */
  readonly h: NonNegativeInteger;
}

/** An authored board-grid position and extent. */
export interface BoardPlacement {
  /** Zero-based board column. */
  readonly col: NonNegativeInteger;
  /** Zero-based board row. */
  readonly row: NonNegativeInteger;
  /** Positive column span. */
  readonly w: PositiveInteger;
  /** Positive row span. */
  readonly h: PositiveInteger;
}

/** A canonical presentation group name. */
export type GroupName = Nominal<string, "GroupName">;

/** A registered static view selection name. */
export type ViewKind = Nominal<string, "ViewKind">;

/** Placement before or after the target actor. */
export type RelativeRelation = (typeof ClosedTables.Relation)[number]["name"];

/** A same-axis alignment relationship. */
export type AlignmentAxis = (typeof ClosedTables.Axis)[number]["name"];

/** The allowed layout anchors for an authored presentation. */
export type PresentationAnchor<D extends DeclarationAddressDomain> =
  | "Flow"
  | { readonly kind: "Relative"; readonly target: D["actorKey"]; readonly relation: RelativeRelation }
  | { readonly kind: "Align"; readonly target: D["actorKey"]; readonly axis: AlignmentAxis };

/** A full normalized actor presentation value; null denotes explicit field absence. */
export interface Presentation<D extends DeclarationAddressDomain> {
  /** Optional user-facing label. */
  readonly label: string | null;
  /** Optional adjacency group. */
  readonly group: GroupName | null;
  /** Optional Flow, Relative or Align anchor. */
  readonly anchor: PresentationAnchor<D> | null;
  /** Optional fixed authored point. */
  readonly fixed: Point | null;
  /** Optional explicit authored size. */
  readonly size: Size | null;
  /** Optional explicit board placement. */
  readonly board: BoardPlacement | null;
  /** Optional registered view selection. */
  readonly view: { readonly kind: string; readonly config: unknown } | null;
  /** Whether a container is authored as collapsed. */
  readonly collapsed: boolean;
}

/** The annotation kinds outside executable graph semantics. */
export type AnnotationKind = (typeof ClosedTables.AnnotationKind)[number]["name"];

/**
 * An annotation upsert replaces the entire annotation. The protocol defines no placement value for
 * annotations, and the encoder rejects a `placement` key.
 */
export interface AnnotationDeclaration<D extends DeclarationAddressDomain> {
  /** The closed annotation kind. */
  readonly kind: AnnotationKind;
  /**
   * The set of actors this annotation refers to. The encoder sorts the references canonically and
   * rejects duplicates.
   */
  readonly refs: readonly D["actorKey"][];
  /** Static annotation text. */
  readonly body: string;
}

/**
 * An `Edit` message contains the target scope, a client-chosen key, an optional precondition, the
 * environment and the ordered content commands.
 */
export interface EditCommand<D extends DeclarationAddressDomain = AbsoluteAddressDomain> {
  /** The declaration tag. */
  readonly kind: Exclude<(typeof ClosedTables.DeclarationCommand)[number], (typeof ClosedTables.ContentKind)[number]>;
  /**
   * The edited scope, expressed as a list of segments from the root. Both `authoring-snapshot` and
   * `authoring.edit-admission` use this format.
   */
  readonly scope: readonly ScopeSegment[];
  /**
   * The client-chosen key recorded with this commit. Submitting the same edit again with the same key
   * returns the original response.
   */
  readonly commitId: CommitId;
  /** The authoring revision the edit expects. Without it the edit carries no precondition. */
  readonly expectedRevision?: CurrentAuthoringRevision;
  /** The authoring environment the commands were lowered under. */
  readonly expectedEnvironment: AuthoringEnvironment;
  /** The content commands, in order. */
  readonly commands: readonly DeclarationContentCommand<D>[];
}

/** Replaces the declaration at the actor key with a complete normalized declaration. */
export interface UpsertActorCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "UpsertActor";
  /** The domain-bound actor key. */
  readonly actor: D["actor"];
  /** The complete normalized actor value. */
  readonly declaration: ActorDeclaration;
}

/** Explicitly removes one authored actor. */
export interface RetireActorCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "RetireActor";
  /** The domain-bound actor key to retire. */
  readonly actor: D["actor"];
}

/** Replaces the value at the wire key with a complete normalized declaration. */
export interface UpsertEdgeCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "UpsertEdge";
  /** The wire key in this address domain. */
  readonly edge: D["edge"];
  /** The complete normalized wire value. */
  readonly declaration: EdgeDeclaration<D>;
}

/** Disconnects and retires the declared wire. */
export interface RetireEdgeCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "RetireEdge";
  /** The key of the wire to retire, in this address domain. */
  readonly edge: D["edge"];
}

/**
 * Replaces the complete declaration at a scope address, just as `UpsertActor` does for an actor. To
 * instantiate a scope, use an address ending in an instance segment. The same command handles
 * instantiation during self-modification. The declaration contains only the role. The daemon derives
 * the boundary from the child program.
 */
export interface UpsertScopeCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "UpsertScope";
  /** The scope's own address. */
  readonly scope: D["scope"];
  /** The complete normalized scope value. */
  readonly declaration: ScopeDeclaration;
}

/**
 * Retires a scope and its subtree. Supply only the target address. Its existing declaration
 * identifies what is removed.
 */
export interface RetireScopeCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "RetireScope";
  /** The scope address to retire. */
  readonly scope: D["scope"];
}

/** Moves a sequence of existing authored actors into an existing scope without retiring them. */
export interface MoveToScopeCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "MoveToScope";
  /** The actor addresses to move, in this address domain. An empty list is valid at the structural level. */
  readonly actors: readonly D["actor"][];
  /** The existing destination scope. */
  readonly target: D["scope"];
}

/** Replaces one export mount with its full role, operation and surface declaration. */
export interface UpsertExportMountCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "UpsertExportMount";
  /** The domain-bound export mount key. */
  readonly mount: D["exportMount"];
  /** The complete export declaration. */
  readonly declaration: ExportMountDeclaration<D>;
}

/** Explicitly retires one export mount. */
export interface RetireExportMountCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "RetireExportMount";
  /** The domain-bound export mount key to retire. */
  readonly mount: D["exportMount"];
}

/** Replaces one annotation with a complete static annotation value. */
export interface UpsertAnnotationCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "UpsertAnnotation";
  /** The domain-bound annotation key. */
  readonly annotation: D["annotation"];
  /** The complete annotation value. */
  readonly declaration: AnnotationDeclaration<D>;
}

/** Explicitly retires one annotation. */
export interface RetireAnnotationCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "RetireAnnotation";
  /** The domain-bound annotation key to retire. */
  readonly annotation: D["annotation"];
}

/** Changes only supplied presentation axes; null clears an optional axis. */
export interface SetPresentationCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "SetPresentation";
  /** The domain-bound presentation owner. */
  readonly owner: D["presentationOwner"];
  /** Omitted fields keep their values from the current presentation. */
  readonly presentation: Partial<Presentation<D>>;
}

/** Sets the complete closed live-flag value for one actor. */
export interface SetFlagsCommand<D extends DeclarationAddressDomain> {
  /** The declaration tag. */
  readonly kind: "SetFlags";
  /** The domain-bound actor key. */
  readonly actor: D["actor"];
  /** The complete closed flag set. */
  readonly flags: ActorFlags;
}

/** Compacted Template declarations sent through the Declaration partition, with addresses relative to the root. */
export interface UpsertTemplateCommand {
  readonly kind: "UpsertTemplate";
  readonly name: string;
  readonly commands: readonly (ReconstructiveDeclarationCommand<RelativeAddressDomain> | UpsertTemplateCommand)[];
}
export interface RetireTemplateCommand {
  readonly kind: "RetireTemplate";
  readonly name: string;
}

/**
 * The shared declaration command union used by live mutation, accepted history, and reconstruction:
 * one command per generated `DeclarationCommand` name.
 */
export type DeclarationCommand<D extends DeclarationAddressDomain> = {
  readonly Edit: EditCommand<D>;
  readonly UpsertActor: UpsertActorCommand<D>;
  readonly RetireActor: RetireActorCommand<D>;
  readonly UpsertEdge: UpsertEdgeCommand<D>;
  readonly RetireEdge: RetireEdgeCommand<D>;
  readonly UpsertScope: UpsertScopeCommand<D>;
  readonly RetireScope: RetireScopeCommand<D>;
  readonly MoveToScope: MoveToScopeCommand<D>;
  readonly UpsertExportMount: UpsertExportMountCommand<D>;
  readonly RetireExportMount: RetireExportMountCommand<D>;
  readonly UpsertAnnotation: UpsertAnnotationCommand<D>;
  readonly RetireAnnotation: RetireAnnotationCommand<D>;
  readonly SetPresentation: SetPresentationCommand<D>;
  readonly SetFlags: SetFlagsCommand<D>;
  readonly UpsertTemplate: UpsertTemplateCommand;
  readonly RetireTemplate: RetireTemplateCommand;
}[(typeof ClosedTables.DeclarationCommand)[number]];

/** The content commands an edit can contain. */
export type DeclarationContentCommand<D extends DeclarationAddressDomain> = Exclude<
  DeclarationCommand<D>,
  { readonly kind: EditCommand<D>["kind"] }
>;

/** The exact reconstructive subset emitted by an authored-state snapshot. */
export type ReconstructiveDeclarationCommand<D extends DeclarationAddressDomain> = Extract<
  DeclarationContentCommand<D>,
  | UpsertScopeCommand<D>
  | UpsertActorCommand<D>
  | UpsertEdgeCommand<D>
  | UpsertExportMountCommand<D>
  | UpsertAnnotationCommand<D>
  | SetPresentationCommand<D>
  | UpsertTemplateCommand
>
  | SetFlagsCommand<D>;

/** A compacted current-state reconstruction made only from existing declaration commands. */
export type CompactedDeclarationCommandList = readonly ReconstructiveDeclarationCommand<RelativeAddressDomain>[];

/** One edit of the authored state under one scope, sent by `edit(session, request)` in `@circular/client`. */
export type EditRequest = Omit<EditCommand<AbsoluteAddressDomain>, "kind">;

/** A before/after revision pair for one affected authored scope. */
export interface RevisionTransition {
  /** Authoring revision before the accepted commit. */
  readonly authoringBefore: CurrentAuthoringRevision;
  /** Authoring revision after the accepted commit. */
  readonly authoringAfter: CurrentAuthoringRevision;
  /** Topology revision before the accepted commit. */
  readonly topologyBefore: CurrentTopologyRevision;
  /** Topology revision after the accepted commit. */
  readonly topologyAfter: CurrentTopologyRevision;
}

/** Durable metadata atomically published with one accepted authoring commit. */
export interface AcceptedCommitMetadata {
  /** The project-global occurrence cursor assigned to the commit. */
  readonly cursor: StructureCursor;
  /** The scope the edit targeted. */
  readonly targetScope: ScopeId;
  /** Complete transitions for every affected scope and authored ancestor. */
  readonly revisions: ReadonlyMap<ScopeId, RevisionTransition>;
  /** Authoring environment before the commit. */
  readonly beforeEnvironment: AuthoringEnvironment;
  /** Authoring environment after the commit. */
  readonly afterEnvironment: AuthoringEnvironment;
}

/** Metadata from an accepted session Edit. */
export interface EditAnswerMetadata extends AcceptedCommitMetadata {
  /** The position of the acceptance record in the root records stream. */
  readonly recordsCursor: RecordsCursor;
}

/** The flat wire name of a registered query. The list of names is defined outside the client package. */
export type QueryName = Nominal<string, "QueryName">;

/** Whether a registered query is one-shot or cursor-paged. */
export type QueryPaging = "none" | "cursor";

/** The consistency-anchor family registered for one query. */
export type AnchorKind = "Topology" | "AuthoringSnapshot" | "Records";

/** A feature-owned typed descriptor for one registered query. */
export interface QueryDescriptor<Args, Item, Anchor, Paging extends QueryPaging = "cursor"> {
  /** The registered flat wire name. */
  readonly name: QueryName;
  /** The registered paging policy. */
  readonly paging: Paging;
  /** The registered consistency-anchor family. */
  readonly anchorKind: AnchorKind;
  /** Compile-time argument witness, absent from wire values. */
  readonly [queryArguments]?: Args;
  /** Compile-time item witness, absent from wire values. */
  readonly [queryItems]?: Item;
  /** Compile-time anchor witness, absent from wire values. */
  readonly [queryAnchors]?: Anchor;
}

/** An opaque registration-specific cursor position. */
export type CursorPosition = Nominal<Uint8Array, "CursorPosition">;

/** An opaque cursor domain specific to a registration and its schema. */
export type CursorDomain = Nominal<string, "CursorDomain">;

/** A cursor that carries both its immutable anchor and its opaque position. */
export interface QueryCursor<Anchor> {
  /** The consistency anchor this cursor cannot cross. */
  readonly anchor: Anchor;
  /** The registration-specific cursor domain. */
  readonly domain: CursorDomain;
  /** Opaque position bytes represented by the negotiated codec. */
  readonly position: CursorPosition;
}

/** A positive page bound and optional continuation cursor. */
export interface PageRequest<Anchor> {
  /** Maximum item count requested for this page. */
  readonly limit: PositiveInteger;
  /** A cursor returned by the immediately preceding page, or null for the first page. */
  readonly cursor: QueryCursor<Anchor> | null;
}

/** A page that requires another request at the included cursor. */
export interface MoreQueryPage<Item, Anchor> {
  /** The exclusive end of each producer’s prefix when this response was captured. */
  readonly cut?: ReplayCut;
  /**
   * An empty cut means the server folded from the beginning because `since` named an unknown position
   * or went beyond the available prefix.
   */
  readonly folded_from?: ReplayCut;
  /** The daemon’s certificate for the cut it reached. Absent if there is no validated cut. */
  readonly reached?: {
    readonly revision_epoch: import("@circular/protocol/actor-query").CircularUInt;
    readonly cut: ReplayCut;
  };
  /** The page's immutable consistency anchor. */
  readonly anchor: Anchor;
  /** Ordered items in this finite page. */
  readonly items: readonly Item[];
  /** The explicit non-terminal marker. */
  readonly terminal: "More";
  /** The only cursor valid for the next page request. */
  readonly next: QueryCursor<Anchor>;
}

/** The final successful page in a finite query response. */
export interface CompleteQueryPage<Item, Anchor> {
  /** The exclusive end of each producer’s prefix when this response was captured. */
  readonly cut?: ReplayCut;
  /**
   * An empty cut means the server folded from the beginning because `since` named an unknown position
   * or went beyond the available prefix.
   */
  readonly folded_from?: ReplayCut;
  /** The daemon’s certificate for the cut it reached. Absent if there is no validated cut. */
  readonly reached?: {
    readonly revision_epoch: import("@circular/protocol/actor-query").CircularUInt;
    readonly cut: ReplayCut;
  };
  /** The page's immutable consistency anchor. */
  readonly anchor: Anchor;
  /** Ordered items in this final page. */
  readonly items: readonly Item[];
  /** The explicit normal terminal marker. */
  readonly terminal: "Complete";
}

/** A diagnostic terminal page that preserves preceding partial items. */
export interface DiagnosticQueryPage<Item, Anchor> {
  /** The exclusive end of each producer’s prefix when this response was captured. */
  readonly cut?: ReplayCut;
  /**
   * An empty cut means the server folded from the beginning because `since` named an unknown position
   * or went beyond the available prefix.
   */
  readonly folded_from?: ReplayCut;
  /** The daemon’s certificate for the cut it reached. Absent if there is no validated cut. */
  readonly reached?: {
    readonly revision_epoch: import("@circular/protocol/actor-query").CircularUInt;
    readonly cut: ReplayCut;
  };
  /** The invalidated or failed consistency anchor. */
  readonly anchor: Anchor;
  /** Ordered items accepted before diagnostic termination. */
  readonly items: readonly Item[];
  /** The explicit diagnostic terminal marker. */
  readonly terminal: "Diagnostic";
  /** The diagnostic that ended this finite stream. */
  readonly diagnostic: Diagnostic;
}

/** The closed page-response union. */
export type QueryPage<Item, Anchor> =
  | MoreQueryPage<Item, Anchor>
  | CompleteQueryPage<Item, Anchor>
  | DiagnosticQueryPage<Item, Anchor>;

/** A wire query request whose descriptor owner determines argument and item codecs. */
export interface QueryRequest<Args, Anchor> {
  /** Starting coordinates for the first page. Subsequent pages use the continuation cursor as usual. */
  readonly since?: ReplayCut;
  /**
   * The replay lens handle’s `correlation` key. Omit it for a live read. Do not supply both `lens`
   * and `upto`.
   */
  readonly lens?: bigint;
  /** The registered flat query name. */
  readonly name: QueryName;
  /** Registered first-order query arguments. */
  readonly args: Args;
  /** Paging state, or null for a non-paged registration. */
  readonly page: PageRequest<Anchor> | null;
}

/** A flat registered subscription target name. */
export type TargetName = Nominal<string, "TargetName">;

/** The three server-selected subscription delivery disciplines. */
export type DeliveryDiscipline = "lossless" | "conflated" | "credit";

/** A feature-owned typed descriptor for one registered subscription target. */
export interface SubscriptionDescriptor<
  Args,
  Frame,
  Anchor,
  Discipline extends DeliveryDiscipline,
> {
  /** The registered flat target name. */
  readonly name: TargetName;
  /** The server-owned delivery discipline. */
  readonly discipline: Discipline;
  /** Compile-time argument witness, absent from wire values. */
  readonly [subscriptionArguments]?: Args;
  /** Compile-time frame witness, absent from wire values. */
  readonly [subscriptionFrames]?: Frame;
  /** Compile-time anchor witness, absent from wire values. */
  readonly [subscriptionAnchors]?: Anchor;
}

/** A registered subscription target and its first-order arguments. */
export interface SubscriptionTarget<Args> {
  /** The registered flat target name. */
  readonly name: TargetName;
  /** Arguments in the format defined by the target registration. */
  readonly args: Args;
}

/** A successful subscription opening, including server-owned policy values. */
export interface SubscriptionOpened<Anchor, Discipline extends DeliveryDiscipline> {
  /** The correlation ID that identifies this subscription until it ends. */
  readonly correlation: CorrelationId;
  /** The delivery discipline selected by target registration. */
  readonly discipline: Discipline;
  /** The fixed retention depth selected by target registration. */
  readonly retentionDepth: NonNegativeInteger;
  /** The catch-up/live consistency anchor. */
  readonly anchor: Anchor;
}

/** A lossless subscription data frame. */
export interface LosslessFrame<Payload, Anchor> {
  /** The data-frame discriminant. */
  readonly kind: "Data";
  /** The registration-owned payload. */
  readonly payload: Payload;
  /** The frame's consistency anchor. */
  readonly anchor: Anchor;
}

/** An opaque conflation slot key selected by target registration. */
export type SlotKey = Nominal<string, "SlotKey">;

/** A conflated subscription data frame with explicit loss accounting. */
export interface ConflatedFrame<Payload, Anchor> {
  /** The data-frame discriminant. */
  readonly kind: "Data";
  /** The registration-owned payload. */
  readonly payload: Payload;
  /** The frame's consistency anchor. */
  readonly anchor: Anchor;
  /** The registration-selected slot, or null when the target has one implicit slot. */
  readonly slot: SlotKey | null;
  /** The number of prior pending values overwritten in this slot. */
  readonly folded: NonNegativeInteger;
}

/** A credit-disciplined data frame with the remaining unpublished item count. */
export interface CreditFrame<Payload, Anchor> {
  /** The data-frame discriminant. */
  readonly kind: "Data";
  /** The registration-owned payload. */
  readonly payload: Payload;
  /** The frame's consistency anchor. */
  readonly anchor: Anchor;
  /** Items not yet published after this frame in the same world snapshot (u64). */
  readonly pending_after: import("@circular/protocol/actor-query").CircularUInt;
}

/** The unique retained-to-live transition marker in every subscription stream. */
export interface RetentionComplete<Anchor> {
  /** The transition-frame discriminant. */
  readonly kind: "RetentionComplete";
  /** The cut shared by retained and subsequent live frames. */
  readonly anchor: Anchor;
  /** Number of retained frames delivered before this marker. */
  readonly delivered: import("@circular/protocol/actor-query").CircularUInt;
}

/** Opaque bytes identifying the retention floor or authoring cursor reported by ResetRequired. */
export type ResetFloorOrCursor = Nominal<Uint8Array, "ResetFloorOrCursor">;

/**
 * The closed subscription-termination reason union: one arm per generated `SubscriptionEndReason`
 * row, carrying its own fields. `unknown` marks an arm with no fields.
 */
export type SubscriptionEndReason = {
  [Kind in (typeof ClosedTables.SubscriptionEndReason)[number]["name"]]: { readonly kind: Kind } & {
    readonly ByClient: unknown;
    readonly ConsumerBehind: unknown;
    readonly TargetGone: unknown;
    readonly Withdrawn: unknown;
    readonly SessionClosed: unknown;
    readonly ResetRequired: { readonly floorOrCursor: ResetFloorOrCursor };
    readonly ScopeGone: { readonly cursor: StructureCursor };
    readonly IncompatibleClient: {
      readonly requiredEnvironment: {
        readonly declaration_schema: Uint8Array;
        readonly spec_set: Uint8Array;
      };
    };
    /** The target has delivered all frames in its finite response. */
    readonly Complete: unknown;
  }[Kind];
}[(typeof ClosedTables.SubscriptionEndReason)[number]["name"]];

/** The terminal value of a subscription stream. */
export interface SubscriptionEnded<Anchor> {
  /** The terminal-frame discriminant. */
  readonly kind: "Ended";
  /** The closed reason that determines the caller's recovery action. */
  readonly reason: SubscriptionEndReason;
  /** The registered diagnostic code for this termination site. */
  readonly diagnostic: Diagnostic;
  /** The last valid stream anchor. */
  readonly anchor: Anchor;
}

/** A positive frame-credit grant for one live credit subscription. */
export interface CreditRequest {
  /** The subscription correlation identity. */
  readonly subscription: CorrelationId;
  /** Positive number of additional frames accepted by the consumer. */
  readonly amount: PositiveInteger;
}

/** A request to terminate one live subscription by its correlation identity. */
export interface UnsubscribeRequest {
  /** The subscription correlation identity. */
  readonly subscription: CorrelationId;
}

/** Each frame on the credit-based authoring commit subscription carries one accepted edit. */
export interface AuthoringCommitFrame {
  /** The accepted edit: its request key and its accepted commands with absolute addresses. */
  readonly edit: {
    /** The key the client supplied with the edit. */
    readonly commitId: CommitId;
    /** The accepted commands, in order: one arm per generated `ContentKind` name. */
    readonly commands: readonly ({
      readonly [Command in DeclarationContentCommand<AbsoluteAddressDomain> as Command["kind"]]: Command;
    } & {
      readonly ReplaceAuthoringEnvironment: {
        /** A recorded environment transition; this is not a live declaration command. */
        readonly kind: "ReplaceAuthoringEnvironment";
        /** The environment carried by the accepted record. */
        readonly replacement: {
          /** The recorded declaration schema identity. */
          readonly declarationSchema: Uint8Array;
          /** The recorded specification set identity. */
          readonly specSet: Uint8Array;
        };
      };
    })[(typeof ClosedTables.ContentKind)[number]][];
  };
  /** Metadata atomically committed with the edit. */
  readonly metadata: AcceptedCommitMetadata;
  /**
   * The snapshot rows changed by this edit, with absolute addresses. They include changes the daemon
   * derives when applying the edit, such as boundary synthesis and rewiring for MoveToScope and
   * cascading retirements. Retirement rows come first. Each removes one key, and `RetireActor` also
   * removes the actor’s presentation. To reconstruct a later snapshot, apply the frames after the
   * snapshot’s anchor cursor to its rows in order.
   */
  readonly delta: readonly (
    | ReconstructiveDeclarationCommand<AbsoluteAddressDomain>
    | RetireTemplateCommand
    | RetireScopeCommand<AbsoluteAddressDomain>
    | RetireActorCommand<AbsoluteAddressDomain>
    | RetireEdgeCommand<AbsoluteAddressDomain>
    | RetireExportMountCommand<AbsoluteAddressDomain>
    | RetireAnnotationCommand<AbsoluteAddressDomain>
  )[];
}

/** Arguments for the protocol-owned authoring commit subscription target. */
export interface AuthoringCommitArguments {
  /** Only commits whose revision map contains this scope are included. */
  readonly scope: ScopeId;
  /** Last snapshot or commit cursor already incorporated by the caller. */
  readonly after: StructureCursor;
  /** The 32-byte project ID of the pipeline that issued the `after` cursor. */
  readonly project: Uint8Array;
}

/**
 * A non-empty, opaque byte string chosen by the client as the retry key for export injection. Use a
 * Uint8Array. An array of numbers encodes as an `Array` of Floats, which `decode_inject` rejects with
 * `WrongCarrier { key: "idempotency" }`. The published vectors use `Bytes(1 bytes: [01])`.
 */
export type InjectionKey = Nominal<Uint8Array, "InjectionKey">;

/** The exact export-surface event injection payload. */
export interface InjectRequest {
  /**
   * The scope and name used in the mount’s `UpsertExportMount` declaration. Use `scope: []` for a
   * root-scope mount. Names are unique only within a scope, so a name alone is insufficient. Only a
   * declared export mount can receive the injection.
   */
  readonly mount: { readonly scope: readonly ScopeSegment[]; readonly local: ExportName };
  /** The first-order event payload. */
  readonly payload: CircularValue;
  /** The required client-chosen retry identity. */
  readonly idempotency: InjectionKey;
}

export type TypeKeysRequest = Pick<InjectRequest, "mount" | "payload">;

/** The grid measured by a viewer of the actor's terminal session. */
export interface ResizeTerminalRequest {
  readonly actor: BoundaryPortActorKey;
  readonly cols: number | bigint;
  readonly rows: number | bigint;
}

/**
 * An accepted `InjectAck` carries only wire tag `1`, corresponding to Rust
 * `CommandResult::Accepted(Accepted::Nothing)` in
 * `crates/protocol/src/declaration_payload/result.rs`. Read the arrival stamp from the receiving
 * boundary’s record. The acknowledgment contains no recorded fact.
 */
export type InjectionAccepted = undefined;

/** The two terminal decisions available for a pending approval item. */
export type ApprovalDecision = "Approve" | "Deny";

/**
 * A durable approval decision request.
 *
 * The pending effect belongs to this pipeline. The decision checks whether
 * that item is still pending, independently of other items in the queue.
 */
export interface ApprovalDecideRequest {
  /** The pending effect whose approval this decides. */
  readonly item: EffectId;
  /**
   * The 32-byte project ID from the `runtime.approvals` row that named `item`. A session for another
   * pipeline rejects the decision with code 42.
   */
  readonly project: Uint8Array;
  /** The requested terminal decision. */
  readonly decision: ApprovalDecision;
}

/** A registered observation-control name. */
export type ObservationControlName = Nominal<string, "ObservationControlName">;

/** A durable registered observation-control transition. */
export interface SetObservationControlRequest {
  /** The registered control name. */
  readonly name: ObservationControlName;
  /** The registration-owned first-order value. */
  readonly value: CircularValue;
}

export type HarnessVersionStatus = (typeof import('./tables.generated.js').HarnessVersionStatus)[number];

export interface HarnessVersion {
  readonly status: HarnessVersionStatus;
  readonly installed?: string;
  readonly minimum?: string;
  readonly update?: string;
}

export interface HarnessPool {
  readonly policy: (typeof import('./tables.generated.js').HarnessRotation)[number];
  readonly accounts: readonly { readonly id: string; readonly home: string }[];
}

/**
 * A harness binding in the daemon’s settings document. Set `program` to the absolute path of the
 * executable for this harness name, or to `null` to remove the binding. The binding is local to this
 * machine. It is excluded from declarations, journal records and authoring revisions.
 */
export type SetAgentHarnessRequest = {
  readonly harnessPath: { readonly budgetMs: number | bigint };
  readonly name?: never;
  readonly program?: never;
  readonly settings?: never;
  readonly pool?: never;
} | {
  readonly harnessPath?: never;
  /**
   * Account homes and their rotation policy. Omit the pool for a single home. If the pool omits the
   * policy, it defaults to on_limit.
   */
  readonly pool?: Omit<HarnessPool, 'policy'> & { readonly policy?: HarnessPool['policy'] };
  /** Declared endpoint settings; forbidden when removing a binding. */
  readonly settings?: Readonly<Record<string, string>>;
  /** A harness name the daemon has an adapter for. */
  readonly name: string;
  /** The executable to bind, or `null` to erase the binding. */
  readonly program: string | null;
};

/** The accepted value of `SetAgentHarness` and `SetAgentTerminal`. No journal record is written, so `at` is `null`. */
export interface SetAgentHarnessAccepted {
  readonly at: null;
  /** Whether this command changed the named binding row or the saved harness_path text. */
  readonly changed: boolean;
}

/** One saved binding from the daemon's `agent.terminals` query. */
export interface AgentTerminalItem {
  /** The terminal binding's name. */
  readonly name: string;
  /** The executable saved in the settings document. */
  readonly program: string;
  /** Operator-supplied settings; declaration defaults are not copied here. */
  readonly settings: Readonly<Record<string, string>>;
  /** Resolved destinations in canonical spelling and declaration order. */
  readonly egress: readonly string[];
}

/** The accepted value of `CreatePipeline`: the new pipeline's ProjectId and the commit of its
 * creation record in that pipeline's own journal. */
export interface CreatePipelineAccepted {
  readonly project: Uint8Array;
  readonly at: CircularUInt;
}

/**
 * For an accepted `RenamePipeline` or `RetirePipeline` request, `at` is the position where the
 * pipeline’s edit actor recorded the request.
 */
export interface PipelineTransitionAccepted {
  readonly at: CircularUInt;
}

/** Evidence that a ledger transition was durably committed before its response. */
export interface LedgerTransitionAccepted {
  /** The stable key of the resulting fact. */
  readonly fact: string;
  /** The durable ledger revision containing the transition. */
  readonly revision: Digest;
}

/** Resume the pipeline served by this state directory. */
export type ResumeRequest = Readonly<Record<string, never>>;

/** One of the modes in the generated `PauseMode` table. Omitting the mode selects Pause. */
export type PauseMode = (typeof ClosedTables.PauseMode)[number]["name"];

/** A manual request to interrupt the standing pipeline. Omitting the mode selects Pause. */
export interface PauseRequest {
  readonly mode?: PauseMode;
}

/**
 * An accepted lifecycle transition for the standing pipeline, with one variant per row in the generated
 * `LifecycleAccepted` table.
 */
export type LifecycleAccepted = {
  [Kind in (typeof ClosedTables.LifecycleAccepted)[number]["name"]]: { readonly kind: Kind };
}[(typeof ClosedTables.LifecycleAccepted)[number]["name"]];

export declare function lifecycleResultFromValue(value: unknown): Result<LifecycleAccepted>;

/** A scope identity exactly as the daemon publishes it: `[1, name]` / `[2, of, key]` segments. */
export type ObservedScope = readonly (readonly [1n, string] | readonly [2n, string, InstanceTransitionKey])[];
/** A plan actor key exactly as the daemon publishes it: a scope and a local name. */
export interface ObservedActor {
  readonly scope: ObservedScope;
  readonly local: string;
}
/** An endpoint of a recorded wire. */
export interface DeadLetterEndpoint {
  readonly actor: ObservedActor;
  readonly port: string;
}
/** A declared wire, an outcome edge, or a reference encoded as `[3, from, actor, slot, installed]`. */
export type DeadLetterTarget =
  | readonly [1n, DeadLetterEndpoint, DeadLetterEndpoint, bigint]
  | readonly [2n, ObservedActor]
  | readonly [3n, DeadLetterEndpoint, ObservedActor, readonly string[], CircularUInt];
/** The closed table `DeadLetterReasonKind` from `@circular/protocol/tables`. */
export type DeadLetterReasonCode = (typeof ClosedTables.DeadLetterReasonKind)[number];
/**
 * For a `DeadLetterReason` value `{code, detail}`, `detail` is the declared name for
 * `actor_declared`, the cause for `processing`, and `null` for every other code.
 */
export type DeadLetterReason =
  | { readonly code: Exclude<DeadLetterReasonCode, "actor_declared" | "processing">; readonly detail: null }
  | { readonly code: "actor_declared"; readonly detail: string }
  | { readonly code: "processing"; readonly detail: unknown };
/** One decoded `dead.letters` item, with its subject preserved exactly as recorded. */
export interface DeadLetterItem {
  /** Stamp of the record for the rejected input. */
  readonly at: import('./internal/record-values.js').RecordStamp;
  /** The stamp of the emission or delivery that was dropped. The recorder’s observation time is separate. */
  readonly dropped: import('./internal/record-values.js').RecordStamp;
  /** The authored actor and its origin port. A `null` port is the recorded value. */
  readonly origin: { readonly actor: ObservedActor; readonly port: string | null };
  readonly reason: DeadLetterReason;
  /** The scope of the actor that recorded the rejected input. */
  readonly scope: ObservedScope;
  /** The recorded value that failed and the exact wire representation of its port shape. */
  readonly subject: { readonly shape: unknown; readonly value: unknown };
  /** The recorded failure location. If it is absent, the location is unknown. Do not infer it from the origin. */
  readonly target?: DeadLetterTarget;
  /** Recorded observation bucket in milliseconds; absent when the source carries none. */
  readonly observationBucket?: number;
}
/** `DeadLetterRow`: one item of a complete stream answer, with its position in that answer. */
export interface DeadLetterRow {
  /** Stamp of the record for the rejected input. */
  readonly at: import('./internal/record-values.js').RecordStamp;
  readonly dropped: import('./internal/record-values.js').RecordStamp;
  readonly ordinal: bigint;
  readonly actor: ObservedActor;
  readonly port: string | null;
  readonly target: DeadLetterTarget | null;
  readonly reason: DeadLetterReason;
  readonly scope: ObservedScope;
  readonly subject_shape: unknown;
  readonly subject: unknown;
  /** Recorded observation bucket in milliseconds; absent when the source carries none. */
  readonly observationBucket?: number;
}
/** `DeadLetterProjection` contains the rows selected from the stream for this state. */
export interface DeadLetterProjection {
  readonly rows: readonly DeadLetterRow[];
}
/**
 * Inlet outcomes in expansion order. UInt tag 1 identifies an input, tag 2 a suppressed element with
 * its wire and preprocessing step, and tag 3 a failure. Step indices identify instructions on the
 * wire. List indices identify elements.
 */
export type PreprocessElement =
  | readonly [CircularUInt, unknown, readonly [CircularUInt] | readonly [CircularUInt, DeadLetterReason]]
  | readonly [CircularUInt, { readonly edge: DeadLetterTarget; readonly step: { readonly index: CircularUInt; readonly kind: string } }]
  | readonly [CircularUInt, DeadLetterReason];
export declare function preprocessElementsFromValue(value: unknown): readonly PreprocessElement[];
export interface ActorLatestReceivedItem {
  readonly arrival: import('./internal/record-values.js').ActorEventsItem & { readonly kind: 'actor_arrival' };
  readonly elements: readonly PreprocessElement[];
}
/**
 * `PreprocessFailurePoint` identifies the recorded wire, the zero-based step index and the step kind.
 * The failed arm’s code has the form `<step kind>.<arm>` and is `null` if the record contains no
 * code.
 */
export interface PreprocessFailurePoint {
  readonly edge: DeadLetterTarget;
  readonly index: bigint;
  readonly kind: string;
  readonly code: string | null;
}
export declare const DEAD_LETTER_REASONS: readonly DeadLetterReasonCode[];
export declare function deadLetterReasonFromValue(value: unknown): DeadLetterReason;
export declare function deadLetterTargetFromValue(value: unknown): DeadLetterTarget;
export declare function deadLetterItemFromValue(value: unknown): DeadLetterItem;
/** `preprocess_failure_point`: `null` when the cause carries no location. */
export declare function preprocessFailurePoint(detail: unknown): PreprocessFailurePoint | null;
/** Returns the reason for an emission with an Err result (`[2, reason]`) or `null` for an Ok result (`[1]`). */
export declare function envelopeResultReason(
  result: readonly [CircularUInt] | readonly [CircularUInt, DeadLetterReason],
): DeadLetterReason | null;
/**
 * Like `decode_dead_letters`, decodes a complete response from wire values or decoded page items. An
 * invalid row causes the entire response to be rejected.
 */
export declare function decodeDeadLetters(anchor: unknown, items: readonly unknown[]): DeadLetterProjection;

/** An instance key is a scalar or an ordered tuple of scalars. Tuple boundaries are part of the key’s identity. */
export type InstanceTransitionKey = string | bigint | boolean | readonly (string | bigint | boolean)[];
/**
 * An `InstanceTransition` records the creation or retirement of one instance in `container`, the
 * instance-set scope.
 */
export type InstanceTransition = {
  readonly container: ObservedScope;
  readonly key: InstanceTransitionKey;
} & ({ readonly kind: "Minted"; readonly at: import('./internal/record-values.js').RecordStamp }
  | { readonly kind: "Retired" });
/** The incarnation phase recorded in a lifecycle transition. */
export type IncarnationPhase = (typeof ClosedTables.LifecyclePhase)[number]["name"];
/** An `IncarnationTransition` records a lifecycle step for one actor incarnation. Unused detail fields contain 0. */
export interface IncarnationTransition {
  readonly phase: IncarnationPhase;
  readonly actor: ObservedActor;
  readonly generation: bigint;
  readonly declaration_revision: bigint;
  readonly config_revision: bigint;
  readonly at: bigint;
  readonly retired: bigint;
  readonly prepared: bigint;
  readonly remaining: bigint;
  readonly next_recovery: bigint;
}
/** `ActiveInstanceFactTable` lists one container’s live instances in the order their keys became live. */
export interface ActiveInstanceFactTable {
  readonly container: ObservedScope;
  readonly rows: readonly { readonly key: InstanceTransitionKey }[];
}
export declare const INCARNATION_PHASES: readonly IncarnationPhase[];
export declare function instanceTransitionFromValue(value: unknown): InstanceTransition | IncarnationTransition;
/** `decode_instance_transitions`: every row of the answer in recorded order. */
export declare function decodeInstanceTransitions(items: readonly unknown[]): readonly (InstanceTransition | IncarnationTransition)[];
/** Like `project_active_instance_facts`, derives one container’s live instance set from a complete response. */
export declare function projectActiveInstanceFacts(
  anchor: unknown, items: readonly unknown[], container: ObservedScope,
): ActiveInstanceFactTable;

/** `ActorCreateInputPath`: `[1, key]` and `[2, index]` segments, never empty. */
export type ActorCreateInputPath = readonly (readonly [1n, string] | readonly [2n, bigint])[];
/** The wire formats for `ConfigInputConstraint`. */
export type ConfigInputConstraint =
  | readonly [1n, (typeof ClosedTables.IntervalDomain)[number]]
  | readonly [2n, 0n | 1n, bigint | null]
  | readonly [3n] | readonly [4n]
  | readonly [5n, readonly string[]]
  | readonly [6n, (typeof ClosedTables.TextDomain)[number]]
  | readonly [7n] | readonly [8n]
  /** Canonical Stream(Base), using PORT_BASE_SHAPES. */
  | readonly [9n]
  /** A list of intervals, each item in the domain of arm 1. */
  | readonly [10n, (typeof ClosedTables.IntervalDomain)[number]]
  | readonly [11n, readonly string[]];
/**
 * `ConfigInputRequirement` has three forms. Mandatory is `[1]`. Optional is `[2, default]`. Omittable
 * is `[3, absent]` and has no config default. When the key is omitted, `absent` gives the port Flow
 * at the slot’s boundary. Read it with `decodePortFlow`. For a non-flow omission, `absent` is null.
 */
export type ConfigInputRequirement = readonly [1n] | readonly [2n, unknown] | readonly [3n, readonly [1n, unknown] | readonly [2n, unknown, unknown] | null];
export interface ConfigInputSnippet {
  readonly mode: (typeof ClosedTables.EvalMode)[number];
  readonly inlets: readonly string[];
}
/** `ActorCreateInputSlot`: one config slot. `shape` is the exact port-shape wire value. */
export interface ActorCreateInputSlot {
  /** Slot text supplied by the registration’s ConfigSlotMetadata, or null if none is declared. */
  readonly label: string | null;
  readonly description: string | null;
  readonly group: string | null;
  readonly path: ActorCreateInputPath;
  readonly shape: unknown;
  readonly constraint: ConfigInputConstraint | null;
  readonly requirement: ConfigInputRequirement;
  readonly snippet: ConfigInputSnippet | null;
  /**
   * The registration’s suggested form value, in the slot’s declared shape. Admission does not use the
   * suggestion as a default. An `at` slot in arm 4 omits `start` here. Arm 4 supplies the starting
   * value when the slot is left unwritten and the condition holds.
   */
  readonly start?: CircularValue;
  /**
   * The slot’s capability policies and their inputs, if declared. Each input has its own
   * `requirement`. `ProcessSpawn.egress` is optional and defaults to `[]`.
   */
  readonly policies?: { readonly [policy: string]: readonly ActorCreateInputSlot[] };
}
/**
 * UniqueObjectValues uses `[1, at]`, RequiresValue uses `[5, at, other, value]`, and
 * ForbiddenWhenPresent uses `[3, at, present]`. StartsWhen uses `[4, at, start, when, values]`. If
 * `at` is omitted and `when` is one of `values`, its declared default is `start`. StartsWhen does not
 * reject any values.
 */
export type ActorCreateInputRelation = readonly [1n, ActorCreateInputPath]
  | readonly [3n, ActorCreateInputPath, ActorCreateInputPath]
  | readonly [4n, ActorCreateInputPath, CircularValue, ActorCreateInputPath, readonly CircularValue[]]
  | readonly [5n, ActorCreateInputPath, ActorCreateInputPath, string];
/** `ActorCreateInputState`: `1` NotRequired, `[2, {slots, relations}, draft, missing]` Authoring. */
export type ActorCreateInputState =
  | 1n
  | readonly [2n, { readonly slots: readonly ActorCreateInputSlot[]; readonly relations: readonly ActorCreateInputRelation[] },
      { readonly [key: string]: unknown }, readonly ActorCreateInputPath[]];
export interface ActorCreateInputCatalogEntry {
  readonly actor_type: string;
  readonly state: ActorCreateInputState;
}
export declare function actorCreateInputSlotFromValue(value: unknown): ActorCreateInputSlot;
export declare function actorCreateInputCatalogEntryFromValue(value: unknown): ActorCreateInputCatalogEntry;
/**
 * As in `decode_actor_create_inputs`, the anchor must name every entry exactly once, in the same
 * order as the entries.
 */
export declare function decodeActorCreateInputs(anchor: unknown, items: readonly unknown[]): readonly ActorCreateInputCatalogEntry[];

/** The length of one actor’s arrival-log prefix in a replay cut. */
export interface ReplayCutComponent {
  /** The actor whose arrival-log prefix this component measures. */
  readonly actor: unknown;
  /** How many of this actor’s recorded arrivals are included in the cut. */
  readonly index: bigint;
}

/**
 * A replay cut `{project, components}` identifies the issuing pipeline and gives one prefix length
 * per actor. Actor keys are local to a pipeline. A session checks `project` and rejects another
 * pipeline’s cut with code 42 (`ForeignPipeline`). When building `since` from a response, preserve
 * its project with `{ ...cut, components }`.
 */
export interface ReplayCut {
  /** The 32-byte project ID of the pipeline that issued this cut. */
  readonly project: Uint8Array;
  /** One prefix length per recorded actor column. The list may be empty. */
  readonly components: readonly ReplayCutComponent[];
}

/**
 * The replay coordinate `{stream, revision_epoch, cut}` returned by `timeline.at`. The cut gives a
 * prefix for each actor. The revision epoch identifies the graph revision for those prefixes, and the
 * stream distinguishes prefixes at the same revision. The coordinate has no run number or scalar
 * cursor.
 */
export interface ReplayTarget {
  readonly stream: bigint;
  readonly revision_epoch: bigint;
  readonly cut: ReplayCut;
}

/** Whether a divergent replay's tail consumes live input or remains dry. */
export type ReplayTail = "Live" | "DryRun";

/** The four replay arrangements. Three take an origin, each specified by one coordinate. */
export type ReplayArrangement =
  | { readonly kind: "Observational"; readonly from: ReplayTarget }
  | { readonly kind: "Counterfactual"; readonly from: ReplayTarget }
  | { readonly kind: "Divergent"; readonly at: ReplayTarget; readonly tail: ReplayTail }
  | "DryRun";

/** The four replay paces. Realtime scales the recorded intervals by a fraction in lowest terms. */
export type ReplayPace =
  | "Free"
  | "Paused"
  | { readonly kind: "Step"; readonly upto: ReplayTarget }
  | { readonly kind: "Realtime"; readonly num: bigint; readonly den: bigint };

/** `ReplayStart { arrangement, pace }` takes only the arrangement and pace. */
export interface ReplayStartRequest {
  readonly arrangement: ReplayArrangement;
  readonly pace: ReplayPace;
}

/**
 * `ReplayRewind { to?, pace }` sets the pace. If `to` is present, the lens seeks to that coordinate.
 * Otherwise it keeps its current position. The session’s arrangement stays fixed.
 */
export interface ReplayRewindRequest {
  readonly to?: ReplayTarget;
  readonly pace: ReplayPace;
}

/** `ReplayEnd` has no body. The envelope’s correlation identifies the session. */
export type ReplayEndRequest = null;

/** A complete decoded-envelope result or a normal structured rejection. */
export type DecodeResult<E> = { readonly status: "complete"; readonly envelope: E } | Rejected;

/** A frame codec interface for concrete implementations such as Cap'n Proto bindings. */
export interface EnvelopeCodec<Frame> {
  /** Encodes one complete envelope using the negotiated canonical wire representation. */
  encode(envelope: Envelope): Frame;
  /** Decodes exactly one complete frame without exposing a partial-envelope state. */
  decode(frame: Frame): DecodeResult<Envelope>;
}

/** An ordered transport for complete frames. It does not manage transactions or application state. */
export interface Transport<Frame> {
  /** Sends one complete frame in session order. */
  send(frame: Frame): Promise<void>;
  /** Receives complete frames in sender order until the transport closes. */
  readonly incoming: AsyncIterable<Frame>;
  /** Closes transport resources without reporting a successful protocol operation. */
  close(): Promise<void>;
}

/** Stable protocol partitions in canonical declaration order. */
export declare const stablePartitions: readonly Partition[];

/** Stable verbs, excluding dynamically negotiated experimental verbs. */
export declare const stableVerbs: readonly StableVerb[];

/** Constructs an accepted result. */
export declare function accepted<T>(value: T): Accepted<T>;

/** Constructs a structured rejection. */
export declare function rejected(
  reason: Rejected["reason"],
  diagnostics: NonEmptyReadonlyArray<Diagnostic>,
): Rejected;

/** Narrows an unknown value to an accepted result. */
export declare function isAccepted<T = unknown>(value: unknown): value is Accepted<T>;

/** Narrows an unknown value to a structured protocol rejection. */
export declare function isRejected(value: unknown): value is Rejected;

/** Constructs one transport-independent envelope. */
export declare function envelope<
  P extends Partition,
  V extends PartitionVerb<P>,
  Payload,
>(partition: P, verb: V, correlation: CorrelationId, payload: Payload): Envelope<P, V, Payload>;

/** Defines a query descriptor for the feature that owns it. Its type witnesses exist only at compile time. */
export declare function defineQuery<Args, Item, Anchor, Paging extends QueryPaging>(
  descriptor: Pick<QueryDescriptor<Args, Item, Anchor, Paging>, "name" | "paging" | "anchorKind">,
): QueryDescriptor<Args, Item, Anchor, Paging>;

/** Defines a subscription descriptor for the feature that owns it. Its type witnesses exist only at compile time. */
export declare function defineSubscription<
  Args,
  Frame,
  Anchor,
  Discipline extends DeliveryDiscipline,
>(
  descriptor: Pick<SubscriptionDescriptor<Args, Frame, Anchor, Discipline>, "name" | "discipline">,
): SubscriptionDescriptor<Args, Frame, Anchor, Discipline>;

/** Zero-copy framing for in-process transports; remote transports provide a negotiated codec. */
export declare const identityEnvelopeCodec: EnvelopeCodec<Envelope>;

/** The four resource ceilings every value codec entry point requires from its caller. */
export interface ValueResourceCeilings {
  /** Maximum encoded size of one value, in bytes. */
  readonly maximumBytes: number;
  /** Maximum nesting depth of one value. */
  readonly maximumDepth: number;
  /** Maximum number of entries in a single array or object. */
  readonly maximumContainerEntries: number;
  /** Maximum size of one string or byte string, in bytes. */
  readonly maximumStringBytes: number;
}

/**
 * Encodes a twelve-byte header followed directly by the encoded value when the verb has a body.
 * A bodyless verb with a null payload sends just the header. The caller supplies the resource ceilings.
 */
export declare function wireEnvelopeCodec(
  resourceCeilings: ValueResourceCeilings,
): EnvelopeCodec<Uint8Array>;

/** Rust `circular_core::BaseShape` in its wire spelling: the closed table `BaseShape` from `@circular/protocol/tables`. */
export type BaseShape = (typeof ClosedTables.BaseShape)[number];

/** The base shape names accepted when decoding port shapes and flows. */
export declare const PORT_BASE_SHAPES: readonly BaseShape[];

/** Rust `PortShape` (`crates/protocol/src/port_type.rs`), wire arms 1–5. */
export type PortShape =
  | { readonly kind: "Any" }
  | { readonly kind: "Base"; readonly base: BaseShape }
  | { readonly kind: "Array"; readonly item: PortShape }
  | { readonly kind: "Object"; readonly fields: readonly PortShapeField[]; readonly open: boolean }
  | { readonly kind: "Variable"; readonly name: string };

/** Rust `PortShapeField`. */
export interface PortShapeField {
  readonly name: string;
  readonly shape: PortShape;
}

/** Rust `PortRate`: a positive tick period or a rate variable. */
export type PortRate =
  | { readonly kind: "Period"; readonly ticks: bigint }
  | { readonly kind: "Variable"; readonly name: string };

/** Rust `PortFlow`. */
export type PortFlow =
  | { readonly kind: "Stream"; readonly item: PortShape }
  | { readonly kind: "Signal"; readonly item: PortShape; readonly rate: PortRate };

/**
 * Rust `PortFlowAvailability`: the `flow` member of one
 * `authoring.actor-ports` port row. `Unavailable` carries the producer's reason as a value.
 */
export type PortFlowAvailability =
  | { readonly kind: "Known"; readonly flow: PortFlow }
  | { readonly kind: "Unavailable"; readonly reason: string };

/**
 * Decodes a wire value using the shape rules of Rust’s `decode_port_shape`. Throws `TypeError` for an
 * invalid shape.
 */
export declare function decodePortShape(value: unknown): PortShape;

/** The UInt wrapper class exported at runtime from the package root. */
export { CircularUInt } from "./value.js";

/** Rust `decode_port_flow`; refuses exactly what the Rust decoder refuses. Throws `TypeError`. */
export declare function decodePortFlow(value: unknown): PortFlow;

/**
 * Encodes a Flow and checks the result with `decodePortFlow`. Throws `TypeError` with code
 * `FIELD_NAME_INVALID` for a missing, non-string, empty or repeated field name, `FIELD_LIMIT_REACHED`
 * for too many fields, or `CONFIG_VALUE_INVALID` for other invalid values.
 */
export declare function encodePortFlow(flow: PortFlow): CircularValue;

/** Rust’s `TimelineMarkKind` defines four kinds of timeline marks. Incidents are counted separately in each bin. */
export type TimelineMarkKind = (typeof ClosedTables.TimelineMarkKind)[number];

/** The four timeline mark kinds, in declaration order. */
export declare const TIMELINE_MARK_KINDS: readonly TimelineMarkKind[];

/** The registered query name for the timeline bin summary. */
export declare const TIMELINE_BINS_QUERY: "timeline.bins";

/** The registered query name for the replay coordinate at a given instant. */
export declare const TIMELINE_AT_QUERY: "timeline.at";

/** The largest bin count one `timeline.bins` answer carries. */
export declare const TIMELINE_MAX_BINS: bigint;

/**
 * Arguments for `timeline.bins`. Times are in milliseconds on the recorded timeline. Set `actor` to
 * count arrivals and incidents for one actor. Marks still cover the whole stream.
 */
export interface TimelineBinsArgs {
  readonly from_ms: bigint | import("./value.js").CircularUInt;
  readonly to_ms: bigint | import("./value.js").CircularUInt;
  readonly bins: bigint | import("./value.js").CircularUInt;
  readonly actor?: BoundaryPortActorKey;
}

/** `timeline.at` arguments. */
export interface TimelineAtArgs {
  readonly at_ms: bigint | import("./value.js").CircularUInt;
}

/**
 * Each bin counts arrivals and incidents. Incidents are rejected inputs and failed health
 * transitions. The arrival count includes activation, edit and stop arrivals on `_lifecycle`. The
 * `arrival.scan` query omits those lifecycle arrivals.
 */
export interface TimelineBin {
  readonly count: bigint;
  readonly incidents: bigint;
}

/** One mark on the bar — at most one per kind per bin. */
export interface TimelineMark {
  readonly kind: TimelineMarkKind;
  readonly at_ms: bigint;
}

/** A `timeline.bins` response. The `to_ms` field gives the end of the range covered by the bins. */
export interface TimelineBins {
  readonly from_ms: bigint;
  readonly to_ms: bigint;
  readonly bin_ms: bigint;
  readonly bins: readonly TimelineBin[];
  readonly marks: readonly TimelineMark[];
  /** The number of arrivals observed before the latest time previously seen in the same column. */
  readonly clock_regressions: bigint;
}

/** A `timeline.at` answer. */
export interface TimelineAt {
  readonly requested_ms: bigint;
  /** The observed instant of the last arrival inside the cut (running maximum); 0 when the cut is empty. */
  readonly resolved_ms: bigint;
  /**
   * The wire coordinate `{stream, revision_epoch, cut}` accepted by `replayTargetFromValue`. The
   * client accepts `TimelineAt["target"]` for `replay.start({from})`, the lens’s `rewind({to})` and
   * Step pace.
   */
  readonly target: {
    readonly stream: bigint;
    readonly revision_epoch: import("./value.js").CircularUInt;
    /** The wire cut: its pipeline's `project` and one `{actor, index}` per recorded actor column. */
    readonly cut: ReplayCut;
  };
}

/**
 * Returns the bin width and the end of the covered range, as in Rust’s `TimelineBinsArgs::coverage`.
 * Throws `TypeError` for invalid arguments.
 */
export declare function timelineCoverage(args: Pick<TimelineBinsArgs, "from_ms" | "to_ms" | "bins">): {
  readonly bin_ms: bigint;
  readonly to_ms: bigint;
};

/** Encodes the arguments for `timeline.bins` and checks them against the daemon’s argument rules. */
export declare function timelineBinsArgsValue(args: TimelineBinsArgs): unknown;

/** The `timeline.at` argument value. */
export declare function timelineAtArgsValue(args: TimelineAtArgs): unknown;

/** Reads a `timeline.bins` answer (the page anchor). Throws `TypeError`. */
export declare function timelineBinsFromValue(value: unknown): TimelineBins;

/** Reads the `timeline.at` page anchor. Invalid answer fields throw `TypeError` with code `RESULT_UNEXPECTED`.
 * Invalid replay coordinates can throw `ReplayValueError`. */
export declare function timelineAtFromValue(value: unknown): TimelineAt;
