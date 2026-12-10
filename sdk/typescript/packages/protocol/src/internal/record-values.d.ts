import type { PipelineHealthItem } from '../../../client/src/index.js';
import type { EnvelopeResult } from './envelope-result.js';
import type { ApprovalSummary } from './approval-summary.js';
/** These internal types describe wire values. The public names are the registered target strings. */
import type { AuthoringCommitArguments, AuthoringCommitFrame, Rejected, RevisionTransition } from '../index.js';
import type { CircularUInt } from '../value.js';
import type { ActorLatestReceivedItem, ReplayCut } from '../index.js';
import type { ApprovalDecisionKind, RejectionReason, SystemFactKind } from '../tables.generated.js';
import type { QueryDescriptor, SubscriptionDescriptor } from '../index.js';
type Scope = readonly unknown[];
type Producer = 1n | 2n | 3n | {readonly scope: Scope; readonly local: string};
export type RecordStamp = readonly [CircularUInt, CircularUInt, Producer, CircularUInt, CircularUInt];
/**
 * The four-part effect key from `approval_payload.rs`, preserved exactly as the `item` value in
 * `runtime.approvals`.
 */
type ApprovalEffectKey = readonly [unknown, unknown, unknown, unknown];
/** The decoded canonical value carriers, without numeric or byte-string coercion. */
type RecordedValue = null | boolean | bigint | number | string | Uint8Array | CircularUInt
  | readonly RecordedValue[] | { readonly [field: string]: RecordedValue };
/** The complete result body preserves the wire representations of UInt and Bytes. */
export type EffectOutcomeBody =
  | { readonly ok: true; readonly kind: string; readonly value: RecordedValue }
  | { readonly ok: false; readonly kind: string;
      readonly value: { readonly tag: CircularUInt; readonly detail: RecordedValue };
      readonly failure_progress: readonly { readonly [field: string]: RecordedValue }[] };
type RecordedRowFields<ReadableBody, RecordKind> = {
  readonly [field: string]: unknown;
  /** The stamp recorded for this row, if known. */
  readonly at?: RecordStamp;
  /**
   * Causal parents in the order recorded. An empty list means no parents were recorded. If the field
   * is absent, the parents are unknown. The SDK uses the wire field name.
   */
  readonly causal_parents?: readonly RecordStamp[];
  /**
   * On an effect settlement row, the recorded EffectId identifies the arrival that caused the effect.
   * Its stamp is `origin`. If the arrival came over a wire, `edge` identifies that wire. For a wire
   * delivery, scheduled fire or outcome return, find the arrival in the same column by matching
   * `origin` and, if both rows have it, `edge`. An injected arrival records its causal parent as
   * `origin`, so this lookup has no matching row. The field is absent when no arrival caused the
   * effect, as with a poll.
   */
  readonly occasion?: { readonly origin: RecordStamp; readonly edge?: unknown };
  /** The recorded receiving inlet. If the field is absent, the inlet is unknown. */
  readonly port?: string;
  /**
   * The decision the requesting actor recorded on its effect outcome row. The `item` matches the
   * request’s `item` in `runtime.approvals`. Only an approved decision records a `target_effect`. For
   * either decision, `summary` reads the held target from the original approval request, even after
   * settlement.
   */
  readonly approval?: {
    [Decision in (typeof ApprovalDecisionKind)[number]]: Decision extends 'approved'
      ? { readonly item: ApprovalEffectKey; readonly decision: Decision; readonly summary: ApprovalSummary; readonly target_effect: ApprovalEffectKey }
      : { readonly item: ApprovalEffectKey; readonly decision: Decision; readonly summary: ApprovalSummary };
  }[(typeof ApprovalDecisionKind)[number]];
  /**
   * Present on the result row of an effect that used an approved ticket. The `item` identifies the
   * request that issued the ticket. The decision and the use of the ticket are recorded separately.
   * While the target is running, only the approval is visible. Ticket use becomes visible when the
   * target’s result is recorded.
   */
  readonly ticket?: { readonly item: ApprovalEffectKey };
} & (
  | (ReadableBody & { readonly body_unreadable?: never })
  | { readonly kind: RecordKind; readonly body_unreadable: NonNullable<PipelineHealthItem['detail']>;
      readonly body?: never; readonly approval?: never; readonly ticket?: never }
);
/**
 * Arrivals and emissions carry the recorded envelope result. A missing result does not indicate
 * success. On a readable effect outcome row, `body.ok` describes how the effect settled.
 * On an unreadable row, `body_unreadable` gives the reason. The envelope result keeps its recorded value.
 */
