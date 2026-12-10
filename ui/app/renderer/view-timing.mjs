import { timeRows, latestAt } from './recorded-time.mjs';
import { configFieldList } from './config-fields.mjs';
import { fieldName } from './config-form.mjs';
import { reasonText } from './reasons.mjs';
import { escape, kicker, formatReading, formatDuration, formatTime } from './view-registry.mjs';
import { isReceived, primaryOutlet, latestEmission, stampSequence, viewRecords } from './arrivals.mjs';
import { rowText } from './value-text.mjs';
import { identity } from './query.mjs';
import timerFace from '../float/faces/timer.mjs';
const numeric = ({ kind }) => kind === 'integer' || kind === 'number';
const recorded = row => typeof row.observed_at_ms === 'bigint';
const stamp = (row, count) => ({ at: Number(row.observed_at_ms) / 1000, ms: String(row.observed_at_ms), count });
const countsByStamps = new WeakMap(), noStamps = [];
function emissionCounts(stamps = noStamps) {
  let reading = countsByStamps.get(stamps);
  if (reading) return reading;
  let count = null, ms = null;
  const counts = timeRows(stamps).through().map(row => {
    if (row.count !== null && !(count >= row.count)) count = row.count;
    if (ms === null || BigInt(row.ms) > BigInt(ms)) ms = row.ms;
    return {at:row.at, count, ms};
  });
  reading = timeRows(counts);
  countsByStamps.set(stamps, reading);
  return reading;
}

function timingDeclaration(node, ctx) {
  const entry = ctx.configEntry(node), readCode = ctx.configCode;
  const config = node.declaration?.config;
  const list = configFieldList(config, true, entry, readCode);
  const durations = list.fields.filter(field => numeric(field) && field.duration);
  const field = durations.length === 1 ? durations[0] : null;
  const value = field ? formatReading(config?.[field.key])?.full ?? null : null;
  return { key: field?.key ?? null, name: field ? fieldName(field) : null, value,
    code: list.code ?? (durations.length > 1 ? 'READ_UNAVAILABLE' : value === null ? 'UNDECLARED' : null) };
}
export function timingInput(node, ctx) {
  const emitted = ctx.emitted(node), state = node.health?.state ?? 'unobserved', port = primaryOutlet(node);
  const timing = {
    ...timingDeclaration(node, ctx),
    received: viewRecords(node, 'arrivals', { sided: true }).filter(row => recorded(row) && isReceived(row))
      .map(row => ({ at: Number(row.observed_at_ms) / 1000, ms: String(row.observed_at_ms) })),
    emitted: {
      stamps: (emitted ?? []).filter(recorded).map(row => {
        const sequence = stampSequence(row);
        return stamp(row, sequence === null ? null : sequence + 1n);
      }),
      code: emitted === undefined ? 'READ_UNAVAILABLE' : 'EMISSION_UNOBSERVED',
    },
    ring: ctx.pause ? 'paused' : state === 'running' ? 'running' : state === 'waiting' ? 'idle' : 'unobserved',
    state, pause: ctx.pause?.label ?? null, pauseCode: ctx.pause?.code ?? null,
    port: port ?? null,
    emissions: port === undefined ? [] : (emitted ?? [])
      .filter(row => row.port === port && recorded(row))
      .map(row => ({ at: Number(row.observed_at_ms) / 1000, ...rowText(node, row, 'emitted') })),
  };
  emissionCounts(timing.emitted.stamps);
  for (const rows of [timing.received, timing.emissions]) timeRows(rows);
  return {timing};
}

export function sideAt(side, t = Infinity) {
  const row = emissionCounts(side?.stamps).latest(t);
  return row?.count != null ? {count:row.count, ms:row.ms} : { code: side?.code ?? 'READ_UNAVAILABLE' };
}

export function receivedLine(timing, t = Infinity) {
  const latest = latestAt(timing?.received, t);
  return latest ? formatTime(latest.ms) : null;
}
const receivedLead = 'Last received';
const receivedHTML = time => `<span data-fact>${escape(receivedLead)}</span><span data-fact>${escape(time?.text ?? '')}</span>`;
const receivedTitle = time => time ? `${receivedLead} ${time.detail}` : '';

