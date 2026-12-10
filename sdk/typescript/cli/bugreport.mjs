import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { EXIT, UsageError, cliIdentity, packageRoot, parseFlags, pipelineTarget, requirePipeline, requireState, siblingProgram, socketPath, writeJson } from './common.mjs';
import { healthOf, holdingPid, installedDaemon, operatingLogPath, rootDiagnosticsPath } from './daemon.mjs';
import { INSTALLED_PROGRAMS, diagnose } from './doctor.mjs';
import { withSession, query, plain } from './session.mjs';

export const usage = `usage: circular bugreport [--state <dir>] [--pipeline <hex>] [--out <absolute-file>] [--lines <n>]

Writes a JSON file locally and prints its path. Nothing is uploaded. The default path is
~/circular-bugreport-<timestamp>.json. It runs the same checks as circular doctor.
See circular doctor --help for details.

It carries the doctor rows, the installed versions and their paths, daemon.health, the
published pipeline list, and the tail of the daemon's operating log with obvious secrets
redacted. With --pipeline it also reports pipeline.health, how many journal records are on the
first page, whether that page is the last, and the tail of that pipeline's lines in
<state>/pipelines/<hex>/diagnostics.log with obvious secrets redacted; without it no pipeline's
records or diagnostics are read.
The report omits the journal file, config.toml and SDK source files. Only known patterns are
redacted from log excerpts. Check the report for sensitive data before sharing it.
`;

const SECRET_PATTERNS = Object.freeze([
  /\b(?:sk|pk|ghp|gho|ghs|github_pat|xox[abprs])[-_][A-Za-z0-9_-]{16,}/g,
  /\b(?:Bearer|Basic)\s+[A-Za-z0-9+/=._-]{16,}/gi,
  /\b(?:api[_-]?key|secret|token|password|passwd|authorization)\b\s*[:=]\s*\S+/gi,
  /\b[A-Za-z0-9+/]{40,}={0,2}\b/g,
]);

export function redact(text) {
  let redacted = text;
  for (const pattern of SECRET_PATTERNS) redacted = redacted.replaceAll(pattern, '<redacted>');
  return redacted;
}

export function storageCensus(state) {
  const census = [];
  const walk = (directory, relative) => {
    let entries;
    try { entries = fs.readdirSync(directory, { withFileTypes: true }); }
    catch (error) { census.push({ path: relative, error: error.code ?? error.message }); return; }
    let files = 0;
    let bytes = 0;
    for (const entry of entries) {
      const full = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === 'node_modules') { census.push({ path: path.join(relative, entry.name), skipped: 'installed SDK copy' }); continue; }
        walk(full, path.join(relative, entry.name));
        continue;
      }
      files += 1;
      try { bytes += fs.statSync(full).size; } catch {   }
    }
    census.push({ path: relative, files, bytes });
  };
  walk(state, '.');
  return census.sort((left, right) => (left.path < right.path ? -1 : 1));
}

export function rootDiagnosticsTail(state, pipeline, lines) {
  const file = rootDiagnosticsPath(state, pipeline);
  const tail = { path: file, present: fs.existsSync(file), tail: null, redacted: true };
  if (tail.present) {
    const head = `pipeline ${pipeline}: `;
    const own = fs.readFileSync(file, 'utf8').split('\n')
      .filter(line => line.startsWith(head)).map(line => line.slice(head.length));
    tail.tail = redact(own.slice(Math.max(0, own.length - lines)).join('\n')).split('\n');
  }
  return tail;
}

export async function recordCensus(state, pipeline, limit = 4096) {
  try {
    return await withSession(state, async session => {
      const { records, recordsPageFromValue } = await import('@circular/client');
      const firstPage = {
        exchange: (partition, verb, request) => session.exchange(partition, verb, { ...request, page: { limit: BigInt(limit) } }),
      };
      const page = recordsPageFromValue(await query(firstPage, records.name, { scope: [] }));
      return { measured: true, counted: page.items.length, complete: page.terminal === 2n };
    }, { target: pipelineTarget(pipeline) });
  } catch (error) {
    return { measured: false, diagnostic: error.rejection?.message ?? error.message };
  }
}

