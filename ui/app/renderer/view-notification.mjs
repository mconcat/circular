import { kicker, escape, words, writeWords, formatDuration, formatTime, PROSE } from './view-registry.mjs';
import { viewRecords, isReceived, isReadableOutcome, recordedArrivalsText, receivedValues, hasInletIssue, receivedRows, receivedHistory, outcomePairs, sameArrival } from './arrivals.mjs';
import { receivedText, reasonReading } from './value-text.mjs';
import { contentRoles } from './view-output.mjs';
import { reasonText } from './reasons.mjs';
import { interruptedOutcome } from './record-words.mjs';
import { recordedSeconds, outcomeOut, effectLedger } from './view-tools.mjs';
import { addressPath } from './scene.mjs';
import effectFace from '../float/faces/effect.mjs';

const unobserved = 'NOTIFICATION_UNOBSERVED';
const suppressionUnrecorded = 'SUPPRESSION_UNRECORDED';
const portUnrecorded = 'PORT_UNRECORDED';
const undeclared = 'UNDECLARED';

const recordedAt = record => ({ at: Number(record.observed_at_ms ?? 0) / 1000,
  time: formatTime(record.observed_at_ms)?.detail ?? reasonText('TIME_UNRECORDED'), port: record.port ?? null });
export function notificationsOf(record, node, answer = receivedValues(node, record)) {
  const { values } = answer;
  const notifications = values.map(value => {
    const roles = contentRoles(node, record, 'arrivals', value);
    const [first, ...lines] = [roles.title, roles.status, receivedText(node, record, value)].filter(Boolean);
    return { ...recordedAt(record), message: first.text, whole: first.whole, code: first.code, lines };
  });
  if (hasInletIssue(answer)) {
    const why = reasonReading(answer);
    if (notifications.length) notifications.at(-1).lines.push(why);
    else notifications.push({ ...recordedAt(record), message: why.text, whole: why.whole, code: why.code, lines: [] });
  }
  return notifications;
}

const byTime = (a, b) => a.observed_at_ms === b.observed_at_ms ? 0 : a.observed_at_ms < b.observed_at_ms ? -1 : 1;
const outcomeText = record => `${record.body.kind} · ${record.body.ok ? 'ok' : interruptedOutcome(record.body) ? 'interrupted' : 'failed'}`;
const asked = record => typeof record.port === 'string' && isReceived(record);
export function notificationInput(node) {
  const arrivals = [...viewRecords(node)].sort(byTime);
  const notifications = arrivals.filter(asked)
    .flatMap(record => notificationsOf(record, node));
  const latest = new Map(arrivals.filter(isReadableOutcome).map(record => [record.body.kind, record]));
  const outcome = [...latest.values()].reverse().map(outcomeText).join(', ') || null;
  const shown = notifications.at(-1);
  return {notifications, outcome, notificationsRecorded: typeof node.recordedArrivals === 'bigint' ? recordedArrivalsText(node) : null,
    preview: {message: shown?.whole ?? shown?.message ?? reasonText(unobserved), code: shown?.code ?? null, lines: shown?.lines ?? []}};
}

export const interval = config => config?.minimum_interval == null ? null : formatDuration(config.minimum_interval);
const fact = (name, text, { code, title } = {}) =>
  `<span data-fact="${name}"${code ? ` data-reason="${escape(code)}"` : ''}${title ? ` title="${escape(title)}"` : ''}>${escape(text)}</span>`;
const reasonAttribute = code => code ? ` data-reason="${escape(code)}"` : '';
const linesHTML = lines => lines.map(line => `<p${reasonAttribute(line.code)} style="margin:0;${PROSE}">${words(line.whole ?? line.text)}</p>`).join('');
const messageHTML = preview => `<strong data-notification-message${reasonAttribute(preview?.code)} style="${PROSE}">${words(preview?.message ?? '')}</strong>`
  + `<div data-notification-lines${preview?.lines?.length ? '' : ' hidden'}>${linesHTML(preview?.lines ?? [])}</div>`;
const writeReason = (element, code) => code ? element.setAttribute('data-reason', code) : element.removeAttribute('data-reason');
const sinkLabels = { program: 'Program', webhook_url: 'Webhook URL', webhook_secret: 'Webhook secret' };

export function notificationTarget(config, references = []) {
  let target = { text: reasonText(undeclared), code: undeclared };
  for (const [slot, label] of Object.entries(sinkLabels)) {
    const reference = references.find(ref => ref.slot.length === 1 && ref.slot[0] === slot);
    if (reference) {
      target = { text: `${label} ← ${addressPath(reference.from.actor)} · ${reference.from.port}`, code: null };
      break;
    }
    if (config?.[slot] != null) {
      target = { text: `${label}: ${config[slot]}`, code: null };
      break;
    }
  }
  const minimum = interval(config);
  return { target, interval: { text: minimum?.text ?? (config?.minimum_interval == null ? reasonText(undeclared) : String(config.minimum_interval)),
    code: config?.minimum_interval == null ? undeclared : null, title: minimum?.title } };
}
const intervalWords = 'Minimum interval';
const targetOf = node => notificationTarget(node.config ?? node.declaration?.config, node.declaration?.configRefs ?? node.configRefs);
const declaredFacts = node => {
  const { target, interval: minimum } = targetOf(node);
  return fact('target', target.text, { code: target.code })
    + fact('interval', `${intervalWords} ${minimum.text}`, { code: minimum.code, title: minimum.title });
};

