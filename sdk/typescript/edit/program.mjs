/** Program files and diagnostics shared by the CLI and the private edit evaluator. */
import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';

export function loadProgram(file, root = path.dirname(file), directory = undefined) {
  root = fs.realpathSync(root);
  const moduleRoot = directory === undefined ? path.dirname(fs.realpathSync(file)) : fs.realpathSync(directory);
  const modules = new Map();
  function visit(file, entry = false) {
    const actual = fs.realpathSync(file);
    if (!actual.startsWith(root + path.sep) || !actual.endsWith('.ts')) {
      throw new Error(`SDK program modules must be TypeScript files inside the session: ${file}`);
    }
    if (!actual.startsWith(moduleRoot + path.sep)) throw new Error(`SDK program modules must stay inside the session program directory: ${file}`);
    const at = entry ? path.join(moduleRoot, path.basename(actual)) : actual;
    const name = path.relative(moduleRoot, at).split(path.sep).join('/');
    if (modules.has(name)) return name;
    const bytes = fs.readFileSync(actual);
    modules.set(name, bytes);
    for (const imported of ts.preProcessFile(bytes.toString('utf8'), true, true).importedFiles) {
      if (!imported.fileName.startsWith('.')) continue;
      const target = path.resolve(path.dirname(at), imported.fileName);
      visit(path.extname(target) ? target : target + '.ts');
    }
    return name;
  }
  const entry = visit(file, true);
  function collect(directory) {
    if (!fs.existsSync(directory)) return;
    if (!fs.realpathSync(directory).startsWith(moduleRoot + path.sep)) throw new Error(`bundle directory must stay inside the session: ${directory}`);
    for (const item of fs.readdirSync(directory, { withFileTypes: true })) {
      const target = path.join(directory, item.name);
      if (item.isDirectory()) collect(target);
      else if (item.name.endsWith('.ts')) visit(target);
      else if (item.isSymbolicLink()) throw new Error(`a symlink under scopes/ must have a .ts filename: ${target}`);
    }
  }
  collect(path.join(moduleRoot, 'scopes'));
  return { entry, modules };
}

/**
 * One line for one diagnostic: its message and arguments, the daemon's own message and numeric code,
 * its source or module location when present, and the daemon's hint.
 */
function formatDiagnosticArg(arg) {
  if (Array.isArray(arg) && arg.length > 0 && arg.every(seg => Array.isArray(seg) && seg.length === 2
    && (((seg[0] === 1n || seg[0] === 1) && typeof seg[1] === 'string')
      || ((seg[0] === 2n || seg[0] === 2) && (typeof seg[1] === 'bigint' || typeof seg[1] === 'number'))))) {
    return arg.map(([tag, val], idx) => (tag === 1n || tag === 1)
      ? (idx === 0 ? val : `.${val}`)
      : `[${val}]`).join('');
  }
  return String(arg);
}

export function diagnosticLine(diagnostic, locate = source => source) {
  const span = diagnostic.primary?.kind === 'Source' ? diagnostic.primary.span : null;
  const location = span ? ` at ${locate(span.source)}:${span.startLine}:${span.startColumn}`
    : diagnostic.primary?.kind === 'Bundle' ? ` in ${locate(diagnostic.primary.module)}` : '';
  const args = (diagnostic.args?.filter(arg => arg !== null && arg !== undefined) ?? []).map(formatDiagnosticArg);
  const daemon = diagnostic.protocol?.message && diagnostic.protocol.message !== diagnostic.message
    ? `: ${diagnostic.protocol.message}` : '';
  return `${diagnostic.message}${args.length ? ': ' + args.join('; ') : ''}${daemon}`
    + `${typeof diagnostic.code === 'number' && diagnostic.code !== 0 ? ` (code ${diagnostic.code})` : ''}`
    + location
    + `${typeof diagnostic.protocol?.hint === 'string' ? ` (hint: ${diagnostic.protocol.hint})` : ''}`;
}

/** A refusal carries its diagnostics, not only their text, so a reporter can still say where. */
export function refusal(diagnostics) {
  const error = new Error(diagnostics.map(diagnostic => diagnosticLine(diagnostic)).join('; '));
  error.diagnostics = diagnostics;
  return error;
}

