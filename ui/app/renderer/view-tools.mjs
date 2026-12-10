import { timeRows, latestAt } from './recorded-time.mjs';
import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { identity, actorKey } from './query.mjs';
import { spark, table, bytesText, escape, kicker, formatTime, empty } from './view-registry.mjs';
import { viewRecords, causingArrival, isReadableOutcome, isEmission, resultValue, elementTag, recordedArrivalsText, outcomePairs, causeUnread } from './arrivals.mjs';
import { recordedCall } from './approval-call.mjs';
import { reasonText } from './reasons.mjs';
import { kindText, causedBy, outcomeState, effectText, interruptedOutcome } from './record-words.mjs';
import { valueText, reasonReading } from './value-text.mjs';
import effectFace from '../float/faces/effect.mjs';

const undeclared = 'TOOLS_UNDECLARED';
const unobserved = 'TOOL_RESULT_UNOBSERVED';
const valueNotBytes = 'RESULT_VALUE_NOT_BYTES';
const pageUnavailable = reasonText('READ_UNAVAILABLE');

export function declaredTools(config) {
  const tools = config?.tools;
  if (!tools || typeof tools !== 'object' || Array.isArray(tools)) return [];
  return Object.entries(tools).map(([name, template]) => ({ name,
    effect: typeof template?.effect === 'string' ? template.effect : null }));
}

const byThis = (row, id) => identity(actorIdentityFromValue(row.actor)) === id;

function toolResults(node) {
  return viewRecords(node, 'emitted').flatMap(row => {
    if (typeof row.observed_at_ms !== 'bigint') return [];
    if (row.body_unreadable) return [{ at: Number(row.observed_at_ms) / 1000, bytes: null, detail: row.body_unreadable }];
    const answer = node.preprocessed?.get(row.index);
    const results = isEmission(row) && byThis(row, node.id) ? [resultValue(row.body, row.result)]
      : node.portRecords?.direction === 'arrivals' && answer?.status === 'accepted'
        ? answer.value.flatMap(element => elementTag(element) === 1n ? [resultValue(element[1], element[2])]
          : elementTag(element) === 3n ? [{ failure: element[1] }] : []) : [];
    return results.flatMap(({ body, failure }) => {
      const ok = !failure;
      if (ok && typeof body?.effect !== 'string') return [];
      return [{ at: Number(row.observed_at_ms) / 1000, at_ms: String(row.observed_at_ms),
        effect: body?.effect, ok, reason: failure,
        bytes: !ok ? null : body.value instanceof Uint8Array ? body.value.length
          : body.value?.stdout instanceof Uint8Array ? body.value.stdout.length : null }];
    });
  });
}

export function toolsPage(node, page) {
  return { toolFacts: { observed: (page?.items ?? []).some(row =>
    (row.kind === 'actor_arrival' || isEmission(row)) && typeof row.observed_at_ms === 'bigint') } };
}

const integer = value => typeof value === 'bigint' ? value : typeof value?.value === 'bigint' ? value.value : null;

function readCall(node, arrival, outcome) {
  const emission = outcome && viewRecords(node, 'emitted')
    .find(row => isEmission(row) && byThis(row, node.id) && row.index === outcome.index);
  const detail = arrival.body_unreadable ?? emission?.body_unreadable;
  return detail ? { call: null, code: detail.code, detail }
    : recordedCall(node.preprocessed?.get(arrival.index), emission?.body?.call);
}

export function toolOutcomes(node) {
  const column = viewRecords(node);
  return column.filter(row => isReadableOutcome(row) && typeof row.observed_at_ms === 'bigint').map(row => {
    const cause = causingArrival(row, column);
    const read = cause.row ? readCall(node, cause.row, row) : null;
    const call = read?.call ?? null;
    return { index: String(row.index), at: Number(row.observed_at_ms) / 1000, at_ms: String(row.observed_at_ms),
      kind: row.body.kind, ok: row.body.ok, interrupted: interruptedOutcome(row.body),
      exit: row.body.ok && row.body.kind === 'process_result' ? integer(row.body.value.exit) : null,
      cause: cause.row ? String(cause.row.index) : null, tool: call?.tool ?? null,
      code: cause.code ?? read.code, failure: read?.failure ?? null, detail: read?.detail };
  });
}
const outcomeText = outcome => [outcomeState(outcome), kindText(outcome.kind),
  outcome.cause === null ? null : causedBy(outcome.cause), formatTime(outcome.at_ms)?.detail].filter(Boolean).join(' · ');