export type ActorEventsItem = RecordedRowFields<{ readonly body?: RecordedValue | EffectOutcomeBody }, 'actor_arrival' | 'actor_emission'>
  & { readonly origin?: RecordStamp } & (
  | { readonly kind: 'actor_emission' | 'actor_arrival'; readonly result: EnvelopeResult }
  | { readonly kind?: 'actor_health_transition'; readonly result?: never }
);
export interface Reached { readonly revision_epoch: CircularUInt; readonly cut: ReplayCut }
export interface RecordsCursor {
  readonly anchor: readonly [Uint8Array, Scope];
  readonly domain: 'records';
  /** Opaque resume position of the recorded fact. */
  readonly position: Uint8Array;
}
export interface RecordsArguments { readonly scope: Scope; readonly since?: RecordsCursor }
/**
 * Use the records query arguments to open a subscription, or set `live: true` to start at the head. A
 * live opening skips retained records and uses the head cursor as the first frame’s anchor. Do not
 * combine `live` with `since`.
 */
export type RecordsSubscriptionArguments =
  | RecordsArguments
  | { readonly scope: Scope; readonly live: true };
/**
 * Opening fields recorded for the request and shared with `runtime.approvals`. Queue state and the
 * target summary are excluded.
 */
export interface ApprovalOpening {
  readonly item: ApprovalEffectKey;
  readonly emitter: 3n | 4n | readonly [1n, Scope, string] | readonly [2n, Scope, Uint8Array];
  readonly target_effect: ApprovalEffectKey;
  /**
   * The arrival coordinate in the emitter’s `actor.events`, or null if no arrival is named. The
   * arrival body explains what prompted the request.
   */
  readonly cause: { readonly actor: { readonly scope: Scope; readonly local: string }; readonly index: bigint } | null;
}
export declare function effectKey(value: unknown, place: string): void;
export declare function approvalEmitter(value: unknown): void;
export declare function approvalCause(value: unknown): void;
export interface RecordsItem {
  readonly cursor: RecordsCursor;
  readonly fact?: Uint8Array;
  readonly approval?: ApprovalOpening;
  /** The actor event carries the same body or unreadable detail as its `actor.events` row. */
  readonly actor_event?: ActorEventsItem;
  /** The decoded item returned by the `dead.letters` query. */
  readonly dead_letter?: import('../index.js').DeadLetterItem;
  /** Recorded observation bucket in milliseconds, present only on observation records.
   * UInt values beyond Number.MAX_SAFE_INTEGER are rejected rather than rounded. */
  readonly observationBucket?: number;
  /**
   * Present only when a stream starts or restarts. `atMs` is the run-clock time and `wallMs` is the
   * corresponding Unix time in milliseconds. Within that stream lifetime, a run-clock time
   * `t >= atMs` corresponds to wall time `wallMs + (t - atMs)`. As with `observationBucket`, UInt
   * values above Number.MAX_SAFE_INTEGER are rejected.
   */
  readonly wallClock?: { readonly atMs: number; readonly wallMs: number };
  /** The daemon’s kernel codec decodes this field. The SDK does not decode the record envelope. */
  readonly system?: ({ readonly producer: 'Pipeline'; readonly revision: CircularUInt } & (
    | { readonly kind: 'PauseAccepted'; readonly force: boolean }
    | { readonly kind: 'ResumeAccepted' }
    | { readonly kind: 'RecordRejected'; readonly record: (typeof SystemFactKind)[number]['as_str'] }
    | { readonly kind: 'ActivationOutcome' | 'RevisionAdoptionOutcome' | 'RecoveryOutcome'; readonly code: Extract<(typeof RejectionReason)[number], { name: "ActivationFailed" | "RevisionAdoptionFailed" | "RecoveryFailed" }>["codes"]["Query"] | null }
  ))
    | { readonly producer: 'Pipeline'; readonly kind: 'Question'; readonly arrival: CircularUInt; readonly revision: CircularUInt }
    | { readonly producer: 'Edit'; readonly kind: 'Request'; readonly arrival: CircularUInt; readonly scope: Scope;
        readonly question: Uint8Array | CircularUInt }
    | { readonly producer: 'Edit'; readonly kind: 'Request'; readonly arrival: CircularUInt;
        readonly actor: { readonly scope: Scope; readonly local: string }; readonly question: Uint8Array }
    | { readonly producer: { readonly scope: Scope; readonly local: string }; readonly kind: 'Answer';
        readonly arrival: CircularUInt; readonly question: Uint8Array; readonly correlation: CircularUInt | null;
        readonly result: import('../index.js').Result<unknown> }
    | { readonly producer: 'Edit'; readonly kind: 'Answer'; readonly arrival: CircularUInt; readonly question: Uint8Array;
        readonly correlation: CircularUInt; readonly result: import('../index.js').Result<unknown> }
    | { readonly producer: 'Edit'; readonly kind: 'Answer'; readonly arrival: CircularUInt; readonly revision: CircularUInt;
        readonly correlation: CircularUInt; readonly applied: CircularUInt | null }
    | { readonly producer: 'Edit'; readonly kind: 'Accepted'; readonly request: CircularUInt; readonly revision: CircularUInt | null;
        readonly transitions: readonly (RevisionTransition & { readonly scope: Scope })[] | null; readonly terminal: RecordedValue }
    | { readonly producer: 'Edit'; readonly kind: 'Rejected'; readonly request: CircularUInt; readonly rejection: Rejected };
  readonly reached?: Reached;
}
/**
 * An `edge.depths` frame with measurements for one incoming wire, taken by the responding actor at
 * its inlet.
 */
