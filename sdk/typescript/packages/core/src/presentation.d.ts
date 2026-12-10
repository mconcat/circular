import type { ViewConfigValue } from "./view-config.js";

declare const layoutActorReferenceBrand: unique symbol;
declare const staticViewSelectionBrand: unique symbol;
declare const viewKindBrand: unique symbol;

/** Identifies an actor that may participate in authored relative layout constraints. */
export interface LayoutActorReference {
  /** Distinguishes authored actor references from arbitrary application objects. */
  readonly [layoutActorReferenceBrand]: true;
}

/** Marks an immutable static view value. The current implementation is `SurfaceMark` from `@circular/exports`. */
export interface StaticViewSelection {
  /** Separates static view values from arbitrary host objects. */
  readonly [staticViewSelectionBrand]: true;
}

/** Names one canonical GUI view kind without granting renderer authority. */
export type ViewKind = string & { readonly [viewKindBrand]: "ViewKind" };

/** Selects a source-level view name or an immutable authored static view value. */
export type ViewSelection = string | StaticViewSelection;

/** Describes the three closed live actor switches. */
export interface ActorFlags {
  /** Bypasses the actor's calculation through generated default ports. */
  readonly bypass: boolean;
  /** Prevents the actor's emissions from entering the router. */
  readonly mute: boolean;
  /** Prevents the actor from consuming new input. */
  readonly pause: boolean;
}

/**
 * A `fixed` position in the layout units shown on the canvas. Each coordinate is transmitted as the
 * same integer.
 */
export interface AuthoredPoint {
  /** Holds the horizontal coordinate, positive to the right. */
  readonly x: number;
  /** Holds the vertical coordinate, positive downward. */
  readonly y: number;
}

/**
 * An actor's size in the layout units used by `AuthoredPoint`. Each dimension is a non-negative
 * integer transmitted without conversion.
 */
export interface AuthoredSize {
  /** Holds the non-negative authored width. */
  readonly w: number;
  /** Holds the non-negative authored height. */
  readonly h: number;
}

/** Describes an authored grid-board placement and extent. */
export interface BoardPlacement {
  /** Holds the unsigned starting column. */
  readonly col: number;
  /** Holds the unsigned starting row. */
  readonly row: number;
  /** Holds the non-negative column span. */
  readonly w: number;
  /** Holds the non-negative row span. */
  readonly h: number;
}

/** Names a rank relationship, independent of screen direction. */
export type RelativeRelation = "before" | "after";

/** Names one of the two wire alignment axes. */
export type AlignmentRelation = "align-horizontal" | "align-vertical";

/** Describes one authored relative layout anchor. */
export type AuthoredAnchor =
  | {
      /** Discriminates a rank relationship. */
      readonly kind: "relative";
      /** Identifies the referenced actor in the same authored scope. */
      readonly target: LayoutActorReference;
      /** Names the rank relationship. */
      readonly relation: RelativeRelation;
      /** The canonical layout hints do not accept a gap. */
      readonly gap?: number;
    }
  | {
      /** Discriminates an alignment relationship. */
      readonly kind: "align";
      /** Identifies the referenced actor in the same authored scope. */
      readonly target: LayoutActorReference;
      /** Names the alignment axis. */
      readonly relation: AlignmentRelation;
    };

/** Describes the authored presentation axes to change; null clears an optional axis. */
export interface Presentation {
  /** Holds the optional display label. */
  readonly label?: string | null;
  /** Holds the optional canonical group name. */
  readonly group?: string | null;
  /** Holds the optional relative anchor. */
  readonly anchor?: AuthoredAnchor | null;
  /** Holds the optional authored absolute point. */
  readonly fixed?: AuthoredPoint | null;
  /** Holds the optional explicit authored size. */
  readonly size?: AuthoredSize | null;
  /** Holds the optional board placement and extent. */
  readonly board?: BoardPlacement | null;
  /** Holds the optional authored view selection. */
  readonly view?: { readonly kind: string; readonly config: ViewConfigValue } | null;
  /** Whether the actor should be collapsed. */
  readonly collapsed?: boolean;
}

