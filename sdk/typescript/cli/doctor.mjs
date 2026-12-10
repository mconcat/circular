import fs from 'node:fs';
import path from 'node:path';
import { EXIT, UsageError, cleanlyRetired, cliIdentity, failureReport, packageRoot, parseFlags, pipelineTarget, programRemedy, requirePipeline, requireState, rootStateWords, shellQuote, siblingProgram, socketPath, writeJson } from './common.mjs';
import { DAEMON_PROGRAM, daemonVersionFinding, healthOf, holdingPid, installedDaemon, operatingLogPath, rootDiagnosticsPath } from './daemon.mjs';
import { plain, query, queryAll, withSession } from './session.mjs';
import { LOGIN_REQUEST_WAIT_MS, loginRead } from './harness.mjs';
import { deadLetterCode } from './journal.mjs';

export const usage = `usage: circular doctor [--state <dir>] [--pipeline <hex>] [--json]

Reports what is installed, what this machine can reach and what is missing. It runs the
installed daemon with --version. With --state and a responding daemon, it asks the daemon to
run each harness's declared sign-in check under the same restrictions as a turn. The check
may write to the harness's own files in its login home. The command installs no packages and
writes no settings file of its own.

Each row has a stable code, a finding and a status (ok, failed or unknown). An unknown status
means the check could not determine the result. Rows with a problem to fix or an actor waiting
with a reported reason include a remedy. Otherwise the remedy is null. A waiting actor alone
does not cause pipeline.actors to fail. The row lists the reason when the daemon reports one.
Without --state, doctor checks the installation and marks agent-cli.login and state unknown.
With a responding daemon it lists published pipelines. Use --pipeline for lifecycle, pause,
recorder and actor checks. Find the ID with circular pipeline list --state <dir>.

Exit code is 0 when no row failed, 1 when one did, 2 for a usage error.
`;

export const INSTALLED_PROGRAMS = Object.freeze(['circular-daemon', 'circular']);

const row = (code, status, detail, remedy = null) => ({ code, status, detail, remedy });

const ACTOR_TROUBLE = new Set(['backpressure', 'failed']);

const TERMINAL = 'terminal on the canvas';
const bindRemedy = target => `circular harness list --state ${target}; bind the reported name with circular harness bind <name> --program <absolute-program-path> --state ${target}`;
const terminalRemedy = target => `circular terminal list --state ${target}; bind the agent's terminal name with circular terminal bind <name> --program <absolute-program-path> --declaration <file> --state ${target}`;
const WAIT_REMEDIES = new Map([
  ['harness_unbound', bindRemedy],
  ['harness_unusable', bindRemedy],
  ['harness_version_unsupported', target => `circular harness list --state ${target}; update the reported harness CLI to the minimum version or newer, then run circular harness bind <name> --program <absolute-program-path> --state ${target}`],
  ['endpoint_unbound', target => `check the harness endpoint settings in circular harness list --state ${target} --json, then retry binding with circular harness bind <name> --program <absolute-program-path> --state ${target} or circular daemon restart --state ${target}`],
  ['terminal_unbound', terminalRemedy],
  ['terminal_unusable', terminalRemedy],
  ['session_refused', target => `check the agent's working_folder in its config. For the harness home, see circular harness list --state ${target} --json`],
  ['authentication_required', () => 'sign in to the harness in each home marked not_logged_in in agent-cli.login. The wait clears when the agent completes a later turn'],
  ['quota_exhausted', () => 'wait for the harness usage limit to reset. The wait clears when the agent completes a later turn'],
  ['hook_channel_pending', () => `check the agent's ${TERMINAL} for sign-in or folder trust prompts while the session waits for its first hook event. See agent-cli.login for each home and reference/actors/agent.md (Harness binding and home) for the circular home sign-in command`],
  ['session_ended', () => 'a later turn of that agent opens its session'],
  ['input_line_dirty', () => `submit a prompt in the agent's ${TERMINAL}`],
  ['question_pending', () => `answer the harness question with a control answer for a pipe session or in the agent's ${TERMINAL} for a pty session. The wait clears when the question is answered or the turn ends`],
  ['edit_pending', () => `when that agent's capabilities.Edit.approval is "required", press that agent's name on the canvas and approve or deny the edit in its list (enter the container first for a nested agent); with "none" an edit that grants a right the agent lacks waits for approval in the same list, as reference/actors/agent.md (Editing its scope) says`],
]);

