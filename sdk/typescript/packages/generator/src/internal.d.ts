import type { CompactedDeclarationCommandList, ScopeId } from '@circular/protocol';
import type { ProgramGeneratorOptions, generateProgram, SdkDiagnostic, SdkDiagnosticPhase, AuthoringDiagnosticLocation } from './generator-entry.js';

/**
 * In a child scope, an input uses `project_input`. An output uses `primary_output` when primary is
 * true, `output` when it is false, and `project_output` when it is unspecified. Other actors keep
 * their type.
 */
export declare function actorSpelling(actorType: string, scope: readonly unknown[], config?: unknown): string;
export declare function bindingIdentifier(name: string): boolean;
export declare function replicatorPolicy(config: unknown): boolean;
/** A replicator's Template value has exactly one boundary inlet: its config's `in` names one topic. */
export declare function replicatorInlet(config: unknown): boolean;
export declare function compactTemplateCommands(commands: readonly unknown[], relative?: boolean): CompactedDeclarationCommandList;
export declare const EXPORT_MARK_NAMES: ReadonlySet<string>;
export declare function generateProgramFromSession(
  session: { authoringSnapshot(scope: ScopeId, pageLimit: number): Promise<unknown> },
  options: ProgramGeneratorOptions & { readonly scope?: ScopeId; readonly pageLimit?: number },
): Promise<ReturnType<typeof generateProgram>>;

export declare function makeDiagnostic<Phase extends SdkDiagnosticPhase>(
  phase: Phase, message: string, primary?: AuthoringDiagnosticLocation | null,
  options?: {
    code?: number; args?: readonly import('@circular/protocol').CircularValue[];
    related?: readonly AuthoringDiagnosticLocation[]; protocol?: unknown;
    class?: SdkDiagnostic['class'];
  },
): SdkDiagnostic<Phase>;
export declare function orderDiagnostics<Diagnostic extends SdkDiagnostic>(
  diagnostics: readonly Diagnostic[], entry: string,
): readonly Diagnostic[];
