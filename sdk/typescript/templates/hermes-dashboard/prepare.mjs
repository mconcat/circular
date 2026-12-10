import fs from 'node:fs';
import { scopedProgram } from '../deployment.mjs';
import { parseFlags, UsageError, TargetError } from '../../cli/common.mjs';
import { ERROR_EVIDENCE_FIELDS, WARNING_EVIDENCE_FIELDS, NORMAL_EVIDENCE_FIELDS } from '../agent-session-monitor/prepare.mjs';
import { PATH_PATTERN, LINE_PATTERN, NORMALIZATION_TRANSFORM, CONTENTION_PREDICATE } from './source-adapter.mjs';

export const usage = 'usage: circular template deploy hermes-dashboard --state <dir> --pipeline <hex> --root <profiles dir> --agents <name,name,…> [--log-file gateway.log] [--poll-ms 2000] [--stall-quiet-ms 300000] [--glob <pattern>] [--scope <name>] [--skip-preflight]';
export function parseArguments(argv) {
  const options = parseFlags(argv, { values: { '--state': 'state', '--pipeline': 'pipeline', '--scope': 'scope', '--root': 'root', '--agents': 'agents',
    '--glob': 'glob', '--log-file': 'logFile', '--poll-ms': 'pollMs',
    '--stall-quiet-ms': 'stallQuietMs' }, flags: { '--skip-preflight': 'skipPreflight' } });
  if (options.positional.length) throw new UsageError(usage);
  try { return hermesOptions({ scope: 'hermes-dashboard', ...options, agents: options.agents?.split(',').filter(Boolean) }); }
  catch (error) { throw new UsageError(error.message); }
}

export const DEFAULTS = Object.freeze({
  logFile: "gateway.log",
  pollMs: 2000n,
  stallQuietMs: 300_000n,
});

/** The option names the engine reads as `Int` milliseconds. */
export const MILLISECOND_OPTIONS = Object.freeze(["pollMs", "stallQuietMs"]);

const AGENT_NAME = /^[a-z][a-z0-9_]*$/;

function milliseconds(name, value) {
  const millis = typeof value === "bigint" ? value : BigInt(value);
  if (typeof value === "number" && !Number.isSafeInteger(value)) {
    throw new Error(`${name} must be a whole number of milliseconds`);
  }
  if (millis <= 0n) throw new Error(`${name} must be a positive number of milliseconds`);
  return millis;
}

/**
 * Normalizes and checks the authored options once, so a bad value is refused here rather than at
 * daemon activation with a config rejection that names a port instead of a template argument.
 */
export function hermesOptions(options) {
  const resolved = { ...DEFAULTS, ...options };
  if (typeof resolved.root !== "string" || resolved.root.length === 0 || !resolved.root.startsWith("/")) {
    throw new Error("hermes-dashboard requires an absolute path for `root`, the profiles directory with one subdirectory per agent");
  }
  const agents = [...(resolved.agents ?? [])];
  if (agents.length === 0) throw new Error("hermes-dashboard requires a non-empty `agents` list");
  for (const agent of agents) {
    if (!AGENT_NAME.test(agent)) {
      throw new Error(`invalid agent name for a port: ${JSON.stringify(agent)}`);
    }
  }
  if (new Set(agents).size !== agents.length) throw new Error("agent names must be unique");
  const root = resolved.root.replace(/\/+$/, "");
  for (const name of MILLISECOND_OPTIONS) resolved[name] = milliseconds(name, resolved[name]);
  return Object.freeze({
    ...resolved,
    root,
    agents: Object.freeze(agents),
    glob: resolved.glob ?? `${root}/*/logs/${resolved.logFile}`,
  });
}

const evidenceOf = (field) => `event.evidence.${field}`;
const disjunction = (fields) => fields.map(evidenceOf).join(" || ");

/**
 * `agent-session-monitor`'s severity priority, spelled over the same evidence booleans, but
 * preserving the rest of the envelope: the conflict surface needs to say *which agent* and *which
 * line*, and that template's own transform drops those because its rail carries no agent.
 */
export const CONFLICT_ROW_TRANSFORM = [
  "{'agent': event.agent, 'at': event.at, 'level': event.level, 'logger': event.logger,",
  " 'message': event.message, 'contention': event.contention, 'classification': ",
  `((${disjunction(ERROR_EVIDENCE_FIELDS)}) ? 'error' : `,
  `((${disjunction(WARNING_EVIDENCE_FIELDS)}) ? 'warning' : `,
  `((${disjunction(NORMAL_EVIDENCE_FIELDS)}) ? 'normal' : 'unclassified')))}`,
].join("");

/** Repeat an authored SDK fragment, then fill literal settings. No daemon is contacted. */
export function prepare(options) {
  const resolved = hermesOptions(options);
  if (!resolved.skipPreflight && !fs.existsSync(resolved.root)) throw new TargetError(`the file reader's FsRead root does not exist: ${resolved.root}`);
  const fragment = fs.readFileSync(new URL('./agent.ts', import.meta.url), 'utf8');
  const values = {
    $AGENTS: resolved.agents.map(agent => fragment.replaceAll('$AGENT', agent)).join('\n'),
    $ROOT: JSON.stringify(resolved.root), $GLOB: JSON.stringify(resolved.glob),
    $POLL: `${resolved.pollMs}n`,
    $QUIET: `${resolved.stallQuietMs}n`, $QUIET_MS: String(resolved.stallQuietMs),
    $CASES: JSON.stringify(Object.fromEntries(resolved.agents.map(agent => [agent, agent]))),
    $PATH_PATTERN: JSON.stringify(PATH_PATTERN), $LINE_PATTERN: JSON.stringify(LINE_PATTERN),
    $NORMALIZE: JSON.stringify(NORMALIZATION_TRANSFORM), $CONTENTION: JSON.stringify(CONTENTION_PREDICATE),
    $CONFLICT_ROW: JSON.stringify(CONFLICT_ROW_TRANSFORM),
  };
  const source = fs.readFileSync(new URL('./program.ts', import.meta.url), 'utf8').replace('$AGENTS', () => values.$AGENTS)
    .replace(/\$[A-Z_]+\b/g, name => values[name]);
  return scopedProgram(source, options.scope ?? 'hermes-dashboard');
}
