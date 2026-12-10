import type { CircularUInt } from "./value.js";
import type { FrameOrigin } from "./tables.generated.js";
/**
 * Encodes `Subscribe { target, args, lens? }`. To read through a replay lens, pass its correlation
 * key as `lens`. Omit `lens` for a live subscription.
 */
export declare function subscribeValue(request: {
  readonly target: string;
  readonly args: unknown;
  readonly lens?: bigint | number;
}): unknown;
export declare function creditValue(request: { readonly frames: bigint | number }): unknown;
export declare const UNSUBSCRIBE_BODY: null;
export declare function subscriptionFrameFromValue(value: unknown): {
  readonly arm: "Lossless" | "Conflated" | "Signal";
  readonly origin: (typeof FrameOrigin)[number]["name"];
  readonly payload: unknown;
  readonly folded?: bigint;
  readonly slot?: unknown;
} | {
  readonly arm: "Credit";
  readonly origin: (typeof FrameOrigin)[number]["name"];
  readonly payload: unknown;
  /**
   * The number of items in the same world snapshot that remain unpublished after this frame. Credit
   * is counted separately.
   */
  readonly pending_after: CircularUInt;
} | {
  readonly arm: "RetentionComplete";
  readonly anchor: unknown;
  readonly delivered: CircularUInt;
};
export declare function subscriptionEndedFromValue(value: unknown): unknown;
