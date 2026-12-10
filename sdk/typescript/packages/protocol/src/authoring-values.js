/** Shared values for hand-authored declaration commands. */

import { DEFAULT_EDGE_ATTRS } from "@circular/protocol/declaration";

export const address = (value) => Object.freeze({ arm: "absolute", value });

/** A scope identity is a segment sequence; the hierarchy lives in the segments, not in a string. */
export const scope = (...names) => address(names.map((name) => ({ name })));

export const FLAGS = Object.freeze({ bypass: false, mute: false, pause: false });

/** One authored edge capacity — the product default's, so graphs cannot disagree with it. */
export const EDGE_CAPACITY = DEFAULT_EDGE_ATTRS.policy.capacity;

/**
 * The edge attributes a declared edge carries.
 *
 * `Lossless` is a choice rather than a default: `Delivery` has no unspecified arm, `BestEffort`
 * would drop under load, and `Durable` would bind throughput to commits. The delay is the
 * irreducible `1/5` second (200 ms). A wire with no stated capacity has a limit of 64.
 */
export const EDGE_ATTRS = DEFAULT_EDGE_ATTRS;

/**
 * The environment barrier's two Bytes axes are placeholders, with values [1] and [3].
 * The daemon has no spec_set of its own; the first edit declares this environment.
 * Pass this value at genesis and echo snapshot.anchor.environment for subsequent edits.
 * The published declaration vocabulary has no command to replace the environment.
 * Keep the placeholder bytes in this declaration instead of restating them at each caller.
 */
export const PLACEHOLDER_ENVIRONMENT = Object.freeze({
  declarationSchema: Uint8Array.from([0x01]),
  specSet: Uint8Array.from([0x03]),
});
