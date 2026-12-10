import path from 'node:path';
import { EXIT, UsageError, failure, refusalLine, parseFlags, requireState, writeJson } from './common.mjs';
import { query, withSession } from './session.mjs';
import { applyBinding, bindingAnswerLost, bindingResultText, formatBindingTable, parseSettings } from './binding.mjs';

export const usage = `usage: circular harness list --state <dir> [--json]
       circular harness path --state <dir> [--json]
       circular harness bind <name> --program <absolute-path> [--setting <key>=<value> …] --state <dir> [--json]
       circular harness unbind <name> --state <dir> [--json]

list    shows each harness's name, program, binding status and login in a table.
        Programs found on this machine are marked as not bound until you bind them.
        The daemon runs each harness's declared sign-in check under the same restrictions as a
        turn. The check may write to the harness's own files in its login home.
        --json returns the full binding and discovery answers, including saved settings
        and each login row.
        Use a reported name verbatim in agent({ harness: ... }).
path    reads the login shell PATH and saves it for future harness children.
bind    sends one SetAgentHarness command. The daemon checks the name and absolute program path,
        saves the entry under [agent] harnesses in <state>/config.toml, and sends it to each
        root to apply. An accepted command confirms the saved setting. The daemon writes no
        journal entry.
        Supply both the name and the path. The daemon does not infer either value or substitute
        the reference test executor.
        Without --setting, saved settings are kept. With --setting, only the given values are saved.
unbind  sends the same command with no program: the daemon removes that name's entry.

If no reply arrives, the command checks daemon.harnesses. It exits 0 if the saved program and
settings match and the daemon has not marked that executable unsupported, or if the name is absent after unbind.
An unsupported executable exits 1. An unconfirmed change exits 4. You can repeat either command.
`;

const ROLES = [1n, 4n];

export const LOGIN_BUDGET_MS = 5000;
export const LOGIN_REQUEST_WAIT_MS = LOGIN_BUDGET_MS + 5000;
/** The harness queries' login-check argument. */
export async function loginRead() {
  const { CircularUInt } = await import('@circular/protocol');
  return { login: { budget_ms: new CircularUInt(BigInt(LOGIN_BUDGET_MS)) } };
}

async function savedHarnesses(state, { login = false } = {}) {
  const { daemonHarnesses, daemonHarnessesPageFromValue } = await import('@circular/client');
  const args = login ? await loginRead() : null;
  return withSession(state, async session => daemonHarnessesPageFromValue(await query(session, daemonHarnesses.name, args)),
    { target: { kind: 'Daemon' }, ...(login ? { requestTimeoutMs: LOGIN_REQUEST_WAIT_MS } : {}) });
}

export async function listBindings(state, options) {
  return (await savedHarnesses(state, options)).items;
}

export async function listCandidates(state) {
  const { agentHarnessCandidates, agentHarnessCandidatesPageFromValue } = await import('@circular/client');
  const args = await loginRead();
  return withSession(state, async session => agentHarnessCandidatesPageFromValue(await query(session, agentHarnessCandidates.name, args))
    .items, { target: { kind: 'Daemon' }, requestTimeoutMs: LOGIN_REQUEST_WAIT_MS });
}

export async function setBinding(state, name, program, settings) {
  const { setAgentHarness, daemonHarnesses, daemonHarnessesPageFromValue } = await import('@circular/client');
  return withSession(state, async session => {
    const binding = program === null ? undefined
      : daemonHarnessesPageFromValue(await query(session, daemonHarnesses.name)).items.find(row => row.name === name);
    const pool = binding?.saved_pool;
    settings ??= binding?.saved_settings ?? {};
    try {
      const answer = await setAgentHarness(session, { name, program, ...(program === null ? {} : { settings }), ...(pool ? { pool } : {}) });
      return { answer, settings };
    }
    catch (error) {
      throw bindingAnswerLost('SetAgentHarness', error, settings);
    }
  }, { roles: ROLES, target: { kind: 'Daemon' } });
}

/** The daemon's login rows, one per account: the status, and the reason when it is unknown. */
const loginText = rows => rows.map(({ account, status, reason }) =>
  `${account === null ? '' : `${account} `}${status}${status === 'unknown' ? ` (${reason})` : ''}`).join(', ') || '—';

function versionSummary(version) {
  if (!version) return null;
  if (version.status === 'unsupported') {
    const detail = version.installed && version.minimum
      ? `Unsupported v${version.installed} (requires v${version.minimum}+)`
      : 'Unsupported version';
    return version.update ? `${detail}; update: ${version.update}` : detail;
  }
  if (version.status === 'unknown') {
    const detail = 'Installed version unknown' + (version.minimum ? ` (requires v${version.minimum}+)` : '');
    return version.update ? `${detail}; update: ${version.update}` : detail;
  }
  return version.installed ? `v${version.installed}` : null;
}