/** Provides immutable fluent presentation and flag operations. */
export interface ActorAuthoringSurface {
  /** Changes the supplied presentation axes; null clears an optional axis. */
  setPresentation(presentation: Presentation): void;
  /** Sets the actor's authored display label. */
  label(text: string): this;
  /**
   * Sets an absolute position in the layout units shown on the canvas. A non-integer coordinate
   * raises CIRCULAR_LAYOUT_COORD_UNREPRESENTABLE.
   */
  at(x: number, y: number): this;
  /**
   * Sets the actor's size in the same layout units as `at`. A negative or non-integer dimension
   * raises CIRCULAR_LAYOUT_COORD_UNREPRESENTABLE.
   */
  size(width: number, height: number): this;
  /**
   * Places the actor on a grid board without selecting an export surface. A negative or non-integer
   * component raises CIRCULAR_BOARD_PLACEMENT_UNREPRESENTABLE.
   */
  board(col: number, row: number, width: number, height: number): this;
  /** Assigns the actor to one canonical presentation group. */
  group(name: string): this;
  /** Accepts shared configuration keys and view-specific data. Set a key to null to omit it from this
   * actor’s view, even if the type supplies a default. */
  view(kind: string, config?: ViewConfigValue): this;
  /** Sets whether the actor should be collapsed. */
  collapsed(value: boolean): this;
  /** Places this actor before another actor in the same scope's rank order. Supplying a gap is rejected. */
  before(target: LayoutActorReference, gap?: number): this;
  /** Places this actor after another actor in the same scope's rank order. Supplying a gap is rejected. */
  after(target: LayoutActorReference, gap?: number): this;
  /** Emits a Horizontal alignment constraint with another actor in the same scope. */
  alignHorizontal(target: LayoutActorReference): this;
  /** Emits a Vertical alignment constraint with another actor in the same scope. */
  alignVertical(target: LayoutActorReference): this;
  /** Replaces all three closed live actor flags. */
  setFlags(flags: ActorFlags): this;
}

/** Describes shared options for row and column layout groups. */
export interface LinearFlowOptions {
  /** Setting a gap on a row or column throws `CIRCULAR_UNSUPPORTED_LAYOUT_GAP`. */
  readonly gap?: number;
}

/** Describes shared options for a grid layout group. */
export interface GridFlowOptions {
  /** Setting a grid gap throws `CIRCULAR_UNSUPPORTED_LAYOUT_GAP`. */
  readonly gap?: number;
  /** Setting a row gap throws `CIRCULAR_UNSUPPORTED_LAYOUT_GAP`. */
  readonly row_gap?: number;
  /** Setting a column gap throws `CIRCULAR_UNSUPPORTED_LAYOUT_GAP`. */
  readonly col_gap?: number;
}

/** Provides authored group-level relative layout constraints. */
export interface FlowLayout {
  /** Places each actor after the previous one in relative order and returns the original list. */
  row<const Actors extends readonly [LayoutActorReference, ...LayoutActorReference[]]>(
    actors: Actors,
    options?: LinearFlowOptions,
  ): Actors;
  /** Places each actor after the previous one in relative order and returns the original list. */
  column<const Actors extends readonly [LayoutActorReference, ...LayoutActorReference[]]>(
    actors: Actors,
    options?: LinearFlowOptions,
  ): Actors;
  /** Constrains a non-empty matrix of non-empty actor rows and returns the same matrix. */
  grid<
    const Rows extends readonly [
      readonly [LayoutActorReference, ...LayoutActorReference[]],
      ...(readonly [LayoutActorReference, ...LayoutActorReference[]])[],
    ],
  >(rows: Rows, options?: GridFlowOptions): Rows;
}

/** Emits authored row, column, and grid constraints without running a layout solver. */
export declare const flow: FlowLayout;
