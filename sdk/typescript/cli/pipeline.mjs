/** The daemon publishes roots; the user chooses one for subsequent root commands. */
import {
  EXIT, UsageError, failure, refusalLine, parseFlags, pipelineTarget, requirePipeline, requireState, rootStateWords, shellQuote, writeJson,
} from './common.mjs';
import { plain, query, withSession } from './session.mjs';
export const usage = `usage: circular pipeline list --state <dir> [--json]
       circular pipeline create --state <dir> [--json]
       circular pipeline rename --state <dir> --pipeline <hex> (<name> | --clear) [--json]
       circular pipeline retire --state <dir> --pipeline <hex> [--json]
       circular pipeline pause --state <dir> --pipeline <hex> [--force] [--json]
       circular pipeline resume --state <dir> --pipeline <hex> [--json]

list    shows the ProjectId, execution, lifecycle, pause, failure and name of each pipeline on
        this daemon. Pause appears as pause force=false and Force Pause as pause force=true.
        If the daemon cannot read a site's identity, the list shows site <name> and the failure.
        Names appear last, in double quotes, and may repeat.
create  sends one CreatePipeline command and prints the new pipeline's ProjectId.
rename  sends one RenamePipeline command: <name> becomes the pipeline's name, and --clear
        leaves it with no name.
retire  sends one RetirePipeline command. A retired pipeline cannot run again, but its records
        remain readable. Its status is retiring while the pipeline shuts down and
        retired when shutdown finishes.
pause   sends one Pause lifecycle interruption to the pipeline (--force sends Force Pause).
resume  sends one Resume lifecycle command to clear a manual pause on the pipeline.
`;
const ROLES = [1n, 4n];
const ROOT_WRITER_ROLES = [1n, [2n, []]];
const ACTIONS = ['list', 'create', 'rename', 'retire', 'pause', 'resume'];
const PIPELINE_ACTIONS = ['rename', 'retire', 'pause', 'resume'];
const hexOf = root => root.project ?? root.site;
const readRoots = async (session, { pipelineRoots, pipelineRootsPageFromValue }) =>
  plain(pipelineRootsPageFromValue(await query(session, pipelineRoots.name)).items);

export async function main(argv, io = process) {
  let options;
  try {
    options = parseFlags(argv, {
      values: { '--state': 'state', '--pipeline': 'pipeline' },
      flags: { '--json': 'json', '--clear': 'clear', '--force': 'force' },
    });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    const [action] = options.positional;
    if (!ACTIONS.includes(action)) throw new UsageError('pipeline takes list, create, rename, retire, pause or resume');
    const operands = action === 'rename' && !options.clear ? 2 : 1;
    if (options.positional.length !== operands) {
      throw new UsageError(action === 'rename' ? 'pipeline rename takes one <name> or --clear' : `pipeline ${action} takes no operand`);
    }
    if (action === 'rename' && !options.clear && options.positional[1].trim() === '') {
      throw new UsageError('pipeline rename requires a non-empty <name>, or use --clear');
    }
    if (options.clear && action !== 'rename') throw new UsageError('--clear is only valid with pipeline rename');
    if (options.force && action !== 'pause') throw new UsageError('--force is only valid with pipeline pause');
    if (options.pipeline !== undefined && !PIPELINE_ACTIONS.includes(action)) {
      throw new UsageError(`pipeline ${action} does not accept --pipeline`);
    }
    if (PIPELINE_ACTIONS.includes(action)) requirePipeline(options);
    const state = requireState(options);
    const client = await import('@circular/client');
    if (action === 'create') return await create(state, options, io, client);
    if (action === 'rename' || action === 'retire') return await transition(action, state, options, io, client, argv);
    if (action === 'pause' || action === 'resume') return await lifecycle(action, state, options, io);
    const roots = await withSession(state, session => readRoots(session, client), { target: { kind: 'Daemon' } });
    if (options.json) writeJson(io, { state, roots });
    else for (const root of roots) io.stdout.write(`${rootLine(root)}\n`);
    return EXIT.OK;
  } catch (error) {
    if (error instanceof UsageError) { io.stderr.write(`circular pipeline: ${error.message}\n${usage}`); return EXIT.USAGE; }
    return failure(io, 'circular pipeline', error, { ...options, argv });
  }
}

/**
 * One list row on one line. The first word is the ProjectId (or `site <name>`), which scripts read;
 * the name goes last, in double quotes, because it may hold spaces.
 */
const rootLine = root => `${root.project ?? `site ${root.site}`}  ${rootStateWords(root).join('  ')}`
  + (root.failure === null ? '' : `  ${root.failure}: ${root.failure_detail.code}`)
  + (root.name === null ? '' : `  ${JSON.stringify(root.name)}`);

/**
 * RenamePipeline and RetirePipeline on a session of that pipeline with its root Writer. Neither is
 * idempotent in what it records, so a lost answer is never answered by sending again: a new session
 * reads that pipeline's row, which says whether the name or the retirement stands. A refusal reads
 * the row too: a session opened after a retirement holds Reader only and is refused with 8.
 */