export function actorsRow(items, state = null) {
  const trouble = items.filter(item => ACTOR_TROUBLE.has(item.state));
  const waits = items.filter(item => item.state === 'waiting' && item.reason != null);
  const detail = at => at == null ? '' : `: ${at.code}${at.slot === null ? '' : ` at ${at.slot}`}`;
  const name = item => `${item.actor?.local ?? '?'} ${item.state}${item.reason ? ` ${item.reason}` : ''}${detail(item.detail)}`;
  const waitDetail = waits.length ? `; ${waits.map(name).join(', ')}` : '';
  const target = state === null ? '<absolute-state-directory>' : shellQuote(state);
  const logs = `circular daemon logs --state ${target}; open the actor's row in the Journal window on the canvas for its recorded results`;
  const remedy = trouble.length || waits.some(item => !WAIT_REMEDIES.has(item.reason)) ? [logs] : [];
  const reasons = new Set(waits.map(item => item.reason));
  for (const [reason, remedyFor] of WAIT_REMEDIES) {
    const line = reasons.has(reason) ? remedyFor(target) : null;
    if (line !== null && !remedy.includes(line)) remedy.push(line);
  }
  if (trouble.length === 0) {
    return row('pipeline.actors', 'ok', `actor health reports: ${items.length}, none with backpressure or failure${waitDetail}`,
      remedy.length ? remedy.join('; ') : null);
  }
  return row('pipeline.actors', 'failed', `failed or under backpressure (${trouble.length} of ${items.length}): ${trouble.map(name).join(', ')}${waitDetail}`,
    remedy.join('; '));
}

export function deadLettersRow(items, state = null, pipeline = '<pipeline-hex>') {
  const count = items.length;
  if (count === 0) return row('pipeline.dead_letters', 'ok', 'rejected inputs: 0');
  const byReason = new Map();
  for (const item of items) {
    const code = deadLetterCode(item?.reason);
    byReason.set(code, (byReason.get(code) ?? 0) + 1);
  }
  const codes = [...byReason.entries()].map(([code, tally]) => `${code}×${tally}`).join(', ');
  const target = state === null ? '<absolute-state-directory>' : shellQuote(state);
  return row('pipeline.dead_letters', 'ok', `rejected inputs: ${count} (${codes})`,
    `circular journal --state ${target} --pipeline ${pipeline} --rejected`);
}

