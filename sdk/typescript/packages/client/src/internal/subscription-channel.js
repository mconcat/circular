import { CREDIT_PENDING_AFTER } from '../../../protocol/src/internal/read-failure.js';
import { CircularUInt } from "../../../protocol/src/value.js";

/**
 * One reader owns the held correlation. What is read before its reader asks keeps its arrival
 * order: the frames (and the ending) that overtake a request's answer, and whatever
 * had already arrived when this side looked whether the stream is over. A frame is taken by
 * `next`, an answer by `untilAnswer`; neither takes the other's.
 */
export function subscriptionChannel(channel) {
  const ahead = [];
  function matches(envelope, frames) {
    switch (envelope.kind.verb) {
      case "Frame":
      case "SubscriptionEnded": return frames;
      case "SubscribeAck": return !frames;
      default: return true;
    }
  }
  const waiting = new Set();
  let ended = false;
  function deliver(envelope) {
    if (envelope.kind.verb === "SubscriptionEnded") ended = true;
    for (const reader of waiting) {
      if (matches(envelope, reader.frames)) {
        waiting.delete(reader);
        reader.resolve(envelope);
        return;
      }
    }
    ahead.push(envelope);
  }

  async function pull(reader, waitMs) {
    try {
      while (waiting.has(reader)) {
        const envelope = await channel.next(waitMs);
        if (envelope === null) {
          reader.resolve(null);
          return;
        }
        deliver(envelope);
      }
    } catch (error) {
      reader.reject(error);
    } finally {
      waiting.delete(reader);
    }
  }
  async function read(frames, waitMs) {
    const at = ahead.findIndex(envelope => matches(envelope, frames));
    if (at !== -1) return ahead.splice(at, 1)[0];
    const reader = { frames, ...Promise.withResolvers() };
    waiting.add(reader);
    void pull(reader, waitMs);
    return reader.promise;
  }
  return {
    get slot() { return channel.slot; },
    send: (...args) => channel.send(...args),
    release: () => channel.release(),
    next: waitMs => read(true, waitMs),
    untilAnswer: waitMs => read(false, waitMs),
    async over() {
      for (let envelope = await channel.next(0); envelope !== null; envelope = await channel.next(0)) deliver(envelope);
      return this.ended;
    },
    /** Whether the stream's ending is among what has been read from the key — nothing more is read. */
    get ended() {
      return ended;
    },
  };
}

/** Validate the existing Credit ACK without erasing its pending UInt wrapper. */
export function creditAccepted(payload, fail) {
  if (!Array.isArray(payload) || payload[0] !== 1n) return false;
  const accepted = payload[1];
  if (payload.length !== 2 || !(accepted?.pending_after instanceof CircularUInt)
    || Object.keys(accepted).length !== 1) {
    fail(CREDIT_PENDING_AFTER, "an accepted Credit response must contain only pending_after, a UInt (u64)");
  }
  return true;
}
