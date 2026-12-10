/** Terminal bindings are daemon settings, separate from harness bindings. */
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { EXIT, UsageError, failure, parseFlags, requireState, writeJson } from './common.mjs';
import { query, withSession } from './session.mjs';
import { applyBinding, bindingAnswerLost, bindingResultText, formatBindingTable, parseSettings } from './binding.mjs';

export const usage = `usage: circular terminal list --state <dir> [--json]
       circular terminal bind <name> --program <absolute-path> [--declaration <file>] [--setting <key>=<value> …] --state <dir> [--json]
       circular terminal unbind <name> --state <dir> [--json]

list    shows each saved terminal's name, program and declared destinations in a table.
        --json returns the saved bindings, including settings and egress.
bind    sends one SetAgentTerminal command. The daemon checks the name, executable and
        declaration, saves the entry under [agent] terminals in <state>/config.toml, and sends
        it to each root. The daemon writes no journal entry.
        --declaration sends the file's text unchanged; the daemon requires it for a first binding.
        Without --setting, saved settings are kept. With --setting, only the given values are saved.
        The saved binding's egress shows the destinations opened by its declaration.
unbind  sends the same command with no program: the daemon removes that name's entry.

If no reply arrives, bind and unbind check agent.terminals. Bind without --declaration exits 0
if the saved program and settings match. A bind with --declaration exits 4 because the query
does not return the declaration. Unbind exits 0 if the name is absent. Other unconfirmed
changes exit 4. You can repeat either command.

A terminal is selected independently of the harness.
The agent config's terminal field uses this binding name.
`;

/** Reader for agent.terminals, Operator for SetAgentTerminal. */
const ROLES = [1n, 4n];

async function listBindings(state) {
  const { agentTerminals, agentTerminalsPageFromValue } = await import('@circular/client');
  return withSession(state, async session => agentTerminalsPageFromValue(await query(session, agentTerminals.name)).items,
    { target: { kind: 'Daemon' } });
}

async function setBinding(state, name, program, declaration, settings) {
  const { setAgentTerminal, agentTerminals, agentTerminalsPageFromValue } = await import('@circular/client');
  return withSession(state, async session => {
    if (program !== null && settings === undefined) {
      const binding = agentTerminalsPageFromValue(await query(session, agentTerminals.name)).items.find(row => row.name === name);
      settings = binding?.settings ?? {};
    }
    try {
      const answer = await setAgentTerminal(session, {
        name, program,
        ...(program === null ? {} : { settings }),
        ...(declaration === undefined ? {} : { declaration }),
      });
      return { answer, settings };
    } catch (error) {
      throw bindingAnswerLost('SetAgentTerminal', error, settings);
    }
  }, { roles: ROLES, target: { kind: 'Daemon' } });
}

const egressText = egress => egress.join(', ') || 'none';

function terminalTable(bindings) {
  if (!bindings.length) return 'No terminals are bound for this state directory.\n';
  return formatBindingTable(['Name', 'Program', 'Egress'], bindings.map(({ name, program, egress }) =>
    [name, program, egressText(egress)]));
}

function writeSaved(io, options, state, name, program, binding, receipt) {
  const done = program === null ? { state, unbound: name }
    : { state, bound: name, program, settings: binding.settings, egress: binding.egress };
  if (options.json) writeJson(io, { ...done, ...receipt });
  else {
    io.stdout.write(`${bindingResultText('terminal', name, program, receipt)}\n`);
    if (program !== null) io.stdout.write(`egress: ${egressText(binding.egress)}\n`);
  }
}

export async function main(argv, io = process, { list = listBindings, set = setBinding } = {}) {
  let options, verb, settings;
  try {
    const parsed = parseSettings(argv);
    settings = parsed.settings;
    options = parseFlags(parsed.remaining, {
      values: { '--state': 'state', '--program': 'program', '--declaration': 'declaration' }, flags: { '--json': 'json' },
    });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    verb = options.positional[0];
    if (!['list', 'bind', 'unbind'].includes(verb)) throw new UsageError('choose list, bind or unbind');
    if (verb !== 'bind' && Object.keys(settings).length) throw new UsageError('--setting is only accepted by bind');
    if (verb !== 'bind' && options.declaration !== undefined) throw new UsageError('--declaration is only accepted by bind');
    if (verb !== 'bind' && options.program !== undefined) throw new UsageError(`${verb} takes no --program`);
    if (verb === 'list') {
      if (options.positional.length !== 1) throw new UsageError('list takes no positional arguments');
    } else {
      if (options.positional.length !== 2) throw new UsageError(`${verb} takes exactly one name`);
      if (verb === 'bind' && (!options.program || !path.isAbsolute(options.program))) throw new UsageError('--program requires an absolute path');
    }
  } catch (error) {
    io.stderr.write(`circular terminal: ${error.message}\n${usage}`);
    return EXIT.USAGE;
  }
  try {
    const state = requireState(options);
    if (verb === 'list') {
      const bindings = await list(state);
      if (options.json) writeJson(io, { state, bindings });
      else io.stdout.write(terminalTable(bindings));
      return EXIT.OK;
    }
    const name = options.positional[1], program = verb === 'bind' ? options.program : null;
    const declaration = options.declaration === undefined ? undefined : await readFile(options.declaration, 'utf8');
    const readSaved = async () => (await list(state)).find(row => row.name === name);
    return await applyBinding({
      kind: 'terminal', command: 'SetAgentTerminal', queryName: 'agent.terminals', state, name, program, declaration, io, readSaved,
      set: () => set(state, name, program, declaration, Object.keys(settings).length ? settings : undefined),
    }, async ({ binding, receipt }) => {
      if (program !== null && !binding) {
        binding = await readSaved();
        if (!binding) throw new Error(`agent.terminals does not show ${name} saved as ${program} yet`);
      }
      writeSaved(io, options, state, name, program, binding, receipt);
    });
  } catch (error) {
    if (error instanceof UsageError) { io.stderr.write(`circular terminal: ${error.message}\n${usage}`); return EXIT.USAGE; }
    return failure(io, 'circular terminal', error, { ...options, argv });
  }
}
