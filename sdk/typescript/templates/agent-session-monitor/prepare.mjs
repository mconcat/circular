import fs from 'node:fs';
import { scopedProgram } from '../deployment.mjs';
import { parseFlags, UsageError } from '../../cli/common.mjs';
import { logsNormalizationTransform, metricsNormalizationTransform } from './source-adapter.mjs';

export const usage = 'usage: circular template deploy agent-session-monitor --state <dir> --pipeline <hex> [--logs-listen <ip:port>] [--metrics-listen <ip:port>] [--bearer-secret <name>] [--scope <name>] [--skip-preflight]';
export function parseArguments(argv) {
  const options = parseFlags(argv, {
    values: {
      '--state': 'state', '--pipeline': 'pipeline', '--scope': 'scope',
      '--logs-listen': 'logsListen', '--metrics-listen': 'metricsListen', '--bearer-secret': 'bearerSecret',
    },
    flags: { '--skip-preflight': 'skipPreflight' },
  });
  if (options.positional.length) throw new UsageError(usage);
  return { scope: 'agent-session-monitor', logsListen: '127.0.0.1:32181', metricsListen: '127.0.0.1:32182', ...options };
}

export const OBSERVATION_MOUNTS = Object.freeze({
  logs: "agent-observed-logs",
  metrics: "agent-observed-metrics",
});

export const CLASSIFICATIONS = Object.freeze(["normal", "warning", "error", "unclassified"]);

export const ERROR_EVIDENCE_FIELDS = Object.freeze(["error"]);
export const WARNING_EVIDENCE_FIELDS = Object.freeze(["warning"]);
export const NORMAL_EVIDENCE_FIELDS = Object.freeze(["normal"]);

const evidence = (field) => `('evidence' in event && !(event.evidence in [null]) && '${field}' in event.evidence && event.evidence.${field} in [true])`;
const disjunction = (fields) => fields.map(evidence).join(" || ");

/** The generic classifier: only normalized evidence crosses this boundary. */
export const CLASSIFICATION_TRANSFORM = [
  "{'signal': ('signal' in event ? string(event.signal) : ''), 'recognized': ('recognized' in event && event.recognized in [true]), 'classification': ",
  `((${disjunction(ERROR_EVIDENCE_FIELDS)}) ? 'error' : `,
  `((${disjunction(WARNING_EVIDENCE_FIELDS)}) ? 'warning' : `,
  `((${disjunction(NORMAL_EVIDENCE_FIELDS)}) ? 'normal' : 'unclassified'))), `,
  `'evidence': {'error': ${evidence("error")}, 'warning': ${evidence("warning")}, 'normal': ${evidence("normal")}}}`,
].join("");

/** Fill expression and webhook literals only; the SDK program owns the topology. */
export function prepare(options = {}) {
  const values = {
    $LOGS: JSON.stringify(logsNormalizationTransform()),
    $METRICS: JSON.stringify(metricsNormalizationTransform()),
    $CLASSIFY: JSON.stringify(CLASSIFICATION_TRANSFORM),
    $LOGS_LISTEN: JSON.stringify(options.logsListen ?? '127.0.0.1:32181'),
    $METRICS_LISTEN: JSON.stringify(options.metricsListen ?? '127.0.0.1:32182'),
    $BEARER_SECRET_FIELD: options.bearerSecret !== undefined ? `\n  bearer_secret: ${JSON.stringify(options.bearerSecret)},` : '',
  };
  const source = fs.readFileSync(new URL('./program.ts', import.meta.url), 'utf8')
    .replace(/\$(LOGS_LISTEN|METRICS_LISTEN|BEARER_SECRET_FIELD|LOGS|METRICS|CLASSIFY)\b/g, name => values[name]);
  return scopedProgram(source, options.scope ?? 'agent-session-monitor');
}