export interface EdgeDepthsEdgeRow {
  readonly edge: unknown;
  readonly depth: CircularUInt;
  readonly queued: CircularUInt;
  readonly capacity: CircularUInt;
}
/**
 * An `edge.depths` frame for an actor that ended before answering the query. The `code` field
 * contains the daemon’s numeric code for `EndedBeforeAnswering`.
 */
export interface EdgeDepthsEndedRow {
  readonly actor: { readonly scope: Scope; readonly local: string };
  readonly code: CircularUInt;
}
export declare function edgeDepthsItemFromValue(value: unknown): EdgeDepthsEdgeRow | EdgeDepthsEndedRow;
export declare function recordStampFromValue(value: unknown): RecordStamp;
export declare function effectOutcomeFromValue(value: unknown): EffectOutcomeBody;
export declare function arrivalScanItemFromValue(value: unknown): RecordedRowFields<{ readonly body: RecordedValue | EffectOutcomeBody }, bigint> & {
  readonly role: string; readonly kind: bigint; readonly origin: Uint8Array | null;
  readonly at: RecordStamp; readonly causal_parents: readonly RecordStamp[];
  readonly actor: { readonly scope: Scope; readonly local: string };
  readonly index: bigint; readonly observed_at_ms: bigint;
  readonly edge?: unknown;
  readonly result: EnvelopeResult;
};
export declare function actorEventsItemFromValue(value: unknown): ActorEventsItem;
export declare function actorEventPageItemFromValue(value: unknown): import('../../../client/src/index.js').ActorEventsItem;
type EmissionItem = ReturnType<typeof actorEventPageItemFromValue> & { readonly kind: 'actor_emission' };
export type LatestEmissionItem = EmissionItem & { readonly turn_emissions: readonly EmissionItem[] };
export declare function actorLatestEmissionsPageFromValue(value: unknown): import('../../../client/src/index.js').ObservationPage<LatestEmissionItem>;
export declare function reachedFromValue(value: unknown): Reached;
export declare function recordsCursorFromValue(value: unknown): RecordsCursor;
export declare function recordsArgumentsValue(value: unknown): RecordsArguments;
export declare function recordsSubscriptionArgumentsValue(value: unknown): RecordsSubscriptionArguments;
export declare function recordsItemFromValue(value: unknown): RecordsItem;
export declare function recordQueryPageFromValue<T>(value: unknown, readItem: (value: unknown) => T): {
  readonly cut?: ReplayCut; readonly folded_from?: ReplayCut;
  readonly anchor: unknown; readonly items: readonly T[];
  readonly terminal: bigint | readonly [bigint, unknown]; readonly reached?: Reached;
};
export type LatestReceivedReading = (ActorLatestReceivedItem | {
  readonly arrival: null;
  readonly elements: readonly [];
}) & { readonly edge_arrivals: readonly (readonly [edge: unknown, index: bigint])[] };

