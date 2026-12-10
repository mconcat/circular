/** @packageDocumentation Client APIs for Circular's stable RPC partitions after session establishment. */

/** Published by circular_transport::OWNER_LOCAL_SOCKET_NAME. */
export declare const OWNER_LOCAL_SOCKET_NAME: typeof import("@circular/protocol/tables").OWNER_LOCAL_SOCKET_NAME;
export declare const OWNER_LOCAL_RESOURCE_CEILINGS: Readonly<{
  maximumBytes: 1048576; maximumDepth: 64;
  maximumContainerEntries: 65535; maximumStringBytes: 1048576;
}>;

import type {
  AbsoluteAddressDomain,
  ActorCreateInputPath,
  Accepted,
  AuthoringCommitArguments,
  AuthoringCommitFrame,
  AuthoringEnvironment,
  AuthoringSnapshotAnchor,
  DeclarationContentCommand,
  Diagnostic,
  ExportName,
  FeatureSet,
  Goodbye,
  InjectRequest,
  TypeKeysRequest,
  ResizeTerminalRequest,
  InjectionAccepted,
  LedgerTransitionAccepted,
  LosslessFrame,
  ConflatedFrame,
  CreditFrame,
  NonEmptyReadonlyArray,
  PageRequest,
  PositiveInteger,
  QueryDescriptor,
  QueryPage,
  QueryPaging,
  ReconstructiveDeclarationCommand,
  Rejected,
  RelativeAddressDomain,
  Result,
  RetentionComplete,
  SessionId,
  SessionTarget,
  SessionRole,
  SessionToken,
  SetObservationControlRequest,
  ApprovalDecideRequest,
  SubscriptionDescriptor,
  SubscriptionEnded,
  SubscriptionOpened,
  TransportTrust,
  AcceptedCommitMetadata,
  EditAnswerMetadata,
  StructureCursor,
  TargetName,
  CorrelationId,
  CurrentAuthoringRevision,
  NonNegativeInteger,
} from "@circular/protocol";
import type { ActorHealthReasonCode, ActorHealthState, LifecycleWord, RejectionReason } from "@circular/protocol/tables";
import type { ReplayPartition } from "./replay.js";
import type { OwnerLocalSession, PipelineSession, DaemonSession } from "./owner-local-session.js";

/** Session-establishment options for Circular's owner-local byte wire. */
export interface EstablishOptions {
  /** Choose the value codec limits explicitly. There is no default. */
  readonly resourceCeilings: unknown;
  /** Optional protocol version, feature minor, and requested roles encoded as `Hello`. */
  readonly hello: {
    readonly target: SessionTarget;
    readonly protocolVersion?: number;
    readonly minor?: number;
    readonly requestedRoles?: readonly unknown[];
  };
  /**
   * Maximum number of request correlations that can be active at once. Defaults to
   * `MAXIMUM_LIVE_CORRELATIONS` from `@circular/client/correlation`. Set a lower limit to narrow
   * the pool.
   */
  readonly maxInFlight?: PositiveInteger;
  /** Maximum time to wait for a response. Omit this option to wait without a timeout. */
  readonly requestTimeoutMs?: number;
}

/** Establishes one session over the byte wire, including its Hello/HelloAck exchange. */
export declare function establish<T extends SessionTarget>(
  transport: unknown,
  options: EstablishOptions & { readonly hello: { readonly target: T } },
): Promise<T extends { kind: 'Daemon' } ? DaemonSession : PipelineSession>;

/** The established byte-wire session returned by `establish`. */
export type { OwnerLocalSession, DaemonSession, PipelineSession, Established } from "./owner-local-session.js";

/** A complete, anchored query outcome. */
export interface CompletePageResult<Item, Anchor> {
  readonly cut?: ObservationCut;
  readonly folded_from?: ObservationCut;
  /** The normal-completion discriminant. */
  readonly kind: "Complete";
  /** The immutable consistency anchor shared by every consumed page. */
  readonly anchor: Anchor;
  /** Every ordered item from the finite page stream. */
  readonly items: readonly Item[];
}

/** A query that ended with a diagnostic. The result includes the items received so far and is incomplete. */
export interface PartialPageResult<Item, Anchor> {
  readonly cut?: ObservationCut;
  readonly folded_from?: ObservationCut;
  /** The diagnostic-completion discriminant. */
  readonly kind: "Partial";
  /** The immutable consistency anchor shared by every accepted page. */
  readonly anchor: Anchor;
  /** Ordered items received before diagnostic termination. */
  readonly items: readonly Item[];
  /** The diagnostic that ended the query. To obtain a complete result, issue a new query. */
  readonly diagnostic: Diagnostic;
}

/** The only two terminal outcomes of an already accepted page stream. */
export type PageOutcome<Item, Anchor> = CompletePageResult<Item, Anchor> | PartialPageResult<Item, Anchor>;

/** An accepted finite query stream that retains anchors and explicit terminal pages. */
export interface PageStream<Item, Anchor> extends AsyncIterable<QueryPage<Item, Anchor>> {
  /** The request correlation retained until a terminal page is observed. */
  readonly correlation: CorrelationId;
  /** The first page's anchor, shared by the entire stream. */
  readonly anchor: Anchor;
  /** Reads through the terminal page and reports whether the result is complete or partial. */
  collect(): Promise<PageOutcome<Item, Anchor>>;
}

/** A typed query call. For cursor paging, supply a positive page limit. */
export type QueryCall<Args, Item, Anchor, Paging extends QueryPaging> = Paging extends "cursor"
  ? {
      /** The feature-owned typed registration descriptor. */
      readonly descriptor: QueryDescriptor<Args, Item, Anchor, Paging>;
      /** First-order registered arguments. */
      readonly args: Args;
      readonly since?: ObservationCut;
      readonly upto?: ObservationCut;
      /** Required page limit. The client has no default. */
      readonly limit: PositiveInteger;
    }
  : {
      /** The feature-owned typed registration descriptor. */
      readonly descriptor: QueryDescriptor<Args, Item, Anchor, Paging>;
      /** First-order registered arguments. */
      readonly args: Args;
      readonly since?: ObservationCut;
      readonly upto?: ObservationCut;
    };

