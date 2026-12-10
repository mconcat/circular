import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { decodeDeadLetters, envelopeResultReason, preprocessFailurePoint } from '@circular/protocol';
import { LifecyclePhase } from '@circular/protocol/tables';
import {
  EXIT, UsageError, failure, lineJson, parseFlags, pipelineTarget, plain, refusalLine,
  requirePipeline, requireState, scopePath, writeJson,
} from './common.mjs';
import { queryAll, withSession } from './session.mjs';

export const usage = `usage: circular journal --state <dir> --pipeline <hex> [--rejected] [--actor <name>] [--limit <n>] [--json]

Reads recorded actor events (arrivals, lifecycle notices, effect outcomes and emissions) from
the pipeline journal, or rejected inputs (dead letters) when --rejected is passed.

--rejected     reads dead.letters instead of actor.events.
--actor <name> filters rows to one actor path (for example reviewer or orders/order_tap).
--limit <n>    maximum number of newest rows to return (positive integer, default 50).
--json         writes one JSON object on stdout.
`;

const DEFAULT_LIMIT = 50;

function actorPathOf(rawActor) {
  if (!rawActor) return '?';
  const { scope, local } = actorIdentityFromValue(rawActor);
  return `${scopePath(scope)}${local}`;
}

function compactText(value, max = 160) {
  if (value === undefined) return '—';
  const raw = typeof value === 'string' ? JSON.stringify(value) : JSON.stringify(value, lineJson);
  return raw.length > max ? `${raw.slice(0, max - 1)}…` : raw;
}

function lifecycleSummary(body) {
  if (!Array.isArray(body) || body.length === 0) return null;
  const rawTag = body[0];
  const tag = typeof rawTag?.value === 'bigint' ? rawTag.value
    : typeof rawTag === 'bigint' || Number.isInteger(rawTag) ? BigInt(rawTag) : null;
  if (tag === null) return null;
  const word = LifecyclePhase.find(entry => BigInt(entry.tag) === tag)?.name ?? `tag_${tag}`;
  const extras = body.slice(1).map(item => compactText(item, 40));
  return extras.length ? `${word}(${extras.join(', ')})` : word;
}

function formatEventLine(item) {
  const actor = actorPathOf(item.actor);
  const stamp = item.observed_at_ms === undefined ? '—' : `${item.observed_at_ms}ms`;
  if (item.kind === 'actor_emission') {
    const failureReason = envelopeResultReason(item.result);
    const prefix = failureReason ? `${failureReason.code} · ` : '';
    return `emission(#${item.index})  ${actor}/${item.port ?? '?'}  ${stamp}  ${prefix}${compactText(item.body)}`;
  }
  const where = item.port ? `${actor}/${item.port}` : `${actor} (outcome)`;
  const detail = item.body_unreadable
    ? `unreadable:${item.body_unreadable.code ?? item.body_unreadable}`
    : item.port === '_lifecycle'
      ? (lifecycleSummary(item.body) ?? compactText(item.body))
      : compactText(item.body);
  return `#${item.index}  ${where}  ${stamp}  ${detail}`;
}

export function deadLetterCode(reason) {
  if (!reason || typeof reason !== 'object') return 'unknown';
  if (reason.code === 'processing' && Array.isArray(reason.detail) && typeof reason.detail[0] === 'string') {
    if (reason.detail[0] === 'effect_failed' && Array.isArray(reason.detail[1]) && typeof reason.detail[1][0] === 'string') {
      return `effect_failed:${reason.detail[1][0]}`;
    }
    return reason.detail[0];
  }
  if (reason.code === 'actor_declared' && typeof reason.detail === 'string') {
    return `actor_declared:${reason.detail}`;
  }
  return reason.code ?? 'unknown';
}

function formatDeadLetterLine(row) {
  const actor = actorPathOf(row.actor);
  const where = row.port ? `${actor}/${row.port}` : actor;
  const stamp = row.observationBucket === undefined ? '—' : `${row.observationBucket}ms`;
  const point = preprocessFailurePoint(row);
  const step = point ? ` step ${point.index} (${point.kind})` : '';
  return `dead_letter #${row.ordinal}  ${where}  ${stamp}  ${deadLetterCode(row.reason)}${step}  ${compactText(row.subject)}`;
}

