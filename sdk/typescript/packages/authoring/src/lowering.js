/**
 * The offline host lowers a program with lowerProgram. The installed host collects commands
 * with collectProgram for both execution and edit admission.
 */
import { isDeepStrictEqual } from "node:util";
import { runWithExecutionContext } from "@circular/core/internal";
import { exceptionDiagnostic } from "./exception-diagnostic.js";
import { runWithCurrentNamespace } from "./current-context.js";

import { makeDiagnostic } from '@circular/generator/internal';
export { makeDiagnostic } from '@circular/generator/internal';

export function sameRevision(left, right) {
  return left?.kind === right?.kind
    && (left?.kind !== "At" || isDeepStrictEqual(left.revision, right.revision));
}

export function currentBaselineRejection(snapshot, options) {
  if (snapshot === null) return null;
  if (!isDeepStrictEqual(snapshot.anchor.scope, options.targetScope)) {
    return executionRejected(null, makeDiagnostic("Host", "authoring.current.target-scope-mismatch"));
  }
  if (!sameRevision(snapshot.anchor.authoringRevision, options.expectedRevision)) {
    return executionRejected(null, makeDiagnostic("Host", "authoring.current.revision-mismatch"));
  }
  if (!isDeepStrictEqual(snapshot.anchor.environment, options.expectedEnvironment)) {
    return executionRejected(null, makeDiagnostic("Host", "authoring.current.environment-mismatch"));
  }
  return null;
}

function executionRejected(protocol, diagnostic) {
  return Object.freeze({
    status: "rejected",
    protocol,
    diagnostics: Object.freeze([diagnostic]),
  });
}

/** The daemon's refusal of the edit, each of its diagnostics an `Admission` diagnostic. */
export function protocolExecutionRejected(protocol) {
  if (protocol.diagnostics?.length) return Object.freeze({ status: "rejected", protocol,
    diagnostics: Object.freeze(protocol.diagnostics.map(detail => makeDiagnostic("Admission", detail.message, detail.primary ?? null, {
      code: detail.code ?? 0, protocol: detail,
    }))),
  });
  const reason = String(protocol.reason ?? "Invalid").toLowerCase();
  return executionRejected(
    protocol,
    makeDiagnostic("Admission", `authoring.execution.protocol-${reason}`),
  );
}

/**
 * Evaluates the program once and collects every command it emits, sending nothing. The result is
 * `{ status: "lowered", commands }`, or the rejection of a program that could not run to its end.
 */
export function lowerProgram(dependencies, program, options) {
  const baselineFailure = currentBaselineRejection(options.currentSnapshot, options);
  if (baselineFailure !== null) {
    return baselineFailure;
  }

  let edgeResolver;
  try {
    edgeResolver = dependencies.edges.create(options);
  } catch {
    return executionRejected(null, makeDiagnostic("Host", "authoring.edge-resolver-invalid"));
  }
  if (typeof edgeResolver?.resolve !== "function") {
    return executionRejected(null, makeDiagnostic("Host", "authoring.edge-resolver-invalid"));
  }

  const commands = [];
  const context = Object.freeze({
    declareExportMount: dependencies.evaluator.declareExportMount,
    declareExportSurface: dependencies.evaluator.declareExportSurface,
    openScope: dependencies.evaluator.openScope,
    closeScope: dependencies.evaluator.closeScope,
    allocateReference: dependencies.evaluator.allocateReference,
    emit: (command) => {
      if (command?.kind === "RetireEdge") edgeResolver.release?.(command.edge);
      commands.push(dependencies.evaluator.lowerCommand?.(command) ?? command);
    },
    resolveActor: (spelling, config) => dependencies.actors.resolve(spelling, config),
    resolveEdge: (from, to, edgeOptions, existingOrdinal) => (
      edgeResolver.resolve(from, to, edgeOptions, existingOrdinal)
    ),
  });

  try {
    runWithExecutionContext(context, () => {
      let current = null;
      if (options.currentSnapshot !== null) {
        const resolved = dependencies.currentProjectResolver.resolve({
          specifier: "circular:current",
          snapshot: options.currentSnapshot,
        });
        if (resolved.status === "rejected") {
          const error = new Error("Current snapshot resolution was rejected");
          error.circularDiagnostics = resolved.diagnostics;
          throw error;
        }
        current = resolved.value?.current ?? null;
      }

      const evaluate = () => dependencies.evaluator.evaluate(program, { current });
      if (current === null) {
        return evaluate();
      }
      return runWithCurrentNamespace(current, evaluate);
    });
  } catch (error) {
    const diagnostics = Array.isArray(error?.circularDiagnostics)
      ? error.circularDiagnostics
      : [exceptionDiagnostic(makeDiagnostic("Host", "authoring.execution-program-threw"), error)];
    return Object.freeze({
      status: "rejected",
      protocol: null,
      diagnostics: Object.freeze(diagnostics),
    });
  }

  return Object.freeze({ status: "lowered", commands: Object.freeze([...commands]) });
}

export async function commitCommands(send, commands, options) {
  const answer = await send(Object.freeze({
    scope: options.targetScope,
    commitId: options.commitId,
    expectedRevision: options.expectedRevision,
    expectedEnvironment: options.expectedEnvironment,
    commands,
  }));
  if (answer.status === "rejected") {
    return protocolExecutionRejected(answer);
  }
  if (answer.status === "unknown") {
    return Object.freeze({
      status: "unknown",
      commitId: options.commitId,
      commands,
      diagnostics: Object.freeze(answer.diagnostics.map(detail => makeDiagnostic("Commit", detail.message, null, { protocol: detail }))),
    });
  }
  return Object.freeze({
    status: "committed",
    commit: answer.value.metadata,
    commands,
    diagnostics: Object.freeze([]),
  });
}
