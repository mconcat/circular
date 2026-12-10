import { escape, words, kicker, formatReading, formatDuration, formatTime, PROSE } from './view-registry.mjs';
import { viewRecords, latestEmission, stampSequence } from './arrivals.mjs';
import { reasonText } from './reasons.mjs';
import { identity } from './query.mjs';
import { faceWords } from './record-words.mjs';
import { latestResultRow, valueText, rowFailure } from './value-text.mjs';
import conditionFace from '../float/faces/condition.mjs';

export const stateOf = body => body && typeof body === 'object' && typeof body.to === 'string' ? body : null;
export const alertingRows = node => viewRecords(node, 'emitted');
export const currentTransition = rows => latestResultRow(rows, stateOf);

export function alertingInput(node) {
  const latest = currentTransition(alertingRows(node));
  if (latest?.failure) return {condition: latest.failure};
  if (latest) return {condition: {state: latest.value.to, from: typeof latest.value.from === 'string' ? latest.value.from : null,
    ms: formatReading(latest.row.observed_at_ms)?.full ?? null}};
  return {condition: {code: 'EMISSION_UNOBSERVED'}};
}

const unread = code => `<span data-reason="${escape(code)}">${escape(reasonText(code))}</span>`;

const recordedAtWord = 'Recorded at', recoveryWord = 'Recovery after', fromWord = 'From';
function renderCondition(n) {
  const condition = n.condition, code = condition?.code ?? (!condition ? 'READ_UNAVAILABLE' : null);
  const state = code ? { tone: 'unobserved', glyph: '—', text: condition?.whole ?? condition?.text ?? reasonText(code) }
    : { tone: 'recorded', glyph: '—', text: `Condition state: ${condition.state}` };
  const time = formatTime(condition?.ms), recovery = formatDuration(n.config?.recovery_delay);
  const transition = code ? '' : `<small class="condition-transition facts">${condition.from ? `<span>${fromWord} ${escape(condition.from)}</span>` : ''}${time
    ? `<span>${recordedAtWord} <span title="${escape(time.title)}">${escape(time.text)}</span></span>` : unread('TIME_UNRECORDED')}</small>`;
  return `<div class="alert-content ${state.tone}"${code ? ` data-reason="${escape(code)}"` : ''}>
    <span class="condition-mark" aria-hidden="true">${state.glyph}</span>
    <strong>${escape(state.text)}</strong>
    ${predicateHTML(n)}
    <small>${recoveryWord} ${recovery ? `<span title="${escape(recovery.title)}">${escape(recovery.text)}</span>` : unread('UNDECLARED')}</small>
    ${transition}</div>`;
}
export const declaredPredicate = n => typeof n.config?.predicate === 'string' && n.config.predicate.length ? n.config.predicate : null;
const predicateHTML = n => `<p class="condition-predicate" data-words="predicate" style="${PROSE}">${declaredPredicate(n) === null ? unread('UNDECLARED') : words(declaredPredicate(n))}</p>`;

export function updateAlertingView(card, node) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="alerting"]');
  if (!viewer) return;
  const condition = node?.condition, code = condition ? condition.code ?? null : 'READ_UNAVAILABLE';
  viewer.setAttribute('aria-disabled', String(Boolean(code)));
  if (code) viewer.setAttribute('data-reason', code); else viewer.removeAttribute?.('data-reason');
  const time = formatTime(condition?.ms);
  viewer.title = code ? condition?.whole ?? condition?.text ?? reasonText(code) : time ? `Recorded transition at ${time.detail}` : reasonText('TIME_UNRECORDED');
}

