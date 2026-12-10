import fs from 'node:fs';
import path from 'node:path';
import { scopedProgram } from '../deployment.mjs';
import { parseFlags, UsageError, TargetError } from '../../cli/common.mjs';

const DEFAULT_NOTIFY_PROGRAM = path.join(import.meta.dirname, 'bin/notify');
export const usage = 'usage: circular template deploy incident-autopilot --state <dir> --pipeline <hex> --remediator <abs path> --verifier <abs path> [--listen <ip:port>] [--path <path>] [--bearer-secret <name>] [--notify-program <abs path> | --notify-webhook-secret <name> | --notify-webhook-url <url>] [--scope <name>] [--skip-preflight]';
export function parseArguments(argv) {
  const options = parseFlags(argv, {
    values: {
      '--state': 'state', '--pipeline': 'pipeline', '--scope': 'scope',
      '--remediator': 'remediator', '--verifier': 'verifier',
      '--listen': 'listen', '--path': 'path', '--bearer-secret': 'bearerSecret',
      '--notify-program': 'notifyProgram', '--notify-webhook-secret': 'notifyWebhookSecret', '--notify-webhook-url': 'notifyWebhookUrl',
    },
    flags: { '--skip-preflight': 'skipPreflight' },
  });
  if (options.positional.length || !options.remediator || !options.verifier) throw new UsageError(usage);
  const sinks = [options.notifyProgram, options.notifyWebhookSecret, options.notifyWebhookUrl].filter(v => v !== undefined);
  if (sinks.length > 1) throw new UsageError('choose at most one of --notify-program, --notify-webhook-secret and --notify-webhook-url');
  return { scope: 'incident-autopilot', listen: '127.0.0.1:32180', path: '/incidents', ...options };
}

/** Fill the tool, webhook and notification sink literals before the common host sees the program. */
export function prepare(options) {
  for (const role of ['remediator', 'verifier']) {
    const program = options[role];
    if (!path.isAbsolute(program)) throw new UsageError(`${role} must be an absolute path`);
    if (!options.skipPreflight) {
      try { fs.accessSync(program, fs.constants.X_OK); }
      catch { throw new TargetError(`${role} ${program} is missing or not executable on this host`); }
    }
  }
  let notifyField;
  if (options.notifyWebhookSecret !== undefined) {
    notifyField = `webhook_secret: ${JSON.stringify(options.notifyWebhookSecret)}`;
  } else if (options.notifyWebhookUrl !== undefined) {
    notifyField = `webhook_url: ${JSON.stringify(options.notifyWebhookUrl)}`;
  } else {
    const notifyProgram = options.notifyProgram ?? DEFAULT_NOTIFY_PROGRAM;
    if (!path.isAbsolute(notifyProgram)) throw new UsageError('notify-program must be an absolute path');
    if (!options.skipPreflight) {
      try { fs.accessSync(notifyProgram, fs.constants.X_OK); }
      catch { throw new TargetError(`notify-program ${notifyProgram} is missing or not executable on this host`); }
    }
    notifyField = `program: ${JSON.stringify(notifyProgram)}`;
  }
  const replacements = {
    $REMEDIATOR: JSON.stringify(options.remediator),
    $VERIFIER: JSON.stringify(options.verifier),
    $LISTEN: JSON.stringify(options.listen ?? '127.0.0.1:32180'),
    $PATH: JSON.stringify(options.path ?? '/incidents'),
    $BEARER_SECRET_FIELD: options.bearerSecret !== undefined ? `\n  bearer_secret: ${JSON.stringify(options.bearerSecret)},` : '',
    $NOTIFY_SINK_FIELD: notifyField,
  };
  const source = fs.readFileSync(new URL('./program.ts', import.meta.url), 'utf8')
    .replace(/\$(REMEDIATOR|VERIFIER|LISTEN|PATH|BEARER_SECRET_FIELD|NOTIFY_SINK_FIELD)\b/g, name => replacements[name]);
  return scopedProgram(source, options.scope ?? 'incident-autopilot');
}
