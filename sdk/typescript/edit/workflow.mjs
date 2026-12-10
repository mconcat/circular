/** Open an edit session from the daemon fold and judge or apply its SDK program. */
import fs from 'node:fs';
import path from 'node:path';
import { executeProgram, judgeProgram, openAuthoringSession } from './execution.mjs';
import { diagnosticLine, loadProgram, refusal } from './program.mjs';
import { acceptedSnapshot, copyProgram, replaceCurrent, snapshotFromSession, writeCurrent } from './current.mjs';
import { commitsAfter, cutOf, deltaSummary, openCommits } from '../cli/commit-delta.mjs';
import { pipelineTarget, requireState, UsageError } from '../cli/common.mjs';
import { siteOf, standingRow, withSession } from '../cli/session.mjs';

export const EDIT_DIRECTORY = 'edit';

const write = (file, body) => fs.writeFileSync(file, body, { mode: 0o600, flag: 'wx' });

export function currentFile(directory) {
  for (const relative of ['current.ts', 'current/main.ts']) {
    if (fs.existsSync(path.join(directory, relative))) return path.join(directory, relative);
  }
  throw Object.assign(new Error('The current recovery copy is missing. Open a new session to regenerate it from the daemon.'),
    { code: 'CURRENT_RECOVERY_ABSENT' });
}

function readOpenedCursor(directory) {
  try {
    const header = fs.readFileSync(currentFile(directory), 'utf8').slice(0, 160);
    const match = /^\/\/ Pipeline at journal commit (\d+),/.exec(header);
    return match ? BigInt(match[1]) : null;
  } catch {
    return null;
  }
}

/** The file an edit session writes its change in, and the program `--session` applies when `--program` is absent. */
export const PROPOSAL = 'proposal.ts';

function startingProposal(currentName, isEmpty = false) {
  return `// Write only the changes you intend. Anything you leave out stays as it is.\n`
    + `// ${currentName} is a read-only copy of the current pipeline. It is regenerated after each approval.\n`
    + (isEmpty
      ? `// This pipeline is currently empty. Import actor constructors from "@circular/core", for example:\n`
        + `//   import { tap, timer } from "@circular/core";\n`
        + `//   export const tick = timer({ every: 5000n });\n`
        + `//   export const out = tick.tap();\n`
      : `// Import existing actors from "circular:current" (and new constructors from "@circular/core"), for example:\n`
        + `//   import { name } from "circular:current";\n`);
}

function privateDirectory(directory) {
  try { fs.mkdirSync(directory, { mode: 0o700 }); }
  catch (error) { if (error.code !== 'EEXIST') throw error; }
  const stat = fs.lstatSync(directory);
  if (!stat.isDirectory() || stat.isSymbolicLink() || stat.uid !== process.getuid() || (stat.mode & 0o7777) !== 0o700) {
    throw new Error(`unsafe edit session directory: ${directory}`);
  }
}

async function readCurrent(state, pipeline, notice = () => {}) {
  const target = pipelineTarget(pipeline);
  const row = await withSession(state, daemon => standingRow(
    daemon,
    rows => rows.findLast(item => siteOf(item) === pipeline) ?? null,
    () => notice(`waiting to see whether pipeline ${pipeline} reaches the standing state`),
  ), { target: { kind: 'Daemon' } });
  const readOnly = row?.execution === 'retired' || row?.execution === 'retiring';
  if (readOnly) {
    notice(`note: pipeline ${pipeline} is ${row.execution} (read-only; edits cannot be deployed)`);
  }
  const standing = await withSession(state, snapshotFromSession, { target });
  return { ...standing, readOnly };
}

function assertWritableSession(session, pipeline) {
  const roles = session?.established?.roles;
  if (Array.isArray(roles) && !roles.some(role => Array.isArray(role) && role[0] === 2n)) {
    throw Object.assign(
      new Error(`pipeline ${pipeline ?? ''} is retired and read-only; edits cannot be deployed (code 38)`.replace(/\s+/g, ' ')),
      { code: 38 },
    );
  }
}

