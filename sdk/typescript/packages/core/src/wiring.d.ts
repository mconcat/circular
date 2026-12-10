import type { CircularValue, EdgeId, DeclaredDelay, WirePolicy } from "@circular/protocol";
import type { DownstreamActorMethods } from "./catalog.js";

declare const pendingEndpointBrand: unique symbol;
declare const sourceEndpointBrand: unique symbol;
declare const targetEndpointBrand: unique symbol;
declare const writableBoundaryBrand: unique symbol;
declare const newEdgeBrand: unique symbol;
declare const currentEdgeBrand: unique symbol;

export type { DeclaredDelay, DeliveryPolicy, ShedPolicy, WirePolicy } from "@circular/protocol";

/** The identity and delivery attributes of an authored wire. */
export interface EdgeOptions {
  /**
   * Selects the ordinal that distinguishes parallel wires. For a (source, target) pair, the default
   * is 0 with or without `circular:current`. Redeclaring the wire at ordinal 0 updates it in place,
   * so deploying the same line again leaves one wire. Supply an explicit ordinal for a parallel
   * wire. If two declarations in one program use the same (source, target, ordinal), the second is
   * rejected with `CIRCULAR_EDGE_ORDINAL_CONFLICT`.
   */
  readonly ordinal?: number;
  /** Sets the physical delay in rational seconds. */
  readonly delay?: DeclaredDelay;
  /** Sets the complete delivery policy. */
  readonly policy?: WirePolicy;
}

/** Marks an endpoint belonging to an actor created by the edit this program sends. */
export interface NewHandleMode {
  /** Discriminates a handle to an actor created by this edit. */
  readonly kind: "new";
}

/** Marks an endpoint resolved from one anchored current-state snapshot. */
export interface CurrentHandleMode {
  /** Discriminates an anchored current-state handle. */
  readonly kind: "current";
}

/** Distinguishes new and anchored-current authored handles. */
export type HandleMode = NewHandleMode | CurrentHandleMode;

/** Port value parameters are structural hints, including bigint and Uint8Array.
 * They do not constrain or change the protocol CircularValue carrier. */
/** Represents a graph source endpoint and its upstream-first construction operations. */
export interface SourceEndpoint<
  Value = CircularValue,
  Mode extends HandleMode = HandleMode,
> extends DownstreamActorMethods<Value> {
  /** Prevents arbitrary host values from being used as graph sources. */
  readonly [sourceEndpointBrand]: { readonly value: Value; readonly mode: Mode };
  /** Binds a role on a roles-only mount. The default is request for writable boundary handles and
   * result for sources. Without the installed authoring host, this method throws
   * CIRCULAR_EXPORT_MOUNT_HOST_MISSING.
   */
  mount<Receiver extends SourceEndpoint<Value, Mode>>(this: Receiver, name: string,
    role?: Receiver extends { readonly [writableBoundaryBrand]: true }
      ? "request" : "result" | "progress" | "error"): Receiver;
  into<TargetValue, TargetMode extends HandleMode>(
    target: TargetEndpoint<TargetValue, TargetMode>,
    options?: EdgeOptions,
  ): this;
}

/** An upstream endpoint with an ordered list of preprocessing steps. This local value exposes no observable port. */
export interface PendingEndpoint<Value = CircularValue> extends DownstreamActorMethods<Value> {
  readonly [pendingEndpointBrand]: Value;
  into<TargetValue, TargetMode extends HandleMode>(
    target: TargetEndpoint<TargetValue, TargetMode>, options?: EdgeOptions,
  ): this;
}

/** Represents a graph target endpoint selected from an actor's canonical input set. */
export interface TargetEndpoint<
  Value = CircularValue,
  Mode extends HandleMode = HandleMode,
> {
  /** Prevents arbitrary host values from being used as graph targets. */
  readonly [targetEndpointBrand]: { readonly value: Value; readonly mode: Mode };
}

/**
 * The mount method for a named inlet (`actor.in.<x>`). Read roles observe the inlet, and its
 * registration may also allow direct injection. Only named inlet entries expose this method. An
 * actor handle can be both a source and a target, so the method is absent from `TargetEndpoint`.
 */
export interface InletObservation<Injectable extends boolean = false> {
  /** Binds a read role to this inlet for observation. An inlet registered for injection also accepts
   * `request`. Without the installed authoring host, this method throws
   * CIRCULAR_EXPORT_MOUNT_HOST_MISSING.
   */
  mount(name: string, role?: "result" | "progress" | "error" | (Injectable extends true ? "request" : never)): this;
}

/** Represents a read-only observed endpoint used by export and GUI declaration APIs. */
export type ObservedEndpoint<Value = CircularValue> = SourceEndpoint<
  Value,
  HandleMode
>;

/**
 * A child ingress boundary that acts as a source endpoint and accepts writes through export
 * injection. In v2, only child `projectInput` handles carry this marker.
 */
export interface WritableBoundaryEndpoint<
  Value = CircularValue,
  Mode extends HandleMode = HandleMode,
> extends SourceEndpoint<Value, Mode> {
  /** Separates writable boundaries from ordinary observed source endpoints. */
  readonly [writableBoundaryBrand]: true;
}

/** A handle for a wire created by the program's edit. */
export interface NewEdgeHandle {
  /** Distinguishes new wire handles from handles resolved from the current snapshot. */
  readonly [newEdgeBrand]: true;
  /** Replaces the new wire's delay and policy before the edit is sent, preserving its chained
   * preprocessing steps. Passing `preprocess` is rejected with
   * `CIRCULAR_EDGE_PREPROCESS_REPLACEMENT`. To change the steps, redeclare the wire. */
  replaceOptions(options: EdgeOptions): this;
}

/** A handle for an accepted wire at the revision identified by the snapshot anchor. */
export interface CurrentEdgeHandle {
  /** The wire's stable declared identity. */
  readonly edgeId: EdgeId;
  /** Distinguishes this handle from one for a wire created by the current edit. */
  readonly [currentEdgeBrand]: true;
  /** Adds the operation that retires this wire to the program's edit. */
  disconnect(): void;
  /** Replaces the wire's delay and policy, preserving its source, target, ordinal, and preprocessing
   * steps. Passing `preprocess` is rejected with `CIRCULAR_EDGE_PREPROCESS_REPLACEMENT`. To change
   * the steps, redeclare the same (source, target, ordinal), for example with
   * `source.map(…).into(target)`. */
  replaceOptions(options: Omit<EdgeOptions, "ordinal">): void;
}
