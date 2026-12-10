import path from 'node:path';
import fs from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { connect } from './frames.mjs';
import { noDaemon } from '../renderer/reasons.mjs';

const fail = code => Object.assign(new Error(code), { code });
const parsed = text => { try { return JSON.parse(text); } catch { return undefined; } };
const commandEvidence = (value, stderr) => {
  const error = value?.error;
  const written = error !== null && typeof error === 'object' && typeof error.message === 'string';
  return { ...(written ? { error } : {}), stderr: stderr || null };
};
const unavailable = (value, stderr) => Object.assign(fail('CLI_STATUS_UNAVAILABLE'), { evidence: commandEvidence(value, stderr) });

export const installedCli = executable => path.resolve(path.dirname(executable), '../../..', 'circular');

export function runCli(program, args, stdin) {
  return new Promise((resolve, reject) => {
    const child = execFile(program, args, (error, stdout, stderr) => {
      if (error && typeof error.code !== 'number') return reject(fail('CLI_UNAVAILABLE'));
      resolve({ code: error?.code ?? 0, stdout, stderr });
    });
    if (stdin !== undefined) child.stdin?.end(stdin);
  });
}

export async function daemonStatus({ state, cli, run = runCli }) {
  const result = await run(cli, ['daemon', 'status', '--state', state, '--json']);
  const value = parsed(result.stdout);
  if (![0, 1].includes(result.code) || typeof value?.running !== 'boolean' ||
      typeof value.answering !== 'boolean' || value.state !== state) throw unavailable(value, result.stderr);
  return value;
}

export async function attachState({ state, cli, run = runCli, open = connect }) {
  if (!state) throw fail('STATE_REQUIRED');
  try { return await open({ state }); }
  catch (error) {
    if (!noDaemon.has(error?.code)) throw error;
    let presence;
    try { presence = await daemonStatus({ run, cli, state }); }
    catch (probe) { throw probe?.code === 'CLI_UNAVAILABLE' ? error : probe; }
    if (presence.running && !presence.answering) throw fail('DAEMON_NOT_ANSWERING');
    throw error;
  }
}

export async function startDaemon({ state, cli, run = runCli, open = connect }) {
  if (!state) throw fail('STATE_REQUIRED');
  const started = await run(cli, ['daemon', 'start', '--state', state, '--json']);
  if (started.code === 0) return attachState({ state, cli, run, open });
  const value = parsed(started.stdout);
  if (value?.state !== state || value.started !== false || typeof value.reason !== 'string')
    throw unavailable(value, started.stderr);
  throw Object.assign(fail('CLI_START_FAILED'),
    { evidence: { reason: value.reason, logTail: value.logTail ?? null, log: value.log ?? null } });
}

const isRecord = value => value != null && typeof value === 'object' &&
  (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null);
const harnessName = name => typeof name === 'string' && /^[A-Za-z0-9._-]+$/.test(name);
const setupFailure = (step, result, harness) => ({
  code: 'CLI_SETUP_FAILED',
  evidence: { step, ...(harness === undefined ? {} : { harness }), stdout: result.stdout, ...commandEvidence(parsed(result.stdout), result.stderr) },
});

export async function setupState({ state, cli, setup, run = runCli }) {
  const { pipeline, harness, programs } = setup ?? {};
  if (!canStandGuide({ state, pipeline }) || !harnessName(harness) || !isRecord(programs) ||
      !Object.entries(programs).every(([name, file]) => harnessName(name) && typeof file === 'string' && path.isAbsolute(file))) throw fail('STATE_REQUIRED');
  let pathFailure;
  try {
    const refreshed = await run(cli, ['harness', 'path', '--state', state, '--json']);
    const receipt = parsed(refreshed.stdout);
    if (refreshed.code !== 0 || receipt?.state !== state || typeof receipt.changed !== 'boolean') pathFailure = setupFailure('harness-path', refreshed);
  } catch (error) {
    pathFailure = { code: 'CLI_SETUP_FAILED', evidence: { step: 'harness-path', error: { code: error.code, message: error.message } } };
  }
  try {
    const actors = await deploySetup({ state, cli, run, pipeline, harness, programs });
    return { setup: true, actors, ...(pathFailure && { pathFailure }) };
  } catch (error) {
    if (pathFailure) error.evidence = { ...error.evidence, pathFailure };
    throw error;
  }
}