export async function createEditSession({ state, pipeline }, dependencies = {}) {
  state = requireState({ state });
  const standing = await (dependencies.readCurrent ?? readCurrent)(state, pipeline, dependencies.notice);
  const parent = path.join(state, EDIT_DIRECTORY);
  privateDirectory(parent);
  const stamp = (dependencies.now?.() ?? new Date()).toISOString().replaceAll(':', '-');
  let directory = path.join(parent, stamp);
  for (let collision = 1; ; collision++) {
    try { fs.mkdirSync(directory, { mode: 0o700 }); break; }
    catch (error) {
      if (error.code !== 'EEXIST') throw error;
      directory = path.join(parent, `${stamp}-${collision}`);
    }
  }
  const current = replaceCurrent(directory, standing);
  const proposal = path.join(directory, PROPOSAL);
  const isEmpty = standing.actors === 0;
  write(proposal, startingProposal(path.relative(directory, current), isEmpty));
  return { directory, current, proposal, ...(standing.readOnly ? { readOnly: true } : {}) };
}

export function sessionDirectory(state, directory, argument) {
  const root = path.join(requireState({ state }), EDIT_DIRECTORY) + path.sep;
  const actual = fs.realpathSync(directory);
  if (!actual.startsWith(root)) {
    if (!argument) throw new Error(`--session must be inside ${root}`);
    const operand = argument === '--rollback' ? 'a file' : 'a directory';
    throw Object.assign(new UsageError(`${argument} must name ${operand} inside ${root}`), { argument });
  }
  const stat = fs.statSync(actual);
  if (!stat.isDirectory() || stat.uid !== process.getuid() || (stat.mode & 0o777) !== 0o700) {
    const message = 'the session directory must belong to the current user and have mode 0700';
    if (!argument) throw new Error(message);
    throw Object.assign(new UsageError(`${argument}: ${message}`), { argument });
  }
  return actual;
}

export function rollbackProgram(state, file) {
  const actual = fs.realpathSync(file);
  const directory = sessionDirectory(state, path.dirname(actual), '--rollback');
  if (path.basename(actual) !== 'current.ts' || !fs.existsSync(path.join(directory, 'committed.txt'))) {
    throw new Error('--rollback requires the preserved current.ts from a committed approval');
  }
  return actual;
}

/**
 * Judges a saved program the way its approval would, without recording it in the pipeline journal. The
 * program runs through the installed host as it does for --approve, at a fresh authoring snapshot, and
 * its commands go to the daemon's `authoring.edit-admission` query instead of an edit. A refusal throws
 * with the diagnostics an approval would have got. This writes no file.
 */
export async function dryRunProgram({ state, pipeline, directory, file }, dependencies = {}) {
  directory = sessionDirectory(state, directory);
  const program = loadProgram(file, directory);
  const session = await (dependencies.openSession ?? openAuthoringSession)(state, pipeline);
  try {
    assertWritableSession(session, pipeline);
    const result = await judgeProgram(session, program, await session.authoringSnapshot([], 256));
    if (result.status !== 'admitted') throw refusal(result.diagnostics);
    return result;
  } finally {
    await session.goodbye().catch(() => session.close());
  }
}

