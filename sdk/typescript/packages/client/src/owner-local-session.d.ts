import type { SessionTarget } from "@circular/protocol";
/** An error during a session exchange. For ESTABLISHMENT_REJECTED, Error.cause contains the daemon's
 * rejection object. */
export declare class SessionError extends Error {
  /** Names the exact refusal. */
  readonly code: string;
}

/** Partition names in declaration order from `Partition` in `@circular/protocol/tables`. A `Hello` specifies a minor version for each. */
export declare const PARTITION_SPELLINGS: readonly string[];

export declare function helloBody(options: {
  readonly target: SessionTarget;
  readonly protocolVersion?: number;
  readonly minor?: number;
  readonly requestedRoles?: readonly unknown[];
}): unknown;

/** The six required fields of an established session's handshake result. */
export interface Established {
  readonly target: SessionTarget;
  readonly features: unknown;
  readonly protocolVersion: bigint;
  readonly roles: unknown;
  readonly token: Uint8Array;
  readonly trust: bigint;
}

/** Reads an `Established` from a `HelloAck` body, refusing an incomplete one. */
export declare function readEstablished(body: unknown): Established;

/** One held correlation slot: send on it, await the next envelope, release it. */
export interface OwnerLocalHeldStream {
  readonly releaseOn: string | null;
  /**
   * The first send retains a slot only if encoding succeeds. Sending after the slot has been
   * returned or after `release` throws without sending anything.
   */
  send(partition: string, verb: string, payload: unknown): Promise<void>;
  /**
   * Pass Infinity to wait for an envelope or session closure without a timer. Once you call
   * `release`, or once the slot has been returned and its queue drained, the call returns `null`
   * immediately.
   */
  next(waitMs?: number): Promise<unknown>;
  /**
   * Returns immediately. A pending `next` resolves to `null`, and the caller receives no more
   * envelopes. If the caller stops reading a paged query before `Complete`, the session waits for
   * any outstanding reply. If more pages remain, the session sends `QueryClose` and holds the slot until
   * the terminal response arrives. For an open subscription, the session sends `Unsubscribe`
   * unless it has already sent one. It holds the slot until it has received both the stream
   * ending and all outstanding replies.
   */
  release(): void;
}

interface SessionTransport {
  /** Envelopes that arrived on a slot nobody held. */
  readonly unmatched: readonly unknown[];
  /** How many exchanges are live. */
  readonly liveCorrelations: number;
  /** Sends any verb and returns the answering envelope. */
  /** Lifecycle accepts wire Values or SDK input: Pause {mode?: "Pause" | "ForcePause"};
   * Resume takes an empty object {}.
   * The session lowers the Pause mode before transport. */
  exchange(partition: "Query", verb: "Query", payload: {
    readonly name: string;
    readonly args: unknown;
    readonly since?: import("./index.js").ObservationCut;
    readonly upto?: import("./index.js").ObservationCut;
    readonly page?: { readonly limit: bigint; readonly cursor?: unknown };
  }): Promise<{
    readonly payload: readonly [1n, {
      readonly anchor: unknown;
      readonly items: readonly unknown[];
      readonly terminal: bigint | readonly [bigint, unknown];
      readonly cut?: import("./index.js").ObservationCut;
      readonly folded_from?: import("./index.js").ObservationCut;
    }] | readonly [2n, unknown];
  }>;
  exchange(partition: string, verb: string, payload: unknown): Promise<unknown>;
  /**
   * Creates a stream handle for a paged query or subscription. The first successfully encoded send takes a
   * correlation slot. `releaseOn` names the incoming verb that ends the hold. Call `release()` to stop
   * reading.
   */
  hold(label: string, releaseOn?: string | null): OwnerLocalHeldStream;
  /** Sends Goodbye and closes the session. */
  goodbye(): Promise<void>;
  close(): Promise<void>;
}

/** A daemon connection for configuration and root-list observations. */
export interface DaemonSession extends SessionTransport {
  readonly established: Established & { readonly target: Extract<SessionTarget, { kind: 'Daemon' }> };
}
/** A pipeline connection keeps its target fixed for its lifetime. */
export interface PipelineSession extends SessionTransport {
  readonly established: Established & { readonly target: Extract<SessionTarget, { kind: 'Pipeline' }> };
  /** Acquires all pages of one immutable compacted declaration snapshot. */
  authoringSnapshot(
    /** The scope's segment list from the root; the root is `[]`. */
    scope: readonly import("@circular/protocol").ScopeSegment[],
    pageLimit: number,
    /** Upper actor-local cut returned by an observation query; omitted for Live. */
    upto?: import("./index.js").ObservationCut,
    /** The declaration revision in the last component of a Minted stamp. Use this or upto, never both. */
    declarationRevision?: bigint,
  ): Promise<unknown>;
  /**
   * The event-injection partition. `inject` sends one `Inject` to an export mount whose request
   * role is bound (never an actor or a port) and returns the `InjectAck` result as a value.
   */
  readonly interactions: Pick<import("./index.js").InteractionPartitions, "inject" | "typeKeys" | "resizeTerminal">;
  readonly replay: import("./replay.js").ReplayPartition;
}
export type OwnerLocalSession = DaemonSession | PipelineSession;

/** Establishes a session for the explicitly selected target. */
export declare function establish<T extends SessionTarget>(
  transport: unknown,
  options: import('./index.js').EstablishOptions & { readonly hello: { readonly target: T } },
): Promise<T extends { kind: 'Daemon' } ? DaemonSession : PipelineSession>;
