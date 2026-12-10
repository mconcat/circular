import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { EXIT, TargetError, UsageError, claimPath, cleanlyRetired, cliIdentity, failure, failureReport, parseFlags, programAbsent, requireState, rootStateWords, shellQuote, siblingProgram, socketPath, writeJson } from './common.mjs';
import { connect, plain, query, socketPresent, withSession } from './session.mjs';

export const DAEMON_PROGRAM = 'circular-daemon';

export const usage = `usage: circular daemon start --state <dir> [--json]
       circular daemon stop --state <dir> [--json]
       circular daemon restart --state <dir> [--json]
       circular daemon status --state <dir> [--json]
       circular daemon logs --state <dir> [--follow] [--lines <n>]
       circular daemon install --state <dir>
       circular daemon uninstall --state <dir>

start   launches ${DAEMON_PROGRAM} in the background for this state directory and appends stdout
        and stderr to the operating log below. If the daemon already responds, start reports it
        and leaves it running. Otherwise, start waits for a socket response or for the process
        to exit, with no startup time limit. On failure it shows the last lines of the log if
        available.
stop    sends SIGTERM to the process holding the state directory's claim file and waits for it
        to exit. If it is still running when the wait ends, stop reports that. To pause a
        pipeline, use Pause.
restart is stop followed by start.
status  reports running if a process holds the claim and answering if the daemon responds to
        both daemon.health and pipeline.roots.
logs    shows the end of the daemon's operating log. Use the arrival queries to read recorded
        arrivals from the journal.
install writes the per-user LaunchAgent that starts circular-daemon for the specified state
        directory. uninstall removes it. Both commands leave processes and state data alone and
        return the registration exit code (0 for success, 2 for an invalid request, 3 to fix or
        create the directory).

The desktop app and this command use the same log for this state directory, at
~/Library/Logs/Circular/direct/<digest>.log.
`;

const ACTIONS = ['start', 'stop', 'restart', 'status', 'logs', 'install', 'uninstall'];

export function operatingLogPath(state, home = os.userInfo().homedir) {
  const digest = createHash('sha256').update(Buffer.from(state, 'utf8')).digest('hex').slice(0, 16);
  return path.join(home, 'Library', 'Logs', 'Circular', 'direct', `${digest}.log`);
}

export function rootDiagnosticsPath(state, pipeline) {
  return path.join(state, 'pipelines', pipeline, 'diagnostics.log');
}

const lookupFailed = message => Object.assign(new Error(`daemon.process: ${message}`), { code: 'daemon.process' });
const processEnded = error => error?.code === 'ENOENT' || error?.code === 'ESRCH';
const why = error => error?.code ?? error?.message;

const processHost = () => ({ platform: os.platform(), spawnSync, readFileSync: fs.readFileSync, readdirSync: fs.readdirSync, statSync: fs.statSync });

const HOLDER_LOOKUP = {
  linux(claim, host) {
    let target;
    try { target = host.statSync(claim, { bigint: true }); }
    catch (error) { if (error?.code === 'ENOENT') return []; throw error; }
    let table;
    try { table = host.readFileSync('/proc/locks', 'utf8'); }
    catch (error) { throw lookupFailed(`could not read /proc/locks: ${why(error)}`); }
    const candidates = new Set();
    for (const line of table.split('\n')) {
      const fields = line.trim().split(/\s+/);
      if (fields[1] !== 'FLOCK') continue;
      const [, , , access, pid, where] = fields;
      const inode = /^[0-9a-f]+:[0-9a-f]+:(\d+)$/.exec(where ?? '')?.[1];
      if (inode === undefined) throw lookupFailed(`unexpected /proc/locks line: ${line.trim()}`);
      if (access !== 'WRITE' || BigInt(inode) !== target.ino) continue;
      if (!/^[1-9]\d*$/.test(pid) || !Number.isSafeInteger(Number(pid)))
        throw lookupFailed(`invalid PID in /proc/locks for ${claim}: ${line.trim()}`);
      candidates.add(Number(pid));
    }
    return [...candidates].filter(pid => opensClaim(pid, target, host));
  },
  darwin(claim, host) {
    const result = host.spawnSync('/usr/sbin/lsof', ['-t', '--', claim], { encoding: 'utf8', timeout: 5000 });
    if (result.error) throw result.error;
    const output = result.stdout?.trim();
    if (result.status === 1 && output === '' && !result.stderr?.trim() && !result.signal) return [];
    const pids = typeof output === 'string' ? output.split('\n').map(line => Number(line.trim())) : [];
    if (result.status !== 0 || result.signal || result.stderr?.trim()
      || pids.length === 0 || pids.some(pid => !Number.isSafeInteger(pid) || pid <= 0)) {
      throw lookupFailed(`could not inspect ${claim} with lsof: ${result.stderr?.trim() || result.signal || `exit ${result.status}, invalid PID output`}`);
    }
    return pids;
  },
};

