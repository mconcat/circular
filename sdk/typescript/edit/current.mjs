/**
 * The program standing now: read from one authoring snapshot through a session, and written where a
 * reader keeps it. Both `circular edit` (workflow.mjs) and the in-graph agent's evaluator (evaluate.mjs)
 * read and write current through this module.
 */
import fs from 'node:fs';
import path from 'node:path';
import { generateProgram, generatorEnvironment } from '@circular/generator';
import { actorCatalog, authoringSnapshot } from '@circular/client';
import { refusalLine } from '../cli/common.mjs';

const { programFiles, scopedNameKey } = await import(new URL('./declaration-names.js', import.meta.resolve('@circular/generator')));
const { snapshotPorts } = await import(new URL('./snapshot-ports.js', import.meta.resolve('@circular/generator')));

export const emptySource = '// This read-only copy of the fold contains no commands.\nexport {};\n';

export function currentFileSource(source, cursor) {
  const origin = `Pipeline at journal commit ${cursor}, excluding later commits`;
  return `// ${origin}. When a program is applied, circular:current comes from the daemon at that time, independently of this copy.\n`
    + (typeof source === 'string' ? source : new TextDecoder().decode(source));
}

export async function daemonCatalog(session) {
  const catalog = await actorCatalog(session);
  if (catalog.status === 'rejected') throw refusalLine('actor.catalog', catalog.diagnostics[0], 'Query');
  return catalog.value.items;
}

export function acceptedSnapshot(snapshot) {
  if (snapshot.status === 'rejected') throw refusalLine(authoringSnapshot.name, snapshot.diagnostics[0], 'Query');
  if (snapshot.status === 'partial') {
    const { code, message } = snapshot.diagnostic;
    throw new Error(`authoring snapshot is incomplete: ${code}: ${message}`);
  }
  return snapshot.value;
}

/**
 * The program standing now in `scope` (the root unless named), generated from one authoring snapshot of
 * that scope with its descendants; nothing above it is read. Its reads are actor.catalog,
 * authoring-snapshot and authoring.actor-ports: the `circular edit` flow at the root and the in-graph
 * agent's evaluator (evaluate.mjs) in the scope that agent stands in call this same function.
 */
export async function snapshotFromSession(session, { explicitDefaults = false, scope = [] } = {}) {
  const catalog = await daemonCatalog(session);
  const result = await snapshotPorts(session, scope, 256);
  const snapshot = acceptedSnapshot(result);
  const ports = await result.readPorts();
  if (ports.status === 'rejected') throw refusalLine('authoring.actor-ports', ports.diagnostics[0], 'Query');
  if (ports.status === 'anchor-mismatch') throw new Error('authoring port facts do not match the snapshot revision');
  const { admissions, templates } = ports;
  const generated = generateProgram(snapshot.commands, {
    ...generatorEnvironment, specSet: snapshot.anchor.environment.specSet, catalog, admissions, templateAdmissions: templates, explicitDefaults,
  });
  if (generated.status !== 'complete') throw new Error(`Could not reconstruct the current pipeline: ${generated.diagnostics.map(d => `${d.message} ${d.args?.filter(Boolean).join(' ')}`).join('; ')}`);
  const { program } = generated.value;
  const actors = snapshot.commands.filter(command => command.kind === 'UpsertActor').length;
  return { program, cursor: snapshot.anchor.cursor, source: snapshot.commands.length ? new TextDecoder().decode(program.modules.get(program.entry)) : emptySource,
    actors, scope: snapshot.anchor.scope ?? [], daemon: 'connected',
    portFacts: actor => admissions.get(scopedNameKey(actor)) };
}

const write = (file, body) => fs.writeFileSync(file, body, { mode: 0o600, flag: 'wx' });

export function copyProgram(program, directory, entryName, origin = null) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  for (const [module, bytes] of programFiles(program, entryName)) {
    const destination = path.join(directory, module);
    fs.mkdirSync(path.dirname(destination), { recursive: true, mode: 0o700 });
    write(destination, origin ? currentFileSource(bytes, origin.cursor) : bytes);
  }
  return path.join(directory, entryName);
}

/**
 * Writes the program standing now where the session keeps it: current.ts, or current/ when it has
 * scope modules. It is a projection of the fold, so it is replaced after every commit and never
 * edited in place.
 */
export function replaceCurrent(directory, standing) {
  fs.rmSync(path.join(directory, 'current'), { recursive: true, force: true });
  fs.rmSync(path.join(directory, 'current.ts'), { force: true });
  if (!standing) return null;
  if (standing.program.modules.size > 1) return copyProgram(standing.program, path.join(directory, 'current'), 'main.ts', { cursor: standing.cursor });
  write(path.join(directory, 'current.ts'), currentFileSource(standing.source, standing.cursor));
  return path.join(directory, 'current.ts');
}

/**
 * Reads the program standing now in `scope` through `session` and writes it where `directory` keeps it.
 * A failed reconstruction leaves no current projection behind for a later reader to mistake for the fold.
 * The `circular edit` approval (the root) and the in-graph agent's evaluator (the scope that agent stands
 * in) write current through here.
 */
export async function writeCurrent(directory, session, scope = []) {
  let standing;
  try { standing = await snapshotFromSession(session, { scope }); }
  catch (error) {
    replaceCurrent(directory, null);
    error.code = 'CURRENT_RECONSTRUCTION_FAILED';
    throw error;
  }
  return { standing, file: replaceCurrent(directory, standing) };
}
