import type { ActorFlags, ScopeRole } from "@circular/protocol";

/**
 * Explicit normalized authoring: identities and values are validated by the shared command codec.
 * These inputs also admit the byte codec's structured addresses, Int and Bytes carriers; the older
 * nominal protocol declarations do not yet describe those runtime carriers.
 */
export declare function declareActor(
  constructor: (...args: never[]) => unknown,
  actor: unknown, config: unknown, flags: ActorFlags, actorType: string,
): void;
/** Declares a wire with explicit endpoints, an identity that distinguishes parallel wires, and all normalized attributes. No defaults are applied. */
export declare function declareEdge(edge: unknown, from: unknown, to: unknown, ordinal: number, attrs: unknown): void;
/** Declares a complete concrete or template scope. */
export declare function declareScope(scope: unknown, role: ScopeRole): void;
/**
 * Moves the listed actors into the target scope. For each moved actor, the daemon stands up a new
 * instance under the actor's new key with fresh hook state. Its old key is retired, and state such
 * as a counter's count or a timer's sequence does not carry over. The old key's health row stays
 * stopped. The daemon reconnects wires that cross the scope boundary.
 */
export declare function moveToScope(actors: readonly unknown[], target: unknown): void;
/** Replaces all three flags. */
export declare function setFlags(actor: unknown, flags: ActorFlags): void;