export function harnessTable(bindings, candidates) {
  const rows = new Map(candidates.map(({ name, found, login, version }) => {
    const note = versionSummary(version);
    const status = !found ? 'Not bound; not found on this machine'
      : version?.status === 'unsupported' ? `Not bound; ${note}`
      : note ? `Not bound; found on this machine (${note})`
      : 'Not bound; found on this machine';
    return [name, [name, found ?? '—', status, loginText(login)]];
  }));
  for (const { name, saved, saved_login, version } of bindings) {
    const note = versionSummary(version);
    const status = version?.status === 'unsupported' ? `Saved; ${note}`
      : note ? `Saved (${note}; check each pipeline for status)`
      : 'Saved (check each pipeline for status)';
    rows.set(name, [name, saved, status, loginText(saved_login)]);
  }
  if (!rows.size) return 'No harnesses are available for this state directory.\n';
  const sorted = [...rows].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  return formatBindingTable(['Name', 'Program', 'Status', 'Login'], sorted.map(([, row]) => row));
}

export async function main(argv, io = process) {
  let options, verb, settings;
  try {
    const parsed = parseSettings(argv), remaining = parsed.remaining;
    settings = parsed.settings;
    options = parseFlags(remaining, { values: { '--state': 'state', '--program': 'program' }, flags: { '--json': 'json' } });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    verb = options.positional[0];
    if (!['list', 'path', 'bind', 'unbind'].includes(verb)) throw new UsageError('choose list, path, bind or unbind');
    if (verb !== 'bind' && Object.keys(settings).length) throw new UsageError('--setting is only accepted by bind');
    if (verb === 'list' || verb === 'path') {
      if (options.positional.length !== 1) throw new UsageError(`${verb} takes no positional arguments`);
      if (verb === 'path' && options.program !== undefined) throw new UsageError('path takes no --program');
    } else {
      if (options.positional.length !== 2) throw new UsageError(`${verb} takes exactly one name`);
      if (verb === 'bind' && (!options.program || !path.isAbsolute(options.program))) throw new UsageError('--program requires an absolute path');
      if (verb === 'unbind' && options.program !== undefined) throw new UsageError('unbind takes no --program');
    }
  } catch (error) {
    io.stderr.write(`circular harness: ${error.message}\n${usage}`);
    return EXIT.USAGE;
  }
  try {
    const state = requireState(options);
    if (verb === 'list') {
      const { items: bindings, anchor: { harness_path } } = await savedHarnesses(state, { login: true });
      const candidates = await listCandidates(state);
      if (options.json) writeJson(io, { state, bindings, candidates, harness_path });
      else io.stdout.write(`Harness PATH: ${harness_path === null ? 'not set' : JSON.stringify(harness_path)}\n` + harnessTable(bindings, candidates));
      return EXIT.OK;
    }
    if (verb === 'path') {
      const { setAgentHarness } = await import('@circular/client');
      const answer = await withSession(state, session => setAgentHarness(session, { harnessPath: { budgetMs: LOGIN_BUDGET_MS } }),
        { roles: ROLES, target: { kind: 'Daemon' }, requestTimeoutMs: LOGIN_REQUEST_WAIT_MS });
      if (answer[0] !== 1n) throw refusalLine('SetAgentHarness', answer[1], 'LedgerTransition');
      const { changed } = answer[1];
      if (options.json) writeJson(io, { state, changed });
      else io.stdout.write(changed ? 'Saved the harness PATH.\n' : 'The saved harness PATH is unchanged.\n');
      return EXIT.OK;
    }
    const name = options.positional[1], program = verb === 'bind' ? options.program : null;
    return await applyBinding({
      kind: 'harness', command: 'SetAgentHarness', queryName: 'daemon.harnesses', state, name, program, io,
      set: () => setBinding(state, name, program, Object.keys(settings).length ? settings : undefined),
      readSaved: async () => {
        const row = (await listBindings(state)).find(binding => binding.name === name);
        return row && { program: row.saved, settings: row.saved_settings, version: row.version };
      },
    }, ({ receipt, settings, binding }) => {
      if (program !== null && binding?.version?.status === 'unsupported') {
        throw new Error(`${name}: ${versionSummary(binding.version)}`);
      }
      const done = program === null ? { state, unbound: name } : { state, bound: name, program, settings };
      if (options.json) writeJson(io, { ...done, ...receipt });
      else io.stdout.write(`${bindingResultText('harness', name, program, receipt)}\n`);
    });
  } catch (error) {
    if (error instanceof UsageError) { io.stderr.write(`circular harness: ${error.message}\n${usage}`); return EXIT.USAGE; }
    return failure(io, 'circular harness', error, { ...options, argv });
  }
}