/** The `Result` for a `QueryCall` carries its page stream or a rejection. Other inputs yield `never`. */
export type QueryCallResult<C> = C extends QueryCall<infer _Args, infer Item, infer Anchor, infer _Paging>
  ? Result<PageStream<Item, Anchor>>
  : never;

/** Query operations that expose anchors, page limits, and terminal markers. */
export interface QueryPartition {
  /** Opens one finite query stream from a feature-owned descriptor. */
  open<Args, Item, Anchor, Paging extends QueryPaging>(
    call: QueryCall<Args, Item, Anchor, Paging>,
  ): Promise<Result<PageStream<Item, Anchor>>>;
  /** Opens a same-partition batch and preserves each call's distinct result type. */
  batch<const Calls extends readonly QueryCall<unknown, unknown, unknown, QueryPaging>[]>(
    calls: Calls,
  ): Promise<{ readonly [Index in keyof Calls]: QueryCallResult<Calls[Index]> }>;
}

/** Events emitted by an accepted lossless subscription. */
export type LosslessSubscriptionEvent<Payload, Anchor> =
  | LosslessFrame<Payload, Anchor>
  | RetentionComplete<Anchor>
  | SubscriptionEnded<Anchor>;

/** Events emitted by an accepted conflated subscription. */
export type ConflatedSubscriptionEvent<Payload, Anchor> =
  | ConflatedFrame<Payload, Anchor>
  | RetentionComplete<Anchor>
  | SubscriptionEnded<Anchor>;

/** Events emitted by an accepted credit subscription. */
export type CreditSubscriptionEvent<Payload, Anchor> =
  | CreditFrame<Payload, Anchor>
  | RetentionComplete<Anchor>
  | SubscriptionEnded<Anchor>;

/** Common lifetime and identity of one accepted subscription. */
export interface SubscriptionHandle<Anchor> {
  /** Correlation identity used by frames, unsubscribe, credit, and terminal values. */
  readonly correlation: CorrelationId;
  /** Registered flat target name. */
  readonly target: TargetName;
  /** Catch-up and live consistency anchor. */
  readonly anchor: Anchor;
  /** Fixed server-selected retained-frame depth. */
  readonly retentionDepth: NonNegativeInteger;
  /** Requests typed `ByClient` termination after already queued frames. */
  unsubscribe(): Promise<Result<{ readonly subscription: CorrelationId }>>;
}

/** An accepted lossless subscription. Its handle has no credit operation. */
export interface LosslessSubscription<Payload, Anchor> extends SubscriptionHandle<Anchor>, AsyncIterable<LosslessSubscriptionEvent<Payload, Anchor>> {
  /** The server-selected delivery discipline. */
  readonly discipline: "lossless";
}

/** An accepted conflated subscription. Each data frame reports how many pending values it replaced in its slot. */
export interface ConflatedSubscription<Payload, Anchor> extends SubscriptionHandle<Anchor>, AsyncIterable<ConflatedSubscriptionEvent<Payload, Anchor>> {
  /** The server-selected delivery discipline. */
  readonly discipline: "conflated";
}

/** An accepted credit subscription. The consumer grants credit as it processes frames. */
export interface CreditSubscription<Payload, Anchor> extends SubscriptionHandle<Anchor>, AsyncIterable<CreditSubscriptionEvent<Payload, Anchor>> {
  /** The server-selected delivery discipline. */
  readonly discipline: "credit";
  /** Grants credit for a positive number of frames. The consumer must replenish credit explicitly. */
  grant(amount: PositiveInteger): Promise<Result<{ readonly pending_after: import("@circular/protocol/actor-query").CircularUInt }>>;
}

/** Selects the only handle subtype valid for a descriptor's registered discipline. */
export type SubscriptionFor<Payload, Anchor, Discipline> =
  Discipline extends "lossless" ? LosslessSubscription<Payload, Anchor>
    : Discipline extends "conflated" ? ConflatedSubscription<Payload, Anchor>
      : Discipline extends "credit" ? CreditSubscription<Payload, Anchor>
        : never;

/** A typed subscription-opening call with no caller-selected discipline or retention depth. */
export interface SubscriptionCall<Args, Payload, Anchor, Discipline extends "lossless" | "conflated" | "credit"> {
  /** The feature-owned typed target descriptor. */
  readonly descriptor: SubscriptionDescriptor<Args, Payload, Anchor, Discipline>;
  /** First-order registered target arguments. */
  readonly args: Args;
}

/** The `Result` for a `SubscriptionCall` carries its discipline-specific handle or a rejection. Other inputs yield `never`. */
export type SubscriptionCallResult<C> = C extends SubscriptionCall<
  infer _Args,
  infer Payload,
  infer Anchor,
  infer Discipline
>
  ? Result<SubscriptionFor<Payload, Anchor, Discipline>>
  : never;

/** Subscription-partition access preserving the registration-selected delivery discipline. */
export interface SubscriptionPartition {
  /** Opens one subscription without accepting a discipline or retention override. */
  open<Args, Payload, Anchor, Discipline extends "lossless" | "conflated" | "credit">(
    call: SubscriptionCall<Args, Payload, Anchor, Discipline>,
  ): Promise<Result<SubscriptionFor<Payload, Anchor, Discipline>>>;
  /** Opens a same-partition batch and preserves each call's distinct handle result. */
  batch<
    const Calls extends readonly SubscriptionCall<
      unknown,
      unknown,
      unknown,
      "lossless" | "conflated" | "credit"
    >[],
  >(calls: Calls): Promise<{ readonly [Index in keyof Calls]: SubscriptionCallResult<Calls[Index]> }>;
}

/** Client operations over the event-injection and durable-ledger partitions. */
export interface InteractionPartitions {
  /** Injects one event through a declared export request role. */
  inject(request: InjectRequest): Promise<Result<InjectionAccepted>>;
  typeKeys(request: TypeKeysRequest): Promise<Result<InjectionAccepted>>;
  resizeTerminal(request: ResizeTerminalRequest): Promise<Result<InjectionAccepted>>;
  /** Sends only event-injection envelopes and preserves one result per request. */
  batchInjections(requests: NonEmptyReadonlyArray<InjectRequest>): Promise<readonly Result<InjectionAccepted>[]>;
  /** Commits one terminal decision for a pending durable approval item. */
  decideApproval(request: ApprovalDecideRequest): Promise<Result<LedgerTransitionAccepted>>;
  /** Commits one registered observation-control transition. */
  setObservationControl(request: SetObservationControlRequest): Promise<Result<LedgerTransitionAccepted>>;
  /** Sends only ledger-transition envelopes and preserves one result per request. */
  batchLedgerTransitions(
    requests: NonEmptyReadonlyArray<ApprovalDecideRequest | SetObservationControlRequest>,
  ): Promise<readonly Result<LedgerTransitionAccepted>[]>;
}

