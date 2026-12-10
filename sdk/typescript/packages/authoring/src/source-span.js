import ts from 'typescript';
import { SourceMap } from 'node:module';
import { callbackSourceSegments } from './callback-expression.js';

/** Internal: the prepass source map is read by the installed host, not by callers. */

export function sourceSpan(file, start, end) {
  const a = file.getLineAndCharacterOfPosition(start), b = file.getLineAndCharacterOfPosition(end);
  return { source: file.fileName, startLine: a.line + 1, startColumn: a.character + 1,
    endLine: b.line + 1, endColumn: b.character + 1 };
}

/** Scan comment trivia, skipping parsed literal tokens (including template middles and tails). */
export function scanRetiredNotes(file, report) {
  const literals = [];
  function collect(node) {
    if (ts.isStringLiteralLike(node) || ts.isTemplateLiteralToken(node) || ts.isRegularExpressionLiteral(node)) {
      literals.push([node.getStart(file), node.end]);
    } else ts.forEachChild(node, collect);
  }
  collect(file);
  const scanner = ts.createScanner(ts.ScriptTarget.ES2022, false, ts.LanguageVariant.Standard, file.text);
  let literalIndex = 0;
  for (let token = scanner.scan(); token !== ts.SyntaxKind.EndOfFileToken; token = scanner.scan()) {
    const start = scanner.getTokenPos();
    while (literalIndex < literals.length && literals[literalIndex][1] <= start) literalIndex++;
    const literal = literals[literalIndex];
    if (literal && literal[0] <= start) { scanner.setTextPos(literal[1]); continue; }
    if ((token === ts.SyntaxKind.SingleLineCommentTrivia || token === ts.SyntaxKind.MultiLineCommentTrivia)
      && /^\/(?:\/|\*)\s*@note(?:\s|$)/.test(scanner.getTokenText())) {
      report(start, scanner.getTextPos(),
        ['Use export let explanation = note({ refs: [result], text: "…" }); explanation.at(40, 20).size(240, 120).']);
    }
  }
}

function positionLessThanOrEqual(left, right) {
  return left.line < right.line || (left.line === right.line && left.column <= right.column);
}

function spanPosition(span, edge) {
  return edge === "start"
    ? { line: span.startLine, column: span.startColumn }
    : { line: span.endLine, column: span.endColumn };
}

/**
 * Maps exact generated ranges and identity-shaped subranges conservatively.
 * A transform that changes column geometry must emit finer-grained source-map segments.
 */
export function mapAuthoringSourceSpan(sourceMap, generated) {
  for (const segment of sourceMap.segments) {
    if (segment.generated.source !== generated.source) continue;
    const contains = positionLessThanOrEqual(
      spanPosition(segment.generated, "start"),
      spanPosition(generated, "start"),
    ) && positionLessThanOrEqual(
      spanPosition(generated, "end"),
      spanPosition(segment.generated, "end"),
    );
    if (!contains) continue;
    if (callbackSourceSegments.has(segment)) return segment.original;

    const lineOffsetStart = generated.startLine - segment.generated.startLine;
    const lineOffsetEnd = generated.endLine - segment.generated.startLine;
    const startColumn = lineOffsetStart === 0
      ? segment.original.startColumn + generated.startColumn - segment.generated.startColumn
      : generated.startColumn;
    const endColumn = lineOffsetEnd === 0
      ? segment.original.startColumn + generated.endColumn - segment.generated.startColumn
      : generated.endColumn;

    return Object.freeze({
      source: segment.original.source,
      startLine: segment.original.startLine + lineOffsetStart,
      startColumn,
      endLine: segment.original.startLine + lineOffsetEnd,
      endColumn,
    });
  }
  return null;
}

/** The innermost stack frame the engine recorded inside one evaluated module, 1-based; null when none. */
function framePosition(stack, filename) {
  const needle = `${filename}:`;
  for (const line of typeof stack === 'string' ? stack.split('\n') : []) {
    if (!/^\s+at /.test(line)) continue;
    const at = line.indexOf(needle);
    if (at < 1 || (line[at - 1] !== ' ' && line[at - 1] !== '(')) continue;
    const position = /^(\d+):(\d+)/.exec(line.slice(at + needle.length));
    if (position) return { line: Number(position[1]), column: Number(position[2]) };
  }
  return null;
}

/**
 * Where a thrown value left one evaluated module, in the agent's original source: the engine's frame
 * position in the transpiled text goes back through the TypeScript source map to the prepared module
 * text, and from there through the prepass source map to the original module. A throw
 * with no frame in that module (a thrown non-Error has no stack) or a position no map covers has no
 * source range, and none is guessed: the answer is null.
 */
export function thrownSourceSpan(error, { filename, path, transpiledSourceMap, sourceMap }) {
  const frame = framePosition(error?.stack, filename);
  if (frame === null) return null;
  const entry = new SourceMap(JSON.parse(transpiledSourceMap)).findEntry(frame.line - 1, frame.column - 1);
  if (!Number.isSafeInteger(entry?.originalLine) || !Number.isSafeInteger(entry?.originalColumn)) return null;
  const line = entry.originalLine + 1, column = entry.originalColumn + 1;
  return mapAuthoringSourceSpan(sourceMap, { source: path, startLine: line, startColumn: column, endLine: line, endColumn: column });
}