async function deploySetup({ state, cli, run, pipeline, harness, programs }) {
  const failed = (step, result, name) => Object.assign(new Error('CLI_SETUP_FAILED'), setupFailure(step, result, name));
  const listed = await run(cli, ['harness', 'list', '--state', state, '--json']);
  const harnesses = parsed(listed.stdout);
  if (listed.code !== 0 || harnesses?.state !== state || !Array.isArray(harnesses.bindings) ||
      !Array.isArray(harnesses.candidates) ||
      !harnesses.bindings.every(row => typeof row?.name === 'string') ||
      !harnesses.candidates.every(row => typeof row?.name === 'string' &&
        (row.found === null || typeof row.found === 'string'))) throw failed('harness-list', listed);
  const candidates = new Map(harnesses.candidates.map(row => [row.name, row]));
  const names = new Set([harness, ...candidates.keys(), ...Object.keys(programs)]);
  for (const name of names) {
    const candidate = candidates.get(name);
    const binding = harnesses.bindings.find(row => row.name === name);
    const file = (Object.hasOwn(programs, name) ? programs[name] : null) ?? binding?.saved ?? candidate?.found;
    if (!file) {
      if (name !== harness) continue;
      throw failed('harness-bind', { stdout: '', stderr: 'The selected harness has no program. Choose its executable and try again.' }, harness);
    }
    const unsupported = (file === candidate?.found && candidate.version?.status === 'unsupported')
      || (file === binding?.saved && binding.version?.status === 'unsupported');
    if (unsupported && name !== harness) continue;
    if (!unsupported && file === binding?.saved) continue;
    const bound = await run(cli, ['harness', 'bind', name, '--program', file, '--state', state, '--json']);
    if (bound.code !== 0) throw failed('harness-bind', bound, name);
    if (unsupported) throw failed('harness-bind', { stdout: bound.stdout, stderr: 'The selected harness version is unsupported.' }, name);
  }
  const result = await run(cli, ['template', 'deploy', 'terminal-agent', '--state', state, '--pipeline', pipeline, '--if-unauthored', '--harness', harness]);
  const agent = parsed(result.stdout);
  if (result.code !== 0 || typeof agent?.committed !== 'boolean' || (agent.committed && !Array.isArray(agent.actors))) throw failed('deploy', result);

  try {
    const guide = await standGuide({ state, pipeline, cli, run });
    return [...(agent.committed ? agent.actors : []), ...guide.actors];
  } catch (error) {
    throw Object.assign(fail('CLI_SETUP_FAILED'), { evidence: { step: 'deploy-guide', ...error.evidence } });
  }
}

export function canStandGuide({ state, pipeline }) {
  return Boolean(state) && typeof pipeline === 'string' && /^[0-9a-f]{64}$/.test(pipeline);
}

export async function standGuide({ state, pipeline, cli, run = runCli }) {
  let result;
  try { result = await run(cli, ['template', 'deploy', 'getting-started', '--state', state, '--pipeline', pipeline]); }
  catch (error) {
    throw Object.assign(fail('GUIDE_OPEN_FAILED'), { evidence: { error: { code: error.code, message: error.message } } });
  }
  const value = parsed(result.stdout);
  if (result.code !== 0 || value?.committed !== true || !Array.isArray(value.actors))
    throw Object.assign(fail('GUIDE_OPEN_FAILED'), { evidence: { stdout: result.stdout, ...commandEvidence(value, result.stderr) } });
  return { actors: value.actors };
}

export async function manageSecrets({ state, cli, secrets, run = runCli }) {
  if (!state) throw fail('STATE_REQUIRED');
  const { op, name, value } = secrets ?? {};
  if (op === 'list') {
    const result = await run(cli, ['secret', 'list', '--state', state, '--json']);
    const body = parsed(result.stdout);
    if (result.code !== 0 || body?.state !== state || !Array.isArray(body.names))
      throw Object.assign(fail('CLI_SECRET_FAILED'), { evidence: commandEvidence(body, result.stderr) });
    return { names: body.names };
  }
  if (op === 'set') {
    if (typeof name !== 'string' || typeof value !== 'string' || !value.length)
      throw fail('SECRET_INPUT_INVALID');
    const result = await run(cli, ['secret', 'set', name, '--state', state, '--json'], value);
    const body = parsed(result.stdout);
    if (result.code !== 0 || body?.saved !== true)
      throw Object.assign(fail('CLI_SECRET_FAILED'), { evidence: commandEvidence(body, result.stderr) });
    return { saved: true, name: body.name };
  }
  if (op === 'delete') {
    if (typeof name !== 'string') throw fail('SECRET_INPUT_INVALID');
    const result = await run(cli, ['secret', 'delete', name, '--state', state, '--json']);
    const body = parsed(result.stdout);
    if (result.code !== 0 || typeof body?.deleted !== 'boolean')
      throw Object.assign(fail('CLI_SECRET_FAILED'), { evidence: commandEvidence(body, result.stderr) });
    return { deleted: body.deleted, name: body.name };
  }
  throw fail('SECRET_INPUT_INVALID');
}