/** The accepted authoring-snapshot query arguments. */
export interface AuthoringSnapshotArguments {
  readonly declaration_revision?: import("@circular/protocol").CircularUInt;
  /** User canvas or authored descendant scope to reconstruct. */
  readonly scope: import("@circular/protocol").ScopeId;
}

/** The protocol's typed query descriptor for reconstructing the current authored state from compacted declarations. */
export declare const authoringSnapshot: QueryDescriptor<
  AuthoringSnapshotArguments,
  ReconstructiveDeclarationCommand<RelativeAddressDomain>,
  AuthoringSnapshotAnchor,
  "cursor"
>;

/** The protocol's credit-controlled subscription to accepted commits after a snapshot cursor. */
export declare const authoringCommits: SubscriptionDescriptor<
  AuthoringCommitArguments,
  AuthoringCommitFrame,
  StructureCursor,
  "credit"
>;

/** An established session whose properties are the server-confirmed values, never the requested proposal. */
export interface Session {
  readonly target: SessionTarget;
  /** Engine-issued identity used only where records or payloads need to name this session. */
  readonly id: SessionId;
  /** Roles actually established by the server. */
  readonly roles: ReadonlySet<SessionRole>;
  /** Trust actually established from the transport channel. */
  readonly trust: TransportTrust;
  /** The features negotiated for each partition. They stay fixed for the session. */
  readonly features: FeatureSet;
  readonly token: SessionToken;
  /** Registered finite state and record queries. */
  readonly queries: QueryPartition;
  /** Registered live target subscriptions. */
  readonly subscriptions: SubscriptionPartition;
  /** Export injection and durable ledger transitions. */
  readonly interactions: InteractionPartitions;
  /** Replay-control operations and descriptors. */
  readonly replay: ReplayPartition;
  /** Gracefully closes this session and resolves every live request and subscription. */
  close(command?: Goodbye): Promise<void>;
}

/** Re-exports the normal protocol success value for client-only consumers. */
export type { Accepted };

/** Re-exports the normal structured rejection value for client-only consumers. */
export type { Rejected };

export declare const reasons: Readonly<{ RevisionConflict: Extract<(typeof RejectionReason)[number], { name: "RevisionConflict" }>["codes"]["Declaration"] }>;

/** Re-exports the normal result channel for client-only consumers. */
export type { Result };

/** Metadata for accepted commits in the authoring feed and in session edit replies. */
export type { AcceptedCommitMetadata, EditAnswerMetadata };

/** The authoring revision an edit can supply as a precondition. */
export type { CurrentAuthoringRevision };

/** The environment the daemon checks for every edit. */
export type { AuthoringEnvironment };

/** Re-exports the accepted absolute command type used by commit feeds. */
export type AcceptedDeclarationCommand = DeclarationContentCommand<AbsoluteAddressDomain>;

export { actorCatalog, actorCreateAdmission, actorCreateInputs, authoringActorPorts, authoringEditAdmission } from './authoring-adapter.js';

export declare const actorEvents: typeof import('../../protocol/src/internal/record-values.js').recordRegistrations['actor.events']['query'];
/** Last recorded emission per actor, sharing actor.events rows, anchor and cut. */
export declare const actorLatestEmissions: typeof import('../../protocol/src/internal/record-values.js').recordRegistrations['actor.latest-emissions']['query'];
export { actorLatestEmissionsPageFromValue } from '../../protocol/src/internal/record-values.js';
export declare const actorEventsSubscription: typeof import('../../protocol/src/internal/record-values.js').recordRegistrations['actor.events']['subscription'];
export declare const records: typeof import('../../protocol/src/internal/record-values.js').recordRegistrations['records']['query'];
export declare const recordsSubscription: typeof import('../../protocol/src/internal/record-values.js').recordRegistrations['records']['subscription'];

/**
 * Pass the accepted edit's `value.metadata` or the authoring host's `result.commit`.
 * The records subscription starts just after the edit's acceptance record.
 * The first ActivationOutcome, RevisionAdoptionOutcome or RecoveryOutcome at or after `commit.cursor` supplies the result.
 * A recorded outcome carries its own revision.
 * A failed outcome also carries its failure code.
 * Root failure codes 23 and 38 return `failed` with the requested revision.
 * Other session failures and subscription endings return `closed` with the code, reason and requested revision.
 * If the cursor position is no longer retained, the subscription ends with `ResetRequired` and the result is `closed`.
 * The wait uses no polling or deadline.
 * It releases its subscription when it returns.
 */
export declare function waitForAdoption(session: Pick<PipelineSession, 'established' | 'hold'>, commit: EditAnswerMetadata): Promise<
  | { readonly status: 'adopted'; readonly revision: bigint; readonly code: null }
  | { readonly status: 'failed'; readonly revision: bigint; readonly code:
      | NonNullable<Extract<RecordsItem['system'], { revision: ObservationUInt; code: unknown }>['code']>
      | Extract<(typeof RejectionReason)[number], { name: "ArrivalRecorderStopped" | "PipelineUnavailable" }>["codes"]["Subscription"] }
  | { readonly status: 'closed'; readonly revision: bigint; readonly code: string | number; readonly reason: string }
>;

