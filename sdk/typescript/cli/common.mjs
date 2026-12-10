import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CircularUInt } from '@circular/protocol';
import { Exit, RejectionReason } from '@circular/protocol/tables';
import { actorIdentityFromValue } from '@circular/protocol/establishment';

export const EXIT = Object.freeze({
  OK: Exit.find(row => row.name === 'None').tag,
  FAILED: Exit.find(row => row.name === 'Failed').tag,
  USAGE: Exit.find(row => row.name === 'FixRequest').tag,
  WAIT: Exit.find(row => row.name === 'Wait').tag,
});

/** No daemon answer and an unknown commit both mean wait; an answered refusal does not. */
export function exitFor(error) {
  if (error instanceof UsageError || error instanceof TargetError) return EXIT.USAGE;
  const connection = error?.code === 'CONNECT_FAILED' ? error.cause?.code : null;
  return error?.commitUnknown === true || ['ENOENT', 'ECONNREFUSED', 'ETIMEDOUT'].includes(connection)
    || ['SOCKET_MISSING', 'REQUEST_TIMED_OUT', 'QUERY_TIMED_OUT', 'SUBSCRIPTION_UNANSWERED', 'SESSION_CLOSED'].includes(error?.code)
    ? EXIT.WAIT : EXIT.FAILED;
}

export function failure(io, command, error, options = {}) {
  const report = failureReport(error, { ...options, command });
  if (options.json) writeJson(io, { error: report.error, ...(report.next && { next: report.next }) });
  else io.stderr.write(`${command}: ${report.text}\n${report.next ? report.next + '\n' : ''}`);
  return exitFor(error);
}

/** The wire partition selects the code. The original rejection remains available to JSON readers. */
export function refusalLine(request, body, partition) {
  const { code, message, at, hint } = body;
  const value = Number(code?.value ?? code);
  const reason = RejectionReason.find(row => row.codes[partition] === value)?.name;
  const rejection = { ...plain(body), code: value, ...(reason && { reason }) };
  const detail = typeof at?.code === 'string' && (at.slot === null || typeof at.slot === 'string')
    && Object.keys(at).length === 2
    ? at.code + (at.slot === null ? '' : ` at ${at.slot}`) : JSON.stringify(rejection.at);
  const text = `${message} (${request}: ${value}${reason ? ' ' + reason : ''}${at == null ? '' : '; ' + detail})`
    + (hint == null ? '' : `; ${hint}`);
  return Object.assign(new Error(text), { code, hint, at, rejection });
}

export function failureReport(error, { state, pipeline, command, argv } = {}) {
  const establishment = error?.code === 'ESTABLISHMENT_REJECTED';
  const observed = establishment ? refusalLine('Hello', error.cause, 'SessionMechanics') : error;
  const protocol = error?.diagnostics?.find(detail => detail.protocol?.code > 0)?.protocol;
  const rejection = observed?.rejection ?? (protocol && refusalLine('Edit', protocol, 'Declaration').rejection);
  let next = null;
  if (error?.code === 'SOCKET_MISSING' && state) next = `circular daemon start --state ${shellQuote(state)}`;
  else if (establishment && rejection.at?.code === 'session_policy.unresolved' && rejection.at.slot === 'target' && state) {
    next = `circular pipeline list --state ${shellQuote(state)}`;
  } else if (error instanceof UsageError && ['--session', '--rollback'].includes(error.argument) && state && pipeline) {
    next = `circular edit --state ${shellQuote(state)} --pipeline ${shellQuote(pipeline)}`;
  } else if (rejection?.reason === 'RevisionConflict' && argv) next = [command, ...argv.map(shellQuote)].join(' ');
  return { text: observed?.message ?? String(observed),
    error: rejection ?? { code: error?.code ?? error?.name, message: observed?.message ?? String(observed) }, next };
}

import { OWNER_LOCAL_SOCKET_NAME as SOCKET_NAME, OWNER_LOCAL_RESOURCE_CEILINGS as CEILINGS } from '@circular/client';
export { SOCKET_NAME, CEILINGS };

