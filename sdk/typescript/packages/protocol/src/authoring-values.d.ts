import { DEFAULT_EDGE_ATTRS } from "@circular/protocol/declaration";

/** Wraps an existing identity in an absolute address without copying it. */
export declare function address<Value>(value: Value): { readonly arm: "absolute"; readonly value: Value };

/** Builds an absolute scope address with one segment per name, in the order supplied. */
export declare function scope(...names: string[]): {
  readonly arm: "absolute";
  readonly value: { name: string }[];
};

export declare const FLAGS: { readonly bypass: false; readonly mute: false; readonly pause: false };

/** The default wire capacity from `DEFAULT_EDGE_ATTRS.policy.capacity`. */
export declare const EDGE_CAPACITY: typeof DEFAULT_EDGE_ATTRS.policy.capacity;
export declare const EDGE_ATTRS: typeof DEFAULT_EDGE_ATTRS;

/**
 * Use this value for the first edit, which declares the environment. The daemon has no `spec_set` of
 * its own. The two Bytes placeholders are [1] for `declarationSchema` and [3] for `specSet`. Use this
 * constant wherever those bytes are needed. For later edits, pass `snapshot.anchor.environment`. No
 * declaration command replaces the environment.
 */
export declare const PLACEHOLDER_ENVIRONMENT: {
  readonly declarationSchema: Uint8Array;
  readonly specSet: Uint8Array;
};
