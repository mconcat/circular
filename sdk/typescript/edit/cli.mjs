import path from 'node:path';
import { PROPOSAL, approveProgram, createEditSession, currentFile, dryRunProgram, rollbackProgram, sessionDirectory } from './workflow.mjs';
import { copyProgram } from './current.mjs';
import { diagnosticLine, loadProgram } from './program.mjs';
import { EXIT, UsageError, exitFor, failure, failureReport, parseFlags, requirePipeline, requireState, shellQuote } from '../cli/common.mjs';

export const usage = `usage: circular edit --state <dir> --pipeline <hex>
  circular edit --state <dir> --pipeline <hex> --session <dir> [--program <relative.ts>] (--dry-run | --approve)
  circular edit --state <dir> --pipeline <hex> --rollback <approval-*/current.ts> [--dry-run | --approve]

Open an edit session to read the current pipeline and write a program to change it.
--dry-run checks the saved program against the daemon's current state without recording an edit.
--approve applies the program through the installed host. Rollback runs the saved code again
using the current revision anchor. Actors added after that approval stay in place.
`;

const flags = {
  values: { '--state': 'state', '--pipeline': 'pipeline', '--session': 'session', '--program': 'program', '--rollback': 'rollback' },
  flags: { '--dry-run': 'dryRun', '--approve': 'approve' },
};

export function parseArguments(argv) {
  const { positional, ...options } = parseFlags(argv, flags);
  if (positional.length) throw new UsageError(`unknown argument: ${positional[0]}`);
  for (const [flag, key] of Object.entries(flags.values)) {
    if (options[key] === '') throw new UsageError(`${flag} requires a value`);
  }
  if (options.help) return options;
  requireState(options, { mustExist: false });
  requirePipeline(options);
  if (options.approve && options.dryRun) throw new UsageError('--approve and --dry-run are mutually exclusive');
  if (options.session && !options.approve && !options.dryRun) throw new UsageError('--session requires --dry-run or --approve');
  if (options.session && options.rollback) throw new UsageError('--session and --rollback are mutually exclusive');
  if (options.program && !options.session) throw new UsageError('--program requires --session');
  if ((options.dryRun || options.approve) && !options.session && !options.rollback) {
    throw new UsageError(`${options.dryRun ? '--dry-run' : '--approve'} requires --session or --rollback`);
  }
  return options;
}

export async function main(argv, io = process, dependencies = {}) {
  let options;
  try { options = parseArguments(argv); }
  catch (error) { io.stderr.write(`circular edit: ${error.code ? `${error.code}: ` : ''}${error.message}\n${usage}`); return EXIT.USAGE; }
  if (options.help) { io.stdout.write(usage); return EXIT.OK; }
  let directory, file, current, readOnly = false;
  try {
    if (options.session) {
      directory = sessionDirectory(options.state, options.session, '--session');
      current = currentFile(directory);
      file = path.resolve(directory, options.program ?? PROPOSAL);
    } else {
      const rollback = options.rollback ? rollbackProgram(options.state, options.rollback) : null;
      const created = await (dependencies.createEditSession ?? createEditSession)(options,
        { notice: line => io.stderr.write(`circular edit: ${line}\n`) });
      ({ directory, current } = created);
      readOnly = Boolean(created.readOnly);
      file = created.proposal;
      if (rollback) {
        const source = loadProgram(rollback);
        file = copyProgram(source, path.join(directory, 'rollback'), 'current.ts');
      }
    }
    if (options.dryRun) {
      const judged = await (dependencies.dryRunProgram ?? dryRunProgram)({ state: options.state, pipeline: options.pipeline, directory, file });
      io.stdout.write(`${JSON.stringify({ committed: false, session: directory, current, program: file })}\n`);
      io.stderr.write(`circular edit: the daemon accepted the program's ${judged.commands.length} command${judged.commands.length === 1 ? '' : 's'} for this dry run. It did not record an edit in the pipeline journal or compare the authoring revision.\n`);
      return EXIT.OK;
    }
    if (!options.approve) {
      const relative = path.relative(directory, file);
      const command = `circular edit --state ${shellQuote(options.state)} --pipeline ${shellQuote(options.pipeline)} --session ${shellQuote(directory)} --program ${shellQuote(relative)}`;
      io.stdout.write(`${JSON.stringify({ committed: false, session: directory, current, program: file, ...(readOnly ? { readOnly: true } : {}) })}\n`);
      if (readOnly) {
        io.stderr.write(`circular edit: reconstructed read-only recovery copy at ${shellQuote(current)} (retired pipelines cannot deploy edits).\n`);
      } else {
        io.stderr.write(`circular edit: ${options.rollback ? 'review' : 'write the change in'} ${shellQuote(relative)}. Check it with ${command} --dry-run, then apply it with ${command} --approve.\n`);
      }
      return EXIT.OK;
    }
    const result = await (dependencies.approveProgram ?? approveProgram)({ state: options.state, pipeline: options.pipeline, directory, file, approve: true });
    io.stdout.write(`${JSON.stringify({ ...result, session: directory, rollback: Boolean(options.rollback) })}\n`);
    if (result.advancedSinceOpen) {
      io.stderr.write(`circular edit: note: pipeline advanced from commit ${result.openedAtCommit} to ${result.appliedAtCommit} since this session opened; evaluated against commit ${result.appliedAtCommit}.\n`);
    }
    if (result.unchanged) {
      io.stderr.write('circular edit: program emitted 0 commands; nothing was committed to the pipeline journal.\n');
    }
    return EXIT.OK;
  } catch (error) {
    const report = { state: options.state, pipeline: options.pipeline, command: 'circular edit', argv };
    if (error.commitUnknown || error.code === 'ESTABLISHMENT_REJECTED' || (error.rejection && !error.commitAccepted)
      || (directory === undefined && exitFor(error) === EXIT.WAIT)) return failure(io, 'circular edit', error, report);
    const head = `circular edit: ${error.commitAccepted
      ? error.adoption ? 'commit accepted' : 'commit accepted, could not finish recording edit history'
      : 'refused'} — `;
    const code = error.code ?? (error.commitAccepted ? 'HISTORY_FINALIZATION_FAILED' : null);
    if (error.commitAccepted) io.stdout.write(`${JSON.stringify({ committed: true,
      code, current: error.current,
      previous: error.previous, program: error.program, session: directory,
      rollback: Boolean(options.rollback) })}\n`);
    const locate = source => source.startsWith('<') || !file ? source
      : path.relative(directory ?? process.cwd(), path.resolve(path.dirname(file), source));
    const diagnostics = error.diagnostics ?? error.circularDiagnostics;
    const lines = diagnostics?.length ? diagnostics.map(diagnostic => diagnosticLine(diagnostic, locate))
      : [code && !error.message.startsWith(`${code}:`) ? `${code}: ${error.message}` : error.message];
    const { next } = failureReport(error, report);
    io.stderr.write(lines.map(line => `${head}${line}\n`).join('') + (next ? `${next}\n` : ''));
    return exitFor(error);
  }
}
