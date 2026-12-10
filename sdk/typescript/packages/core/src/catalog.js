import { circularError, endpointOf } from "./internal.js";
import { tap } from "./catalog.generated.js";
export * from "./catalog.generated.js";

/**
 * Joins several sources into one stream, in **arrival order at the joining actor**.
 *
 * **This is not a catalog element.** Fan-in is a property of the wire, not of a
 * actor, so what this builds is one
 * `tap` — the data-invariant pass-through whose value is being a named place to
 * observe — with one edge from each source into its default inlet.
 *
 * The joined order is the receiving actor's own arrival order and nothing else:
 * not upstream emission time, not edge `ordinal`, not the order of the arguments
 * here. Nothing waits for a slower input. Replay is deterministic
 * because that order is **recorded**, not recomputed.
 */
export function merge(...sources) {
  if (sources.length < 2) throw circularError("authoring.constructor.arguments-invalid", "merge() requires at least two sources");

  for (const source of sources) endpointOf(source, "source");

  const joined = tap();
  for (const source of sources) source.into(joined);
  return joined;
}
