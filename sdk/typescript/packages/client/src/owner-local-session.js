/**
 * A session over the byte wire: `Hello`, then commands, then `Goodbye`.
 *
 * The pieces for this were all present and none of them were joined. The envelope codec could
 * build a frame, the correlation pool could hold a slot, the transport could move bytes, and
 * nothing sent a command and read its answer. This is that join, and it is deliberately thin —
 * it owns the exchange discipline and nothing else.
 *
 * ## One wire identifier, allocated here rather than in the caller
 *
 * A caller does not choose a wire correlation. The session gives each local exchange a diagnostic
 * label and `CorrelationPool` assigns the `u32` that actually rides in the envelope. Keeping that
 * assignment here is what lets `establish` compose directly with `wireEnvelopeCodec`.
 *
 * ## One reader, not one per request
 *
 * Every arriving envelope is read by one loop and handed to whoever holds its correlation.
 * A request that read the stream itself would consume answers belonging to other requests, and
 * with a single stream there is no way to put one back.
 *
 * ## A caller still owns its wait policy
 *
 * A terminating envelope is the last one on its key. A caller's optional
 * `requestTimeoutMs` bounds only its wait: the exchange keeps the key until the peer's terminal
 * answer or session teardown. A late answer can finish its own exchange, including closing a
 * page sequence or replay lens, without reaching another caller.
 */

import { RESULT_UNEXPECTED, ENVELOPE_MALFORMED, ESTABLISHED_INCOMPLETE, ESTABLISHED_SHAPE } from '../../protocol/src/internal/read-failure.js';
import { sessionTargetValue, sessionTargetFromValue } from "../../protocol/src/session-payload.js";
import { sameValue } from "../../protocol/src/internal/value-equal.js";
import { wireEnvelopeCodec } from "@circular/protocol";
import { Partition } from "@circular/protocol/tables";
import { lifecyclePayloadValue } from '../../protocol/src/lifecycle-payload.js';
import {
  REPLAY_END_BODY,
  replayRewindValue,
  replayStartValue,
  replayTargetFromValue,
} from '../../protocol/src/replay-values.js';
import { declarationResultFromValue } from "@circular/protocol/declaration";
import {
  authoringSnapshotArgumentsValue,
  authoringSnapshotQueryResultFromValue,
} from "@circular/protocol/authoring-query";

import { CorrelationPool, CorrelationPoolError, opensExchange, terminatesExchange } from "./correlation.js";
import { inject, typeKeys, resizeTerminal } from "./interaction.js";

export class SessionError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.code = code;
  }
}

function fail(code, message) {
  throw new SessionError(code, message);
}

function tokenBytes(value) {
  if (!(value instanceof Uint8Array) || value.length !== 32) {
    fail(ESTABLISHED_SHAPE, "a session token is exactly 32 raw bytes");
  }
  return Uint8Array.from(value);
}

/** The partitions in declaration order (`Partition::ALL`, `@circular/protocol/tables`). A `Hello` names its minor for each. */
export const PARTITION_SPELLINGS = Object.freeze(Partition.map(({ name }) => name));

export function helloBody(options = {}) {
  const protocolVersion = options.protocolVersion ?? 1;
  const minor = options.minor ?? 0;
  const requestedRoles = options.requestedRoles ?? [];
  if (!Number.isSafeInteger(minor) || minor < 0 || minor > 0xff) {
    fail("MINOR_WIDTH", "a feature minor is a u8");
  }
  return {
    features: Object.fromEntries(PARTITION_SPELLINGS.map((name) => [name, BigInt(minor)])),
    protocol_version: BigInt(protocolVersion),
    requested_roles: [...requestedRoles],
    target: sessionTargetValue(options.target),
  };
}

/**
 * Reads an `Established` from a `HelloAck` body.
 *
 * All six members are required, so a body missing one is refused rather than
 * returned with a hole in it — a caller that had to check each member would be enforcing that
 * invariant itself, at every call site.
 */