export type ObservationUInt = import('@circular/protocol/actor-query').CircularUInt;
export type ObservationScope = readonly unknown[];
export type ObservationActor = { readonly scope: ObservationScope; readonly local: string };
export type ObservationCut = import("@circular/protocol").ReplayCut;
export interface ObservationPage<Item, Anchor = unknown> {
  readonly anchor: Anchor;
  readonly items: readonly Item[];
  readonly terminal: 2n | readonly [1n, unknown] | readonly [3n, bigint];
  readonly cut?: ObservationCut;
  readonly folded_from?: ObservationCut;
  readonly reached?: { readonly revision_epoch: ObservationUInt; readonly cut: ObservationCut };
}
/** Daemon operating defaults; this page contains no actor rows. */
export interface DaemonHealthAnchor {
  readonly version: ObservationUInt;
  readonly config_defaults: readonly { readonly key: string; readonly value: ObservationUInt }[];
}
export type DaemonHealthItem = never;
export type DaemonHealthPage = ObservationPage<DaemonHealthItem, DaemonHealthAnchor>;
export declare function daemonHealthPageFromValue(value: unknown): DaemonHealthPage;
export declare const daemonHealth: QueryDescriptor<null, DaemonHealthItem, DaemonHealthAnchor, 'none'>;

export interface PipelineHealthAnchor {
  readonly project: Uint8Array;
  readonly execution: 'standing' | 'failed' | 'retiring' | 'retired';
  readonly version: ObservationUInt;
  readonly lifecycle: (typeof LifecycleWord)[number]["as_str"] | null;
  /** The plan revision applied by the live System.
   * It is null for a bounded read or when no live System has an applied revision. */
  readonly plan_revision: ObservationUInt | null;
  readonly pause: { readonly force: boolean } | null;
  readonly storage: ObservationUInt | null;
  /** The root owner's unrecorded failure cause, in family.arm form. It has no associated configuration slot. */
  readonly storage_detail: { readonly code: string; readonly slot: null } | null;
  readonly dead_letter: import('../../protocol/src/internal/record-values.js').RecordStamp | null;
  /**
   * One clock pair for each recorded stream start or restart, in ascending `at_ms` order. `wall_ms`
   * is Unix time in milliseconds. `at_ms` is the same instant on the run clock used by
   * `observed_at_ms`, `at_ms`, and `since_ms`. From this pair's `at_ms` up to but excluding the
   * next pair's, run-clock time `t` corresponds to wall time `wall_ms + (t - at_ms)`. The first
   * pair comes from the record that opened the stream. A lens or bounded read includes only pairs
   * within its bound. The list is empty before the stream exists.
   */
  readonly wall_clocks: readonly { readonly at_ms: ObservationUInt; readonly wall_ms: ObservationUInt }[];
  /** The arrival journal records crossings of its storage ceilings without refusing input. `ceiling` is
   * `null` when the recorded health state shows no active crossing, including after usage returns within
   * the limits. Otherwise, `code` names every ceiling crossed as `journal.<arm>`, and `record` is the
   * one-based record ordinal. `usage` reports the daemon's current journal measurements. The configured
   * limits are `arrivals_max_mib` for `bytes`, `arrivals_max_records` for `records`, and `total_max_mib`
   * for `file_bytes`. It is `null` if the daemon holds no arrival journal. */
  readonly journal: {
    readonly ceiling: { readonly code: string; readonly record: ObservationUInt; readonly since_ms: ObservationUInt } | null;
    readonly usage: Readonly<Record<
      'arrivals_max_bytes' | 'arrivals_max_records' | 'bytes' | 'file_bytes' | 'records' | 'total_max_bytes',
      ObservationUInt>> | null;
  };
}
export type PipelineHealthItem = {
  readonly actor: ObservationActor;
  readonly reason: (typeof ActorHealthReasonCode)[number]["as_str"] | null;
  /** One-based arrival-journal record ordinal, not a commit or a time coordinate. */
  readonly record: ObservationUInt;
  readonly since_ms: ObservationUInt;
  /** Inlet depths sampled at this recorded health transition. An absent field means there was no
   * sample. An empty array means there were no wires to measure, and a depth of zero means the
   * inlet was empty. Replay does not interpolate these samples to a later cut. Each wire uses the
   * existing EdgeId representation. */
  readonly mailbox_depths?: ReadonlyArray<{ readonly edge: unknown; readonly depth: ObservationUInt }>;
  /** The code names the recorded problem as `<family>.<arm>`. The slot identifies the affected
   * field or position, or is null when the code applies to the whole value. A row with no reason has no detail. */
  readonly detail: { readonly code: string; readonly slot: string | null } | null;
} & (
  | { readonly state: (typeof ActorHealthState)[number]; readonly recorded?: undefined }
  | { readonly state: 'not_standing'; readonly recorded: (typeof ActorHealthState)[number] }
);
export type PipelineHealthPage = ObservationPage<PipelineHealthItem, PipelineHealthAnchor>;
/** Reads the recorded anchor and rows from a `pipeline.health` response. It interprets each row
 * using the anchor's `lifecycle` word (see `PipelineHealthItem`). The canvas uses this same reader. */
export declare function pipelineHealthPageFromValue(value: unknown): PipelineHealthPage;
export declare const pipelineHealth: QueryDescriptor<null, PipelineHealthItem, PipelineHealthAnchor, 'none'>;

export interface PipelineRootItem {
  readonly project: Uint8Array | null;
  /** The site's directory name, 64 lowercase hex digits, when `project` is `null`. */
  readonly site: string | null;
  /** The pipeline's last recorded name (`renamePipeline`), or `null` for none. Names need not be
   * unique. A row without `project` has no name. */
  readonly name: string | null;
  readonly lifecycle: PipelineHealthAnchor['lifecycle'];
  readonly pause: PipelineHealthAnchor['pause'];
  readonly execution: 'opening' | PipelineHealthAnchor['execution'];
  /** System lists the actors it knows are not standing. An empty list means it knows of none.
   * A null value means System has supplied no list for this root. */
  readonly unstood: readonly ObservationActor[] | null;
  readonly failure: ObservationUInt | null;
  readonly failure_detail: PipelineHealthAnchor['storage_detail'];
}
export type PipelineRootsPage = ObservationPage<PipelineRootItem, null>;
export declare const pipelineRoots: QueryDescriptor<null, PipelineRootItem, null, 'none'>;
export declare const pipelineRootsSubscription: SubscriptionDescriptor<null, PipelineRootItem, null, 'credit'>;
export declare function pipelineRootsPageFromValue(value: unknown): PipelineRootsPage;

