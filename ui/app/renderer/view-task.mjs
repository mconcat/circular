import { latestAt as latest } from './recorded-time.mjs';
import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { identity } from './query.mjs';
import { escape, words, writeWords, kicker, formatTime, formatDuration, formatReading, PROSE } from './view-registry.mjs';
import { viewRecords, causingArrival, isReadableOutcome, isReceived, isEmission, primaryOutlet, turnOutletReading, recordedArrivalsText, receivedValues, passedElements, resultValue } from './arrivals.mjs';
import { receivedLines, receivedText, rowShape, valueFields, valueText } from './value-text.mjs';
import { codeText, reasonText } from './reasons.mjs';
import { kindText, causedBy, interruptedOutcome, outcomeState, outcomeFacts } from './record-words.mjs';
import taskFace from '../float/faces/task.mjs';

export const taskRows = 3;

const turnUnobserved = 'TURN_UNOBSERVED';
const stepUnobserved = 'STEP_UNOBSERVED';
const resultUnobserved = 'RESULT_UNOBSERVED';
const meaningUndeclared = 'TASK_MEANING_UNDECLARED';
const pageUnavailable = reasonText('READ_UNAVAILABLE');

export function taskPage(node, page) {
  return { taskFacts: taskFacts(page?.items ?? [], node) };
}

const isDeclaredInlet = (node, row) => isReceived(row) && typeof row.port === 'string'
  && (!Array.isArray(node.in) || node.in.some(port => port[0] === row.port));
const primaryInlet = node => node.portRecords?.port ?? node.in?.find(port => port[5])?.[0];
function isTaskTurn(node, row) {
  if (!isDeclaredInlet(node, row)) return false;
  const primary = primaryInlet(node);
  return primary === undefined || row.port === primary;
}

function taskFacts(items, node) {
  const id = node.id, answers = primaryOutlet(node);
  const own = row => identity(actorIdentityFromValue(row.actor)) === id;
  const here = items.filter(row => row.kind === 'actor_arrival' && own(row));
  return { observed: items.some(row => (row.kind === 'actor_arrival' || isEmission(row))
    && typeof row.observed_at_ms === 'bigint'),
    turns: here.filter(row => isTaskTurn(node, row)),
    steps: here.filter(isReadableOutcome),
    results: items.filter(row => isEmission(row) && own(row) && typeof row.port === 'string'
      && row.port === answers) };
}

const seconds = row => Number(row.observed_at_ms) / 1000;
const stamp = row => ({ at: seconds(row), at_ms: String(row.observed_at_ms) });

const absence = { code: resultUnobserved, text: reasonText(resultUnobserved) };

function received(node, row, answer = receivedValues(node, row)) {
  const { values, suppressed } = answer;
  const { text, whole = text, code } = receivedLines(node, row, answer);
  return { text: values.length || answer.detail || answer.failure || suppressed === 0 ? whole : '', code, withheld: !values.length && suppressed !== null, suppressed,
    detail: suppressed && values.length ? `${suppressed} suppressed · ${reasonText('TURN_SUPPRESSED')}` : null };
}

export function taskReadings(node) {
  const facts = node.taskFacts;
  const turnRows = new Map((facts?.turns ?? []).map(row => [row.index ?? row, { row }]));
  for (const item of [node.latest?.previousReceived, node.latest?.received]) {
    if (item && isTaskTurn(node, item.arrival)) {
      turnRows.set(item.arrival.index, { row: item.arrival, answer: passedElements(item.elements) });
    }
  }
  const turns = [...turnRows.values()]
    .sort((a, b) => a.row.index < b.row.index ? -1 : a.row.index > b.row.index ? 1 : 0)
    .map(({ row, answer }) => ({ row, reading: { ...stamp(row), port: row.port, ...received(node, row, answer) } }));
  const { previous, latest: current } = turnOutletReading(node, primaryOutlet(node));
  const resultRows = new Map();
  for (const row of [previous, ...(facts?.results ?? []), current]) {
    if (row) resultRows.set(row.at ? identity(row.at) : row, row);
  }
  const results = [...resultRows.values()].map(row => {
    const value = resultValue(row.body, row.result);
    return { row, failure: value.failure, reading: { ...stamp(row), port: row.port, ...receivedText(node, row, value, 'emitted') } };
  });
  const column = new Map(viewRecords(node).map(row => [row.index ?? row, row]));
  for (const { row } of turns) column.set(row.index ?? row, row);
  const arrivals = [...column.values()];
  const steps = (facts?.steps ?? []).flatMap(row => {
    const at = row.body.ok ? results.filter(result => row.index != null && result.row.index === row.index)
      .reduce((first, result) => Math.min(first, result.reading.at), Infinity) : seconds(row);
    if (at === Infinity) return [];
    return [{ row, reading: { ...stamp(row), at, kind: row.body.kind, ok: row.body.ok,
      interrupted: interruptedOutcome(row.body), ...stepCause(row, arrivals),
      attempts: !row.body.ok && row.body.kind === 'retry_exhausted' ? sequence(row.body.value.detail) : null } }];
  });
  return { turns, results, steps };
}

