import path from 'node:path';
import { agentHarnessCandidates, agentHarnessCandidatesPageFromValue } from '@circular/client';
import { parseFlags, UsageError } from '../../cli/common.mjs';
import { query, withSession } from '../../cli/session.mjs';
import { shopDirectory } from '../getting-started/shop/server.mjs';

export const usage = 'usage: circular template deploy terminal-agent --state <dir> --pipeline <hex> [--harness <name>]';

export function parseArguments(argv) {
  const options = parseFlags(argv, { values: { '--state': 'state', '--pipeline': 'pipeline', '--harness': 'harness' } });
  if (options.positional.length) throw new UsageError(usage);
  if (options.harness !== undefined && !/^[A-Za-z0-9._-]+$/.test(options.harness)) {
    throw new UsageError('--harness accepts letters, digits, dots, underscores and hyphens');
  }
  return options;
}

export async function prepare({ state, harness = 'claude' }) {
  const candidates = await withSession(state, async session => {
    const answer = await query(session, agentHarnessCandidates.name, null);
    return agentHarnessCandidatesPageFromValue(answer).items;
  }, { target: { kind: 'Daemon' } });
  const candidate = candidates.find(row => row.name === harness);
  const pty = candidate?.transports.includes('pty');
  const config = { harness, ...(pty && { transport: 'pty' }) };
  if (candidate?.config_keys.includes('capabilities.Edit')) config.capabilities = { Edit: { approval: 'required' } };
  if (candidate?.config_keys.includes('instructions')) {
    const guide = path.resolve(import.meta.dirname, '../getting-started/GUIDE.md');
    config.instructions = 'When asked to change this pipeline, first read EDITING.md and current.ts in your node folder and follow EDITING.md. '
      + `Only if the person asks for the Getting started tutorial or tour, read \`${guide}\` and use \`${shopDirectory()}\` as the shop folder.`;
  }
  const request = pty ? 'terminal.in.keys.mount("agent", "request");' : `export const draft = input({ label: "prompt" }).label("Draft").at(540, 660).size(800, 240);
draft.mount("agent", "request");
draft.into(terminal.in.turn);`;
  const program = `import { agent, ${pty ? '' : 'input, '}tap } from "@circular/core";

const terminal = agent(${JSON.stringify(config, null, 2)}).at(540, 0).size(800, 600);
export { terminal as agent };

${request}

export const activity = tap().view("transcript", { heading: "Activity" })
  .at(1400, 60).size(480, 480);
terminal.out.record.into(activity);
`;
  return { entry: 'main.ts', modules: new Map([['main.ts', Buffer.from(program)]]) };
}