export async function approveProgram({ state, pipeline, directory, file, approve, ifUnauthored, prepare }, dependencies = {}) {
  if (approve !== true) throw new Error('deployment requires --approve');
  function readProgram() {
    directory = sessionDirectory(state, directory);
    return loadProgram(file, directory);
  }
  let program = prepare ? undefined : readProgram();
  const open = dependencies.openSession ?? openAuthoringSession;
  const sessions = [];
  const reopen = async () => {
    const opened = await open(state, pipeline);
    sessions.push(opened);
    return opened;
  };
  let session = await reopen();
  let committed = false, history, rollback, submitted, standingFile;
  try {
    assertWritableSession(session, pipeline);
    const snapshot = await session.authoringSnapshot([], 256);
    const accepted = acceptedSnapshot(snapshot);
    if (ifUnauthored && accepted.anchor.authoringRevision.kind === 'At') {
      return { committed: false, authoringRevision: 'At' };
    }
    const openedCursor = !prepare && directory ? readOpenedCursor(directory) : null;
    const currentCursor = accepted.anchor.cursor;
    const advancedSinceOpen = openedCursor !== null && typeof currentCursor === 'bigint' && currentCursor !== openedCursor;
    const advanceNote = advancedSinceOpen
      ? { advancedSinceOpen: true, openedAtCommit: String(openedCursor), appliedAtCommit: String(currentCursor) }
      : {};
    if (prepare) {
      ({ directory, file } = await prepare());
      program = readProgram();
    }
    const written = path.dirname(fs.realpathSync(file)) === directory
      ? [...program.modules.keys()].map(module => path.join(directory, module)) : [];
    let commits = await openCommits(session, cutOf(snapshot));
    const current = await snapshotFromSession({
      authoringSnapshot: async () => snapshot,
      exchange: (...args) => session.exchange(...args),
    }, { explicitDefaults: true });
    history = fs.mkdtempSync(path.join(directory, 'approval-'));
    rollback = copyProgram(current.program, history, 'current.ts', { cursor: current.cursor });
    submitted = copyProgram(program, path.join(history, 'submitted'), program.entry);
    const result = await (dependencies.executeProgram ?? executeProgram)(session, program, snapshot, { openSession: reopen, skipEmpty: true });
    if (result.status === 'unchanged') {
      commits.feed?.release();
      fs.rmSync(history, { recursive: true, force: true });
      history = undefined;
      return { committed: false, unchanged: true, current: currentFile(directory), program: file, ...advanceNote };
    }
    if (result.status === 'unknown') {
      const code = 'EDIT_LOST_UNKNOWN';
      throw Object.assign(new Error(`${code}: ${result.diagnostics.map(d => diagnosticLine(d)).join('; ')}`),
        { code, commitUnknown: true, commitId: result.commitId });
    }
    if (result.status !== 'committed') throw refusal(result.diagnostics);
    committed = true;
    if (result.session !== undefined && result.session !== session) {
      commits.feed?.release();
      session = result.session;
      commits = await openCommits(session, cutOf(snapshot));
    }
    write(path.join(history, 'committed.txt'), 'The approved SDK program was committed. current.ts contains the recovery copy from before the program ran.\n');
    const adopted = result.adoption.status === 'adopted';
    if (adopted) for (const module of written) fs.rmSync(module, { force: true });
    const { standing, file: nextCurrentFile } = await writeCurrent(directory, session);
    standingFile = nextCurrentFile;
    const proposal = path.join(directory, PROPOSAL);
    if (adopted && written.length > 0 && path.join(directory, program.entry) === proposal) {
      write(proposal, startingProposal(path.relative(directory, standingFile)));
    }
    const delta = deltaSummary(await commitsAfter(session, commits, { sent: result.commit }),
      { before: current.portFacts, after: standing.portFacts });
    if (result.adoption.status !== 'adopted') {
      throw Object.assign(new Error(`commit accepted; adoption ${result.adoption.status} (code ${result.adoption.code})`),
        { code: result.adoption.code, adoption: result.adoption });
    }
    return { committed: true, current: standingFile, previous: rollback, program: submitted, delta, ...advanceNote };
  } catch (error) {
    error.commitAccepted = committed;
    if (committed) {
      error.current = standingFile ?? null;
      error.previous = rollback;
      error.program = submitted;
    } else if (history !== undefined && !error.commitUnknown) {
      fs.rmSync(history, { recursive: true, force: true });
    }
    throw error;
  } finally {
    await Promise.all(sessions.map(opened => opened.goodbye().catch(() => opened.close())));
  }
}