export async function collect({ state, pipeline, launcher, lines }) {
  const identity = await cliIdentity();
  const report = {
    schema: 'circular-bugreport/1',
    writtenAt: new Date().toISOString(),
    platform: { platform: process.platform, release: os.release(), arch: process.arch, node: process.versions.node },
    cli: { version: identity.version, commit: identity.commit, packageRoot },
    installed: Object.fromEntries(INSTALLED_PROGRAMS.map(name => [name, siblingProgram(name, launcher).path])),
    installedDaemonVersion: installedDaemon(launcher).version,
    state: state ?? null,
    doctor: await diagnose({ state, pipeline, launcher }),
  };
  if (state === null) return report;
  report.socket = socketPath(state);
  report.pid = holdingPid(state);
  const reachable = await healthOf(state);
  report.daemonHealth = reachable.answering ? reachable.health : null;
  report.daemonHealthDiagnostic = reachable.answering ? null : reachable.diagnostic;
  report.pipelines = reachable.answering ? reachable.pipelines : null;
  report.storage = storageCensus(state);
  report.pipeline = null;
  const opening = report.pipelines?.find(root => (root.project ?? root.site) === pipeline)?.execution === 'opening';
  if (pipeline !== undefined && opening) {
    const diagnostic = `pipeline ${pipeline} is opening`;
    report.pipeline = { project: pipeline, health: null, healthDiagnostic: diagnostic,
      records: { measured: false, diagnostic }, diagnosticsLog: rootDiagnosticsTail(state, pipeline, lines) };
  } else if (pipeline !== undefined) {
    report.pipeline = { project: pipeline, health: null, healthDiagnostic: null, records: null, diagnosticsLog: null };
    try {
      const { pipelineHealthPageFromValue } = await import('@circular/client');
      report.pipeline.health = await withSession(state, async session =>
        plain(pipelineHealthPageFromValue(await query(session, 'pipeline.health'))), { target: pipelineTarget(pipeline) });
    } catch (error) { report.pipeline.healthDiagnostic = error.message; }
    report.pipeline.records = await recordCensus(state, pipeline);
    report.pipeline.diagnosticsLog = rootDiagnosticsTail(state, pipeline, lines);
  }
  const log = operatingLogPath(state);
  report.operatingLog = { path: log, present: fs.existsSync(log), tail: null, redacted: true };
  if (report.operatingLog.present) {
    const text = fs.readFileSync(log, 'utf8').split('\n');
    report.operatingLog.tail = redact(text.slice(Math.max(0, text.length - lines)).join('\n')).split('\n');
  }
  return report;
}

export async function main(argv, io = process, launcher = process.argv[1]) {
  let options;
  try {
    options = parseFlags(argv, { values: { '--state': 'state', '--pipeline': 'pipeline', '--out': 'out', '--lines': 'lines' }, flags: {} });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    if (options.positional.length) throw new UsageError('bugreport takes no positional arguments');
    if (options.out !== undefined && !path.isAbsolute(options.out)) throw new UsageError('--out requires an absolute file path');
    if (options.pipeline !== undefined) {
      requirePipeline(options);
      if (options.state === undefined) throw new UsageError('--pipeline requires --state');
    }
  } catch (error) {
    io.stderr.write(`circular bugreport: ${error.message}\n${usage}`);
    return EXIT.USAGE;
  }
  const lines = options.lines === undefined ? 500 : Number(options.lines);
  if (!Number.isSafeInteger(lines) || lines <= 0) {
    io.stderr.write(`circular bugreport: --lines must be a positive integer\n${usage}`);
    return EXIT.USAGE;
  }
  try {
    const state = options.state === undefined ? null : requireState(options);
    const report = await collect({ state, pipeline: options.pipeline, launcher, lines });
    const stamp = report.writtenAt.replaceAll(':', '-');
    const out = options.out ?? path.join(os.userInfo().homedir, `circular-bugreport-${stamp}.json`);
    fs.writeFileSync(out, `${JSON.stringify(report, null, 2)}\n`, { mode: 0o600 });
    io.stdout.write(`${out}\n`);
    io.stderr.write('circular bugreport: nothing was uploaded. Review the file before sharing it.\n');
    return EXIT.OK;
  } catch (error) {
    if (error instanceof UsageError) { io.stderr.write(`circular bugreport: ${error.message}\n${usage}`); return EXIT.USAGE; }
    io.stderr.write(`circular bugreport: ${error.message}\n`);
    return EXIT.FAILED;
  }
}
