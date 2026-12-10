/** @packageDocumentation Compiler-free SDK program reconstruction. */

import type { CircularValue, DiagnosticCode, EnvelopePath, NonEmptyReadonlyArray, SourceSpan } from "@circular/protocol";
import type { ActorCatalogItem, ActorCreateAdmissionItem, AuthoringActorPortsItem } from "@circular/protocol/actor-query";
import type { ProviderBindingRegistry } from "@circular/specs";

declare const generatorNominal: unique symbol;
type Nominal<Base, Name extends string> = Base & { readonly [generatorNominal]: Name };

/** A normalized manifest-relative TypeScript module path. */
export type NormalizedModulePath = Nominal<string, "NormalizedModulePath">;

/** Immutable source bytes for one TypeScript module. */
export type SourceModuleBytes = Readonly<Uint8Array>;

/** A bundle of TypeScript modules authored by a user or an agent. */
export interface SourceProgramBundle {
  /** The manifest-relative entry module. */
  readonly entry: NormalizedModulePath;
  /** The source bytes of each module, keyed by its normalized manifest-relative path. */
  readonly modules: ReadonlyMap<NormalizedModulePath, SourceModuleBytes>;
}

/** The five phases in which executing a mutation can produce a rejection or a warning. */
export type AuthoringDiagnosticPhase = "Prepass" | "Host" | "Lowering" | "Admission" | "Commit";

/** Phases for integrity checks outside a writer mutation. */
export type IntegrityDiagnosticPhase = "Artifact";

/** Every phase represented by this package's structured diagnostics. */
export type SdkDiagnosticPhase = AuthoringDiagnosticPhase | IntegrityDiagnosticPhase;

/** The stable message-template key of one authoring diagnostic. */
export type DiagnosticMessageKey = Nominal<string, "DiagnosticMessageKey">;

/** A path to one field of one compacted declaration command. */
export interface CommandDiagnosticLocation {
  readonly kind: "Command";
  /** The zero-based position in the ordered compacted command list. */
  readonly commandIndex: number;
  /** The structural field path inside that existing command value. */
  readonly path: EnvelopePath | null;
}

/** A manifest or dependency location inside one module bundle. */
export interface BundleDiagnosticLocation {
  readonly kind: "Bundle";
  /** The normalized module associated with the diagnostic. */
  readonly module: NormalizedModulePath;
  /** The referenced module specifier when the diagnostic concerns a dependency. */
  readonly specifier: string | null;
}

/** A source, envelope, existing-command, or bundle location visible outside a host. */
export type AuthoringDiagnosticLocation =
  | { readonly kind: "Source"; readonly span: SourceSpan }
  | { readonly kind: "Envelope"; readonly path: EnvelopePath }
  | CommandDiagnosticLocation
  | BundleDiagnosticLocation;

/** One deterministic host diagnostic with a phase-appropriate public location. */
export interface SdkDiagnostic<Phase extends SdkDiagnosticPhase = SdkDiagnosticPhase> {
  /** The phase responsible for reporting the condition and determining its disposition. */
  readonly phase: Phase;
  /** Whether the condition rejects the whole operation or allows it to continue with a warning. */
  readonly class: "Rejection" | "Warning";
  /** The registry-owned machine-readable diagnostic code. */
  readonly code: DiagnosticCode;
  /** The primary public source, envelope, command, or bundle location. */
  readonly primary: AuthoringDiagnosticLocation | null;
  /** Additional ordered locations needed to explain the same condition. */
  readonly related: readonly AuthoringDiagnosticLocation[];
  /** A stable key for the message template. Do not use it to make programmatic decisions. */
  readonly message: DiagnosticMessageKey;
  /** Circular values supplied to the message template. Use the diagnostic code for decisions. */
  readonly args: readonly CircularValue[];
}

/** A diagnostic emitted while preparing, lowering, admitting, or committing a mutation program. */
export type AuthoringDiagnostic = SdkDiagnostic<AuthoringDiagnosticPhase>;

/** A successful local SDK operation with all admitted warnings preserved. */
export interface SdkOperationComplete<Value, DiagnosticValue extends SdkDiagnostic = SdkDiagnostic> {
  readonly status: "complete";
  /** The operation's complete value. */
  readonly value: Value;
  /** Stable ordered warnings retained after successful completion. */
  readonly diagnostics: readonly DiagnosticValue[];
}

/** A rejected local SDK operation that never exposes a partial value. */
export interface SdkOperationRejected<DiagnosticValue extends SdkDiagnostic = SdkDiagnostic> {
  readonly status: "rejected";
  /** The diagnostics for the rejected operation, in stable order. The list contains at least one entry. */
  readonly diagnostics: NonEmptyReadonlyArray<DiagnosticValue>;
}

/** The result of a local SDK host operation, either complete or rejected. */
export type SdkOperationResult<Value, DiagnosticValue extends SdkDiagnostic = SdkDiagnostic> =
  | SdkOperationComplete<Value, DiagnosticValue>
  | SdkOperationRejected<DiagnosticValue>;

/** Pins constructor provenance to an SDK release and the daemon's spec_set. */
export interface StructureGeneratorOptions {
  readonly bindings: ProviderBindingRegistry;
  readonly sdkVersion: string;
  readonly specSet: Uint8Array;
}

/** A bundle of generated source code, distinct from a semantic-prepass PreparedProgram. */
export interface GeneratedStructure {
  readonly program: SourceProgramBundle;
  readonly pin: { readonly sdkVersion: string; readonly specSet: Uint8Array };
  /**
   * Every printed statement of `program`, in module order and then line order. Keys use the admission
   * key shape: a JSON array of the exact scope names followed by the local name.
   */
  readonly statements: readonly {
    /** The module that holds the statement. */
    readonly module: NormalizedModulePath;
    /** The one-based line of the statement in that module. */
    readonly line: number;
    /**
     * The declaration described by the statement. An actor owns its declaration, presentation,
     * flags, mount statements, and incoming wires. A Note owns its declaration and presentation. An
     * export mount owns its surface. Statements in a template body belong to that template.
     */
    readonly owner:
      | { readonly actor: string }
      | { readonly annotation: string }
      | { readonly mount: string }
      | { readonly template: string };
    /** Keys of the other actors the statement names: a wire's source, an anchor target, a Note's refs. */
    readonly refs: readonly string[];
  }[];
}

/** The port query describes each stored template in its own namespace. */
export interface ProgramGeneratorOptions {
  readonly templateAdmissions?: Extract<
    ReturnType<typeof import('@circular/protocol/actor-query').authoringPortsResultFromValue>,
    { status: 'accepted' }
  >['value']['templates'];
}

/** Options for the program generator. Admission keys are canonical binding paths or JSON arrays of exact name components. */
export interface ProgramGeneratorOptions extends StructureGeneratorOptions {
  readonly catalog?: readonly ActorCatalogItem[];
  readonly admissions?: ReadonlyMap<string, Extract<ActorCreateAdmissionItem[1], { readonly config: CircularValue }> | AuthoringActorPortsItem>;
}
/** Reconstructs main.ts and Concrete scope modules from a complete compacted log. Diagnostics identify the location of unsupported commands. */
export declare function generateProgram(
  commands: readonly unknown[],
  options: ProgramGeneratorOptions,
): SdkOperationResult<GeneratedStructure, AuthoringDiagnostic>;

export declare const generatorEnvironment: Readonly<Pick<ProgramGeneratorOptions, 'sdkVersion' | 'bindings'>>;