export type RecordsCursor = import('../../protocol/src/internal/record-values.js').RecordsCursor;
export interface RecordsItem {
  /** The actor event carries the same body or unreadable detail as its `actor.events` row. */
  readonly actor_event?: ActorEventsItem;
  readonly cursor: RecordsCursor;
  /** Recorded observation bucket in milliseconds, present only on observation records.
   * UInt values beyond Number.MAX_SAFE_INTEGER are rejected rather than rounded. */
  readonly observationBucket?: number;
  /** Present only on a stream start or restart. `atMs` is the time on that lifetime's run clock,
   * which `observed_at_ms` also uses. `wallMs` is Unix time in milliseconds at the same instant.
   * Within that lifetime, a run-clock time `t >= atMs` corresponds to wall time
   * `wallMs + (t - atMs)`. Values beyond Number.MAX_SAFE_INTEGER are rejected to avoid rounding. */
  readonly wallClock?: { readonly atMs: number; readonly wallMs: number };
  readonly reached?: ObservationPage<never>['reached'];
  /** ProductRecordCodec bytes, including System and Edit records. */
  readonly fact?: Uint8Array;
  readonly approval?: Pick<RuntimeApprovalItem, 'item' | 'emitter' | 'target_effect' | 'cause'>;
  /** Daemon-decoded Pipeline observations and questions, and Edit requests, answers and
   * dispositions, also present on records subscription items. */
  readonly system?: import('../../protocol/src/internal/record-values.js').RecordsItem['system'];
}
export type RecordsPage = ObservationPage<RecordsItem>;
/** The scan preserves the recorded origin kind and external-origin bytes.
 * Each arrival carries its body or the reason its body could not be read. */
export type ArrivalScanItem = ReturnType<typeof import('../../protocol/src/internal/record-values.js').arrivalScanItemFromValue>;
/** Includes the recorded envelope `result` and the `at` and `causal_parents` stamps. A readable effect
 * outcome can include an approval decision or ticket use. Ticket use appears after the target's
 * result has been recorded. An arrival or emission with an unreadable body carries the error in `body_unreadable`. */
export type ActorEventsItem = WireActorEventsItem & {
  readonly actor: ObservationActor;
  readonly index: bigint;
  readonly observed_at_ms: bigint;
  readonly edge?: unknown;
} & (
  | { readonly body: Exclude<WireActorEventsItem['body'], undefined> }
  | Extract<WireActorEventsItem, { readonly body_unreadable: NonNullable<PipelineHealthItem['detail']> }>
);
import type { ActorEventsItem as WireActorEventsItem, RecordStamp } from '../../protocol/src/internal/record-values.js';
export type ActorEventsPage = ObservationPage<ActorEventsItem>;
export declare function recordsPageFromValue(value: unknown): RecordsPage;
export declare function actorEventsPageFromValue(value: unknown): ActorEventsPage;

export type ActorEventParent =
  /** The one given row that carried the event this stamp names. */
  | { readonly stamp: RecordStamp; readonly status: 'found'; readonly row: ActorEventsItem }
  /** None of the supplied rows carries the event. The lookup uses only those rows. The parent of a
   * `_lifecycle` row is the record that created its cell. That record is outside actor.events. */
  | { readonly stamp: RecordStamp; readonly status: 'absent'; readonly code: 'not_in_rows' }
  /** Recorded fields do not pick one row, so none is named; `candidates` are the given rows they allow.
   * `emission_arrived_twice`: the sending actor recorded two arrivals of the emission
   * the stamp names (one emission on two of its inlets or wires).
   * `no_sending_end`: the row did not arrive over a wire and the stamp names an
   * emission, so nothing recorded says which arrival of it is meant.
   * `stamp_shared`: a given row's `at` is the stamp and another given row also carries
   * it, or a given row carries a `_lifecycle` row's parent (a record, never a row), so two events
   * were issued the same stamp.
   * For `stamp_shared`, `candidates` includes the supplied rows that carry the stamp, restricted to the
   * sending actor when it is known. The event named by the stamp may be absent from those rows. */
  | {
      readonly stamp: RecordStamp; readonly status: 'undecidable';
      readonly code: 'emission_arrived_twice' | 'no_sending_end' | 'stamp_shared';
      readonly candidates: readonly ActorEventsItem[];
    };
export declare function actorEventParents(row: ActorEventsItem, rows: readonly ActorEventsItem[]):
  | { readonly status: 'recorded'; readonly parents: readonly ActorEventParent[] }
  | { readonly status: 'unknown' };

