/**
 * The subscription client — open, credit, receive, close.
 *
 * Built **after** the vectors, and the order mattered more here than anywhere else on this
 * track: the workplan's skeleton for this workstream was withdrawn, and a client written from it
 * would have carried a closed-sum target and a frame policy in the opening envelope. Neither has
 * a place on the wire. Every offline test would have agreed with it.
 *
 * # Conflation is visible, and absence is not zero
 *
 * A conflated frame always carries how many observations were folded into it, `0` included.
 * Made a required field of the receipt here rather than an optional one,
 * because a client that treats absence and zero alike usually does so without recording the
 * decision — and the whole reason the count rides is that folding must not itself be folded.
 *
 * **A missing `slot` is different and stays different.** No key means the target has one slot,
 * so there is no value to name; `slot` is `null` there, and `folded` is never
 * null. One field says "none exists" by absence and the other says "none happened" by zero.
 *
 * # Credit is the only speed control
 *
 * Delivery discipline and retained depth are the registration's. What a
 * consumer chooses is how fast it will take frames, which is the credit balance and nothing
 * else. So this tracks the balance and refuses to invent the rest.
 *
 * # An ending is a frame, not an answer
 *
 * An accepted `Unsubscribe` produces both a reply and, separately, a terminal frame.
 * Folding them would let the reply arrive ahead of frames still in the
 * queue and claim the end of a stream that had not ended. So `close()` resolves when the reply
 * lands and never reads the reply as the ending.
 */

import { FRAME_ARM_UNKNOWN, FRAME_ORIGIN_UNKNOWN, FRAME_FOLDED_MISSING, ENDING_SHAPE } from '../../protocol/src/internal/read-failure.js';
import { creditValue, subscribeValue, subscriptionEndedFromValue, subscriptionFrameFromValue, SubscriptionValueError, UNSUBSCRIBE_BODY } from "@circular/protocol/subscription";
import { rejectionCode } from '../../protocol/src/internal/closed-tables.js';

import { recordRegistrations } from '../../protocol/src/internal/record-values.js';
import { subscriptionChannel, creditAccepted } from "./internal/subscription-channel.js";

export class SubscriptionError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.code = code;
  }
}

function fail(code, message) {
  throw new SubscriptionError(code, message);
}

const UNRESOLVED = BigInt(rejectionCode('Unresolved', 'Subscription'));
const refusedAsUnresolved = (payload) => {
  if (!Array.isArray(payload) || payload[0] !== 2n) return false;
  const code = payload[1]?.code;
  return (typeof code === "bigint" ? code : typeof code?.value === "bigint" ? code.value : undefined) === UNRESOLVED;
};

/**
 * Reads one frame body into a receipt.
 *
 * Every data arm reports its origin, because a client that cannot tell "now" from "what was already
 * there" cannot tell a replay from a live edit.
 */
export function readFrame(body) {
  let frame;
  try {
    frame = subscriptionFrameFromValue(body);
  } catch (error) {
    if (!(error instanceof SubscriptionValueError)) throw error;
    let code = error.code;
    if (code === "FRAME_ORIGIN") code = FRAME_ORIGIN_UNKNOWN;
    else if (code === "FRAME_ARM") code = FRAME_ARM_UNKNOWN;
    else if (code === "FRAME_FOLDED" && body[1].folded === undefined) code = FRAME_FOLDED_MISSING;
    fail(code, error.message.slice(error.code.length + 2));
  }
  if (frame.arm === "RetentionComplete" || frame.arm === "Conflated") return frame;
  return Object.freeze({ ...frame, folded: null, slot: null });
}

/** Reads a terminal frame's reason, preserving the client's raw argument and Int code. */
export function readEnding(body) {
  let ending;
  try {
    ending = subscriptionEndedFromValue(body);
  } catch (error) {
    if (!(error instanceof SubscriptionValueError)) throw error;
    const code = error.code === "SUBSCRIPTION_END_REASON" ? "ENDING_REASON_UNKNOWN" : ENDING_SHAPE;
    fail(code, error.message.slice(error.code.length + 2));
  }
  return Object.freeze({ reason: ending.reason.kind, argument: Array.isArray(body.reason) ? body.reason[1] : null,
    code: body.code, anchor: ending.anchor });
}

/** The key a read names to go through a replay lens — the lens handle's own correlation. */
function lensCorrelation(lens) {
  if (lens === null || typeof lens !== "object" || !Number.isSafeInteger(lens.correlation)) {
    fail("SUBSCRIPTION_LENS", "pass the lens handle returned by session.replay.start");
  }
  return lens.correlation;
}

/**
 * Opens a subscription over any session that can `exchange`.
 *
 * `initialCredit` is required. There is no default, because a default would be this file
 * choosing a consumer's speed — the one thing the wire leaves to the consumer — and a client
 * that opened with an invented balance would look like it was keeping up when it was being fed.
 */