function opensClaim(pid, target, host) {
  let status;
  try { status = host.readFileSync(`/proc/${pid}/status`, 'utf8'); }
  catch (error) { if (processEnded(error)) return false; throw lookupFailed(`could not read /proc/${pid}/status: ${why(error)}`); }
  const euid = /^Uid:\s+\d+\s+(\d+)/m.exec(status)?.[1];
  if (euid === undefined) throw lookupFailed(`no valid effective UID in /proc/${pid}/status`);
  if (BigInt(euid) !== target.uid) return false;
  let fds;
  try { fds = host.readdirSync(`/proc/${pid}/fd`); }
  catch (error) { if (processEnded(error)) return false; throw lookupFailed(`could not list /proc/${pid}/fd: ${why(error)}`); }
  for (const fd of fds) {
    let opened;
    try { opened = host.statSync(`/proc/${pid}/fd/${fd}`, { bigint: true }); }
    catch (error) { if (error?.code === 'ENOENT') continue; throw lookupFailed(`could not inspect /proc/${pid}/fd/${fd}: ${why(error)}`); }
    if (opened.dev === target.dev && opened.ino === target.ino) return true;
  }
  return false;
}

export function holdingPid(state, host = processHost()) {
  const claim = claimPath(state);
  if (!fs.existsSync(claim)) return null;
  if (!Object.hasOwn(HOLDER_LOOKUP, host.platform)) throw lookupFailed(`cannot check the claim file on ${host.platform}`);
  const pids = [...new Set(HOLDER_LOOKUP[host.platform](claim, host))];
  if (pids.length > 1) throw lookupFailed(`possible holders of ${claim}: PIDs ${pids.join(', ')}`);
  return pids[0] ?? null;
}

const alive = pid => { try { process.kill(pid, 0); return true; } catch (error) { return error.code === 'EPERM'; } };
const sleep = ms => new Promise(resolve => { setTimeout(resolve, ms); });

export async function healthOf(state, transport) {
  if (!socketPresent(state)) return { answering: false, diagnostic: 'daemon socket file missing' };
  try {
    return await withSession(state, async session => {
      const health = plain(await query(session, 'daemon.health'));
      const pipelines = plain((await query(session, 'pipeline.roots')).items);
      return { answering: true, health, pipelines };
    }, { transport, target: { kind: 'Daemon' } });
  } catch (error) {
    const report = failureReport(error, { state });
    return { answering: false, diagnostic: [report.text, report.next].filter(Boolean).join('\n'), cause: error,
      ...(error.rejection || error.code === 'ESTABLISHMENT_REJECTED' ? { error: report.error } : {}) };
  }
}

export function installedDaemon(launcher) {
  const found = siblingProgram(DAEMON_PROGRAM, launcher);
  if (found.path === null) return { program: null, version: null, source: found.source };
  const result = spawnSync(found.path, ['--version'], { encoding: 'utf8', timeout: 5000 });
  const version = result.status === 0 && typeof result.stdout === 'string' ? result.stdout.split('\n')[0].trim() : null;
  return { program: found.path, version, source: found.source };
}

export function daemonVersionFinding(program, version, missing = { detail: 'circular-daemon not found', remedy: null }) {
  if (program === null) return missing;
  if (!version) {
    return { detail: 'circular-daemon version unavailable', remedy: `run ${shellQuote(program)} --version to check the executable` };
  }
  return { detail: version, remedy: null };
}

async function statusValue(state, launcher) {
  const pid = holdingPid(state);
  const reachable = await healthOf(state);
  const installed = installedDaemon(launcher);
  return {
    state,
    running: pid !== null,
    pid,
    answering: reachable.answering,
    socket: socketPath(state),
    log: operatingLogPath(state),
    installedDaemon: installed.program,
    installedDaemonVersion: installed.version,
    pipelines: reachable.answering ? reachable.pipelines : null,
    diagnostic: reachable.answering ? null : reachable.diagnostic,
    ...(reachable.error && { error: reachable.error }),
    ...(reachable.cause === undefined ? {} : { cause: plain(reachable.cause) }),
  };
}

function logTail(file, lines) {
  if (!fs.existsSync(file)) return null;
  const text = fs.readFileSync(file, 'utf8');
  const split = text.split('\n');
  const start = Math.max(0, (split.at(-1) === '' ? split.length - 1 : split.length) - lines);
  return split.slice(start).join('\n');
}