export function emittedLine(timing, t = Infinity) {
  const latest = latestAt(timing?.emissions, t);
  return latest ? { port: timing.port, text: latest.whole ?? latest.text, code: latest.code } : null;
}
const emittedLead = line => line ? `Last emitted on ${line.port}` : '';
const emittedHTML = line => `<span data-fact>${escape(emittedLead(line))}</span><span data-fact${reasonAttribute(line?.code)}>${escape(line?.text ?? '')}</span>`;
const emittedTitle = line => line ? `${emittedLead(line)}: ${line.text}` : '';

const write = (element, text) => { if (element && element.textContent !== text) element.textContent = text; };
const titled = (element, text) => { if (element && element.title !== text) element.title = text; };
const attributed = (element, code) => {
  if (!element) return;
  if (code) element.dataset.reason = code;
  else delete element.dataset.reason;
};
const reasonAttribute = code => code ? ` data-reason="${escape(code)}"` : '';
const durationCode = timing => timing?.code ?? (formatDuration(timing?.value) ? null : 'READ_UNAVAILABLE');
export const declared = timing => {
  const duration = formatDuration(timing?.value), code = durationCode(timing);
  return { key: timing?.key ? timing.name : reasonText(code), text: duration?.text ?? '—', code,
    keyCode: timing?.key ? null : code, title: duration ? `${timing.key} · ${duration.title}` : reasonText(code) };
};
const ringCode = timing => timing?.ring === 'paused' ? timing.pauseCode : !timing || timing.ring === 'unobserved' ? 'unobserved' : null;
const ringLabel = timing => !timing || timing.ring === 'unobserved' ? reasonText('unobserved')
  : timing.ring === 'paused' ? timing.pause : timing.state;
const plural = (count, one, many) => count === 1n || count === 1 ? one : many;
export const head = (timing, t, label) => emissionHead(sideAt(timing?.emitted, t), label);
function emissionHead(read, label) {
  const time = read.code ? null : formatTime(read.ms);
  return { read, time, label: label ?? (read.code ? '' : 'emitted'),
    title: read.code ? reasonText(read.code)
      : `${read.count} ${plural(read.count, 'emission', 'emissions')} · newest recorded ${time?.detail ?? read.ms}` };
}
const sideHTML = (name, side) => `<p class="timing-side" data-timing-side="${name}" title="${escape(side.title)}"${reasonAttribute(side.read.code)}>` +
  `<strong data-timing-count${side.read.code ? ' hidden' : ''}>${escape(side.read.code ? '—' : String(side.read.count))}</strong> ` +
  `<span data-timing-label${side.read.code ? ' hidden' : ''}>${escape(side.label)}</span>` +
  ` <small data-timing-at title="${escape(side.time?.title ?? reasonText(side.read.code))}"${reasonAttribute(side.read.code)}>${escape(side.time?.text ?? reasonText(side.read.code))}</small></p>`;
const sideFact = side => side.read.code ? { reason: side.read.code, title: side.title }
  : { count: String(side.read.count), noun: side.label, title: side.title };
function updateSide(row, side) {
  if (!row) return;
  titled(row, side.title);
  attributed(row, side.read.code);
  const count = row.querySelector('[data-timing-count]'), label = row.querySelector('[data-timing-label]');
  write(count, side.read.code ? '—' : String(side.read.count));
  write(label, side.label);
  const at = row.querySelector('[data-timing-at]');
  for (const slot of [count, label]) if (slot) slot.hidden = Boolean(at) && Boolean(side.read.code);
  write(at, side.time?.text ?? reasonText(side.read.code));
  titled(at, side.time?.title ?? reasonText(side.read.code));
  attributed(at, side.read.code);
}

export function updateTimingView(card, node, t = Infinity) {
  if (!node) return;
  const viewer = card?.querySelector('.node-viewer[data-viewer="timing"]');
  const timing = node.timing;
  if (!viewer || !timing) return;
  const ring = viewer.querySelector('.timing-ring');
  if (ring) {
    ring.classList.toggle('idle', timing.ring !== 'running');
    ring.dataset.timingState = timing.ring;
    ring.setAttribute('aria-label', ringLabel(timing));
    attributed(ring, ringCode(timing));
  }
  updateSide(viewer.querySelector('[data-timing-side="emitted"]'), head(timing, t, node.viewConfig?.count_label));
  const duration = declared(timing);
  if (timing.code) viewer.setAttribute?.('data-reason', timing.code); else viewer.removeAttribute?.('data-reason');
  const declaredLine = viewer.querySelector('[data-timing-window]');
  titled(declaredLine, duration.title);
  attributed(declaredLine, duration.code);
  write(viewer.querySelector('[data-timing-key]'), duration.key);
  attributed(viewer.querySelector('[data-timing-key]'), duration.keyCode);
  write(viewer.querySelector('[data-timing-value]'), duration.text);
  titled(viewer.querySelector('[data-timing-value]'), duration.title);
  attributed(viewer.querySelector('[data-timing-value]'), duration.code);
  const received = viewer.querySelector('[data-timing-received]');
  if (received) {
    const time = receivedLine(timing, t), [lead, at] = [...(received.querySelectorAll?.('[data-fact]') ?? [])];
    write(lead, receivedLead);
    write(at, time?.text ?? '');
    titled(received, receivedTitle(time));
    received.hidden = !time;
  }
  const value = viewer.querySelector('[data-timing-emitted]');
  if (value) {
    const line = emittedLine(timing, t), [port, text] = [...(value.querySelectorAll?.('[data-fact]') ?? [])];
    write(port, emittedLead(line));
    write(text, line?.text ?? '');
    attributed(text, line?.code);
    titled(value, emittedTitle(line));
    value.hidden = !line;
  }
}

