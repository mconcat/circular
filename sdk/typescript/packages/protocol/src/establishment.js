
import { diagnosticValue } from "./internal/diagnostic-value.js";
import { encodeValueBeta } from "./value.js";

/** The transport trust grades. All three are argument-free, so `trust` is one integer. */
export const TRANSPORT_TRUST_TAGS = Object.freeze({
  LocalOwner: 1,
  LocalUser: 2,
  Remote: 3,
});

/**
 * The session roles and the arguments each arm carries.
 *
 * `null` marks an argument-free arm, whose value is the tag itself. The others publish their
 * argument order here because the table is what carries the identity — position is the table's
 * projection, not the identity itself.
 */
export const SESSION_ROLE_ARMS = Object.freeze({
  Reader: Object.freeze({ tag: 1, argument: null }),
  Writer: Object.freeze({ tag: 2, argument: "scope" }),
  Operator: Object.freeze({ tag: 4, argument: null }),
});

/** Scope segment arms. */
export const SCOPE_SEGMENT_ARMS = Object.freeze({ named: 1, instance: 2 });

/**
 * Lexicographic order on two byte strings.
 *
 * Written out rather than borrowed from `Buffer`, so the ordering does not depend on an Actor
 * built-in — the rule is about the encoded bytes themselves. A shorter string that is a prefix
 * of a longer one sorts first, which is the ordinary lexicographic answer and the one
 * applies to object keys.
 */
function compareBytes(left, right) {
  const shared = Math.min(left.length, right.length);
  for (let index = 0; index < shared; index += 1) {
    if (left[index] !== right[index]) return left[index] < right[index] ? -1 : 1;
  }
  return left.length === right.length ? 0 : (left.length < right.length ? -1 : 1);
}

export class EstablishmentValueError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.code = code;
  }
}

function fail(code, message) {
  throw new EstablishmentValueError(code, message);
}

export function canonicalValueSequence(values, resourceCeilings) {
  if (!Array.isArray(values)) fail("SET_NOT_ARRAY", "a set is supplied as an array of values");
  const encoded = values.map((value) => ({ value, bytes: encodeValueBeta(value, resourceCeilings) }));
  encoded.sort((left, right) => compareBytes(left.bytes, right.bytes));
  for (let index = 1; index < encoded.length; index += 1) {
    if (compareBytes(encoded[index - 1].bytes, encoded[index].bytes) === 0) {
      fail("SET_DUPLICATE", "the set contains a duplicate element");
    }
  }
  return encoded.map((entry) => entry.value);
}

/** The value of one session role: the tag alone, or a sequence whose head is the tag. */
export function sessionRoleValue(role, argument) {
  const arm = SESSION_ROLE_ARMS[role];
  if (arm === undefined) fail("ROLE_UNKNOWN", `${diagnosticValue(role)} is not a declared session role`);
  if (arm.argument === null) {
    if (argument !== undefined) fail("ROLE_TAKES_NO_ARGUMENT", `${diagnosticValue(role)} carries no argument`);
    return BigInt(arm.tag);
  }
  if (argument === undefined) fail("ROLE_ARGUMENT_MISSING", `${diagnosticValue(role)} requires a ${arm.argument} argument`);
  return [BigInt(arm.tag), argument];
}

/** The value of one transport trust grade. All are argument-free. */
export function transportTrustValue(grade) {
  const tag = TRANSPORT_TRUST_TAGS[grade];
  if (tag === undefined) fail("TRUST_UNKNOWN", `${diagnosticValue(grade)} is not a declared transport trust grade`);
  return BigInt(tag);
}

/**
 * A scope identity: an ordered sequence of segments.
 *
 * **Not sorted.** `ScopeId` is a sequence rather than a set and its order is the hierarchy
 * itself, so sorting would erase it. The set rule above applies where there is no order to
 * lose, and this is not such a place.
 */
export function scopeIdentityValue(segments) {
  if (!Array.isArray(segments)) fail("SCOPE_NOT_ARRAY", "a scope identity is a sequence of segments");
  return segments.map((segment) => scopeSegmentValue(segment));
}

/**
 * Reads a scope identity back into segments.
 *
 * The inverse of `scopeIdentityValue`, so a decoded address can be handed back in the shape it
 * was built from. Without it the codec would encode `{name}` objects and decode `[tag, name]`
 * sequences, and a "round trip" that returns a different shape is not one.
 */