export async function openSubscription(session, options) {
  if (session === null || typeof session !== "object" || typeof session.hold !== "function") {
    fail(
      "SUBSCRIPTION_SESSION_INVALID",
      "a subscription requires a session that can keep one correlation open. Its "
      + "three requests share one key, and the engine sends a stream on that key. A client using "
      + "one-shot exchanges would allocate a slot for each request and lose all but "
      + "the first envelope on each slot",
    );
  }
  if (!Number.isInteger(Number(options?.initialCredit)) || Number(options.initialCredit) <= 0) {
    fail("SUBSCRIPTION_CREDIT_REQUIRED", "set a positive initialCredit when opening a subscription. There is no default.");
  }

  const registration=Object.hasOwn(recordRegistrations,options.target) ? recordRegistrations[options.target] : undefined;
  if (registration?.subscription) (registration.subscriptionArgs ?? registration.args)(options.args);
  const lens = options.lens === undefined ? {} : { lens: lensCorrelation(options.lens) };
  const opening = subscribeValue({ target: options.target, args: options.args, ...lens });

  const channel = subscriptionChannel(session.hold(`subscription-${options.target}`, "SubscriptionEnded"));
  let granted = 0n;
  let received = 0n;
  let ended = null;
  let ack = null;
  let released = false;

  /**
   * Whether this handle is over: the daemon refused the opening, the stream's ending was read, or
   * the owner let it go. `credit`, `receive` and `close` read this one rule.
   */
  const over = () => (ack !== null && ack !== 1n) || ended !== null || released;

  /** Reads envelopes until one answers a request, keeping any frames that overtake it. */
  async function untilAnswer(what, waitMs) {
    const envelope = await channel.untilAnswer(waitMs);
    if (envelope === null) {
      if (over()) fail("SUBSCRIPTION_ENDED", `the subscription closed before the answer to ${what} arrived`);
      fail("SUBSCRIPTION_UNANSWERED", `${what} was not answered`);
    }
    return envelope;
  }

  /** The owner reads no more, and the session ends the stream on its key. */
  const letGo = () => {
    released = true;
    channel.release();
  };

  let opened;
  try {
    await channel.send("Subscription", "Subscribe", opening);
    opened = await untilAnswer("Subscribe", options.openTimeoutMs);
    if (opened.kind.verb !== "SubscribeAck") {
      fail("SUBSCRIPTION_ANSWER_UNEXPECTED", `Subscribe was answered with ${opened.kind.verb}`);
    }
  } catch (error) {
    channel.release();
    throw error;
  }
  ack = opened.payload;

  const handle = {
    /** The engine's answer to the open, whichever arm it carried. */
    get ack() {
      return ack;
    },
    /** The correlation all three requests and every frame share. */
    get correlation() {
      return channel.slot;
    },
    /** Frames granted minus frames received — what the consumer still owes itself. */
    get balance() {
      return granted - received;
    },
    get ended() {
      return ended;
    },

    /**
     * Grants more frames. The unit is one frame, never a byte and never an observation.
     *
     * Returns the daemon's `SubscribeAck` payload. An accepted Credit must carry
     * `[1n, { pending_after: CircularUInt }]`. If `SubscriptionEnded` has arrived, `credit` returns
     * `null` without sending, even after `receive` has read the ending. It also returns `null` if
     * Credit crosses the ending and the channel has seen the ending when the `Unresolved` reply arrives.
     * `receive` delivers earlier frames first, then sets `ended` and returns `null` for the ending.
     * If no ending has arrived, a refused, released or explicitly ended handle throws `SUBSCRIPTION_ENDED`.
     */
    async credit(frames) {
      if (await channel.over()) return null;
      if (over()) fail("SUBSCRIPTION_ENDED", "cannot grant more credit after the subscription ends");
      const body = creditValue({ frames });
      await channel.send("Subscription", "Credit", body);
      const answer = await untilAnswer("Credit", options.creditTimeoutMs);
      if (answer.kind.verb !== "SubscribeAck") fail("SUBSCRIPTION_ANSWER_UNEXPECTED", `Credit was answered with ${answer.kind.verb}`);
      if (creditAccepted(answer.payload, fail)) granted += body.frames;
      else if (refusedAsUnresolved(answer.payload) && channel.ended) return null;
      return answer.payload;
    },

    /**
     * The next frame, or `null` if none arrives.
     *
     * `null` rather than a throw: a credited stream with nothing to say is an ordinary state, and
     * only the caller knows whether it is a fault here. A receive left waiting when the owner lets
     * the stream go answers `null` too; a handle that is over throws `SUBSCRIPTION_ENDED`.
     */
    async receive(waitMs = 2000) {
      if (over()) fail("SUBSCRIPTION_ENDED", "cannot receive more frames after the subscription ends");
      const envelope = await channel.next(waitMs);
      if (envelope === null) return null;
      if (envelope.kind.verb === "SubscriptionEnded") {
        ended = readEnding(envelope.payload);
        return null;
      }
      if (envelope.kind.verb !== "Frame") {
        fail("SUBSCRIPTION_ANSWER_UNEXPECTED", `a frame slot carried ${envelope.kind.verb}`);
      }
      received += 1n;
      const frame=readFrame(envelope.payload);
      if (registration && frame.arm!=="RetentionComplete") {
        if (registration.subscriptionItem) {
          return { ...frame, payload: registration.subscriptionItem(frame.payload) };
        }
        registration.item(frame.payload);
      }
      return frame;
    },

    /** Delivers a terminal frame body directly, for callers holding their own transport. */
    end(body) {
      ended = readEnding(body);
      return ended;
    },

    async close() {
      if (over() || await channel.over()) return null;
      await channel.send("Subscription", "Unsubscribe", UNSUBSCRIBE_BODY);
      const answer = await untilAnswer("Unsubscribe", options.closeTimeoutMs);
      if (answer.kind.verb !== "SubscribeAck") {
        fail("SUBSCRIPTION_ANSWER_UNEXPECTED", `Unsubscribe was answered with ${answer.kind.verb}`);
      }
      return answer.payload;
    },

    /**
     * Lets the stream go without waiting. The session sends the one `Unsubscribe` on
     * this key — unless `close` already did, or the engine already ended the stream — and hands
     * the slot back once the ending and all outstanding answers arrive. Releasing a stream
     * whose slot has already gone back does nothing more.
     */
    release() {
      letGo();
    },
  };

  if (!over()) {
    try {
      await handle.credit(options.initialCredit);
    } catch (error) {
      channel.release();
      throw error;
    }
  }
  return handle;
}
