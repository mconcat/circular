/** ExactPayloadPath, as in route.at and replicator.at: String keys or nonnegative Int indices. */
export type ViewFieldPath = readonly (string | bigint)[];

/** The closed semantic roles within a recorded body. */
export type ViewFieldRole = "title" | "status" | "value";

/** The allowed colours for a message kind (`ViewVocabulary.tones`). */
export type ViewTone = "request" | "pass" | "block" | "change" | "human" | "signal";

/** Selects an already recorded outlet value; this does not compute a sum or count. */
export interface ViewTotal {
  /** The declared outlet id; its existing port label supplies the display name. */
  readonly outlet: string;
  /** A path within that outlet's recorded body; [] selects the whole body. */
  readonly path: ViewFieldPath;
}

/**
 * Keys that each accept one of a fixed set of String values, with the allowed values for each key.
 * Both `validateViewConfig` and the `ViewVocabulary` member types use this table.
 */
export declare const VIEW_CHOICES: {
  readonly side: readonly ["emitted", "arrivals", "both"];
  readonly rows: readonly ["latest", "outlets"];
  readonly spark: readonly ["none", "samples"];
};

/** Configuration keys shared by type defaults and actor presentation.view.config overrides. */
export interface ViewVocabulary {
  /** The card body heading, including a table's title; distinct from actor.label(). */
  readonly heading?: string | null;
  /** Text accompanying an observed count; it does not select or compute the count. */
  readonly count_label?: string | null;
  /** An ordered list of columns with unique paths relative to each row. Null restores the derived columns. */
  readonly columns?: readonly { readonly path: ViewFieldPath; readonly label: string }[] | null;
  /** Authored caption, without replacing the type's description. */
  readonly caption?: string | null;
  /** An observed total selected by outlet and body path. */
  readonly total?: ViewTotal | null;
  /** Field paths relative to the body. The role map replaces the default map in full. */
  readonly fields?: Readonly<Partial<Record<ViewFieldRole, ViewFieldPath>>> | null;
  /** Which recorded rows the view reads: this actor's emissions, its arrivals, or both. */
  readonly side?: (typeof VIEW_CHOICES.side)[number] | null;
  /**
   * Selects either entries from the latest emission or one row per declared outlet. Each outlet row
   * shows its latest emission, the emission time, and whether the outlet is wired. It does not
   * count rows visible on screen.
   */
  readonly rows?: (typeof VIEW_CHOICES.rows)[number] | null;
  /** Whether the view draws the sparkline of its inlet samples. */
  readonly spark?: (typeof VIEW_CHOICES.spark)[number] | null;
  /**
   * Colours for messages arriving at this actor. `at` gives the path to the kind in each recorded
   * arrival's body, using the same path rules as `fields`. `kinds` maps each kind's text to a tone.
   * The tone applies to passages on incoming wires, ticks in the actor's band, row headings in
   * views that list arrivals, and changed-row marks and the status word in views that draw arrival
   * values. These use the text at `at`, except that the status word uses the tone mapped to its own
   * text in `kinds`. A row heading takes a tone only when it displays the received value's `kind`
   * member. Title and port headings have no tone. An unmapped kind or missing text at `at` has no
   * tone. Both keys are required, and `kinds` may be empty.
   */
  readonly tones?: { readonly at: ViewFieldPath; readonly kinds: Readonly<Record<string, ViewTone>> } | null;
}

/** Keys shared wherever view configuration is supplied. Each view defines its own additional keys. */
export type ViewVocabularyKey = keyof ViewVocabulary;

/** A config record may also contain opaque data owned by the selected view. */
export interface ViewConfig extends ViewVocabulary {
  readonly [key: string]: unknown;
}

/** Non-record Values carry no vocabulary keys; they remain available to their view. */
export type ViewConfigValue = ViewConfig | null | boolean | number | bigint | string
  | Uint8Array | readonly unknown[];

/** Type-level config slot text, carried directly on each actor.create-inputs slot. */
export interface ConfigSlotMetadata {
  /** Human-readable slot name, or null when undeclared. */
  readonly label: string | null;
  /** Human-readable help, or null when undeclared. */
  readonly description: string | null;
  /** The form group shown to the user, or null if none is declared. Actor layout groups are separate. */
  readonly group: string | null;
}

/**
 * Validates the shared keys without interpreting the view kind or view-specific data. Invalid
 * values raise a TypeError with the SDK code CIRCULAR_VIEW_CONFIG_INVALID.
 */
export declare function validateViewConfig(config: unknown): void;

/**
 * Resolves each top-level key from the actor declaration first, then the type default. If neither
 * supplies the key, it is absent. An explicit null removes even an inherited key. Omitting the key
 * preserves its default. Arrays and nested records are replaced in full, without concatenation or
 * deep merging. Non-record configs have no vocabulary keys. The inputs are unchanged.
 */
export declare function resolveViewConfig(actorConfig?: unknown, typeDefault?: unknown): ViewConfig;