async function pipelineRows(state, pipeline, listed) {
  if (listed?.find(root => (root.project ?? root.site) === pipeline)?.execution === 'opening') {
    return [row('pipeline.health', 'unknown', `pipeline ${pipeline} is opening; its own rows are read once it stands`,
      `circular pipeline list --state ${shellQuote(state)}`)];
  }
  let page, dead = null;
  try {
    const { deadLetters, deadLettersPageFromValue, pipelineHealthPageFromValue } = await import('@circular/client');
    ({ page, dead } = await withSession(state, async session => {
      const health = plain(pipelineHealthPageFromValue(await query(session, 'pipeline.health')));
      let deadAnswer;
      try {
        deadAnswer = await queryAll(session, deadLetters.name, deadLettersPageFromValue);
      } catch (error) {
        deadAnswer = { refused: error };
      }
      return { page: health, dead: deadAnswer };
    }, { target: pipelineTarget(pipeline) }));
  } catch (error) {
    const report = failureReport(error, { state });
    return [{ ...row('pipeline.health', 'failed', `pipeline ${pipeline}: ${report.text}`,
      report.next ?? `circular pipeline list --state ${shellQuote(state)}`), error: report.error }];
  }
  const anchor = page.anchor;
  const lifecycle = anchor.lifecycle ?? null;
  const log = rootDiagnosticsPath(state, pipeline);
  const deadRow = dead?.refused
    ? row('pipeline.dead_letters', 'unknown', `could not read dead.letters: ${failureReport(dead.refused, { state }).text}`)
    : dead?.partialCode !== undefined
      ? row('pipeline.dead_letters', 'unknown',
        `partial dead.letters read (code ${dead.partialCode}); observed ${dead.items.length}`,
        `circular journal --state ${shellQuote(state)} --pipeline ${pipeline} --rejected`)
      : deadLettersRow(dead?.items ?? [], state, pipeline);
  return [
    row('pipeline.lifecycle', lifecycle === null || lifecycle === 'standing' ? 'ok' : 'failed', `lifecycle ${lifecycle ?? 'none'}`),
    row('pipeline.pause', 'ok', `pause ${anchor.pause == null ? 'none' : `force=${anchor.pause.force}`}`),
    anchor.storage === null
      ? row('pipeline.recorder', 'ok', 'this pipeline\'s recorder stands')
      : row('pipeline.recorder', 'failed', `the pipeline is unavailable: code ${anchor.storage}, ${anchor.storage_detail?.code}`,
        `in ${log}, find lines starting with "pipeline ${pipeline}: ". Check the Journal window on the canvas before restarting`),
    actorsRow(page.items ?? [], state),
    deadRow,
    fs.existsSync(log)
      ? row('pipeline.log', 'ok', `${log} (${fs.statSync(log).size} bytes)`)
      : row('pipeline.log', 'unknown', `${log} does not exist yet`,
        'a pipeline writes its diagnostics there once the daemon has opened it'),
  ];
}

async function loginRows(state, pipeline) {
  const client = await import('@circular/client');
  const args = await loginRead();
  const read = async (descriptor, decode, target) => {
    try {
      return { items: await withSession(state, async session => decode(await query(session, descriptor.name, args)).items,
        { target, requestTimeoutMs: LOGIN_REQUEST_WAIT_MS }) };
    } catch (error) { return { refused: { query: descriptor.name, error } }; }
  };
  const daemon = { kind: 'Daemon' };
  const reads = [
    ['candidate', await read(client.agentHarnessCandidates, client.agentHarnessCandidatesPageFromValue, daemon),
      item => [['candidate', item.login]]],
    pipeline === undefined
      ? ['saved', await read(client.daemonHarnesses, client.daemonHarnessesPageFromValue, daemon),
        item => [['saved', item.saved_login]]]
      : ['bound', await read(client.agentHarnesses, client.agentHarnessesPageFromValue, pipelineTarget(pipeline)),
        item => [['bound', item.login], ['saved', item.saved_login]]],
  ];
  const rows = [];
  for (const [, answer, columns] of reads) {
    if (answer.refused) { rows.push(loginRefused(answer.refused, state)); continue; }
    for (const item of answer.items) {
      for (const [target, measured] of columns(item)) {
        for (const login of measured ?? []) rows.push(loginRow(item.name, target, login, state));
      }
    }
  }
  return rows;
}

const LOGIN_STATUS = Object.freeze({ logged_in: 'ok', not_logged_in: 'failed', unknown: 'unknown' });

function loginRow(name, target, login, state) {
  const where = `${name} ${target}${login.account === null ? '' : ` account ${login.account}`} home ${login.home ?? 'unresolved'}`;
  const status = LOGIN_STATUS[login.status];
  const dir = shellQuote(state);
  const settings = target === 'candidate' ? `the ${name} entry under candidates` : `the saved settings of ${name}`;
  const remedy = status !== 'failed' && !(status === 'unknown' && login.reason === 'home_unavailable') ? null
    : login.home === null
      ? `check ${settings} in circular harness list --state ${dir} --json. Update it with circular harness bind ${name} --program <absolute-program-path> --setting <key>=<value> --state ${dir}, then rerun circular doctor`
      : `log in to ${name} with that home, then run circular doctor again`;
  return row('agent-cli.login', status, `${where}: ${login.status} (${login.reason})`, remedy);
}