/** Four-component effect key owned by approval_payload.rs, retained without reinterpretation. */
import type { ApprovalOpening } from '../../protocol/src/internal/record-values.js';
export type ApprovalEffectKey = ApprovalOpening['item'];
import type { ApprovalSummary, ApprovalUnavailable } from '../../protocol/src/internal/approval-summary.js';
export type { ApprovalEffect, ApprovalToolOutcome, ApprovalSummary } from '../../protocol/src/internal/approval-summary.js';
export interface RuntimeApprovalItem extends ApprovalOpening {
  readonly project: Uint8Array;
  readonly state: 1n | readonly [2n, ApprovalEffectKey, ApprovalEffectKey];
  readonly summary: ApprovalSummary;
  /** Edit approvals carry the recorded widenings or their unavailability reason. Effect approvals carry null. */
  readonly widenings: null | ApprovalUnavailable | readonly [4n, readonly {
    readonly command: ObservationUInt;
    readonly actor: string;
    readonly template: string | null;
    readonly capability: string;
    readonly at: ActorCreateInputPath;
    readonly range: null | string | readonly string[] | ApprovalUnavailable
      | { readonly targets: readonly string[]; readonly egress: readonly string[] };
  }[]];
  /** The requesting agent's Edit approval path when its policy requires approval, otherwise null. */
  readonly approval_path: ActorCreateInputPath | null;
}
export interface RuntimeApprovalsAnchor {
  readonly producer: 1n | readonly [2n, 1n];
  readonly persistence: readonly [3n] | readonly [2n, 1n];
}
export type RuntimeApprovalsPage = ObservationPage<RuntimeApprovalItem, RuntimeApprovalsAnchor>;
export declare function runtimeApprovalsPageFromValue(value: unknown): RuntimeApprovalsPage;
export declare const runtimeApprovals: QueryDescriptor<null, RuntimeApprovalItem, RuntimeApprovalsAnchor, 'cursor'>;
export interface QueryCatalogAnchor {
  readonly preprocess: readonly {
    readonly kind: import('@circular/protocol').PreprocessStep['kind'];
    readonly draft: import('@circular/protocol').CircularRecord;
    readonly slots: readonly import('@circular/protocol').CircularValue[];
  }[];
  readonly queries: readonly string[];
}
/** Each item describes one registration. The canonical format leaves the descriptor fields unspecified. */
export type QueryCatalogPage = ObservationPage<unknown, QueryCatalogAnchor>;
export declare function queryCatalogPageFromValue(value: unknown): QueryCatalogPage;
export declare const deadLetters: QueryDescriptor<null, import('@circular/protocol').DeadLetterItem, null, 'cursor'>;
export type DeadLettersPage = ObservationPage<import('@circular/protocol').DeadLetterItem, null>;
export declare function deadLettersPageFromValue(value: unknown): DeadLettersPage;
export declare const instanceTransitions: QueryDescriptor<null, unknown, null, 'cursor'>;
export type InstanceTransitionsPage = ObservationPage<unknown, null>;
export declare function instanceTransitionsPageFromValue(value: unknown): InstanceTransitionsPage;
export declare const queryCatalog: QueryDescriptor<null, unknown, QueryCatalogAnchor, 'none'>;
export interface HarnessLoginItem {
  /** Shell command for this program and authentication home, when available. */
  readonly sign_in: string | null;
  readonly account: string | null;
  readonly home: string | null;
  readonly status: (typeof import('@circular/protocol/tables').HarnessLoginStatus)[number];
  readonly reason: (typeof import('@circular/protocol/tables').HarnessLoginReason)[number];
}
/** Arguments for the three harness queries. Pass `null` to list entries without running sign-in
 * checks. Each login row then shows `not_checked`. Pass `{login: {budget_ms}}` to run each
 * adapter's declared check within the turn's environment and boundary. The check may write the
 * harness's own files in its authentication home. The budget runs from the time of the request. The
 * query responds when the checks finish, up to `budget_ms` later. If you set `requestTimeoutMs` or
 * a page-reader timeout, allow more than `budget_ms`. */
export type HarnessLoginRead = null | { readonly login: { readonly budget_ms: ObservationUInt } };
/** One `agent.harness-candidates` row describes a declared adapter and where the daemon found its
 * program. `found` is the absolute path of the first declared install candidate a binding would
 * accept at query time, or `null` if there is none. `login` reports the sign-in check for that
 * program with the adapter's default settings. */
export interface AgentHarnessCandidateItem {
  readonly name: string;
  readonly found: string | null;
  readonly transports: readonly string[];
  /** Harness-specific agent config keys this declaration accepts. The daemon uses the same check at commit. */
  readonly config_keys: readonly string[];
  readonly settings: readonly {
    readonly name: string;
    readonly default: string;
    readonly choices: readonly { readonly value: string; readonly path: string | null }[];
  }[];
  readonly login: readonly HarnessLoginItem[];
  readonly version?: import("@circular/protocol").HarnessVersion;
}
/** `agent.harness-candidates` returns a single complete page with a Null anchor and one row per
 * declared adapter, in daemon declaration order. The daemon checks declared locations first, then absolute folders
 * in the saved harness PATH. The query does not bind a harness. Use `SetAgentHarness`
 * (`setAgentHarness`) to create a binding and `agent.harnesses` to list bindings. */
export declare const agentHarnessCandidates: QueryDescriptor<HarnessLoginRead, AgentHarnessCandidateItem, null, 'none'>;
export type AgentHarnessCandidatesPage = ObservationPage<AgentHarnessCandidateItem, null>;
export declare function agentHarnessCandidatesPageFromValue(value: unknown): AgentHarnessCandidatesPage;
/** The selected root's active binding, saved settings, and result of applying a change
 * asynchronously. An unbound row can still report the result of removing its binding.
 * `application.request` identifies the saved request for that result. It is `null` for the binding
 * read when the root opened. Immediately after a save is accepted, both the active binding and the
 * application result can still refer to an earlier binding. */
export interface AgentHarnessItem {
  readonly application: null | {
    readonly state: 'pending' | 'applied' | 'failed' | 'unavailable';
    readonly reason: ObservationUInt | null;
    readonly detail: { readonly code: string; readonly slot: null } | null;
    readonly request: null | {
      readonly correlation: ObservationUInt;
      readonly program: string | null;
      readonly settings: Readonly<Record<string, string>>;
      readonly pool: import("@circular/protocol").HarnessPool | null;
    };
  };
  readonly pool: import("@circular/protocol").HarnessPool | null;
  readonly saved_pool: import("@circular/protocol").HarnessPool | null;
  readonly settings: Readonly<Record<string, string>>;
  readonly saved_settings: Readonly<Record<string, string>>;
  readonly name: string;
  readonly program: string | null;
  readonly saved: string | null;
  /** Sign-in check results for the active binding, or `null` if there is no active binding. */
  readonly login: readonly HarnessLoginItem[] | null;
  /** Sign-in check results for the saved binding, or `null` if there is no saved binding. */
  readonly saved_login: readonly HarnessLoginItem[] | null;
  readonly version?: import("@circular/protocol").HarnessVersion;
}
/** Root-only query: one complete page in name order, with the same rows in the anchor. */
export declare const agentHarnesses: QueryDescriptor<HarnessLoginRead, AgentHarnessItem, readonly AgentHarnessItem[], 'none'>;
export type AgentHarnessesPage = ObservationPage<AgentHarnessItem, readonly AgentHarnessItem[]>;
export declare function agentHarnessesPageFromValue(value: unknown): AgentHarnessesPage;