function outcomeAt(outcomes, t) {
  const outcome = latestAt(outcomes, t);
  const code = outcome ? outcome.code : unobserved;
  const why = code && reasonReading(outcome ?? { code });
  return { state: outcome ? outcomeState(outcome) : reasonText(code),
    code: why?.code ?? null, sentence: outcome ? null : code,
    title: [outcome ? outcomeText(outcome) : null, why?.whole].filter(Boolean).join(' · ') };
}

function renderOutcome(node) {
  const outcome = outcomeAt(node.toolOutcomes ?? [], Infinity);
  return `<div class="viewer-transfer" data-tool-outcome data-reason="${escape(outcome.code)}" title="${escape(outcome.title)}"><span>OUTCOME</span><strong data-tool-outcome-state${outcome.sentence ? ` data-reason="${escape(outcome.sentence)}"` : ''}>${escape(outcome.state)}</strong></div>`;
}

const toolsCount = count => `${count} ${count === 1 ? 'tool' : 'tools'}`;

export const targetReading = (outcomes, matches, t) =>
  timeRows(outcomes.filter(outcome => outcome.code !== null || matches(outcome))).latest(t);
export const recordedSeconds = row => typeof row?.observed_at_ms === 'bigint' ? Number(row.observed_at_ms) / 1000 : undefined;
export function effectOut({ seq, ok, kind, interrupted, exit = null, size = null, sizeText = '' }) {
  const word = outcomeState({ ok, exit, interrupted });
  return { seq, st: interrupted ? 'int' : !ok ? 'failed' : word === outcomeState({ ok: true }) ? 'ok' : 'exit', word,
    exit, size, sizeText, code: ok ? null : kind, kindText: kindText(kind) };
}
export const outcomeOut = (row, more) => row ? effectOut({ seq: row.index, ok: row.body.ok, kind: row.body.kind,
  interrupted: interruptedOutcome(row.body), ...more }) : null;
export function effectLedger(entries, loose, outOf) {
  const apart = loose.flatMap(({ outcome, code }) => {
    const out = outOf(outcome);
    return out ? [{ key: null, loose: true, in: { seq: null, lines: [] }, out: { ...out, cut: code }, at: recordedSeconds(outcome), code }] : [];
  });
  const records = [...entries, ...apart], top = targetReading(records, () => true, Infinity);
  return { records, top, past: timeRows(records).through(Infinity).filter(entry => entry !== top).reverse(),
    loose: apart.map(entry => entry.out), cut: apart.at(-1)?.code ?? causeUnread };
}
function rowsAt(declared, outcomes, observed, t) {
  if (!declared.length) return [];
  return declared.map(({ name, effect }) => {
    const latest = targetReading(outcomes, outcome => outcome.tool === name, t);
    const code = effect === null ? undeclared : latest ? latest.code : unobserved;
    const why = code && reasonReading(effect === null || !latest ? { code } : latest);
    return { name, at: code ? null : latest.at, code: why?.code ?? null, state: code ? why.text : outcomeState(latest),
      title: [name, effect === null ? reasonText(undeclared) : effectText(effect), why?.whole,
        effect !== null && latest ? outcomeText(latest) : null, observed].filter(Boolean).join(' · ') };
  });
}

function bytesAt(results, t) {
  const result = latestAt(results, t);
  return { bytes: result?.bytes ?? null,
    failure: result?.reason, detail: result?.detail,
    code: result === null ? unobserved : result.detail?.code ?? result.reason?.code ?? (result.bytes === null ? valueNotBytes : null) };
}