async function transition(action, state, options, io, client, argv) {
  const pipeline = requirePipeline(options);
  const name = action === 'rename' ? (options.clear ? null : options.positional[1]) : undefined;
  const verb = action === 'rename' ? 'RenamePipeline' : 'RetirePipeline';
  const check = `circular pipeline list --state ${shellQuote(state)}`;
  const reread = async () => {
    const rows = await withSession(state, session => readRoots(session, client), { target: { kind: 'Daemon' } })
      .catch(() => null);
    const row = rows?.find(root => root.project === pipeline) ?? null;
    io.stderr.write(row === null
      ? `circular pipeline: could not read the entry for ${pipeline}. Check with ${check}\n`
      : `circular pipeline: current entry: ${rootLine(row)}\n`);
  };
  let result, established = false;
  try {
    result = await withSession(state, session => {
      established = true;
      return action === 'rename'
        ? client.renamePipeline(session, name)
        : client.retirePipeline(session);
    }, { roles: ROOT_WRITER_ROLES, target: pipelineTarget(pipeline) });
  } catch (error) {
    if (!established) throw error;
    io.stderr.write(`circular pipeline: could not read the reply to ${verb}: ${error.message}\n`);
    await reread();
    io.stderr.write(`circular pipeline: wait until the pipeline list confirms the result before sending ${verb} again\n`);
    return EXIT.WAIT;
  }
  if (result[0] !== 1n) {
    const refusal = refusalLine(verb, result[1], 'LedgerTransition');
    const status = failure(io, 'circular pipeline', refusal, { ...options, argv });
    await reread();
    return status;
  }
  const at = plain(result[1].at);
  if (options.json) writeJson(io, { state, project: pipeline, at, ...(action === 'rename' ? { name } : {}) });
  else io.stdout.write(action === 'rename'
    ? `${pipeline}  ${name === null ? 'no name' : JSON.stringify(name)}\n`
    : `${pipeline}  retirement recorded; its row is retiring until its execution is reclaimed\n`);
  return EXIT.OK;
}

/**
 * CreatePipeline is not idempotent: calling it again makes another pipeline. So a lost or
 * unreadable answer is never answered by calling again. The list read before the send, compared
 * with the list read on a new session after the throw, names the rows that may be this call's.
 */
async function create(state, options, io, client) {
  const check = `circular pipeline list --state ${shellQuote(state)}`;
  let before = null;
  let result;
  try {
    result = await withSession(state, async session => {
      before = await readRoots(session, client);
      return client.createPipeline(session);
    }, { roles: ROLES, target: { kind: 'Daemon' } });
  } catch (error) {
    if (before === null) throw error;
    io.stderr.write(`circular pipeline: could not read the reply to CreatePipeline: ${error.message}\n`);
    const after = await withSession(state, session => readRoots(session, client), { target: { kind: 'Daemon' } })
      .catch(() => null);
    if (after === null) io.stderr.write('circular pipeline: the pipeline list could not be read again\n');
    else {
      const known = new Set(before.map(hexOf));
      const fresh = after.map(hexOf).filter(hex => !known.has(hex));
      if (fresh.length === 0) io.stderr.write('circular pipeline: no new pipeline is listed yet\n');
      for (const hex of fresh) io.stderr.write(`circular pipeline: this command may have created pipeline ${hex}\n`);
    }
    io.stderr.write(`circular pipeline: use ${check} to confirm the outcome before trying to create the pipeline again\n`);
    return EXIT.WAIT;
  }
  if (!Array.isArray(result)) {
    io.stderr.write(`circular pipeline: creation outcome unknown (${result.code}): site ${result.site}\n`
      + `circular pipeline: ${result.message}\n`
      + `circular pipeline: run ${check} and look for the entry named ${result.site} to see the result\n`);
    return EXIT.WAIT;
  }
  if (result[0] !== 1n) {
    throw refusalLine('CreatePipeline', result[1], 'LedgerTransition');
  }
  const project = Buffer.from(result[1].project).toString('hex');
  if (options.json) writeJson(io, { state, project, at: plain(result[1].at) });
  else io.stdout.write(`${project}\n`);
  return EXIT.OK;
}

async function lifecycle(action, state, options, io) {
  const pipeline = requirePipeline(options);
  const verb = action === 'pause' ? 'Pause' : 'Resume';
  const request = action === 'pause' ? { mode: options.force ? 'ForcePause' : 'Pause' } : {};
  const { lifecycleResultFromValue } = await import('@circular/protocol');
  const answer = await withSession(state, session => session.exchange('Lifecycle', verb, request),
    { roles: ROLES, target: pipelineTarget(pipeline) });
  const result = lifecycleResultFromValue(answer.payload);
  if (result.status !== 'accepted') {
    throw refusalLine(verb, result.diagnostics[0], 'Lifecycle');
  }
  const force = Boolean(options.force);
  if (options.json) {
    writeJson(io, { state, project: pipeline, status: result.value.kind, ...(action === 'pause' ? { force } : {}) });
  } else {
    io.stdout.write(action === 'pause'
      ? `${pipeline}  pause force=${force}\n`
      : `${pipeline}  resumed\n`);
  }
  return EXIT.OK;
}