type ActorAccessDecisionName = (typeof import('@circular/protocol/tables').ProductCapabilityDecision)[number]['name'];
type ActorAccessDecision = {
  [Kind in ActorAccessDecisionName]: Kind extends 'Denied'
    ? { readonly kind: Kind; readonly reason: string }
    : { readonly kind: Kind };
}[ActorAccessDecisionName];
interface ActorAccessItem {
  readonly actor: { readonly arm: 'absolute'; readonly value: ObservationActor };
  readonly requirements: readonly {
    readonly capability: string;
    readonly condition: (typeof import('@circular/protocol/tables').ProductCapabilityCondition)[number]['name'];
    readonly authority: (typeof import('@circular/protocol/tables').ProductCapabilityAuthority)[number]['name'];
    readonly decision: ActorAccessDecision;
    readonly subject: null | {
      readonly kind: (typeof import('@circular/protocol/tables').ProductCapabilitySubject)[number]['name'];
      readonly harness: string;
    };
    readonly rule_index: ObservationUInt;
  }[];
}
/** One complete page for an authored scope, anchored by its current authoring revision carrier. */
export declare const authoringActorAccess: QueryDescriptor<
  Pick<AuthoringSnapshotArguments, 'scope'>, ActorAccessItem, unknown,
  Lowercase<(typeof import('@circular/protocol/tables').QueryId)['AuthoringActorAccess']['paging']>
>;
/** Reads absolute actor addresses and named capability variants and preserves the validated wire anchor. */
export declare function authoringActorAccessPageFromValue(value: unknown): ObservationPage<ActorAccessItem> & { readonly terminal: 2n };

/** Daemon settings saved independently of any root's application. */
export interface DaemonHarnessItem {
  readonly name: string;
  readonly saved: string;
  readonly saved_settings: Readonly<Record<string, string>>;
  readonly saved_pool: import("@circular/protocol").HarnessPool | null;
  /** Sign-in check results for the saved binding. */
  readonly saved_login: readonly HarnessLoginItem[];
  readonly version?: import("@circular/protocol").HarnessVersion;
}
export type DaemonHarnessesPage = ObservationPage<DaemonHarnessItem, { readonly harness_path: string | null }>;
export declare const daemonHarnesses: QueryDescriptor<HarnessLoginRead, DaemonHarnessItem, DaemonHarnessesPage['anchor'], 'none'>;
export declare function daemonHarnessesPageFromValue(value: unknown): DaemonHarnessesPage;
export type AgentTerminalItem = import('@circular/protocol').AgentTerminalItem;
/** Saved terminal bindings, read on a daemon session with Null args and no paging. */
export declare const agentTerminals: QueryDescriptor<null, AgentTerminalItem, readonly AgentTerminalItem[], 'none'>;
export type AgentTerminalsPage = ObservationPage<AgentTerminalItem, readonly AgentTerminalItem[]>;
export declare function agentTerminalsPageFromValue(value: unknown): AgentTerminalsPage;
export type SetAgentHarnessResult =
  | readonly [1n, import('@circular/protocol').SetAgentHarnessAccepted]
  | readonly [2n, { readonly code: bigint; readonly message: string; readonly hint?: string; readonly at?: unknown }];
/** With `harnessPath`, asks the daemon to refresh the saved PATH for subsequent harness children.
 * With `name` and `program`, saves one harness binding in the daemon's settings, or removes it when `program: null`. A
 * standing pipeline receives the change, and an agent that declares that harness name switches
 * executors between turns. The binding is separate from declarations and has no journal record.
 * Requires the Operator role on a daemon owner-local session. An accepted result confirms storage
 * only. Its `changed` field reports whether the requested setting changed. To see whether
 * a root applied the change, read agentHarnesses. */
export declare function setAgentHarness(
  session: Pick<DaemonSession, 'established' | 'exchange'>,
  request: import('@circular/protocol').SetAgentHarnessRequest,
): Promise<SetAgentHarnessResult>;
/** Saves or removes a terminal binding on a daemon owner-local Operator session without writing a
 * journal record. Read the saved bindings with `agent.terminals`. Refusals are returned in
 * SetAgentHarnessResult. The terminal codes are 6402 for an invalid program path, 6403 for a
 * program that is not executable, 6412 for a refused declaration, and 1 for an unknown setting.
 * Transport failures throw. Both declaration and settings require a program. On acceptance,
 * `changed` reports whether this terminal's row in `[agent]` changed. */
export declare function setAgentTerminal(
  session: Pick<DaemonSession, 'established' | 'exchange'>,
  request: { readonly name: string } & (
    | { readonly program: string; readonly declaration?: string; readonly settings?: Readonly<Record<string, string>> }
    | { readonly program: null; readonly declaration?: never; readonly settings?: never }
  ),
): Promise<SetAgentHarnessResult>;
/** `CreatePipeline` returned code 40. The pipeline may have been created. Before retrying, look for
 * `site` in `pipeline.roots`. Match it against either the row's `site` or the lowercase hexadecimal
 * representation of its `project`. */
export interface CreatePipelineUnknown {
  readonly status: 'unknown';
  readonly code: bigint;
  /** The site's name: the issued ProjectId as 64 lowercase hex digits. */
  readonly site: string;
  readonly message: string;
}
export type CreatePipelineResult =
  | readonly [1n, import('@circular/protocol').CreatePipelineAccepted]
  | readonly [2n, { readonly code: bigint; readonly message: string; readonly hint?: string; readonly at?: unknown }]
  | CreatePipelineUnknown;
/** Creates a top-level pipeline in this daemon. Requires the Operator role on a daemon owner-local
 * session. The request has no value. After the send, a TypeError means the response was unreadable,
 * and a session error means it was lost. In either case the pipeline may have been created. Before
 * retrying, compare the current `pipeline.roots` list with the one you read before the call. */
export declare function createPipeline(
  session: Pick<DaemonSession, 'established' | 'exchange'>,
): Promise<CreatePipelineResult>;
export type PipelineTransitionResult =
  | readonly [1n, import('@circular/protocol').PipelineTransitionAccepted]
  | readonly [2n, { readonly code: bigint; readonly message: string; readonly hint?: string; readonly at?: unknown }];
/** Records a name for the session's pipeline. Pass `null` to clear it. Names need not be unique.
 * Requires the pipeline's root Writer (`[2n, []]`) on a pipeline owner-local session. Code 38 means
 * the pipeline is retired or unavailable. If the response is lost after sending, the name may
 * already be recorded. Read `pipeline.roots` before retrying. */
export declare function renamePipeline(
  session: Pick<PipelineSession, 'established' | 'exchange'>,
  name: string | null,
): Promise<PipelineTransitionResult>;
/** Retires the session's pipeline, ending execution permanently and retaining its journal. Requires
 * the pipeline's root Writer on a pipeline owner-local session. After retirement, new sessions have
 * only the Reader role. Commands are refused with 38 `pipeline.retired` after clean reclamation. If
 * reclamation failed, they are refused with the failure's own code, 23 or 38 `system.stopped`. If
 * the response is lost after sending, the pipeline may already be retired. Read `pipeline.roots`
 * before retrying. */