export declare const recordRegistrations: {
  readonly 'arrival.scan': {
    readonly query: QueryDescriptor<string, ReturnType<typeof arrivalScanItemFromValue>, unknown, 'cursor'>;
    readonly item: typeof arrivalScanItemFromValue;
    readonly args: (value: unknown) => string;
  };
  readonly 'pipeline.roots': {
    readonly query: QueryDescriptor<null, import('../../../client/src/index.js').PipelineRootItem, null, 'none'>;
    readonly subscription: SubscriptionDescriptor<null, import('../../../client/src/index.js').PipelineRootItem, null, 'credit'>;
    readonly item: (value: unknown) => import('../../../client/src/index.js').PipelineRootItem;
    readonly args: (value: unknown) => null;
  };
  readonly 'authoring-commits': {
    readonly subscription: SubscriptionDescriptor<AuthoringCommitArguments, AuthoringCommitFrame, bigint, 'credit'>;
    readonly item: (value: unknown) => AuthoringCommitFrame;
    readonly args: (value: unknown) => AuthoringCommitArguments;
  };
  readonly 'actor.events': {
    readonly query: QueryDescriptor<null, ActorEventsItem, unknown, 'cursor'>;
    /**
     * This live subscription target is registered by the daemon. It takes null arguments, uses credit
     * and delivers one `ActorEventsItem` per frame.
     */
    readonly subscription: SubscriptionDescriptor<null, ActorEventsItem, unknown, 'credit'>;
    readonly item: typeof actorEventsItemFromValue;
    readonly args: (value: unknown) => null;
  };
  readonly 'actor.latest-emissions': {
    readonly query: QueryDescriptor<null, LatestEmissionItem, unknown, 'cursor'>;
    readonly item: (value: unknown) => LatestEmissionItem;
    readonly args: (value: unknown) => null;
  };
  readonly 'actor.latest-received': {
    readonly query: QueryDescriptor<{ readonly actor: unknown }, LatestReceivedReading, null, 'none'>;
    readonly args: (value: unknown) => { readonly actor: unknown };
    readonly item: (value: unknown) => LatestReceivedReading;
  };
  readonly 'edge.depths': {
    /**
     * Takes null arguments and uses credit. Each frame carries one row as responses arrive. The
     * subscription ends with `Complete` once every actor queried has answered or ended.
     */
    readonly subscription: SubscriptionDescriptor<null, EdgeDepthsEdgeRow | EdgeDepthsEndedRow, unknown, 'credit'>;
    readonly item: typeof edgeDepthsItemFromValue;
    readonly args: (value: unknown) => null;
  };
  readonly records: {
    readonly query: QueryDescriptor<RecordsArguments, RecordsItem, RecordsCursor['anchor'], 'cursor'>;
    readonly subscription: SubscriptionDescriptor<RecordsSubscriptionArguments, RecordsItem, RecordsCursor['anchor'], 'credit'>;
    readonly item: typeof recordsItemFromValue;
    readonly subscriptionItem: typeof recordsItemFromValue;
    readonly args: typeof recordsArgumentsValue;
    readonly subscriptionArgs: typeof recordsSubscriptionArgumentsValue;
  };
};

/** The registration uses the public `@circular/protocol` readers for rejected input records. */
export type { DeadLetterItem, DeadLetterTarget } from '../index.js';
export { deadLetterTargetFromValue, deadLetterItemFromValue } from '../index.js';
export declare const deadLetterRegistration: {
  readonly query: QueryDescriptor<null, import('../index.js').DeadLetterItem, bigint, 'cursor'>;
  readonly item: typeof import('../index.js').deadLetterItemFromValue;
  readonly args: (value: unknown) => null;
};
/** The `pipeline.health` reasons accepted by the item decoder, in protocol order. */
export declare const PIPELINE_HEALTH_REASONS: readonly string[];