export function readEstablished(body) {
  if (body === null || typeof body !== "object" || Array.isArray(body) || body instanceof Uint8Array) {
    fail(ESTABLISHED_SHAPE, "the Established body must be an object with all six required members");
  }
  for (const name of ["features", "protocol_version", "roles", "target", "token", "trust"]) {
    if (!(name in body)) fail(ESTABLISHED_INCOMPLETE, `the Established body requires ${name}`);
  }
  return Object.freeze({
    features: body.features,
    target: sessionTargetFromValue(body.target),
    protocolVersion: body.protocol_version,
    roles: body.roles,
    token: tokenBytes(body.token),
    trust: body.trust,
  });
}

/**
 * Opens a session over a transport that moves whole envelopes.
 *
 * The `Hello`/`HelloAck` pair happens here rather than being left to the caller, because
 * it precedes acceptance of any other partition — a session object that existed
 * before the pair would be one a caller could send commands on too early.
 */
export async function establish(transport, options) {
  const { resourceCeilings } = options;
  if (resourceCeilings === undefined) {
    fail("CEILINGS_MISSING", "supply resourceCeilings explicitly. There is no default.");
  }
  const hello = helloBody(options.hello);
  const codec = wireEnvelopeCodec(resourceCeilings);
  const { maxInFlight } = options;
  if (maxInFlight != null && (!Number.isSafeInteger(maxInFlight) || maxInFlight <= 0)) {
    throw new RangeError("maxInFlight must be a positive safe integer");
  }
  const pool = new CorrelationPool({ maximumLive: maxInFlight });
  const requestTimeoutMs = options.requestTimeoutMs;

  const unmatched = [];
  /**
   * Every hold whose key has not gone back, by its local name — a hold that has not sent yet among
   * them, so the session's end reaches its wait too. A hold borrows its key when its first request
   * leaves; the pool says which name a key carries. See `hold` below.
   */
  const held = new Map();
  let readerFault = null;
  let ended = false;
  let issued = 0;

  const settleAll = (error) => {
    if (readerFault !== null) return;
    readerFault = error;
    for (const stream of [...held.values()]) {
      stream.end(error);
    }
    held.clear();
    pool.releaseAll();
  };

  const reading = (async () => {
    try {
      for await (const frame of transport.incoming) {
        if (readerFault !== null) return;
        const decoded = codec.decode(frame);
        if (decoded.status !== "complete") {
          settleAll(new SessionError(ENVELOPE_MALFORMED, decoded.diagnostics?.[0]?.message ?? "the envelope did not decode"));
          return;
        }
        const { envelope } = decoded;
        const name = pool.correlationFor(envelope.correlation);
        const stream = name === undefined ? undefined : held.get(name);
        if (stream !== undefined) stream.deliver(envelope);
        else unmatched.push(envelope);
      }
      ended = true;
      settleAll(new SessionError("SESSION_CLOSED", "the transport ended before the answer arrived"));
    } catch (error) {
      settleAll(error instanceof SessionError ? error : new SessionError("TRANSPORT_FAILED", String(error?.message ?? error)));
    }
  })();

  /** Sends one request over the same key owner used by page, subscription and replay streams. */
  async function exchange(partition, verb, payload) {
    if (partition === 'ReplayControl') payload = replayPayloadValue(verb, payload, resourceCeilings);
    const stream = hold(verb);
    try {
      await stream.send(partition, verb, payload);
      const answer = await stream.next(requestTimeoutMs ?? Infinity);
      if (answer === null) fail("REQUEST_TIMED_OUT", `no answer to ${verb} within ${requestTimeoutMs} ms`);
      return answer;
    } finally {
      stream.release();
    }
  }

  function hold(label, releaseOn = null) {
    if (readerFault !== null) throw readerFault;
    if (ended) fail("SESSION_CLOSED", "the session has ended");
    issued += 1;
    const name = `${label}-${issued}`;
    let slot;
    let state = "unsent";
    const queue = [];
    const waiting = [];
    let pagesOpen = false;
    let unanswered = 0;
    let closing = null;
    const replayRequests = [];
    let replayOpen = false;
    let subscribed = false;
    let opening = false;
    let unsubscribing = false;
    let requests = 0;
    let leaving = false;
    const free = () => {
      state = "returned";
      held.delete(name);
      if (pool.correlationFor(slot) === name) pool.release(slot);
      for (const take of waiting.splice(0)) take(null);
    };
    const letGo = () => {
      if (requests === 0 && !subscribed) free();
    };
    const stream = {
      releaseOn,
      deliver(envelope) {
        const verb = envelope.kind.verb;
        if (terminatesExchange(verb) && verb !== "ReplayResult" && verb !== "SubscriptionEnded") {
          unanswered = Math.max(0, unanswered - 1);
          pagesOpen = leavesPagesOpen(envelope);
          if (closing !== null) {
            closing(envelope);
            return;
          }
        }
        if (verb === "ReplayResult") {
          const request = replayRequests.shift();
          if (request === "ReplayStart") replayOpen = leavesLensOpen(request, envelope);
          if (request === "ReplayEnd") replayOpen = false;
          if (closing !== null) {
            closing(envelope);
            return;
          }
        }
        if (verb === "SubscribeAck") {
          requests = Math.max(0, requests - 1);
          if (opening) {
            opening = false;
            subscribed = envelope.payload === 1n;
            if (!subscribed) leaving = true;
          }
        }
        if (verb === "SubscriptionEnded") subscribed = false;
        if (state === "reading") {
          const next = waiting.shift();
          if (next === undefined) queue.push(envelope);
          else next(envelope);
        }
        if (verb === releaseOn) leaving = true;
        if (leaving || unsubscribing) letGo();
      },
      end(error) {
        for (const next of waiting.splice(0)) next(undefined, error);
      },
    };
    held.set(name, stream);
    return {
      /** The key's number: it stands once the first request has left. */
      get slot() {
        return slot;
      },
      /** Sends one envelope on this slot. Nothing is awaited: answers arrive through `next`. */
      async send(partition, verb, payload) {
        if (partition === 'Lifecycle') payload = lifecyclePayloadValue(verb, payload);
        if (readerFault !== null) throw readerFault;
        if (ended) fail("SESSION_CLOSED", "the session has ended");
        if (state === "released" || state === "returned") {
          throw new CorrelationPoolError("SLOT_NOT_LIVE", `${name} no longer holds a correlation key`);
        }
        const borrowing = state === "unsent";
        const key = borrowing ? pool.allocate(name) : slot;
        let bytes;
        try {
          bytes = codec.encode({ kind: { partition, verb }, correlation: key, payload });
        } catch (error) {
          if (borrowing) pool.release(key);
          throw error;
        }
        if (borrowing) {
          slot = key;
          state = "reading";
        }
        if (partition === "ReplayControl") replayRequests.push(verb);
        else if (partition === "Subscription") {
          requests += 1;
          if (verb === "Subscribe") {
            subscribed = true;
            opening = true;
          }
          if (verb === "Unsubscribe") unsubscribing = true;
        } else if (opensExchange(verb) || verb === "QueryClose") unanswered += 1;
        try {
          await transport.send(bytes);
        } catch (error) {
          settleAll(error);
          throw error;
        }
      },
      next(waitMs = requestTimeoutMs ?? Infinity) {
        if (queue.length > 0) return Promise.resolve(queue.shift());
        if (state === "released" || state === "returned") return Promise.resolve(null);
        if (readerFault !== null) return Promise.reject(readerFault);
        if (waitMs <= 0) return Promise.resolve(null);
        return new Promise((resolve, reject) => {
          let timer = null;
          const deliver = (envelope, error) => {
            if (timer !== null) clearTimeout(timer);
            if (error !== undefined) reject(error);
            else resolve(envelope);
          };
          waiting.push(deliver);
          if (waitMs !== Infinity) timer = setTimeout(() => {
            const at = waiting.indexOf(deliver);
            if (at !== -1) waiting.splice(at, 1);
            resolve(null);
          }, waitMs);
          timer?.unref?.();
        });
      },
      release() {
        queue.length = 0;
        for (const take of waiting.splice(0)) take(null);
        if (state === "unsent") {
          state = "returned";
          held.delete(name);
          return;
        }
        if (state !== "reading") return;
        state = "released";
        if (readerFault !== null || ended) {
          free();
          return;
        }
        if (replayOpen || replayRequests.length > 0) {
          closing = () => {
            if (replayRequests.length > 0) return;
            if (!replayOpen) { free(); return; }
            replayRequests.push("ReplayEnd");
            transport.send(codec.encode({
              kind: { partition: "ReplayControl", verb: "ReplayEnd" },
              correlation: slot, payload: REPLAY_END_BODY,
            })).catch(settleAll);
          };
          closing();
          return;
        }
        if (subscribed || requests > 0) {
          leaving = true;
          if (subscribed && !unsubscribing) {
            unsubscribing = true;
            requests += 1;
            transport.send(codec.encode({
              kind: { partition: "Subscription", verb: "Unsubscribe" },
              correlation: slot,
              payload: null,
            })).catch(settleAll);
          }
          letGo();
          return;
        }
        if (!pagesOpen && unanswered === 0) {
          free();
          return;
        }
        let sent = false;
        closing = (answer) => {
          if (unanswered > 0) return;
          if (!sent) {
            if (!pagesOpen) {
              free();
              return;
            }
            sent = true;
            unanswered += 1;
            transport.send(codec.encode({
              kind: { partition: "Query", verb: "QueryClose" },
              correlation: slot,
              payload: null,
            })).catch(settleAll);
            return;
          }
          if (!closesPages(answer)) unmatched.push(answer);
          free();
        };
        closing(null);
      },
    };
  }

  const helloAck = await exchange("SessionMechanics", "Hello", hello);
  if (helloAck.kind.verb !== "HelloAck") {
    fail("ESTABLISHMENT_UNEXPECTED", `expected HelloAck during establishment, received ${helloAck.kind.verb}`);
  }
  if (Array.isArray(helloAck.payload) && helloAck.payload[0] === 2n) {
    const { code, message, hint } = declarationResultFromValue(helloAck.payload).diagnostics[0];
    const error = new SessionError("ESTABLISHMENT_REJECTED",
      `[${code}] ${message}${hint === null ? "" : `\n${hint}`}`);
    error.cause = helloAck.payload[1];
    try { await transport.close(); } catch {   }
    throw error;
  }
  const established = readEstablished(helloAck.payload);

  const session = {
    established,

    /** Envelopes that arrived on a slot nobody held. */
    get unmatched() {
      return [...unmatched];
    },

    /** How many exchanges are live. */
    get liveCorrelations() {
      return pool.live;
    },

    /** Reads one complete immutable authoring snapshot over a held correlation. */
    async authoringSnapshot(scope, pageLimit, upto, declarationRevision) {
      if (!Number.isSafeInteger(pageLimit) || pageLimit <= 0) {
        fail("PAGE_LIMIT", "authoring snapshot pageLimit must be a positive safe integer");
      }
      const args = authoringSnapshotArgumentsValue(scope, declarationRevision);
      const stream = hold("authoring-snapshot");
      const items = [];
      let anchor = null;
      let cursor;
      try {
        for (;;) {
          const page = { limit: BigInt(pageLimit) };
          if (cursor !== undefined) page.cursor = cursor;
          await stream.send("Query", "Query", {
            name: "authoring-snapshot",
            args,
            page,
            ...(upto === undefined ? {} : { upto }),
          });
          const envelope = await stream.next(requestTimeoutMs);
          if (envelope === null) fail("QUERY_TIMED_OUT", "authoring-snapshot produced no page");
          if (envelope.kind.verb !== "QueryResult") {
            fail(RESULT_UNEXPECTED, `authoring-snapshot was answered with ${envelope.kind.verb}`);
          }
          const decoded = authoringSnapshotQueryResultFromValue(envelope.payload);
          if (decoded.status === "rejected") return decoded;
          if (anchor === null) anchor = decoded.value.anchor;
          else if (!sameAuthoringSnapshotAnchor(anchor, decoded.value.anchor)) {
            fail("QUERY_ANCHOR_MIXED", "authoring-snapshot changed anchor between pages");
          }
          items.push(...decoded.value.items);
          if (decoded.value.terminal === "Complete") {
            return Object.freeze({
              status: "accepted",
              value: Object.freeze({ anchor, commands: Object.freeze(items) }),
            });
          }
          if (decoded.value.terminal === "Diagnostic") {
            return Object.freeze({
              status: "partial",
              anchor,
              items: Object.freeze(items),
              diagnostic: decoded.value.diagnostic,
            });
          }
          cursor = decoded.value.next;
        }
      } finally {
        stream.release();
      }
    },

    /** Sends any verb and returns the answering envelope, for exchanges with no shorthand. */
    exchange,

    /** Holds one correlation open for a stream of envelopes — what a subscription needs. */
    hold,

    /**
     * `inject(request)` targets an export mount with a bound request role and returns
     * `Result<InjectionAccepted>`.
     */
    interactions: Object.freeze({
      inject: (request) => inject({ exchange }, request),
      typeKeys: (request) => typeKeys({ exchange }, request),
      resizeTerminal: (request) => resizeTerminal({ exchange }, request),
    }),

    replay: Object.freeze({
      async start({ from, pace }) {
        const stream = hold("replay-lens");
        const ask = async (verb, payload) => {
          await stream.send("ReplayControl", verb, replayPayloadValue(verb, payload, resourceCeilings));
          const answer = await stream.next(requestTimeoutMs);
          if (answer === null) fail("REQUEST_TIMED_OUT", `${verb} was not answered`);
          return replayResult(answer, verb);
        };
        let opened;
        try {
          opened = await ask("ReplayStart", {
            arrangement: { kind: "Observational", from: replayTargetFromValue(from) },
            pace: replayPace(pace),
          });
        } catch (error) {
          stream.release();
          throw error;
        }
        if (opened.status !== "accepted") {
          stream.release();
          return opened;
        }
        let turn = Promise.resolve();
        let ended = false;
        const inTurn = (work) => {
          const next = turn.then(work);
          turn = next.catch(() => {});
          return next;
        };
        const lens = Object.freeze({
          /** The lens's correlation key — what a read names to go through this lens. */
          correlation: stream.slot,
          rewind: ({ to, pace }) => inTurn(async () => {
            if (ended) fail("REPLAY_LENS_ENDED", "cannot rewind a lens that has ended");
            return ask("ReplayRewind", to === undefined
              ? { pace: replayPace(pace) }
              : { to: replayTargetFromValue(to), pace: replayPace(pace) });
          }),
          end: () => inTurn(async () => {
            if (ended) fail("REPLAY_LENS_ENDED", "the lens has ended");
            const result = await ask("ReplayEnd", REPLAY_END_BODY);
            ended = true;
            stream.release();
            return result;
          }),
        });
        return Object.freeze({ status: "accepted", value: lens });
      },
    }),

    /**
     * Says goodbye and closes.
     *
     * `Goodbye` is one-way, so it takes no slot and there is nothing
     * to wait for. A slot taken for it would have no moment of return and would leak for the
     * session's life.
     */
    async goodbye() {
      if (!ended) {
        await transport.send(codec.encode({
          kind: { partition: "SessionMechanics", verb: "Goodbye" },
          correlation: 0,
          payload: null,
        }));
      }
      await transport.close();
      await reading;
    },

    async close() {
      await transport.close();
      await reading;
    },
  };
  if (established.target.kind === 'Daemon') {
    const { authoringSnapshot, interactions, replay, ...daemon } = session;
    return Object.freeze(daemon);
  }
  return Object.freeze(session);
}