export const CLAIM_SUFFIX = '.owner-local.lock';

export const packageRoot = path.resolve(import.meta.dirname, '..');

export const shellQuote = value => `'${String(value).replaceAll("'", "'\\''")}'`;

export class UsageError extends Error {}
export class TargetError extends Error {}

export function parseFlags(argv, spec) {
  const options = { positional: [] };
  for (const name of Object.values(spec.flags ?? {})) options[name] = false;
  const seen = new Set();
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === '--help' || argument === '-h') { options.help = true; continue; }
    if (Object.hasOwn(spec.values ?? {}, argument)) {
      if (seen.has(argument)) throw new UsageError(`duplicate argument: ${argument}`);
      seen.add(argument);
      const value = argv[index + 1];
      index += 1;
      if (value === undefined || value.startsWith('-') || /[\x00-\x1f\x7f]/.test(value)) {
        throw new UsageError(`${argument} requires a value without control characters`);
      }
      options[spec.values[argument]] = value;
      continue;
    }
    if (Object.hasOwn(spec.flags ?? {}, argument)) {
      if (seen.has(argument)) throw new UsageError(`duplicate argument: ${argument}`);
      seen.add(argument);
      options[spec.flags[argument]] = true;
      continue;
    }
    if (argument.startsWith('-')) throw new UsageError(`unknown argument: ${argument}`);
    options.positional.push(argument);
  }
  return options;
}

export function requireState(options, { mustExist = true, home } = {}) {
  const state = options.state;
  if (!state || !path.isAbsolute(state)) throw new UsageError('--state requires an absolute path');
  if (!mustExist) return path.resolve(state);
  let canonical;
  try { canonical = fs.realpathSync(path.resolve(state)); }
  catch (error) { throw new TargetError(`--state ${state}: ${error.code === 'ENOENT' ? 'no such directory' : error.message}`); }
  const actualHome = fs.realpathSync(home ?? os.userInfo().homedir);
  if (!canonical.startsWith(`${actualHome}${path.sep}`)) throw new TargetError('--state must resolve to a subdirectory of your home');
  const stat = fs.lstatSync(canonical);
  const invalid = (detail, remedy) => Object.assign(new TargetError(`${detail}. ${remedy}`), { detail, remedy });
  if (!stat.isDirectory()) throw invalid(`${canonical} is not a directory`, 'Choose a directory for --state');
  if (stat.uid !== process.getuid()) throw invalid(`another user owns ${canonical}`, 'Choose a directory you own');
  const mode = stat.mode & 0o7777;
  if (mode !== 0o700) {
    throw invalid(`state directory mode is ${mode.toString(8).padStart(4, '0')} (expected 0700)`, `Run chmod 700 ${shellQuote(canonical)}`);
  }
  return canonical;
}

export const socketPath = state => path.join(state, SOCKET_NAME);
export const claimPath = state => path.join(state, SOCKET_NAME + CLAIM_SUFFIX);

export function siblingProgram(name, launcher = process.argv[1]) {
  const here = path.dirname(path.resolve(launcher ?? packageRoot));
  const sibling = path.join(here, name);
  if (fs.existsSync(sibling)) return { path: sibling, source: 'sibling' };
  for (const directory of (process.env.PATH ?? '').split(path.delimiter)) {
    const candidate = path.resolve(directory || '.', name);
    try {
      fs.accessSync(candidate, fs.constants.X_OK);
      if (fs.statSync(candidate).isFile()) return { path: fs.realpathSync(candidate), source: 'path' };
    } catch {   }
  }
  return { path: null, source: 'absent' };
}

export function programRemedy(name) {
  return name === 'circular'
    ? 'run scripts/install.sh (QUICKSTART §1) or, from a source checkout, run node sdk/typescript/circular.mjs (QUICKSTART §1, lane B)'
    : `run scripts/install.sh (QUICKSTART §1). From a source checkout, add the directory containing ${name} (target/debug) to PATH or start the daemon manually (QUICKSTART §3)`;
}

