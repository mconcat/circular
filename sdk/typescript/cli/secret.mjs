import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { EXIT, TargetError, UsageError, failure, parseFlags, requireState, shellQuote, writeJson } from './common.mjs';

export const usage = `usage: circular secret list --state <dir> [--json]
       circular secret set <name> --state <dir> [--json]    (reads secret bytes from stdin)
       circular secret delete <name> --state <dir> [--json]

list    lists the secret names stored in <state>/secrets/ without reading or printing values.
set     writes stdin to <state>/secrets/<name> with mode 0600 inside a 0700 secrets directory.
delete  removes <state>/secrets/<name> if present.
`;

const ACTIONS = ['list', 'set', 'delete'];

export function validSecretName(name) {
  return typeof name === 'string'
    && name.length >= 1
    && name.length <= 128
    && name !== '.'
    && name !== '..'
    && !name.startsWith('.')
    && !/[\x00-\x1f\x7f\s/\\]/.test(name);
}

function ensureVaultRoot(state, { create = false } = {}) {
  const root = path.join(state, 'secrets');
  let stat;
  try {
    stat = fs.lstatSync(root);
  } catch (error) {
    if (error?.code === 'ENOENT') {
      if (!create) return null;
      fs.mkdirSync(root, { mode: 0o700 });
      fs.chmodSync(root, 0o700);
      stat = fs.lstatSync(root);
    } else {
      throw new TargetError(`secrets vault ${root}: ${error.message}`);
    }
  }
  if (stat.isSymbolicLink()) {
    throw new TargetError(`secrets vault ${root} is a symlink; Circular refuses symlinked secret directories`);
  }
  if (!stat.isDirectory()) {
    throw new TargetError(`secrets vault ${root} is not a directory`);
  }
  if (stat.uid !== process.getuid()) {
    throw new TargetError(`secrets vault ${root} is owned by another user`);
  }
  const mode = stat.mode & 0o7777;
  if (mode !== 0o700) {
    throw new TargetError(`secrets vault mode is ${mode.toString(8).padStart(4, '0')} (expected 0700). Run chmod 700 ${shellQuote(root)}`);
  }
  return root;
}

async function readStdinBytes(stdin) {
  const chunks = [];
  for await (const chunk of stdin) {
    chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
  }
  return Buffer.concat(chunks);
}

export async function main(argv, io = process) {
  let options;
  try {
    options = parseFlags(argv, {
      values: { '--state': 'state' },
      flags: { '--json': 'json' },
    });
    if (options.help) {
      io.stdout.write(usage);
      return EXIT.OK;
    }
    const [action, ...rest] = options.positional;
    if (!ACTIONS.includes(action)) {
      throw new UsageError(`expected one of ${ACTIONS.join(', ')}; see circular secret --help`);
    }
    const state = requireState(options);

    if (action === 'list') {
      if (rest.length > 0) throw new UsageError('secret list takes no positional arguments');
      const root = ensureVaultRoot(state, { create: false });
      const names = [];
      if (root) {
        for (const entry of fs.readdirSync(root)) {
          if (entry.startsWith('.')) continue;
          const file = path.join(root, entry);
          const stat = fs.lstatSync(file);
          if (stat.isSymbolicLink() || !stat.isFile()) {
            throw new TargetError(`secret entry ${JSON.stringify(entry)} is not a regular file`);
          }
          const mode = stat.mode & 0o7777;
          if (mode !== 0o600) {
            throw new TargetError(`secret entry ${JSON.stringify(entry)} mode is ${mode.toString(8).padStart(4, '0')} (expected 0600)`);
          }
          if (stat.size === 0) {
            throw new TargetError(`secret entry ${JSON.stringify(entry)} has an empty value`);
          }
          names.push(entry);
        }
        names.sort();
      }
      if (options.json) writeJson(io, { state, names });
      else if (names.length) io.stdout.write(`${names.join('\n')}\n`);
      return EXIT.OK;
    }

    if (rest.length !== 1) {
      throw new UsageError(`secret ${action} requires exactly one <name>`);
    }
    const [name] = rest;
    if (!validSecretName(name)) {
      throw new UsageError(`invalid secret name ${JSON.stringify(name)} (use 1..128 non-whitespace, non-slash characters without leading dot)`);
    }

    if (action === 'set') {
      const secretBytes = await readStdinBytes(io.stdin);
      if (secretBytes.length === 0) {
        throw new UsageError('secret value read from stdin must not be empty');
      }
      const root = ensureVaultRoot(state, { create: true });
      const target = path.join(root, name);
      try {
        const existing = fs.lstatSync(target);
        if (existing.isSymbolicLink() || !existing.isFile()) {
          throw new TargetError(`secret entry ${JSON.stringify(name)} exists and is not a regular file`);
        }
      } catch (error) {
        if (error instanceof TargetError) throw error;
        if (error?.code !== 'ENOENT') throw new TargetError(`secret ${JSON.stringify(name)}: ${error.message}`);
      }
      const tempName = `tmp_${process.pid}_${crypto.randomBytes(6).toString('hex')}`;
      const staging = path.join(root, tempName);
      const fd = fs.openSync(staging, fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_WRONLY, 0o600);
      try {
        fs.fchmodSync(fd, 0o600);
        let written = 0;
        while (written < secretBytes.length) {
          written += fs.writeSync(fd, secretBytes, written, secretBytes.length - written);
        }
        fs.fsyncSync(fd);
      } catch (error) {
        try { fs.closeSync(fd); } catch {   }
        try { fs.unlinkSync(staging); } catch {   }
        secretBytes.fill(0);
        throw new TargetError(`failed to write secret ${JSON.stringify(name)}: ${error.message}`);
      }
      fs.closeSync(fd);
      secretBytes.fill(0);
      fs.renameSync(staging, target);
      if (options.json) writeJson(io, { state, name, saved: true });
      else io.stdout.write(`saved ${name}\n`);
      return EXIT.OK;
    }

    const root = ensureVaultRoot(state, { create: false });
    let deleted = false;
    if (root) {
      const target = path.join(root, name);
      try {
        const stat = fs.lstatSync(target);
        if (stat.isSymbolicLink() || !stat.isFile()) {
          throw new TargetError(`secret entry ${JSON.stringify(name)} is not a regular file`);
        }
        fs.unlinkSync(target);
        deleted = true;
      } catch (error) {
        if (error instanceof TargetError) throw error;
        if (error?.code !== 'ENOENT') throw new TargetError(`failed to delete secret ${JSON.stringify(name)}: ${error.message}`);
      }
    }
    if (options.json) writeJson(io, { state, name, deleted });
    else io.stdout.write(deleted ? `deleted ${name}\n` : `absent ${name}\n`);
    return EXIT.OK;
  } catch (error) {
    return failure(io, 'circular secret', error, { json: options?.json, state: options?.state, argv });
  }
}