export function conditionRows(node, latest = latestEmission(node).row) {
  const at = latest && identity(latest.at);
  const rows = alertingRows(node).filter(row => !latest || identity(row.at) !== at);
  const time = row => typeof row.observed_at_ms === 'bigint' ? row.observed_at_ms : null;
  const order = (a, b) => a === null || b === null ? (a === null ? 0 : 1) - (b === null ? 0 : 1) : a < b ? -1 : a > b ? 1 : 0;
  rows.sort((a, b) => order(time(a), time(b)));
  if (latest) rows.push(latest);
  return rows.flatMap(row => {
    const fail = rowFailure(row), state = !fail && stateOf(row.body);
    if (!state && !fail) return [];
    return [{ index: row.index ?? null, at: time(row), seq: stampSequence(row), now: !!state && row === latest, latest: row === latest,
      ...(state ? { from: typeof state.from === 'string' ? state.from : null, to: state.to } : {}), ...(fail ? { fail } : {}) }];
  });
}

export function alertingFaceData(node) {
  const { row: latest, none } = latestEmission(node);
  const rows = conditionRows(node, latest), now = rows.find(row => row.now);
  const at = rows.findLastIndex(row => row.to !== undefined);
  const ok = rows.filter(row => row.to !== undefined), timed = ok.filter(row => row.at !== null);
  const words = [], entries = new Map();
  for (const row of ok) {
    for (const word of [row.from, row.to]) if (typeof word === 'string' && !words.includes(word)) words.push(word);
    entries.set(row.to, (entries.get(row.to) ?? 0) + 1);
  }
  const last = rows.at(-1);
  const absent = last?.latest && last.fail;
  const spelled = row => {
    const n = formatReading(row.index)?.text ?? null, time = formatTime(row.at)?.text ?? null;
    return { n, ms: row.at === null ? null : Number(row.at), time, seq: row.seq, now: row.now,
      ...(row.to !== undefined ? { from: row.from, to: row.to, recorded: time === null ? null : `${recordedAtWord} ${time}` } : {}),
      ...(row.fail ? { fail: row.fail } : {}) };
  };
  const span = row => { const next = timed[timed.indexOf(row) + 1]; return row.at !== null && next ? formatDuration(next.at - row.at)?.text ?? null : null; };
  const recovery = formatDuration(node.config?.recovery_delay);
  return {
    sub: node.viewConfig?.heading ?? null,
    predicate: declaredPredicate(node),
    recovery: recovery ? { text: `${recoveryWord} ${recovery.text}`, tip: `${recovery.title}`, code: null }
      : { text: `${recoveryWord} —`, tip: null, code: 'UNDECLARED' },
    none: now ? null : none ?? absent?.code ?? 'EMISSION_NOT_TRANSITION',
    noneText: absent?.text, noneWhole: absent?.whole,
    empty: valueText('').text,
    origin: now ? `${fromWord} · ${faceWords.transition(formatReading(now.index)?.text ?? '—')}` : null,
    entered: now ? entries.get(now.to) : null,
    words,
    ok: ok.map(row => ({ ...spelled(row), span: span(row) })),
    failed: rows.filter(row => row.fail).map(spelled),
    fails: rows.slice(at + 1).filter(row => row.fail).map(spelled),
    time: ms => formatTime(Math.round(ms))?.text ?? null,
  };
}

export default {
  kind: 'alerting',
  render: n => kicker(n.viewConfig?.heading) + renderCondition(n),
  glance: {
    cells: n => {
      const condition = n.condition, code = condition?.code ?? (!condition ? 'READ_UNAVAILABLE' : null), predicate = declaredPredicate(n);
      return { state: condition?.text ? { words: condition.text, whole: condition.whole, code } : code ? { reason: code } : { reading: condition.state, title: `Condition state: ${condition.state}` },
        predicate: predicate === null ? { reason: 'UNDECLARED', declared: 'predicate' }
          : { words: predicate, declared: 'predicate' } };
    },
    reduced: ['state', 'predicate'],
    names: ['state'],
  },
  defaultFor: ['alert'],
  reads: ['predicate', 'recovery_delay'],
  size: { height: 248, min: 174, words: 'predicate' },
  input: alertingInput,
  surfaceInput: binding => binding.direction === 'arrivals' ? alertingInput(binding.node) : null,
  update: updateAlertingView,
  painter: false,
  floating: { input: null, face: conditionFace, data: alertingFaceData },
};