export function programAbsent(name, launcher = process.argv[1]) {
  const here = path.dirname(path.resolve(launcher ?? packageRoot));
  return `install.program.${name}: could not find ${name} in ${here} or on PATH. ${programRemedy(name)}`;
}

export async function cliIdentity() {
  const manifest = JSON.parse(fs.readFileSync(path.join(packageRoot, 'package.json'), 'utf8'));
  try {
    const info = JSON.parse(fs.readFileSync(path.join(packageRoot, 'build-info.json'), 'utf8'));
    return { version: manifest.version, commit: info.commit + (info.dirty ? '-dirty' : '') };
  } catch {
    const { gitDescription } = await import('../scripts/write-build-info.mjs');
    const described = gitDescription(fileURLToPath(new URL('.', import.meta.url)));
    return { version: manifest.version, commit: described === null ? 'unknown' : described.sha + (described.dirty ? '-dirty' : '') };
  }
}

export const writeJson = (io, value) => io.stdout.write(`${JSON.stringify(value)}\n`);

/** A textual ProjectId is 32 bytes in lowercase hex. */
export function requirePipeline(options) {
  if (typeof options.pipeline !== 'string' || !/^[0-9a-f]{64}$/.test(options.pipeline)) {
    throw new UsageError('--pipeline needs a 64-digit lowercase hex ProjectId from circular pipeline list --state <dir>');
  }
  return options.pipeline;
}
export const cleanlyRetired = root => (root.execution === 'retiring' || root.execution === 'retired')
  && root.failure_detail?.code === 'pipeline.retired';
export const pauseWord = root => (root.pause == null ? null : `pause force=${root.pause.force}`);
/**
 * A root's execution, lifecycle and pause, each value after its label, as doctor's pipeline.root row,
 * circular pipeline list and circular daemon status print them. Each caller joins them with its own
 * column spacing.
 */
export const rootStateWords = root => [`execution ${root.execution}`, `lifecycle ${root.lifecycle ?? 'none'}`,
  ...(pauseWord(root) === null ? [] : [pauseWord(root)]),
  ...(root.unstood?.length ? [`actors not standing: ${root.unstood.map(actorPath).join(', ')}`] : [])];
/** A JSON replacer for a value inside a CLI line: a bigint as `<n>n`, bytes as their numbers. */
export const lineJson = (_key, value) => typeof value === 'bigint' ? `${value}n`
  : value instanceof Uint8Array ? [...value] : value;
/**
 * A scope as a CLI line spells it in front of a local name: each segment by its name and `/`, a segment
 * without a name by its JSON. commit-delta.mjs spells endpoints and rows with it.
 */
export const scopePath = scope => (scope ?? []).map(segment => segment.name ?? JSON.stringify(segment, lineJson))
  .map(name => `${name}/`).join('');
const actorPath = actor => {
  const { scope, local } = actorIdentityFromValue({ ...actor,
    scope: actor.scope.map(([tag, ...rest]) => [BigInt(tag), ...rest]) });
  return `${scopePath(scope)}${local}`;
};
export function pipelineTarget(pipeline) {
  return { kind: 'Pipeline', project: new Uint8Array(Buffer.from(requirePipeline({ pipeline }), 'hex')) };
}

export function plain(value) {
  if (typeof value === 'bigint') return value.toString();
  if (value instanceof Uint8Array) return Buffer.from(value).toString('hex');
  if (value instanceof Error) return plain({
    ...value, message: value.message,
    ...(value.cause === undefined ? {} : { cause: value.cause }),
  });
  if (Array.isArray(value)) return value.map(plain);
  if (value && typeof value === 'object') {
    if (value instanceof CircularUInt) return value.value.toString();
    return Object.fromEntries(Object.entries(value).map(([key, inner]) => [key, plain(inner)]));
  }
  return value;
}
