/**
 * The closed tables inside this package, frozen, and the two readings several modules share.
 *
 * The tables are `@circular/protocol/tables` (`../tables.generated.js`): data the Rust declarations
 * generate (`cargo run --locked -p engine --example closed_tables`) and which are checked in.
 * Each SDK check that a value belongs to one of these tables
 * takes the table from there. So do these types: `DaemonHealthItem` `state` and `reason` (client `index.d.ts`),
 * `PreprocessStep` `kind`, `DeadLetterReasonCode`, `BaseShape`, `PauseMode`, `AnnotationKind` and the
 * `LifecycleAccepted` arms (protocol `index.d.ts`), and the
 * `approval` decision (`record-values.d.ts`, from `ApprovalDecisionKind`). The arm sets of
 * `DeclarationCommand`, `SubscriptionEndReason` and the `AuthoringCommitFrame` commands (protocol
 * `index.d.ts`) are the generated `DeclarationCommand`, `SubscriptionEndReason` and `ContentKind`
 * names; each arm's own fields stay beside its name there. The annotation codec
 * (`declaration-values.js`) reads `AnnotationKind`, and the dead letter reason reader
 * (`envelope-result.js`) reads its unit reasons from `DeadLetterReasonKind`. The
 * `records`, `actor.events` and `authoring-commits` registrations (`record-values.js`) take their
 * name, paging form and delivery discipline from the `QueryId` and `SubscriptionTarget` rows.
 * Their `anchorKind` is not in those rows and is spelled in `record-values.js`.
 * The actor-access reader (`observation-values.js`) takes its four `ProductCapability*`
 * tables and the query's name and paging from the generated rows; client `index.d.ts`
 * derives the requirement's arm names from those same tables.
 * The CLI's `EXIT` (`cli/common.mjs`) takes its values by name from the generated `Exit` rows.
 * Lifecycle codecs read `PauseMode` and `LifecycleAccepted`; port shape limits, the owner-local
 * socket name, live correlation limit and timeline bin limit also come from the generated constants.
 * Frame origin types and the client's ending reason type derive from the complete generated rows.
 * Health reason spellings and their waiting subset (`record-values.js`) read `as_str` and `waits`
 * from the generated `ActorHealthReasonCode` rows.
 *
 * Lists, unions and per-arm branches that spell these tables' values by hand remain here:
 * - type unions: the payload arms of `DeadLetterReason`
 *   (protocol `index.d.ts`); the frame arm subsets (`subscription-values.d.ts`, client
 *   `subscription.d.ts`);
 *   the registration keys, their paging
 *   and discipline type arguments, the `system` kinds and code numbers (`record-values.d.ts`);
 * - sums whose arms carry their own shapes: the frame types in protocol `index.d.ts`, and the
 *   decoders that branch on each arm (`subscription-values.js`,
 *   `declaration.js`, `observation-rows.js`, `observation-values.js`, `record-values.js`,
 *   client `subscription.js`), and the
 *   per-combinator config keys (core `runtime.js`, authoring `prepass.js`, generator `generator.js`);
 * - subsets that no Rust declaration names: `RECONSTRUCTIVE_KINDS` and `DELTA_ROWS`
 *   (`declaration.js`), the health states that carry a
 *   reason (`record-values.js`), `CONTENT` and `ENVELOPE` (generator `generator.js`), and the
 *   reasons a `match` `err` outlet receives: its type (core `catalog.generated.d.ts`) admits every
 *   `DeadLetterReason`, while each product `Err` envelope is built with `processing` and
 *   `match` passes an upstream reason on (crates `match_actor.rs`);
 * Code that names one arm or one registration in order to use it, such as sending a `Query` verb
 * or querying `actor.catalog`, is not listed.
 */
import * as generated from '../tables.generated.js';

function frozen(value) {
  if (value !== null && typeof value === 'object') {
    for (const child of Object.values(value)) frozen(child);
    Object.freeze(value);
  }
  return value;
}

for (const table of Object.values(generated)) frozen(table);

export * from '../tables.generated.js';

/** One boundary's codec ceilings (`Ceilings::for_boundary`), in the SDK's option names. */
export function resourceCeilings(boundary) {
  const limits = generated.Ceilings[boundary];
  return Object.freeze({
    maximumBytes: limits.max_bytes,
    maximumDepth: limits.max_depth,
    maximumContainerEntries: limits.max_container_entries,
    maximumStringBytes: limits.max_string_bytes,
  });
}

/** Read a generated sum discriminator in its wire or capture spelling. */
export function armName(table, tag, integer = BigInt) {
  return table.find(row => integer(row.tag) === tag)?.name;
}

export function registeredQuery(row, anchorKind = 'Records') {
  return Object.freeze({ name: row.name, paging: row.paging === 'None' ? 'none' : 'cursor', anchorKind });
}

/** The number Rust assigns this reason in the answering verb's partition. */
export function rejectionCode(reason, partition) {
  const code = generated.RejectionReason.find(row => row.name === reason)?.codes[partition];
  if (code === undefined) throw new Error(`closed tables: ${reason} has no number in ${partition}`);
  return code;
}