export function taskInput(node) {
  const facts = node.taskFacts;
  const observed = facts?.observed ? recordedArrivalsText(node) : pageUnavailable;
  const read = taskReadings(node), only = list => list.map(({ reading }) => reading);
  const turns = only(read.turns), results = only(read.results), steps = only(read.steps);
  const turn = latest(turns, Infinity), result = latest(results, Infinity), step = latest(steps, Infinity);
  return { taskTurns: turns, taskResults: results, taskSteps: steps, taskObserved: observed,
    preview: { task: turn ? title(turn) : reasonText(turnUnobserved), text: turn ? turn.text : '',
      step: step ? settled(step) : reasonText(stepUnobserved),
      ...(result ? { result: result.whole ?? result.text } : {}) } };
}

export function taskExchanges(turns, results, steps) {
  const exchanges = turns.map(turn => ({ turn, answers: [], step: null }));
  const byArrival = new Map(exchanges.filter(({ turn }) => !turn.withheld && turn.seq != null)
    .map(exchange => [exchange.turn.seq, exchange]));
  for (const step of steps) {
    const exchange = byArrival.get(step.cause);
    if (exchange) {
      exchange.step = step;
      if (step.index != null) byArrival.set(String(step.index), exchange);
    }
  }
  for (const result of results) {
    const exchange = result.index != null && byArrival.get(String(result.index));
    if (exchange) exchange.answers.push(result);
    else exchanges.push({ turn: null, answers: [result], step: null });
  }
  const start = exchange => exchange.turn ?? exchange.answers[0];
  exchanges.sort((a, b) => {
    const left = start(a), right = start(b);
    if (left.index != null && right.index != null && left.index !== right.index) return left.index < right.index ? -1 : 1;
    return left.at - right.at;
  });
  return exchanges.map(({ turn, answers, step }) => {
    answers.sort((a, b) => a.at - b.at);
    const end = answers.at(-1)?.at ?? step?.at;
    return { turn, answers, step, dur: turn && end != null ? end - turn.at : null,
      open: !!turn && !turn.withheld && !answers.length && !step };
  });
}

export function taskFaceData(node) {
  const read = taskReadings(node);
  const time = ms => formatTime(ms)?.text ?? reasonText('TIME_UNRECORDED');
  const turns = read.turns.map(({ row, reading: turn }) =>
    ({ ...turn, index: typeof row.index === 'bigint' ? row.index : null, seq: row.index == null ? null : String(row.index) }));
  const cell = (value, shape) => ({ ...valueText(value, { shape }),
    empty: value === null || value === '' || (Array.isArray(value) && !value.length) || valueFields(value, shape)?.length === 0,
    num: typeof value === 'boolean' || (typeof value !== 'string' && formatReading(value) !== null) });
  const answer = (row, result, failure) => {
    if (row.body_unreadable || failure) return { err: result.code, text: result.whole ?? result.text };
    if (node.viewConfig?.fields?.value !== undefined) return { text: result.text, code: result.code };
    const shape = rowShape(node, row, 'emitted'), fields = formatReading(row.body) === null ? valueFields(row.body, shape) : null;
    return fields?.length ? { fields: fields.map(field => ({ name: field.name, ...cell(field.value, field.shape) })) } : cell(row.body, shape);
  };
  const results = read.results.map(({ row, reading: result, failure }) =>
    ({ ...result, index: typeof row.index === 'bigint' ? row.index : null, answer: answer(row, result, failure) }));
  const steps = read.steps.map(({ row, reading: step }) => ({ ...step, index: row.index, seal: outcomeState({ ok: step.ok, interrupted: step.interrupted }),
    after: !step.ok ? outcomeFacts(row.body).slice(1).join(' · ') || null : null }));
  return {
    sub: node.viewConfig?.heading ?? null,
    primary: { in: primaryInlet(node) ?? null, out: primaryOutlet(node) ?? null },
    exchanges: taskExchanges(turns, results, steps).map(({ turn, answers, step, dur, open }) => ({
      turn: turn && { seq: turn.seq, at: time(turn.at_ms), port: turn.port, text: turn.text, code: turn.code && codeText(turn.code),
        withheld: turn.withheld, suppressed: turn.suppressed },
      answers: answers.map(res => ({ port: res.port, at: time(res.at_ms), ...res.answer })),
      step: step && { at: time(Math.round(step.at * 1000)), ok: step.ok, interrupted: step.interrupted, kind: step.kind,
        seal: step.seal, after: step.after },
      dur, took: dur == null ? null : formatDuration(Math.round(dur * 1000))?.text ?? null, open })),
  };
}