export async function setupOrGuide(request, { state, cli, allowSetup = true, openGuide, run }) {
  if (Object.hasOwn(request ?? {}, 'secrets')) {
    try { return await manageSecrets({ state, cli, secrets: request.secrets, run }); }
    catch (error) { return { code: error.code ?? 'CLI_SECRET_FAILED', ...(error.evidence && { evidence: error.evidence }) }; }
  }
  if (Object.hasOwn(request ?? {}, 'setup')) {
    if (!allowSetup) return { code: 'STATE_REQUIRED' };
    try { return await setupState({ state, cli, setup: request.setup, run }); }
    catch (error) { return { code: error.code ?? 'CLI_SETUP_FAILED', ...(error.evidence && { evidence: error.evidence }) }; }
  }
  if (request?.reveal === 'guide') {
    const pipeline = request.pipeline;
    if (!canStandGuide({ state, pipeline })) return openGuide ? openGuide() : { code: 'BRIDGE_UNAVAILABLE' };
    try { return await standGuide({ state, cli, pipeline, run }); }
    catch (error) { return { code: 'GUIDE_OPEN_FAILED', evidence: error.evidence }; }
  }
}

export async function stopDaemon({ state, cli, run = runCli }) {
  if (!state) throw fail('STATE_REQUIRED');
  const result = await run(cli, ['daemon', 'stop', '--state', state, '--json']);
  const value = parsed(result.stdout);
  if (value?.state !== state || typeof value.stopped !== 'boolean') throw unavailable(value, result.stderr);
  if (result.code !== 0) throw Object.assign(fail('CLI_STOP_FAILED'), { evidence: { reason: value.reason ?? null } });
  return { stopped: value.stopped };
}

export const RECENT_FILE = 'ui.json';
export const RECENT_LIMIT = 32;
const VERSION = 1;
async function readPreferences(file) {
  let text;
  try { text = await fs.readFile(file, 'utf8'); }
  catch (error) { if (error.code === 'ENOENT') return { version: VERSION }; throw fail('RECENT_READ_FAILED'); }
  let value;
  try { value = JSON.parse(text); } catch { throw fail('RECENT_INVALID'); }
  const paths = value?.recent_state_locations ?? [];
  if (!value || typeof value !== 'object' || Array.isArray(value) || value.version !== VERSION ||
      !Array.isArray(paths) || paths.some(p => typeof p !== 'string')) throw fail('RECENT_INVALID');
  return value;
}
export async function readRecent(file) {
  return ((await readPreferences(file)).recent_state_locations ?? []).slice(0, RECENT_LIMIT);
}
export async function rememberState(file, state) {
  if (!state) throw fail('STATE_REQUIRED');
  const preferences = await readPreferences(file);
  const paths = [state, ...(preferences.recent_state_locations ?? []).filter(p => p !== state)].slice(0, RECENT_LIMIT);
  try {
    await fs.mkdir(path.dirname(file), { recursive: true });
    const staging = `${file}.tmp`;
    await fs.writeFile(staging, JSON.stringify({ ...preferences, recent_state_locations: paths }, null, 2) + '\n');
    await fs.rename(staging, file);
  } catch { throw fail('RECENT_WRITE_FAILED'); }
  return paths;
}

export async function chooseState(dialog) {
  const result = await dialog.showOpenDialog({ title: 'Open Project', message: 'Choose a project folder',
    buttonLabel: 'Open', properties: ['openDirectory', 'showHiddenFiles'] });
  return result.canceled ? undefined : result.filePaths[0];
}

export async function stateFolder(state, stat = fs.stat) {
  let entry;
  try { entry = await stat(state); }
  catch (error) {
    if (error?.code === 'ENOENT' || error?.code === 'ENOTDIR') throw fail('PROJECT_FOLDER_MISSING');
    throw Object.assign(fail('PROJECT_FOLDER_UNREADABLE'), { evidence: { errno: error?.code ?? null } });
  }
  if (!entry.isDirectory()) throw fail('PROJECT_FOLDER_MISSING');
}

export async function createState(dialog, { recent = [], home, mkdir = fs.mkdir } = {}) {
  const near = recent.length ? path.dirname(recent[0]) : home;
  const result = await dialog.showSaveDialog({ title: 'New Project', message: 'Choose a name and location for the project folder',
    buttonLabel: 'Create', nameFieldLabel: 'Project:', properties: ['createDirectory', 'showHiddenFiles'],
    ...(near ? { defaultPath: path.join(near, 'Untitled') } : {}) });
  if (result.canceled || !result.filePath) return undefined;
  try { await mkdir(result.filePath, { mode: 0o700 }); }
  catch (error) { throw fail(error?.code === 'EEXIST' ? 'PROJECT_EXISTS' : 'PROJECT_CREATE_FAILED'); }
  return result.filePath;
}