export function scopeIdentityFromValue(value) {
  if (!Array.isArray(value)) fail("SCOPE_NOT_ARRAY", "a scope identity is a sequence of segments");
  return value.map((segment) => {
    if (!Array.isArray(segment) || segment.length < 2) {
      fail("SEGMENT_SHAPE", "a segment is a sequence headed by its arm tag");
    }
    const [tag, ...args] = segment;
    if (tag === BigInt(SCOPE_SEGMENT_ARMS.named)) {
      if (typeof args[0] !== "string") fail("SEGMENT_NAME_NOT_TEXT", "a segment name is text");
      return { name: args[0] };
    }
    if (tag === BigInt(SCOPE_SEGMENT_ARMS.instance)) {
      if (typeof args[0] !== "string") fail("SEGMENT_SHAPE", "The `of` field of an instance segment must be a string.");
      return { of: args[0], key: args[1] };
    }
    fail("SEGMENT_ARM_UNKNOWN", `segment arm ${diagnosticValue(tag)} is unassigned`);
    return undefined;
  });
}

/**
 * A plan actor key: the product of a scope and a local name.
 *
 * **No arm tag stands here.** This position's public constructors are limited to
 * `Scoped { local: Named(..) }` alone, so exactly one arm is constructible, and a tag in a
 * one-armed sum distinguishes nothing — the same economy that makes an argument-free arm the
 * tag itself. Publishing tags for `Ephemeral` and the two `System` elements would put on the
 * wire the constructors that invariant says cannot be built.
 *
 * The scope is the same segment sequence `scopeIdentityValue` builds, and for the same reason:
 * `ActorId::Scoped` holds a `ScopeId`, so flattening it into one key would bring back the
 * unwritable prefix comparison.
 */
export function actorIdentityValue(key) {
  if (key === null || typeof key !== "object" || Array.isArray(key) || key instanceof Uint8Array) {
    fail("ACTOR_KEY_SHAPE", "a plan actor key is an object of a scope and a local name");
  }
  if (typeof key.local !== "string") fail("ACTOR_LOCAL_NOT_TEXT", "a local actor name is text");
  for (const name of Object.keys(key)) {
    if (name !== "local" && name !== "scope") {
      fail("ACTOR_KEY_UNEXPECTED", `a plan actor key carries no \`${name}\``);
    }
  }
  return { local: key.local, scope: scopeIdentityValue(key.scope) };
}

/** Reads a plan actor key back into the shape it was built from. */
export function actorIdentityFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    fail("ACTOR_KEY_SHAPE", "a plan actor key is an object of a scope and a local name");
  }
  if (typeof value.local !== "string") fail("ACTOR_LOCAL_NOT_TEXT", "a local actor name is text");
  for (const name of Object.keys(value)) {
    if (name !== "local" && name !== "scope") {
      fail("ACTOR_KEY_UNEXPECTED", `a plan actor key carries no \`${name}\``);
    }
  }
  return { local: value.local, scope: scopeIdentityFromValue(value.scope) };
}

function instanceScalarValue(value) {
  if (typeof value !== "string" && typeof value !== "bigint" && typeof value !== "boolean") {
    fail("SEGMENT_KEY_KIND", "an instance key scalar must be a String, an Int, or a Bool");
  }
  return value;
}

/**
 * One scope segment: `[1, name]` for a named segment, `[2, of, key]` for an instance.
 *
 * An instance key's tuple order is part of the identity, so it is not sorted either. Its scalar
 * is a string, an integer, or a boolean — floats are excluded from identity because `NaN` and
 * signed zero have more than one normal form, and an address with two byte strings breaks encoding identity.
 */
export function scopeSegmentValue(segment) {
  if (segment === null || typeof segment !== "object") fail("SEGMENT_SHAPE", "a segment is an object");
  if ("name" in segment) {
    if (typeof segment.name !== "string") {
      fail("SEGMENT_NAME_NOT_TEXT", "a segment name must be text. Its character rules and NFC normalization apply to text, not raw bytes.");
    }
    return [BigInt(SCOPE_SEGMENT_ARMS.named), segment.name];
  }
  if (typeof segment.of === "string") {
    const { key } = segment;
    const value = Array.isArray(key) ? Array.from(key, instanceScalarValue) : instanceScalarValue(key);
    return [BigInt(SCOPE_SEGMENT_ARMS.instance), segment.of, value];
  }
  fail("SEGMENT_ARM_UNKNOWN", "a segment is either named or an instance");
  return undefined;
}