function replayPayloadValue(verb, payload, ceilings) {
  if (verb === "ReplayStart") return replayStartValue(payload, ceilings);
  if (verb === "ReplayRewind") return replayRewindValue(payload, ceilings);
  if (verb === "ReplayEnd") {
    if (payload !== REPLAY_END_BODY) fail("REPLAY_END_BODY", "ReplayEnd has no body");
    return payload;
  }
  return fail("REPLAY_VERB", `${String(verb)} is not a ReplayControl request`);
}

/** Read the wire coordinate carried by a client Step pace. */
function replayPace(pace) {
  if (pace !== null && typeof pace === "object" && pace.kind === "Step") {
    return { kind: "Step", upto: replayTargetFromValue(pace.upto) };
  }
  return pace;
}

/** ReplayResult is the Declaration partition's CommandResult sum. */
function replayResult(answer, verb) {
  if (answer.kind.verb !== "ReplayResult") {
    fail(RESULT_UNEXPECTED, `${verb} was answered with ${answer.kind.verb}`);
  }
  return declarationResultFromValue(answer.payload, verb);
}

/**
 * Whether an arriving answer leaves its page sequence open on the daemon.
 *
 * `More` is the one terminal after which the daemon still holds the sequence and its key
 * `Complete`, a `Diagnostic` and a rejection all end it.
 */