export function toolsInput(node) {
  const declared = declaredTools(node.declaration.config);
  const facts = node.toolFacts;
  const results = facts ? toolResults(node) : [];
  const outcomes = facts?.observed ? toolOutcomes(node) : [];
  timeRows(outcomes);
  const observed = facts?.observed ? recordedArrivalsText(node) : pageUnavailable;
  const toolRows = rowsAt(declared, outcomes, observed, Infinity);
  const result = bytesAt(results, Infinity);
  return {
    toolDeclared: declared, toolOutcomes: outcomes, toolObserved: observed, toolCode: facts?.observed ? null : unobserved,
    toolResults: results,
    toolRowCodes: toolRows.map(row => row.code),
    preview: { rows: toolRows.map(row => [row.name, row.state]),
      ...(result?.bytes == null ? {} : { bytes: result.bytes }) },
  };
}

const outcomeBytes = row => {
  if (!row?.body?.ok) return null;
  if (row.body.kind === 'process_result' && row.body.value?.stdout instanceof Uint8Array) return row.body.value.stdout.length;
  if (row.body.kind === 'file_bytes' && row.body.value?.value instanceof Uint8Array) return row.body.value.value.length;
  if (row.body.kind === 'written_length') return integer(row.body.value?.value);
  return null;
};
const outcomePreview = row => {
  if (!row?.body?.ok) return null;
  const bytes = row.body.kind === 'process_result' ? row.body.value?.stdout
    : row.body.kind === 'file_bytes' ? row.body.value?.value : null;
  if (!(bytes instanceof Uint8Array) || !bytes.length) return null;
  const shown = valueText(bytes);
  return shown.code ? null : shown.text.trimEnd();
};
const emptyArgs = value => value === '' || value == null
  || (value instanceof Uint8Array && value.length === 0)
  || (Array.isArray(value) && value.length === 0)
  || (typeof value === 'object' && !(value instanceof Uint8Array) && !(value instanceof Map) && Object.keys(value).length === 0);

export function toolsFaceData(node) {
  const config = node.declaration?.config, declared = declaredTools(config);
  const outcomes = new Map(toolOutcomes(node).map(outcome => [outcome.index, outcome]));
  const settled = row => {
    const outcome = row && outcomes.get(String(row.index));
    if (!outcome) return null;
    const size = outcomeBytes(row);
    return effectOut({ seq: row.index, ok: outcome.ok, kind: outcome.kind, interrupted: outcome.interrupted, exit: outcome.exit,
      size, sizeText: size == null ? '' : bytesText(Number(size)) });
  };
  const { pairs, loose } = outcomePairs(node);
  const entries = pairs.slice(-12).map(({ arrival, outcome }) => {
    const read = readCall(node, arrival, outcome);
    const out = settled(outcome);
    const preview = outcomePreview(outcome);
    const argsBlank = read.call ? emptyArgs(read.call.arguments) : false;
    const line = !read.call ? reasonReading(read)
      : argsBlank ? preview
      : preview ? `${valueText(read.call.arguments).text} → ${preview}` : valueText(read.call.arguments).text;
    return { key: read.call?.tool ?? null,
      in: { seq: arrival.index, lines: line == null ? [] : [line], ...(line == null ? { empty: true } : {}) },
      out, at: recordedSeconds(out ? outcome : arrival), code: out ? outcomes.get(String(outcome.index)).code : null };
  });
  const ledger = effectLedger(entries, loose, settled), records = ledger.records, own = entries.filter(entry => entry.code === null);
  const targets = declared.map(({ name, effect }) => {
    const reading = targetReading(records, entry => entry.key === name, Infinity);
    return { key: name, label: name, effect: effectText(effect),
      approval: config.tools[name]?.approval === 'required' ? kindText('approval_required') : null,
      pair: targetReading(own, entry => entry.key === name, Infinity),
      unread: !!reading && reading.code !== null, cut: reading?.code ?? null };
  });
  return { named: true, targets, pairs: entries, loose: ledger.loose, top: ledger.top, past: ledger.past, cut: ledger.cut,
    undeclared: declared.length ? null : undeclared, unobserved, sub: node.viewConfig?.heading ?? null };
}

