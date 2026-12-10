import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { scopedProgram } from '../deployment.mjs';
import { parseFlags, UsageError } from '../../cli/common.mjs';

const HERE = import.meta.dirname;
export const usage = 'usage: circular template deploy otel-astronomy --state <dir> --pipeline <hex> [--scope <name>] [--prometheus <url>] [--demo <url>]';
export const DEFAULTS = Object.freeze({ prometheus: "http://127.0.0.1:9090", demo: "http://127.0.0.1:8080" });

/**
 * The fault table: a service name as the demo's traces report it, and the demo feature flag that
 * makes that service fail. A service in this table gets a cell when it fails, and that cell's
 * flag_off turns this flag off. A service outside it gets no cell.
 */
export const FAULT_FLAGS = Object.freeze({
  payment: "paymentFailure",
  "product-catalog": "productCatalogFailure",
  cart: "cartFailure",
  ad: "adFailure",
});

/**
 * The spans that are requests a service handled: its server spans. A service also records the
 * calls it makes itself. Every demo service keeps a stream open to the flag service, and that
 * client span lasts ten minutes and ends with an error status when the stream is re-opened. That
 * is neither a failed request nor a slow one, so both signals and the five-minute gate read
 * server spans only.
 */
const REQUESTS = 'span_kind="SPAN_KIND_SERVER"';
const ERRORS = `traces_span_metrics_calls_total{${REQUESTS}, status_code="STATUS_CODE_ERROR"}`;
const RECENTLY_FAILING = `and on (service_name) sum by (service_name) (increase(${ERRORS}[5m])) > 0`;
/**
 * The question the pipeline asks every 15 seconds: for every service with a failed request in the
 * last five minutes, two samples labelled by `signal`: failed requests per minute over the last
 * two minutes, and the p95 latency of its requests in milliseconds over the last two minutes.
 */
export const SIGNALS_QUERY = [
  `label_replace(sum by (service_name) (rate(${ERRORS}[2m])) * 60, "signal", "failed_per_minute", "", "") ${RECENTLY_FAILING}`,
  `or label_replace(histogram_quantile(0.95, sum by (service_name, le) (rate(traces_span_metrics_duration_milliseconds_bucket{${REQUESTS}}[2m]))), "signal", "p95_ms", "", "") ${RECENTLY_FAILING}`,
].join("\n");

export function parseArguments(argv) {
  const options = parseFlags(argv, { values: { '--state': 'state', '--pipeline': 'pipeline', '--scope': 'scope', '--prometheus': 'prometheus', '--demo': 'demo' } });
  if (options.positional.length) throw new UsageError(usage);
  return { ...DEFAULTS, scope: 'otel-astronomy', ...options };
}

/** A value lands inside a string literal of the program, so it must be a plain one. */
function literal(value, what) {
  if (/["'`\\\u0000-\u001f\u007f]/.test(value)) throw new UsageError(`${what} ${JSON.stringify(value)} contains a quote, a backslash or a control character`);
  return value;
}

function base(url, what) {
  let parsed;
  try { parsed = new URL(url); } catch { throw new UsageError(`${what} ${JSON.stringify(url)} is not a URL`); }
  if (!["http:", "https:"].includes(parsed.protocol)) throw new UsageError(`${what} ${url} must be an HTTP or HTTPS URL`);
  return literal(url.replace(/\/+$/, ""), what);
}

/** The fault table as a CEL map literal, the form the program's filter and map read it in. */
function faultTable(flags) {
  const entries = Object.entries(flags).map(([service, flag]) =>
    `'${literal(service, "fault table service")}': '${literal(flag, "fault table flag")}'`);
  return `{${entries.join(", ")}}`;
}

function templateName(scope) {
  if (/^[\p{ID_Continue}-]+$/u.test(scope) && !scope.includes('_')) return `incident_${scope.replaceAll('-', '_')}`;
  return `incident_${scope.replace(/[^\p{ID_Continue}]+/gu, '_')}$${createHash('sha256').update(scope, 'utf8').digest('hex').slice(0, 8)}`;
}

/** program.ts with deployment settings filled in, inside the chosen scope module. */
export function prepare({ prometheus, demo, template = HERE, scope = "otel-astronomy" }) {
  const demoBase = base(demo, "--demo");
  const demoUrl = new URL(demoBase);
  const values = {
    $DEMO_EGRESS: `${demoUrl.hostname}:${demoUrl.port || (demoUrl.protocol === "https:" ? "443" : "80")}`,
    $INCIDENT: templateName(scope),
    $TEMPLATE: literal(template, "template directory"), $PROMETHEUS: base(prometheus, "--prometheus"), $DEMO: demoBase,
    $FAULT_FLAGS: faultTable(FAULT_FLAGS), $SIGNALS_QUERY: encodeURIComponent(SIGNALS_QUERY),
  };
  const source = fs.readFileSync(path.join(HERE, "program.ts"), "utf8")
    .replace(/\$(INCIDENT|TEMPLATE|PROMETHEUS|DEMO_EGRESS|DEMO|FAULT_FLAGS|SIGNALS_QUERY)\b/g, name => values[name]);
  return scopedProgram(source, scope);
}