function leavesPagesOpen(envelope) {
  const body = envelope?.payload;
  return envelope?.kind?.verb === "QueryResult" && Array.isArray(body) && body[0] === 1n
    && Array.isArray(body[1]?.terminal) && body[1].terminal[0] === 1n;
}

/**
 * Whether an answer leaves a replay lens open on its key: an accepted `ReplayResult`
 * answering a `ReplayStart`. Every other `ReplayResult` on the one-shot path is the last envelope on
 * its key — the key is fresh, so a rewind or an end sent there finds no lens and is refused.
 */
function leavesLensOpen(verb, envelope) {
  if (verb !== "ReplayStart" || envelope?.kind?.verb !== "ReplayResult") return false;
  const body = envelope.payload;
  return body === 1n || (Array.isArray(body) && body[0] === 1n);
}

/** Whether an answer is the terminal page a `QueryClose` is answered with: a `Diagnostic`. */
function closesPages(envelope) {
  const body = envelope?.payload;
  return envelope?.kind?.verb === "QueryResult" && Array.isArray(body) && body[0] === 1n
    && Array.isArray(body[1]?.terminal) && body[1].terminal[0] === 3n;
}

function bytesEqual(left, right) {
  if (!(left instanceof Uint8Array) || !(right instanceof Uint8Array) || left.length !== right.length) {
    return false;
  }
  return left.every((byte, index) => byte === right[index]);
}

function sameRevision(left, right) {
  return left?.kind === right?.kind
    && (left?.kind === "Absent" || bytesEqual(left?.revision, right?.revision));
}

function sameScope(left, right) {
  if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) return false;
  return left.every((segment, index) => {
    const other = right[index];
    return segment?.name === other?.name
      && segment?.of === other?.of
      && sameValue(segment?.key, other?.key);
  });
}

function sameEnvironment(left, right) {
  return bytesEqual(left?.declarationSchema, right?.declarationSchema)
    && bytesEqual(left?.specSet, right?.specSet);
}

function sameAuthoringSnapshotAnchor(left, right) {
  return sameScope(left?.scope, right?.scope)
    && sameRevision(left?.authoringRevision, right?.authoringRevision)
    && sameRevision(left?.topologyRevision, right?.topologyRevision)
    && left?.cursor === right?.cursor
    && sameEnvironment(left?.environment, right?.environment);
}