export declare function retirePipeline(
  session: Pick<PipelineSession, 'established' | 'exchange'>,
): Promise<PipelineTransitionResult>;
/**
 * The result of `edit` is either acceptance with commit metadata, a refusal from the daemon, or
 * `unknown`. The outcome is unknown if the response is not the Edit's `CommandResult`. It is also
 * unknown if the first response was lost and a single retry with the same `commitId` produced no
 * readable response. The retry may have lost its response, failed before sending, or had no session
 * available. For a refusal, `diagnostics[].at` uses the same `{command?, at?}` format as
 * `authoringEditAdmission`. It gives the refused command's bigint index in `commands` and the
 * location the daemon reported, or `null` if neither is available. An unknown edit may have
 * committed or been refused. Its single diagnostic describes what happened to the requests. Before
 * retrying, look for `commitId` in the authoring-commits feed or check the authoring snapshot for a
 * revision change.
 */
export type EditResult =
  | Result<{ readonly metadata: EditAnswerMetadata }>
  | {
    readonly status: 'unknown';
    readonly commitId: import('@circular/protocol').CommitId;
    readonly diagnostics: NonEmptyReadonlyArray<Diagnostic>;
  };
/** How `edit` resends an edit whose answer was lost. */
export interface EditOptions {
  /**
   * Opens a fresh session for the single retry when a response is lost because the session ended or
   * its transport failed. A request timeout does not use this callback. The caller owns and closes
   * every session the callback opens. Without this callback, a lost response for a reason other
   * than a timeout leaves the edit `unknown`.
   */
  readonly openSession?: () => Promise<PipelineSession>;
}
/**
 * Sends one edit of the authored state under `request.scope` as one `Edit` message and returns the
 * daemon's answer as a value. When the answer is lost, the same body is sent once more under the same
 * `commitId` — after the request timer on the same session, after any other loss on the one
 * `options.openSession` opens; the daemon answers a key it already committed with that commit's first
 * answer. Resending a rejected edit with the same body and `commitId` returns the same rejection.
 * Reusing a `commitId` with different content is rejected with code 43 (`IdempotencyConflict`).
 * A malformed request, or a value the codec or the slot pool refuses, throws before anything is
 * sent; a refusal of the resend is `unknown`, as the first Edit may have left.
 * Before injecting, pass the accepted reply's `value.metadata` to `waitForAdoption`.
 * The daemon checks the environment on every edit. It checks the revision only when the caller supplies `expectedRevision`.
 */
export declare function edit(
  session: PipelineSession,
  request: import('@circular/protocol').EditRequest,
  options?: EditOptions,
): Promise<EditResult>;
/** One `edge.depths` row reports a standing actor's measurement of an incoming wire at its inlet
 * when the daemon asked. The `edge` field uses the same identity as `actor.events` rows, with the
 * sending actor and outlet, receiving actor and inlet, and ordinal. `depth` counts inputs received
 * on the wire that have not been recorded as arrivals. They may be held at the inlet by a declared
 * delay, a pause, or a busy effect actor, or they may be waiting to be recorded. An actor-health
 * transition uses the same measure for `mailbox_depths`. `queued` counts recorded arrivals from
 * this wire still waiting in the actor's mailbox. `capacity` is the wire's effective capacity. */
export interface EdgeDepthItem {
  readonly edge: unknown;
  readonly depth: ObservationUInt;
  readonly queued: ObservationUInt;
  readonly capacity: ObservationUInt;
}
/** An `edge.depths` row with the name of an actor that ended before it could answer and the daemon's
 * `EndedBeforeAnswering` code. */
export interface EdgeDepthEndedItem {
  readonly actor: { readonly local: string; readonly scope: unknown };
  readonly code: ObservationUInt;
}
/** Open `edge.depths` with `openSubscription` using credit and Null args. Opening the subscription
 * asks each standing actor once. Each frame carries one row as an actor responds, without waiting
 * for slower actors to finish their turns. The stream ends with `Complete` when all those actors
 * have answered or ended. An actor that never answers produces no row and keeps the stream open
 * until it is closed. These measurements are current and are not recorded. A past cut shows depths
 * only where an actor-health transition recorded them. */
export declare const edgeDepths: typeof import('../../protocol/src/internal/record-values.js').recordRegistrations['edge.depths']['subscription'];
/** Reads the payload of an `edge.depths` frame as either a wire measurement or a row for an actor that ended. */
export declare function edgeDepthsItemFromValue(value: unknown): EdgeDepthItem | EdgeDepthEndedItem;
export interface ApprovalDecisionReceipt {
  readonly item: ApprovalEffectKey;
  readonly outcome: readonly [1n, ApprovalEffectKey, ApprovalEffectKey] | 2n;
}
/** Existing TransitionResult arms; a refusal stays a result, transport failures throw. */
export type ApprovalDecisionResult = readonly [1n, ApprovalDecisionReceipt] | readonly [2n, {
  readonly code: bigint; readonly message: string; readonly hint?: string; readonly at?: unknown;
}];
export declare function decideApproval(session: Pick<PipelineSession, 'established' | 'exchange'>, request: {
  readonly item: ApprovalEffectKey;
  /** The row's own `project`. */
  readonly project: Uint8Array;
  readonly decision: import('@circular/protocol').ApprovalDecision;
}): Promise<ApprovalDecisionResult>;

/** Read what the actor received from one recorded arrival: its inlet outcomes, or the recorded body itself when the arrival has no preprocessing steps. */
export declare function arrivalPreprocess(session: PipelineSession, actor: unknown, index: bigint): Promise<import('@circular/protocol').Result<readonly import('@circular/protocol').PreprocessElement[]>>;
export declare function actorLatestReceived(session: PipelineSession, actor: unknown): Promise<import('@circular/protocol').Result<(import('@circular/protocol').ActorLatestReceivedItem | { readonly arrival: null; readonly elements: readonly [] }) & { readonly edge_arrivals: readonly (readonly [edge: unknown, index: bigint])[] }>>;
