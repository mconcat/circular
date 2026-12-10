import type { DEFAULT_WIRE_CAPACITY } from "./tables.generated.js";
import type {
  DeclarationCommand,
  UpsertTemplateCommand,
  RetireTemplateCommand,
  AbsoluteAddressDomain,
  ReconstructiveDeclarationCommand,
  RelativeAddressDomain,
} from "./index.js";

export type DeclarationAddressContext = "mutation" | "acceptedHistory" | "snapshot";

export type { UpsertTemplateCommand, RetireTemplateCommand } from "./index.js";

/**
 * CommitId requires a non-empty Uint8Array; its width is not fixed.
 * @throws TypeError with code CARRIER_NOT_BYTES or CARRIER_EMPTY for invalid carriers.
 * @throws TypeError with code KEY_DISAGREES_WITH_DECLARATION when a mutation's
 * UpsertEdge key differs from edgeKeyFromDeclaration(declaration).
 */
export declare function declarationPayloadValue(
  command: DeclarationCommand<AbsoluteAddressDomain>,
  options?: { readonly context?: Exclude<DeclarationAddressContext, "snapshot">; readonly includeKind?: boolean },
): unknown;
export declare function declarationPayloadValue(
  command: DeclarationCommand<RelativeAddressDomain>,
  options: { readonly context: "snapshot"; readonly includeKind?: boolean },
): unknown;

/** Returns the decoded command with its original kind. */
export declare function declarationCommandFromValue(
  arm: "UpsertTemplate", value: unknown,
  options?: { readonly context?: DeclarationAddressContext; readonly includesKind?: boolean },
): UpsertTemplateCommand;
export declare function declarationCommandFromValue(
  arm: "RetireTemplate", value: unknown,
  options?: { readonly context?: DeclarationAddressContext; readonly includesKind?: boolean },
): RetireTemplateCommand;

export declare function declarationCommandFromValue(
  arm: DeclarationCommand<AbsoluteAddressDomain>["kind"],
  value: unknown,
  options?: { readonly context?: Exclude<DeclarationAddressContext, "snapshot">; readonly includesKind?: boolean },
): DeclarationCommand<AbsoluteAddressDomain>;
export declare function declarationCommandFromValue(
  arm: DeclarationCommand<RelativeAddressDomain>["kind"],
  value: unknown,
  options: { readonly context: "snapshot"; readonly includesKind?: boolean },
): DeclarationCommand<RelativeAddressDomain>;

export declare function reconstructiveCommandFromValue(
  value: unknown,
): ReconstructiveDeclarationCommand<RelativeAddressDomain> | UpsertTemplateCommand;

export declare function declarationResultFromValue(
  value: unknown,
  requestKind: "Edit",
): import("./index.js").Result<{ readonly metadata: import("./index.js").EditAnswerMetadata }>;
export declare function declarationResultFromValue(
  value: unknown,
  requestKind: DeclarationCommand<AbsoluteAddressDomain>["kind"],
): import("./index.js").Result<unknown>;

export declare function acceptedCommitMetadataFromValue(
  value: unknown,
): import("./index.js").AcceptedCommitMetadata;

export declare function authoringCommitFrameFromValue(
  value: unknown,
): import("./index.js").AuthoringCommitFrame;

/** Encodes a declaration address, including the address of an actor proposed for creation. */
export declare function declarationAddressValue(address: unknown, entity: string, context: string): [bigint, unknown];
export declare function declarationAddressFromValue(value: unknown, entity: string, context: string): { arm: string; value: unknown };
/** Default attributes for a wire whose author specifies none. */
export declare const DEFAULT_EDGE_ATTRS: {
  readonly delay: { readonly num: 1n; readonly den: 5n };
  readonly policy: { readonly delivery: "Lossless"; readonly capacity: `${typeof DEFAULT_WIRE_CAPACITY}` extends `${infer N extends bigint}` ? N : never };
};
export declare function edgeKeyFromDeclaration<From, To>(declaration: { readonly from: From; readonly to: To; readonly ordinal: number }): { readonly from: From; readonly to: To; readonly ordinal: number };