async function start(state, options, io, launcher) {
  const before = await statusValue(state, launcher);
  if (before.answering) {
    if (options.json) writeJson(io, { ...before, started: false, reason: 'already answering' });
    else io.stdout.write(`daemon already answering for ${state} (pid ${before.pid ?? 'unknown'}); socket ${before.socket}\n`);
    return EXIT.OK;
  }
  const installed = installedDaemon(launcher);
  if (installed.program === null) throw new TargetError(programAbsent(DAEMON_PROGRAM, launcher));
  const log = operatingLogPath(state);
  fs.mkdirSync(path.dirname(log), { recursive: true, mode: 0o700 });
  const handle = fs.openSync(log, 'a', 0o600);
  const child = spawn(installed.program, ['--state', state], { detached: true, stdio: ['ignore', handle, handle] });
  child.unref();
  fs.closeSync(handle);
  let ended = null;
  const end = new Promise(resolve => {
    const settle = value => { ended ??= value; resolve(ended); };
    child.once('exit', (code, signal) => settle({ code, signal }));
    child.once('error', error => settle({ error }));
  });
  let answer = null;
  for (;;) {
    const transport = await connect(state).catch(() => null);
    if (transport !== null) { answer = await healthOf(state, transport); break; }
    if (ended !== null) break;
    await Promise.race([end, sleep(50)]);
  }
  if (answer?.answering) {
    const after = await statusValue(state, launcher);
    if (options.json) writeJson(io, { ...after, started: true, reason: null });
    else io.stdout.write(`daemon started for ${state} (pid ${after.pid ?? child.pid}); socket ${after.socket}; log ${log}\n`);
    return EXIT.OK;
  }
  const tail = logTail(log, 20);
  const reason = answer !== null
    ? `the daemon published its socket and did not answer: ${answer.diagnostic}`
    : ended.error !== undefined
      ? `could not execute ${installed.program}: ${ended.error.message}`
      : ended.code === 4
        ? 'daemon startup failed with exit code 4'
        : `the daemon did not publish its socket (${ended.code === null ? `signal ${ended.signal}` : `exit ${ended.code}`})`;
  if (options.json) writeJson(io, { ...await statusValue(state, launcher), started: false, reason, ...(answer?.error && { error: answer.error }), logTail: tail });
  else io.stderr.write(`circular daemon start: ${reason}; log ${log}\n${tail ?? ''}\n`);
  return EXIT.FAILED;
}

async function stop(state, options, io, launcher) {
  const pid = holdingPid(state);
  if (pid === null) {
    const now = await statusValue(state, launcher);
    if (options.json) writeJson(io, { ...now, stopped: false, reason: 'no process holds this state' });
    else io.stdout.write(`no daemon process holds the claim for ${state}\n`);
    return EXIT.OK;
  }
  try { process.kill(pid, 'SIGTERM'); }
  catch (error) { throw new TargetError(`could not signal pid ${pid}: ${error.message}`); }
  for (let attempt = 0; attempt < 300; attempt += 1) {
    if (!alive(pid) && holdingPid(state) === null) {
      const now = await statusValue(state, launcher);
      if (options.json) writeJson(io, { ...now, stopped: true, reason: null, pid });
      else io.stdout.write(`daemon ${pid} stopped for ${state}\n`);
      return EXIT.OK;
    }
    await sleep(100);
  }
  const now = await statusValue(state, launcher);
  if (options.json) writeJson(io, { ...now, stopped: false, reason: `pid ${pid} still holds ${claimPath(state)}` });
  else io.stderr.write(`circular daemon stop: pid ${pid} still holds ${claimPath(state)}\n`);
  return EXIT.FAILED;
}

async function logs(state, options, io) {
  const file = operatingLogPath(state);
  const lines = options.lines === undefined ? 200 : Number(options.lines);
  if (!Number.isSafeInteger(lines) || lines <= 0) throw new UsageError('--lines must be a positive integer');
  if (!fs.existsSync(file)) {
    io.stderr.write(`circular daemon logs: no operating log at ${file}. If launchd started the daemon, check its LaunchAgent log. If you started it in a terminal, check that terminal's stderr.\n`);
    return EXIT.FAILED;
  }
  io.stdout.write(`${logTail(file, lines)}`);
  if (!options.follow) return EXIT.OK;
  let position = fs.statSync(file).size;
  for (;;) {
    await sleep(250);
    const size = fs.statSync(file).size;
    if (size < position) position = 0;
    if (size === position) continue;
    const handle = fs.openSync(file, 'r');
    const buffer = Buffer.alloc(size - position);
    fs.readSync(handle, buffer, 0, buffer.length, position);
    fs.closeSync(handle);
    position = size;
    io.stdout.write(buffer.toString('utf8'));
  }
}