export function timingFaceData(node, ctx) {
  const { row, none } = latestEmission(node), sequence = stampSequence(row);
  const read = sequence === null ? { code: none ?? 'READ_UNAVAILABLE' } : { count: sequence + 1n, ms: String(row.observed_at_ms) };
  const byStamp = new Map();
  for (const r of viewRecords(node, 'emitted')) {
    if (recorded(r)) byStamp.set(identity(r.at), r);
  }
  if (row && recorded(row)) byStamp.set(identity(row.at), row);
  const emittedRows = [...byStamp.values()].sort((a, b) => {
    const left = stampSequence(a), right = stampSequence(b);
    if (left === right) return 0;
    if (left === null) return -1;
    return right === null || left > right ? 1 : -1;
  });
  const em = emittedRows.slice(-12).map(r => {
    const seq = stampSequence(r);
    return { seq: seq === null ? null : String(seq + 1n), at: formatTime(r.observed_at_ms)?.text ?? '' };
  });
  const rec = viewRecords(node, 'arrivals', { sided: true }).filter(r => recorded(r) && isReceived(r)).at(-1);
  const receivedAt = rec ? formatTime(rec.observed_at_ms)?.text ?? null : null;
  const port = row?.port ?? primaryOutlet(node) ?? null;
  const lastOut = row && row.body !== null && row.body !== undefined
    ? { port, ...rowText(node, row, 'emitted') } : null;
  return { type: node.type, decl: declared(timingDeclaration(node, ctx)), head: emissionHead(read, node.viewConfig?.count_label),
    em, receivedAt, lastOut, sub: node.viewConfig?.heading ?? null };
}

export default {
  kind: 'timing',
  render: n => {
    const timing = n.timing, duration = declared(timing), emitted = emittedLine(timing), received = receivedLine(timing);
    const ring = `<span class="timing-ring ${timing?.ring === 'running' ? '' : 'idle'}" data-timing-state="${escape(timing?.ring ?? 'unobserved')}" aria-label="${escape(ringLabel(timing))}"${reasonAttribute(ringCode(timing))}></span>`;
    return kicker(n.viewConfig?.heading) +
      `<div class="timing-content"><div class="timing-head" data-timing-head>${sideHTML('emitted', head(timing, Infinity, n.viewConfig?.count_label))}</div>` +
      `<p class="facts" data-timing-received title="${escape(receivedTitle(received))}"${received ? '' : ' hidden'}>${receivedHTML(received)}</p>` +
      `<p class="timing-declared" data-timing-window title="${escape(duration.title)}"${reasonAttribute(duration.code)}><span data-timing-key${reasonAttribute(duration.keyCode)}>${escape(duration.key)}</span> <span data-timing-value title="${escape(duration.title)}"${reasonAttribute(duration.code)}>${escape(duration.text)}</span>${ring}</p>` +
      `<p class="facts" data-timing-emitted title="${escape(emittedTitle(emitted))}"${emitted ? '' : ' hidden'}>${emittedHTML(emitted)}</p></div>`;
  },
  glance: {
    cells: (n, t = Infinity) => ({ emitted: sideFact(head(n.timing, t, n.viewConfig?.count_label)) }),
    reduced: ['emitted'],
    names: ['emitted'],
  },
  defaultFor: ['timer', 'debounce'],
  size: { height: 248, min: 174 },
  input: timingInput,
  update: updateTimingView,
  painter: false,
  floating: { input: null, face: timerFace, data: timingFaceData },
};
