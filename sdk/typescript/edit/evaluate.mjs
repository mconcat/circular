/** Private peer of crates/engine/src/kernel/harness_edit.rs's line relay. */
import fs from 'node:fs';
import { constants } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { createAuthoringEdgeResolverFactory } from '@circular/authoring';
import { OWNER_LOCAL_RESOURCE_CEILINGS as ceilings } from '@circular/client';
import { authoringSnapshotArgumentsValue, authoringSnapshotQueryResultFromValue } from '@circular/protocol/authoring-query';
import { scopeIdentityFromValue } from '@circular/protocol/establishment';
import { loadProgram, refusal } from './program.mjs';
import { writeCurrent } from './current.mjs';
import { circularSkill, publicInstruction, referencedDocuments } from './public-instructions.mjs';

const authoring = import.meta.resolve('@circular/authoring');
const { installCodeExecutionHost } = await import(new URL('./installed-host.js', authoring));
const { makeDiagnostic, protocolExecutionRejected } = await import(new URL('./lowering.js', authoring));
const { exceptionDiagnostic } = await import(new URL('./exception-diagnostic.js', authoring));
const { authoredModulePath } = await import(new URL('./declaration-names.js', import.meta.resolve('@circular/generator')));
const { encodeValueBeta, decodeValueBeta } = await import(new URL('./value.js', import.meta.resolve('@circular/protocol')));
const encode = value => Buffer.from(encodeValueBeta(value, ceilings)).toString('base64');
const decode = value => decodeValueBeta(Buffer.from(value, 'base64'), ceilings);
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
const reads = new Set(['authoring-snapshot', 'authoring.actor-ports', 'authoring.edit-admission', 'actor.catalog',
  'actor.create-admission', 'actor.configure-admission']);

function relaySession(input) {
  const answers = input[Symbol.asyncIterator]();
  async function read(name, args) {
    if (!reads.has(name)) throw new Error(`authoring.edit.query-not-allowed: ${name}`);
    write({ read: { name, args: encode(args) } });
    const line = await answers.next();
    if (line.done) throw new Error('authoring.edit.answer-missing');
    const answer = JSON.parse(line.value);
    if (answer === null || typeof answer !== 'object' || Object.keys(answer).length !== 1) {
      throw new Error('authoring.edit.answer-invalid');
    }
    if (typeof answer.rejected === 'string') {
      const rejected = authoringSnapshotQueryResultFromValue([2n, decode(answer.rejected)]);
      const error = refusal(protocolExecutionRejected(rejected).diagnostics);
      error.circularDiagnostics = error.diagnostics;
      throw error;
    }
    if (typeof answer.answer !== 'string') throw new Error('authoring.edit.answer-invalid');
    return decode(answer.answer);
  }
  return {
    async exchange(partition, verb, query) {
      if (partition !== 'Query' || verb !== 'Query') throw new Error('authoring.edit.submission-not-allowed');
      return { kind: { verb: 'QueryResult' }, payload: await read(query.name, query.args) };
    },
    async authoringSnapshot(scope, pageLimit) {
      const payload = await read('authoring-snapshot', authoringSnapshotArgumentsValue(scope));
      if (!Array.isArray(payload) || payload[0] !== 1n || payload[1]?.terminal !== 2n) {
        throw new Error('authoring.edit.snapshot-incomplete');
      }
      const page = payload[1], commands = [];
      const limit = pageLimit ?? Math.max(page.items.length, 1);
      if (!Number.isSafeInteger(limit) || limit <= 0) throw new Error('authoring.edit.page-limit-invalid');
      let anchor, offset = 0;
      do {
        const decoded = authoringSnapshotQueryResultFromValue([1n,
          { ...page, items: page.items.slice(offset, offset + limit) }]);
        anchor ??= decoded.value.anchor;
        commands.push(...decoded.value.items);
        offset += limit;
      } while (offset < page.items.length);
      return { status: 'accepted', value: { anchor, commands } };
    },
    edit() { throw new Error('authoring.edit.submission-not-allowed'); },
  };
}

