import fs from 'node:fs';
import path from 'node:path';
import { parseFlags, UsageError } from '../../cli/common.mjs';
import { ensureShopRunning, shopDirectory } from './shop/server.mjs';

export const usage = 'usage: circular template deploy getting-started --state <dir> --pipeline <hex>';

export function parseArguments(argv) {
  const options = parseFlags(argv, { values: { '--state': 'state', '--pipeline': 'pipeline' } });
  if (options.positional.length) throw new UsageError(usage);
  return options;
}

function renderNote(note, templateSource) {
  const program = templateSource.replace('$NOTE', () => JSON.stringify(note));
  return { entry: 'main.ts', modules: new Map([['main.ts', Buffer.from(program)]]) };
}

export function prepare({ state, template = import.meta.dirname } = {}) {
  const note = fs.readFileSync(new URL('./note.md', import.meta.url), 'utf8');
  const templateSource = fs.readFileSync(new URL('./program.ts', import.meta.url), 'utf8');
  if (!state) return renderNote(note, templateSource);
  const serverPath = path.resolve(template, 'shop/server.mjs');
  return ensureShopRunning({ directory: shopDirectory(), serverPath }).then(shop => {
    if (shop.ok) return renderNote(note, templateSource);
    const quotedServer = `'${serverPath.replaceAll("'", "'\\''")}'`;
    const statusBlock = `\n\nShop status: \`${shop.code}\` — the local tutorial shop on \`127.0.0.1:18770\` did not start automatically (${shop.detail}). Freeform work is unaffected. Before starting the tutorial, run \`node ${quotedServer}\` in a terminal.\n`;
    return renderNote(note.trimEnd() + statusBlock, templateSource);
  });
}