function loginRefused({ query: name, error }, state) {
  const report = failureReport(error, { state });
  return { ...row('agent-cli.login', 'unknown', error.rejection ? report.text
    : `sign-in check failed for ${name}: ${report.text}`, report.next), error: report.error };
}

function loginUnmeasured(why) {
  return row('agent-cli.login', 'unknown', `${why}. The harness sign-in checks were skipped`,
    'use --state <absolute directory> for a running daemon to check harness sign-in');
}

export async function diagnose({ state = null, pipeline = undefined, launcher = process.argv[1] } = {}) {
  const rows = [];
  const identity = await cliIdentity();
  rows.push(row('install.cli', 'ok', `circular ${identity.version} (${identity.commit}) at ${packageRoot}`));

  const major = Number(process.versions.node.split('.')[0]);
  rows.push(major >= 22
    ? row('runtime.node', 'ok', `node ${process.versions.node} at ${process.execPath}`)
    : row('runtime.node', 'failed', `node ${process.versions.node} is older than 22`, 'install Node.js 22 or newer and put it on PATH'));

  const daemon = installedDaemon(launcher);
  for (const name of INSTALLED_PROGRAMS) {
    const found = name === DAEMON_PROGRAM ? { path: daemon.program, source: daemon.source } : siblingProgram(name, launcher);
    rows.push(found.path === null
      ? row(`install.program.${name}`, 'failed', `${name} not found beside the launcher or on PATH`, programRemedy(name))
      : row(`install.program.${name}`, 'ok', `${found.path} (${found.source})`));
  }
  const installation = rows.find(entry => entry.code === `install.program.${DAEMON_PROGRAM}`);
  const version = daemonVersionFinding(daemon.program, daemon.version, installation);
  rows.push(row('install.daemon.version', daemon.version === null ? 'unknown' : 'ok', version.detail, version.remedy));

  if (state === null) {
    rows.push(loginUnmeasured('no --state was given'));
    rows.push(row('state', 'unknown', 'state directory check skipped because --state was omitted',
      'use --state <absolute directory> under your home'));
    return rows;
  }

  rows.push(row('state.directory', 'ok', `you own ${state} (under your home, mode 0700)`));

  const config = path.join(state, 'config.toml');
  if (!fs.existsSync(config)) {
    rows.push(row('state.config', 'ok',
      `${config} is absent; the daemon stands on its defaults, and daemon.health names each one`));
  } else {
    const mode = fs.statSync(config).mode & 0o7777;
    rows.push((mode & 0o077) === 0
      ? row('state.config', 'ok', `${config} mode ${mode.toString(8).padStart(4, '0')}`)
      : row('state.config', 'failed', `${config} mode ${mode.toString(8).padStart(4, '0')} permits group or other access`,
        `chmod 600 ${config}`));
  }

  try {
    const pid = holdingPid(state);
    rows.push(pid === null
      ? row('daemon.process', 'failed', `no claim file holder found in ${state}`, `circular daemon start --state ${shellQuote(state)}`)
      : row('daemon.process', 'ok', `PID ${pid} has the claim file open`));
  } catch (error) {
    rows.push(row('daemon.process', 'unknown', `${error.code}: ${error.message}`,
      `circular daemon status --state ${shellQuote(state)} --json`));
  }

  const reachable = await healthOf(state);
  if (reachable.answering) {
    rows.push(row('daemon.socket', 'ok', `${socketPath(state)} answered daemon.health`));
    const anchor = reachable.health?.anchor ?? null;
    rows.push(row('daemon.config', 'ok', 'the daemon accepted its configuration at startup'));
    const defaults = anchor?.config_defaults;
    rows.push(!Array.isArray(defaults)
      ? row('daemon.config_defaults', 'unknown', 'daemon.health did not return a list of config_defaults',
        'install the circular-daemon that ships beside this command')
      : row('daemon.config_defaults', 'ok', defaults.length === 0
        ? 'none; config.toml sets every operating value'
        : `in force: ${defaults.map(entry => `${entry.key}=${entry.value}`).join(', ')}`));
    for (const root of reachable.pipelines ?? []) {
      const failed = ((root.execution === 'failed' || root.failure !== null) && !cleanlyRetired(root))
        || root.unstood?.length > 0;
      const name = root.project ?? `site ${root.site}`;
      if (root.execution === 'opening') {
        rows.push(row('pipeline.root', 'unknown', `${name} is opening; its execution is listed once it stands`,
          `circular pipeline list --state ${shellQuote(state)}`));
        continue;
      }
      rows.push(row('pipeline.root', failed ? 'failed' : 'ok',
        `${name} ${rootStateWords(root).join(' ')}`
          + (root.failure === null ? '' : `; code ${root.failure}, ${root.failure_detail?.code}`),
        failed ? (root.project === null
          ? `circular daemon logs --state ${shellQuote(state)}`
          : `circular daemon logs --state ${shellQuote(state)}; circular doctor --state ${shellQuote(state)} --pipeline ${root.project}`) : null));
    }
    if (pipeline === undefined) {
      rows.push(row('pipeline.actors', 'unknown', 'pipeline health check skipped because --pipeline was omitted',
        `pass --pipeline <hex> from circular pipeline list --state ${shellQuote(state)}`));
    } else {
      rows.push(...await pipelineRows(state, pipeline, reachable.pipelines));
    }
    rows.push(...await loginRows(state, pipeline));
  } else {
    rows.push(loginUnmeasured('the daemon did not answer'));
    rows.push({ ...row('daemon.socket', 'failed', `${socketPath(state)} did not answer: ${reachable.diagnostic}`,
      `run circular daemon start --state ${shellQuote(state)}, then circular daemon logs --state ${shellQuote(state)}`),
      ...(reachable.error && { error: reachable.error }) });
    rows.push(row('daemon.config', 'unknown', 'could not verify whether the daemon accepted its configuration',
      `run circular daemon start --state ${shellQuote(state)}. For an invalid value, ConfigRejected names the key`));
  }

  const log = operatingLogPath(state);
  rows.push(fs.existsSync(log)
    ? row('daemon.log', 'ok', `${log} (${fs.statSync(log).size} bytes)`)
    : row('daemon.log', 'unknown', `${log} does not exist yet`,
      "a daemon started by launchd writes to its LaunchAgent log; a daemon started in a terminal writes to that terminal's stderr"));

  return rows;
}

