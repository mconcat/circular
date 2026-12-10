import type {
  ConstructorExportName,
  ModuleSpecifierOrigin,
  ActorTypeId,
  ActorTypeName,
} from "./model.js";

/** Maps a daemon catalog type name to its SDK constructor spelling. */
export interface ConstructorBinding<Name extends ActorTypeName = ActorTypeName> {
  /** Names the daemon-owned catalog type. */
  readonly actorTypeId: ActorTypeId & Name;
  /** Records the resolved module provenance. */
  readonly importSpecifier: ModuleSpecifierOrigin;
  /** Names the SDK module's constructor export. */
  readonly constructorExport: ConstructorExportName;
}

/** A successfully resolved binding between an actor type and its exported constructor. */
export interface ResolvedConstructorBinding<Name extends ActorTypeName = ActorTypeName> {
  readonly status: "resolved";
  readonly binding: ConstructorBinding<Name>;
}

/** Reports a binding failure without inferring a match from the constructor name alone. */
export interface RejectedConstructorBinding {
  readonly status: "rejected";
  readonly diagnostics: readonly ProviderBindingDiagnostic[];
}

/** Describes one constructor-binding diagnostic. */
export interface ProviderBindingDiagnostic {
  readonly code: string;
  readonly message: string;
}

export type ConstructorBindingResult<Name extends ActorTypeName = ActorTypeName> =
  | ResolvedConstructorBinding<Name>
  | RejectedConstructorBinding;

/** Resolves source imports and canonical SDK spellings for catalog type names. */
export interface ProviderBindingRegistry {
  /** Resolves a module/export pair without consulting config, labels, or local aliases. */
  resolve<Name extends ActorTypeName>(request: {
    readonly importSpecifier: ModuleSpecifierOrigin;
    readonly constructorExport: ConstructorExportName;
    readonly expectedActorType: Name;
  }): ConstructorBindingResult<Name>;
  /** Finds the canonical constructor binding used by deterministic reification. */
  canonical<Name extends ActorTypeName>(actorType: Name): ConstructorBindingResult<Name>;
}

/** Complete immutable input for one constructor-binding registry. */
export interface ProviderBindingRegistryInput {
  readonly bindings: readonly ConstructorBinding[];
}

/** Creates an immutable lookup from catalog types to SDK constructors. */
export declare function createProviderBindingRegistry(
  input: ProviderBindingRegistryInput,
): ProviderBindingRegistry;