function reference(folder, editing, skills) {
  const instructions = publicInstruction('AGENTS.md');
  if (instructions.path === null) throw new Error('Public AGENTS.md is absent from this installation');
  const documentRoot = path.dirname(instructions.path);
  if (editing) {
    const source = fs.readFileSync(new URL('../EDITING.md', authoring), 'utf8');
    const documents = referencedDocuments(documentRoot, fileURLToPath(new URL('../templates', import.meta.url)));
    const text = source.replaceAll('{{NODE_FOLDER}}', () => folder)
      .replaceAll('{{PUBLIC_INSTRUCTION}}', () => instructions.path)
      .replaceAll('{{REFERENCE_DIRECTORY}}', () => path.join(documentRoot, 'reference'))
      .replaceAll('{{REFERENCED_DOCUMENTS}}', () => documents.map(row =>
        `| ${row.name} | ${row.path === null ? 'not in this installation' : `\`${row.path}\``} |`).join('\n'));
    fs.writeFileSync(path.join(folder, 'EDITING.md'), text);
  }
  if (skills !== undefined) {
    const source = circularSkill();
    if (source.path === null) throw new Error('Public circular SKILL.md is absent from this installation');
    const destination = path.join(skills, 'skills', 'circular');
    fs.mkdirSync(destination, { recursive: true, mode: 0o700 });
    const locations = `\n## Documents in this installation\n\n`
      + `- Public AGENTS.md: \`${instructions.path}\`\n`
      + `- Reference directory: \`${path.join(documentRoot, 'reference')}\`\n`;
    fs.writeFileSync(path.join(destination, 'SKILL.md'), source.text + locations, { mode: 0o600 });
  }
}

function moveModules(folder, program, source) {
  const copies = path.join(folder, program.replace(/\.ts$/, ''));
  for (const [name, bytes] of source.modules) {
    if (name === source.entry || !authoredModulePath(name)) continue;
    const copy = path.join(copies, ...name.split('/'));
    fs.mkdirSync(path.dirname(copy), { recursive: true, mode: 0o700 });
    fs.writeFileSync(copy, bytes, { flag: 'wx', mode: 0o600 });
    const file = path.join(folder, ...name.split('/'));
    let now = null;
    try { now = fs.readFileSync(file); } catch (error) { if (error.code !== 'ENOENT') throw error; }
    if (now?.equals(bytes)) fs.rmSync(file);
  }
}

const diagnosticsOf = error => error.diagnostics ?? error.circularDiagnostics
  ?? [exceptionDiagnostic(makeDiagnostic('Host', 'authoring.host.adapter-failed'), error)];
/** A saved diagnostic ends the relay with failed. A write error with an OS errno ends it with fault. */
function writeDiagnostics(file, error) {
  try {
    fs.writeFileSync(file, JSON.stringify(diagnosticsOf(error),
      (_key, value) => typeof value === 'bigint' ? `${value}n` : value, 2) + '\n');
  } catch (failure) {
    process.stderr.write(`${failure.message}\n`);
    const errno = constants.errno[failure.code];
    if (errno !== undefined) write({ fault: errno });
    return;
  }
  write({ failed: true });
}

/**
 * The node folder's current.ts: the program standing now in the scope this agent stands in, read
 * through its Edit hand and written by the function the `circular edit` approval uses. It is a
 * disposable copy. A failed read or reconstruction removes current.ts (`writeCurrent`). On failure,
 * the evaluator reports failed only after saving current.diagnostics.json. A run that does not reach
 * its end leaves both files as they stood when it stopped.
 */
async function current(folder, scope, input) {
  const diagnostics = path.join(folder, 'current.diagnostics.json');
  try {
    await writeCurrent(folder, relaySession(input), scope);
    fs.rmSync(diagnostics, { force: true });
    write({ current: true });
    return 0;
  } catch (error) {
    writeDiagnostics(diagnostics, error);
    process.stderr.write(`${error.message}\n`);
    return 1;
  }
}

export async function main(args) {
  if (args[0] === '--reference') {
    try {
      let next = 2;
      const editing = args[next] === '--editing';
      if (editing) next++;
      const skills = args[next] === '--skills' ? args[next + 1] : undefined;
      if (skills !== undefined) next += 2;
      if (!args[1] || next !== args.length || (!editing && skills === undefined)
          || (skills !== undefined && !path.isAbsolute(skills))) {
        throw new Error('usage: circular __edit-evaluate --reference <node folder> [--editing] [--skills <absolute folder>]');
      }
      reference(path.resolve(args[1]), editing, skills);
      return 0;
    } catch (error) {
      process.stderr.write(`${error.message}\n`);
      return 1;
    }
  }
  if (args[0] === '--current') {
    let scope;
    try {
      if (args.length !== 4 || args[2] !== '--scope') throw new Error('usage: circular __edit-evaluate --current <node folder> --scope <scope>');
      scope = scopeIdentityFromValue(decode(args[3]));
    } catch (error) {
      process.stderr.write(`${error.message}\n`);
      return 1;
    }
    const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
    try { return await current(path.resolve(args[1]), scope, input); }
    finally { input.close(); process.stdin.pause(); }
  }
  let diagnostics, input;
  try {
    const [program, commitOption, commitId, diagnosticsOption, filename, scopeOption, scopeValue] = args;
    if (args.length !== 7 || commitOption !== '--commit-id' || diagnosticsOption !== '--diagnostics' || scopeOption !== '--scope') {
      throw new Error('usage: circular __edit-evaluate <program> --commit-id <hex> --diagnostics <relative name> --scope <scope>');
    }
    if (path.isAbsolute(filename) || path.dirname(filename) !== 'edits' || !filename.endsWith('.diagnostics.json')) {
      throw new Error('diagnostics must name edits/<name>.diagnostics.json');
    }
    diagnostics = filename;
    if (!/^(?:[\da-f]{2})+$/i.test(commitId)) throw new Error('commit-id must contain hexadecimal bytes');
    const scope = scopeIdentityFromValue(decode(scopeValue));
    const folder = process.cwd();
    const source = loadProgram(path.resolve(program), folder, folder);
    moveModules(folder, program, source);
    input = createInterface({ input: process.stdin, crlfDelay: Infinity });
    const session = relaySession(input);
    const snapshot = await session.authoringSnapshot(scope);
    const host = installCodeExecutionHost({ session }, createAuthoringEdgeResolverFactory, true);
    const result = await host.execute(source, {
      targetScope: snapshot.value.anchor.scope,
      commitId: Buffer.from(commitId, 'hex'),
      expectedRevision: snapshot.value.anchor.authoringRevision,
      expectedEnvironment: snapshot.value.anchor.environment,
      currentSnapshot: snapshot.value,
    });
    if (result.status !== 'prepared') throw refusal(result.diagnostics);
    write({ edit: encode(result.body) });
    return 0;
  } catch (error) {
    if (diagnostics !== undefined) writeDiagnostics(diagnostics, error);
    process.stderr.write(`${error.message}\n`);
    return 1;
  } finally {
    input?.close();
    process.stdin.pause();
  }
}
