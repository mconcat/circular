import type { CircularValue } from "./index.js";

/** An error raised when building a session-establishment value. */
export declare class EstablishmentValueError extends Error {
  /** The code identifying the reason for the error. */
  readonly code: string;
}

/** Numeric tags for transport trust grades. These grades take no arguments. */
export declare const TRANSPORT_TRUST_TAGS: Readonly<Record<string, number>>;

/** The tag assigned to a session role and the name of its argument, if any. */
export interface SessionRoleArm {
  /** The integer tag for this role. */
  readonly tag: number;
  /** The argument's published name, or `null` for an argument-free arm. */
  readonly argument: string | null;
}

/** Maps each session role to its tag and identifies its argument, if it takes one. */
export declare const SESSION_ROLE_ARMS: Readonly<Record<string, SessionRoleArm>>;

/** Scope segment arms: a named segment and an instance segment. */
export declare const SCOPE_SEGMENT_ARMS: Readonly<Record<string, number>>;

/** Orders a set's elements by their canonical bytes, refusing duplicates. */
export declare function canonicalValueSequence(
  values: readonly CircularValue[],
  resourceCeilings: unknown,
): readonly CircularValue[];

/** Encodes a session role as its tag alone or as a sequence beginning with the tag. */
export declare function sessionRoleValue(role: string, argument?: CircularValue): CircularValue;

/** The value of one transport trust grade. */
export declare function transportTrustValue(grade: string): CircularValue;

/** Encodes a scope identity with its segments in the order supplied. */
export declare function scopeIdentityValue(
  segments: readonly unknown[],
): readonly CircularValue[];

/** One scope segment: `[1, name]` or `[2, of, key]`. */
export declare function scopeSegmentValue(segment: unknown): CircularValue;

/** Reads a scope identity back into segments; the inverse of `scopeIdentityValue`. */
export declare function scopeIdentityFromValue(value: unknown): readonly unknown[];

/** Encodes a plan actor key as a scope and a local name, with no separate tag. */
export declare function actorIdentityValue(key: unknown): CircularValue;

/** Reads a plan actor key back; the inverse of `actorIdentityValue`. */
export declare function actorIdentityFromValue(value: unknown): unknown;
