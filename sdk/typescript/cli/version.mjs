import { EXIT, UsageError, cliIdentity, parseFlags, requireState, writeJson } from './common.mjs';
import { daemonVersionFinding, installedDaemon } from './daemon.mjs';

export const usage = `usage: circular version [--state <dir>] [--json]

Prints the CLI version and build commit. With --state, it also runs circular-daemon --version,
looking beside the launcher first and then on PATH. The running daemon is not queried.

circular --version prints the first line alone.
`;

export async function main(argv, io = process, launcher = process.argv[1]) {
  let options;
  try {
    options = parseFlags(argv, { values: { '--state': 'state' }, flags: { '--json': 'json' } });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    if (options.positional.length) throw new UsageError('version takes no positional arguments');
  } catch (error) {
    io.stderr.write(`circular version: ${error.message}\n${usage}`);
    return EXIT.USAGE;
  }
  const cli = await cliIdentity();
  try {
    if (options.state === undefined) {
      if (options.json) writeJson(io, { cli: cli.version, commit: cli.commit, installedDaemon: null, installedDaemonVersion: null });
      else io.stdout.write(`circular ${cli.version} (${cli.commit})\n`);
      return EXIT.OK;
    }
    const state = requireState(options);
    const daemon = installedDaemon(launcher);
    if (options.json) {
      writeJson(io, { state, cli: cli.version, commit: cli.commit, installedDaemon: daemon.program, installedDaemonVersion: daemon.version });
    } else {
      io.stdout.write(`circular ${cli.version} (${cli.commit})\n`
        + `${daemonVersionFinding(daemon.program, daemon.version).detail}${daemon.program ? ` (installed binary ${daemon.program})` : ''}\n`);
    }
    return EXIT.OK;
  } catch (error) {
    io.stderr.write(`circular version: ${error.message}\n`);
    return EXIT.FAILED;
  }
}