const sequence = value => typeof value?.value === 'bigint' ? String(value.value)
  : typeof value === 'bigint' ? String(value) : null;
const stepCause = (row, column) => {
  const cause = causingArrival(row, column);
  return { cause: cause.row ? String(cause.row.index) : null, causeCode: cause.code ?? null };
};
const recordedAt = row => `recorded ${formatTime(row.at_ms)?.title ?? reasonText('TIME_UNRECORDED')}`;
const title = turn => `${turn.port} · ${formatTime(turn.at_ms)?.text ?? reasonText('TIME_UNRECORDED')}`;
const resultTitle = result => `${result.port} · ${recordedAt(result)}`;
const settled = step => [step.ok ? 'Last step succeeded' : step.interrupted ? 'Last step interrupted' : 'Last step failed',
  step.attempts ? `after ${step.attempts} attempts` : null].filter(Boolean).join(' ');
const settledTitle = step => [kindText(step.kind),
  step.cause !== null ? causedBy(step.cause) : step.causeCode ? reasonText(step.causeCode) : null,
  recordedAt(step)].filter(Boolean).join(' · ');

export function updateTaskView(card, node, t = Infinity) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="task"]');
  if (!viewer) return;
  const projected = Boolean(node);
  const observed = (projected && node.taskObserved) || pageUnavailable;
  const turn = projected ? latest(node.taskTurns ?? [], t) : null;
  const result = projected ? latest(node.taskResults ?? [], t) : null;
  const step = projected ? latest(node.taskSteps ?? [], t) : null;
  const detail = code => code ? `${reasonText(code)} · ${observed}` : observed;
  viewer.setAttribute('aria-disabled', String(!turn));
  viewer.title = detail(turn ? null : turnUnobserved);
  if (!turn) viewer.setAttribute('data-reason', turnUnobserved); else viewer.removeAttribute?.('data-reason');
  const write = (selector, text, code, unobserved = Boolean(code), recorded = null, asWords = false) => {
    const target = viewer.querySelector(selector);
    if (!target) return;
    if (asWords) writeWords(target, text); else target.textContent = text;
    target.setAttribute('aria-disabled', String(unobserved));
    target.title = [detail(code), recorded].filter(Boolean).join(' · ');
    if (code) target.setAttribute('data-reason', codeText(code)); else target.removeAttribute?.('data-reason');
  };
  write('.task-content h3', turn ? title(turn) : reasonText(turnUnobserved),
    turn ? meaningUndeclared : turnUnobserved, !turn, turn ? recordedAt(turn) : null);
  const heading = viewer.querySelector('.task-content h3');
  if (heading && turn?.withheld && turn.code) heading.title = `${turn.text || reasonText(turn.code)} · ${heading.title}`;
  write('.task-content p', turn ? turn.text : '', turn ? turn.code : turnUnobserved, !turn || turn.withheld, turn?.detail, true);
  write('.task-content blockquote', result ? result.whole ?? result.text : absence.text,
    result ? result.code : absence.code, !result, result ? resultTitle(result) : null, true);
  write('.task-evidence', step ? settled(step) : reasonText(stepUnobserved),
    step ? null : stepUnobserved, !step, step ? settledTitle(step) : null);
}

export default {
  kind: 'task',
  render: n => kicker(n.viewConfig?.heading) +
    `<div class="task-content"><h3>${escape(n.preview?.task || reasonText(turnUnobserved))}</h3><p style="${PROSE}">${words(n.preview?.text ?? '')}</p>${n.preview?.result ? `<blockquote style="${PROSE}">${words(n.preview.result)}</blockquote>` : ''}<div class="task-evidence">${escape(n.preview?.step ?? reasonText(stepUnobserved))}</div></div>`,
  glance: {
    cells: (n, t = Infinity) => {
      const turn = latest(n.taskTurns ?? [], t), result = latest(n.taskResults ?? [], t);
      return { turn: turn ? { reading: title(turn), title: recordedAt(turn) } : { reason: turnUnobserved },
        result: result ? { words: result.text, whole: result.whole, title: resultTitle(result), code: result.code } : { reason: absence.code } };
    },
    reduced: ['turn', 'result'],
    names: ['result'],
  },
  defaultFor: [{ actorType: 'agent', config: [{ path: ['endpoint'], present: false }] }],
  size: { height: 248, min: 174 },
  rows: taskRows,
  input: taskInput,
  update: updateTaskView,
  painter: false,
  page: taskPage,
  latestReceived: true,
  inlets: (node, page) => (page?.items ?? []).filter(row => row?.kind === 'actor_arrival'
    && identity(actorIdentityFromValue(row.actor)) === node.id && isDeclaredInlet(node, row)
    && typeof row.index === 'bigint'),
  floating: { face: taskFace, data: taskFaceData },
};
