import type { CorrelationId } from "@circular/protocol";
import type { MAX_LIVE_CORRELATIONS } from "@circular/protocol/tables";

/** Maximum number of correlations that can be active at the same time. */
export declare const MAXIMUM_LIVE_CORRELATIONS: typeof MAX_LIVE_CORRELATIONS;

/** An error reported by the correlation pool for a refusal or fault. */
export declare class CorrelationPoolError extends Error {
  /** Identifies the error. A full pool reports `EXHAUSTED`. */
  readonly code: string;
}

/** Bounds one session's live correlations. */
export interface CorrelationPoolOptions {
  /** Overrides the ceiling; the default is `MAXIMUM_LIVE_CORRELATIONS`. */
  readonly maximumLive?: number;
}

/** Maps one session's local exchange identities onto the wire's `u32` correlation slots. */
export declare class CorrelationPool {
  constructor(options?: CorrelationPoolOptions);
  /** Number of slots currently in use. */
  readonly live: number;
  /** The ceiling this pool enforces. */
  readonly maximumLive: number;
  /** Takes a slot, or refuses with `EXHAUSTED` when every slot is held. */
  allocate(correlationId: CorrelationId | string): number;
  /** The slot held by one exchange, or `undefined`. */
  slotFor(correlationId: CorrelationId | string): number | undefined;
  /** The exchange holding one slot, or `undefined`. */
  correlationFor(slot: number): string | undefined;
  /** Releases a slot. Fails if the slot is free. */
  release(slot: number): string;
  /** Releases the slot held by an exchange. Fails if the exchange holds no slot. */
  releaseCorrelation(correlationId: CorrelationId | string): number;
  /** Releases all slots, as when a session ends. */
  releaseAll(): readonly number[];
}

/** How one verb relates to the correlation slot of its exchange. */
export type ExchangeRole = "opens" | "closes" | "continues" | "none";

/** The disposition of every declared verb. */
export declare const EXCHANGE_ROLE: Readonly<Record<string, ExchangeRole>>;

/** Whether receiving an envelope with this verb ends the exchange on its correlation slot. */
export declare function terminatesExchange(verb: string): boolean;

/** Whether sending this verb should take a slot. */
export declare function opensExchange(verb: string): boolean;