export function updateToolsView(card, node, t = Infinity) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="tools"]');
  if (!viewer) return;
  const projected = Boolean(node);
  const observed = (projected && node.toolObserved) || pageUnavailable;
  const rows = projected ? rowsAt(node.toolDeclared ?? [], node.toolOutcomes ?? [], observed, t) : [];
  const code = projected ? node.toolCode ?? null : unobserved;
  viewer.setAttribute('aria-disabled', String(Boolean(code)));
  if (code) viewer.setAttribute('data-reason', code); else viewer.removeAttribute?.('data-reason');
  viewer.title = code ? `${reasonText(code)} · ${observed}` : observed;
  const summary = viewer.querySelector('[data-tool-outcome]');
  if (summary) {
    const outcome = outcomeAt(node?.toolOutcomes ?? [], t);
    const state = summary.querySelector('[data-tool-outcome-state]');
    state.textContent = outcome.state;
    if (outcome.sentence) state.setAttribute('data-reason', outcome.sentence); else state.removeAttribute('data-reason');
    summary.setAttribute('data-reason', outcome.code ?? '');
    summary.title = outcome.title;
  }
  const current = rows.reduce((best, row, index) => row.at !== null
    && (best < 0 || row.at >= rows[best].at) ? index : best, -1);
  const elements = [...viewer.querySelectorAll('.tools-table .viewer-table-row')];
  for (const [index, element] of elements.entries()) {
    element.classList.toggle('current', index === current);
    const row = rows[index];
    if (!row) continue;
    element.firstElementChild.textContent = row.name;
    element.lastElementChild.textContent = row.state;
    if (row.code) element.setAttribute?.('data-reason', row.code); else element.removeAttribute?.('data-reason');
    element.title = row.title;
  }
  const bytes = viewer.querySelector('[data-live="bytes"]');
  if (bytes) {
    const result = bytesAt(node?.toolResults ?? [], t);
    const why = result.code && reasonReading(result);
    const byteCode = why?.code;
    bytes.textContent = bytesText(result.bytes);
    bytes.setAttribute('aria-disabled', String(Boolean(byteCode)));
    bytes.title = byteCode ? `${why.whole} · ${observed}` : observed;
    if (byteCode) bytes.setAttribute('data-reason', byteCode); else bytes.removeAttribute?.('data-reason');
  }
  const spark = viewer.querySelector('.viewer-spark');
  if (spark) {
    const label = code ? `${reasonText(code)} · ${observed}` : observed;
    spark.setAttribute('aria-disabled', String(Boolean(code)));
    spark.setAttribute('aria-label', label);
    spark.title = label;
    if (code) spark.getContext('2d')?.clearRect(0, 0, spark.width, spark.height);
  }
}

export default {
  kind: 'tools',
  render: n => {
    const rows = n.preview?.rows || [];
    const declared = rows.length ? table(['OPERATION', 'STATE'], rows, 'tools-table') : empty(undeclared);
    return `${kicker(n.viewConfig?.heading)}${declared}<div class="viewer-transfer"><span>RESULT BYTES</span><strong data-live="bytes">${bytesText(n.preview?.bytes)}</strong></div>${renderOutcome(n)}${spark}`;
  },
  glance: {
    cells: (n, t = Infinity) => {
      const outcome = outcomeAt(n.toolOutcomes ?? [], t), declared = n.toolDeclared ?? [];
      const rows = rowsAt(declared, n.toolOutcomes ?? [], n.toolObserved ?? pageUnavailable, t);
      return { outcome: outcome.sentence ? { reason: outcome.sentence, title: outcome.title }
        : { reading: outcome.state, caption: 'Outcome', title: outcome.title },
        tools: { words: toolsCount(declared.length), title: rows.map(row => row.title).join('\n') } };
    },
    reduced: ['outcome', 'tools'],
    names: ['outcome'],
  },
  defaultFor: ['tool_executor'],
  floating: { face: effectFace, data: toolsFaceData },
  reads: ['tools'],
  size: { height: 280, min: 240 },
  input: toolsInput,
  update: updateToolsView,
  page: toolsPage,
  inlets: (node, page) => {
    const column = (page?.items ?? []).filter(row => row.kind === 'actor_arrival' && actorKey(row.actor) === node.id);
    return [...new Set([...column.filter(isReadableOutcome).map(row => causingArrival(row, column).row).filter(Boolean),
      ...column.filter(row => node.in?.some(([port]) => port === row.port))])];
  },
};