export function updateNotificationView(card, node, t, source, drawn) {
  if (!node) return;
  const viewer = card?.querySelector('.node-viewer[data-viewer="notification"]');
  if (!viewer) return;
  const notifications = node.notifications ?? [];
  const latest = notifications.at(-1);
  viewer.setAttribute('aria-disabled', String(!latest));
  if (latest) viewer.removeAttribute('data-reason');
  else viewer.setAttribute('data-reason', unobserved);
  const title = viewer.querySelector('[data-notification-message]');
  const under = viewer.querySelector('[data-notification-lines]');
  const detail = viewer.querySelector('[data-notification-facts]');
  const message = latest ? latest.whole ?? latest.message : reasonText(unobserved);
  if (title) { writeWords(title, message); writeReason(title, latest?.code); }
  if (under) {
    const lines = latest?.lines ?? [], html = linesHTML(lines);
    if (under.innerHTML !== html) under.innerHTML = html;
    under.hidden = !lines.length;
  }
  if (detail) {
    const html = declaredFacts(node) + fact('arrivals', node.notificationsRecorded ?? reasonText('READ_UNAVAILABLE'),
      { code: node.notificationsRecorded ? null : 'READ_UNAVAILABLE' });
    if (detail.innerHTML !== html) detail.innerHTML = html;
  }
  if (node.outcome) viewer.setAttribute('data-outcome', node.outcome); else viewer.removeAttribute?.('data-outcome');
  viewer.setAttribute('data-reason', latest ? suppressionUnrecorded : unobserved);
  viewer.title = latest
    ? notifications.map(row => `${row.time} · ${row.port ?? reasonText(portUnrecorded)} · ${row.whole ?? row.message}`).join('\n')
    : `${reasonText(unobserved)} · ${reasonText(suppressionUnrecorded)}`;
}

export function notificationFaceData(node) {
  const { target, interval: minimum } = targetOf(node);
  const column = viewRecords(node);
  const { head, tail, none } = receivedHistory(node, column.filter(asked));
  const latest = head?.record;
  const seen = latest && column.find(row => sameArrival(row, latest));
  const { pairs, loose } = outcomePairs(node, latest && !seen ? [...column, latest] : column);
  const pair = ({ record, answer }, current) => {
    const outcome = pairs.find(p => p.arrival === record)?.outcome;
    const notifications = notificationsOf(record, node, answer);
    const lines = notifications.flatMap(({ message, whole, code, lines }) =>
      [{ text: message, whole, code }, ...lines].map(line => line.code ? line : line.text));
    return { key: 'target', in: { seq: record.index, lines, title: true },
      out: outcomeOut(outcome), at: recordedSeconds(outcome ?? record), code: null,
      outCode: current && !outcome ? 'RESULT_UNOBSERVED' : null };
  };
  const entries = tail.map(entry => pair(entry, false));
  const current = head ? pair({ record: seen ?? latest, answer: head.answer }, true) : null;
  if (current) entries.push(current);
  const held = entries.slice(-12);
  const ledger = effectLedger(held.filter(entry => entry !== current), loose, outcomeOut);
  const past = current && ledger.top ? [ledger.top, ...ledger.past] : ledger.past;
  return { named: false,
    targets: [{ key: 'target', label: target.text, facts: minimum.code ? [] : [[intervalWords, minimum.text]] }],
    pairs: held, loose: ledger.loose, top: current ?? ledger.top, past, cut: ledger.cut, undeclared: target.code, unobserved: none, sub: node.viewConfig?.heading ?? null };
}

export default {
  kind: 'notification',
  latestReceived: true,
  render: n => kicker(n.viewConfig?.heading) +
    `<div class="notification-content">${messageHTML(n.preview)}<span class="facts" data-notification-facts>${declaredFacts(n)}</span></div>`,
  glance: {
    cells: n => {
      const latest = n.notifications?.at(-1);
      return { message: latest ? { words: latest.message, whole: latest.whole, code: latest.code } : { reason: unobserved },
        arrivals: n.notificationsRecorded ? { words: n.notificationsRecorded }
          : { reason: 'READ_UNAVAILABLE' } };
    },
    reduced: ['message', 'arrivals'],
    names: ['message'],
  },
  defaultFor: ['notify'],
  floating: { input: null, face: effectFace, data: notificationFaceData },
  reads: [...Object.keys(sinkLabels), 'minimum_interval'],
  size: { height: 248, min: 174 },
  input: notificationInput,
  inlets: receivedRows,
  update: updateNotificationView,
  painter: false,
};