async function readEventsWindow(session, client, { actor, limit }) {
  const { actorEvents, actorEventsPageFromValue } = client;
  const firstAnswer = await session.exchange('Query', 'Query', {
    name: actorEvents.name,
    args: null,
    page: { limit: 1n },
  });
  if (firstAnswer.kind?.verb !== 'QueryResult') {
    throw new Error(`${actorEvents.name} returned ${firstAnswer.kind?.verb ?? 'no result'}`);
  }
  if (firstAnswer.payload?.[0] === 2n) throw refusalLine(actorEvents.name, firstAnswer.payload[1], 'Query');
  if (firstAnswer.payload?.[0] !== 1n) throw new Error(`${actorEvents.name} returned an unknown query result tag`);
  const firstRaw = firstAnswer.payload[1];
  const components = firstRaw?.cut?.components;
  let since;
  if (Array.isArray(components) && components.length > 0) {
    const matched = actor ? components.filter(c => actorPathOf(c.actor) === actor) : components;
    const depth = matched.length > 0
      ? BigInt(actor ? limit : Math.max(8, Math.ceil(limit / matched.length)))
      : 0n;
    since = {
      ...firstRaw.cut,
      components: components.map(component => {
        const include = !actor || actorPathOf(component.actor) === actor;
        const index = include ? (component.index > depth ? component.index - depth : 0n) : component.index;
        return { actor: component.actor, index };
      }),
    };
  }
  const answer = await queryAll(session, actorEvents.name, actorEventsPageFromValue, { since });
  const filtered = actor ? answer.items.filter(item => actorPathOf(item.actor) === actor) : answer.items;
  return {
    items: filtered.slice(-limit),
    observed: filtered.length,
    ...(answer.partialCode !== undefined ? { partialCode: answer.partialCode } : {}),
  };
}

async function readRejectedWindow(session, client, { actor, limit }) {
  const { deadLetters, deadLettersPageFromValue } = client;
  const answer = await queryAll(session, deadLetters.name, deadLettersPageFromValue);
  const decoded = decodeDeadLetters(answer.anchor ?? null, answer.items).rows;
  const filtered = actor ? decoded.filter(item => actorPathOf(item.actor) === actor) : decoded;
  return {
    items: filtered.slice(-limit),
    total: filtered.length,
    ...(answer.partialCode !== undefined ? { partialCode: answer.partialCode } : {}),
  };
}

export async function main(argv, io = process) {
  let options;
  try {
    options = parseFlags(argv, {
      values: { '--state': 'state', '--pipeline': 'pipeline', '--actor': 'actor', '--limit': 'limit' },
      flags: { '--rejected': 'rejected', '--json': 'json' },
    });
    if (options.help) { io.stdout.write(usage); return EXIT.OK; }
    if (options.positional.length) throw new UsageError('journal takes no positional arguments');
    let limit = DEFAULT_LIMIT;
    if (options.limit !== undefined) {
      if (!/^[1-9]\d*$/.test(options.limit) || !Number.isSafeInteger(Number(options.limit))) {
        throw new UsageError('--limit requires a positive integer');
      }
      limit = Number(options.limit);
    }
    const state = requireState(options);
    const pipeline = requirePipeline(options);
    const client = await import('@circular/client');
    const result = await withSession(
      state,
      session => options.rejected
        ? readRejectedWindow(session, client, { actor: options.actor, limit })
        : readEventsWindow(session, client, { actor: options.actor, limit }),
      { target: pipelineTarget(pipeline) },
    );
    if (options.json) {
      const items = result.items.map(item => ({
        ...plain(item),
        actorPath: actorPathOf(item.actor),
        ...(options.rejected ? { reasonCode: deadLetterCode(item.reason) } : {}),
      }));
      writeJson(io, {
        state,
        project: pipeline,
        mode: options.rejected ? 'rejected' : 'events',
        ...(options.actor ? { actor: options.actor } : {}),
        ...(options.rejected ? { total: result.total } : { observed: result.observed }),
        ...(result.partialCode !== undefined ? { partialCode: result.partialCode } : {}),
        items,
      });
      return EXIT.OK;
    }
    if (result.partialCode !== undefined) {
      io.stderr.write(`circular journal: partial query answer (code ${result.partialCode})\n`);
    }
    if (result.items.length === 0) {
      io.stdout.write(options.rejected ? 'no rejected inputs\n' : 'no recorded events\n');
      return EXIT.OK;
    }
    for (const item of result.items) {
      io.stdout.write(`${options.rejected ? formatDeadLetterLine(item) : formatEventLine(item)}\n`);
    }
    return EXIT.OK;
  } catch (error) {
    if (error instanceof UsageError) {
      io.stderr.write(`circular journal: ${error.message}\n${usage}`);
      return EXIT.USAGE;
    }
    return failure(io, 'circular journal', error, { ...options, argv });
  }
}
