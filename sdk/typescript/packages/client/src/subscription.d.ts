import type { CircularUInt } from "@circular/protocol/actor-query";
import type { FrameOrigin, SubscriptionEndReason } from "@circular/protocol/tables";
/** A refusal while opening, reading, crediting, or closing a subscription. */
export declare class SubscriptionError extends Error {
  constructor(code: string, message: string);
  readonly code: string;
}

/** Reads a wire frame; an absent slot is null, while a zero fold count stays zero. */
export declare function readFrame(body: unknown): Readonly<{
  arm: "Lossless" | "Signal";
  origin: (typeof FrameOrigin)[number]["name"];
  payload: unknown;
  folded: null;
  slot: null;
} | {
  arm: "Credit";
  origin: (typeof FrameOrigin)[number]["name"];
  payload: unknown;
  folded: null;
  slot: null;
  readonly pending_after: CircularUInt;
} | {
  arm: "Conflated";
  origin: (typeof FrameOrigin)[number]["name"];
  payload: unknown;
  folded: bigint;
  slot: unknown;
} | {
  arm: "RetentionComplete";
  anchor: unknown;
  delivered: CircularUInt;
}>;

/** Reads a terminal frame, preserving its reason argument and anchor. */
export declare function readEnding(body: unknown): {
  readonly reason: (typeof SubscriptionEndReason)[number]["name"];
  readonly argument: unknown;
  readonly code: bigint;
  readonly anchor: unknown;
};

/**
 * Opens a subscription on one correlation slot. Supply the initial credit explicitly. If the daemon
 * refuses to open it, the call still resolves. The handle's `ack` contains the refusal, no Credit
 * is sent, and the slot has been released. The handle has ended. Its `credit` and `receive` methods
 * throw `SUBSCRIPTION_ENDED`, and `close` returns `null`. The caller can release the handle with
 * `release`.
 */
export declare function openSubscription(
  session: {
    hold(label: string): {
      /** The slot number assigned when the hold sends its first request. */
      readonly slot: number;
      send(partition: string, verb: string, payload: unknown): Promise<unknown>;
      next(waitMs?: number): Promise<{
        readonly kind: { readonly verb: string };
        readonly payload: unknown;
      } | null>;
      release(): void;
    };
  },
  options: {
    readonly target: string;
    readonly args: unknown;
    readonly initialCredit: bigint | number;
    /**
     * The lens returned by `session.replay.start` to use for this subscription. Omit it for a live
     * subscription independent of any lens on the connection.
     */
    readonly lens?: { readonly correlation: number };
    readonly openTimeoutMs?: number;
    readonly creditTimeoutMs?: number;
    readonly closeTimeoutMs?: number;
  },
): Promise<{
  readonly ack: unknown;
  readonly correlation: number;
  readonly balance: bigint;
  /** The ending read by `receive` or supplied to `end`, initially `null`. Releasing the handle preserves this value. */
  readonly ended: ReturnType<typeof readEnding> | null;
  /**
   * Returns the daemon's `SubscribeAck` payload. An accepted Credit must carry
   * `[1n, { pending_after: CircularUInt }]`. If `SubscriptionEnded` has arrived, `credit` returns
   * `null` without sending, even after `receive` has read the ending. It also returns `null` if
   * Credit crosses the ending and the channel has seen the ending when the `Unresolved` reply arrives.
   * `receive` delivers earlier frames first, then sets `ended` and returns `null` for the ending.
   * If no ending has arrived, a refused, released or explicitly ended handle throws `SUBSCRIPTION_ENDED`.
   */
  credit(frames: bigint | number): Promise<unknown>;
  /**
   * Pass Infinity to wait for a frame, the end of the subscription, or session closure without a
   * timer. Releasing the handle resolves a waiting `receive` to `null` immediately. Subsequent
   * calls to `receive` throw `SUBSCRIPTION_ENDED` if opening was refused, the ending was read, or
   * the handle was released. A receive loop therefore sees an error on further reads.
   */
  receive(waitMs?: number): Promise<ReturnType<typeof readFrame> | null>;
  end(body: unknown): ReturnType<typeof readEnding>;
  /**
   * Resolves with the daemon's reply to `Unsubscribe`. If the daemon accepts the request,
   * `receive` reads any queued frames in order, then reads the `ByClient` ending.
   * If the subscription was refused, the handle was released or the ending has already arrived,
   * this call resolves to `null` without sending a request.
   */
  close(): Promise<unknown>;
  /**
   * Releases the handle immediately and resolves a waiting `receive` to `null`. The session sends
   * one `Unsubscribe` if the stream still needs it. This ends the local read without making any
   * assumption about the daemon's response.
   */
  release(): void;
}>;