function registration(action, state, io, launcher) {
  const installed = siblingProgram(DAEMON_PROGRAM, launcher);
  if (installed.path === null) throw new TargetError(programAbsent(DAEMON_PROGRAM, launcher));
  const result = spawnSync(installed.path, [action, '--state', state], { stdio: 'inherit' });
  if (result.error) throw new TargetError(`cannot execute ${installed.path}: ${result.error.message}`);
  return result.status ?? EXIT.FAILED;
}

export async function main(argv, io = process, launcher = process.argv[1]) {
  const reportError = error => {
    if (error.rejection || ['SOCKET_MISSING', 'ESTABLISHMENT_REJECTED'].includes(error.code)) {
      return failure(io, 'circular daemon', error, { ...options, argv });
    }
    const usageError = error instanceof UsageError;
    if (argv.includes('--json')) writeJson(io, { error: plain({
      code: error.code ?? (usageError ? 'UsageError' : error instanceof TargetError ? 'TargetError' : error.name),
      message: error.message, hint: error.hint ?? null,
    }) });
    else {
      const code = error.code != null && !error.message.startsWith(`${error.code}:`) ? `${error.code}: ` : '';
      io.stderr.write(`circular daemon: ${code}${error.message}\n${usageError ? usage : ''}`);
    }
    return usageError ? EXIT.USAGE : EXIT.FAILED;
  };
  let options;
  try {
    options = parseFlags(argv, {
      values: { '--state': 'state', '--lines': 'lines' },
      flags: { '--json': 'json', '--follow': 'follow', '-f': 'follow' },
    });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    if (options.positional.length !== 1 || !ACTIONS.includes(options.positional[0])) {
      throw new UsageError(`choose one of ${ACTIONS.join(', ')}`);
    }
  } catch (error) {
    return reportError(error);
  }
  const action = options.positional[0];
  try {
    if (action === 'install' || action === 'uninstall') {
      return registration(action, requireState(options, { mustExist: false }), io, launcher);
    }
    const state = requireState(options);
    if (action === 'logs') return await logs(state, options, io);
    if (action === 'status') {
      const value = await statusValue(state, launcher);
      if (options.json) writeJson(io, value);
      else {
        const identity = await cliIdentity();
        io.stdout.write([
          `state       ${value.state}`,
          `running     ${value.running ? `yes (pid ${value.pid})` : 'no'}`,
          `answering   ${value.answering ? 'yes' : `no (${value.diagnostic})`}`,
          `socket      ${value.socket}`,
          `cli         ${identity.version} (${identity.commit})`,
          `daemon      ${daemonVersionFinding(value.installedDaemon, value.installedDaemonVersion).detail}${value.installedDaemon ? ` (installed binary ${value.installedDaemon})` : ''}`,
          ...(value.answering ? (value.pipelines.length ? value.pipelines.map(root => `pipeline    ${root.project ?? `site ${root.site}`}  ${rootStateWords(root).join('  ')}`
            + (root.failure === null ? '' : cleanlyRetired(root)
              ? `  (code ${root.failure}, ${root.failure_detail?.code})`
              : `  failed (code ${root.failure}, ${root.failure_detail?.code})`)
            + (root.name == null ? '' : `  ${JSON.stringify(root.name)}`)) : ['pipeline    none listed'])
            : ['pipeline    unknown']),
          `log         ${value.log}`,
        ].join('\n') + '\n');
      }
      return value.answering && value.pipelines.every(root => root.failure === null || cleanlyRetired(root))
        ? EXIT.OK : EXIT.FAILED;
    }
    if (action === 'start') return await start(state, options, io, launcher);
    if (action === 'stop') return await stop(state, options, io, launcher);
    if (!options.json) {
      const stopped = await stop(state, options, io, launcher);
      if (stopped !== EXIT.OK) return stopped;
      return await start(state, options, io, launcher);
    }
    let stopOut = '';
    const stopIo = { ...io, stdout: { write: chunk => { stopOut += chunk; } } };
    const stopped = await stop(state, options, stopIo, launcher);
    if (stopped !== EXIT.OK) {
      io.stdout.write(stopOut);
      return stopped;
    }
    let startOut = '';
    const startIo = { ...io, stdout: { write: chunk => { startOut += chunk; } } };
    const started = await start(state, options, startIo, launcher);
    const stopValue = JSON.parse(stopOut);
    const startValue = JSON.parse(startOut);
    writeJson(io, { ...startValue, stopped: stopValue.stopped, previousPid: stopValue.pid ?? null });
    return started;
  } catch (error) {
    return reportError(error);
  }
}