export async function main(argv, io = process, launcher = process.argv[1]) {
  let options;
  try {
    options = parseFlags(argv, { values: { '--state': 'state', '--pipeline': 'pipeline' }, flags: { '--json': 'json' } });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    if (options.positional.length) throw new UsageError('doctor takes no positional arguments');
    if (options.pipeline !== undefined) {
      requirePipeline(options);
      if (options.state === undefined) throw new UsageError('--pipeline requires --state');
    }
  } catch (error) {
    io.stderr.write(`circular doctor: ${error.message}\n${usage}`);
    return EXIT.USAGE;
  }
  let state = null;
  try { state = options.state === undefined ? null : requireState(options); }
  catch (error) {
    if (error instanceof UsageError) { io.stderr.write(`circular doctor: ${error.message}\n${usage}`); return EXIT.USAGE; }
    const detail = error.detail ?? error.message;
    const rows = [row('state.directory', 'failed', detail, error.remedy ?? 'check the path given to --state')];
    if (options.json) writeJson(io, { state: options.state, rows });
    else io.stdout.write(`failed   state.directory   ${detail}\n         remedy: ${rows[0].remedy}\n`);
    return EXIT.FAILED;
  }
  const rows = await diagnose({ state, pipeline: options.pipeline, launcher });
  if (options.json) writeJson(io, { state, rows });
  else {
    for (const entry of rows) {
      io.stdout.write(`${entry.status.padEnd(8)} ${entry.code.padEnd(28)} ${entry.detail}\n`);
      if (entry.remedy) io.stdout.write(`${' '.repeat(9)}remedy: ${entry.remedy}\n`);
    }
  }
  return rows.some(entry => entry.status === 'failed') ? EXIT.FAILED : EXIT.OK;
}
