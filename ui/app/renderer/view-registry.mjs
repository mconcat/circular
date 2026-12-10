
import { observeActors, observedNodes } from './scene.mjs';
import { actorColumns, readInlets, recordedArrivalsText } from './arrivals.mjs';
import { codeText, reasonText } from './reasons.mjs';
import { recordValue } from './record-text.mjs';
import { DETAIL, NAMES, wordsHTML } from './tier.mjs';
import { RATE_SECONDS } from './activity.mjs';

export const escape = value => String(value ?? '').replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
export const spark = '<canvas class="viewer-spark" width="480" height="130" aria-label="Recent arrival density"></canvas>';
export const kicker = (heading, live) => heading == null && live === undefined ? ''
  : `<div class="viewer-kicker">${escape(heading)}<span>${escape(live)}</span></div>`;
export const atDetail = (tier, html) => tier === DETAIL ? html : '';
export const formAt = tier => tier === DETAIL ? '' : ' reduced';
export const styleAt = (tier, reduced, names = '') => {
  const declarations = tier === DETAIL ? '' : tier === NAMES ? [reduced, names].filter(Boolean).join(';') : reduced;
  return declarations ? ` style="${declarations}"` : '';
};
export const ROW = 'margin:0;padding:0;font-size:inherit;line-height:var(--resize-handle);letter-spacing:0';
export const places = (html, grow = false) => `<div class="viewer-places"${grow ? ' style="flex:1 1 auto"' : ''}>${html}</div>`;
export const ONE_LINE = 'min-width:0;max-width:100%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis';
export const WORDS = 'flex:1 1 auto;width:auto;min-width:0;white-space:normal;overflow:hidden;text-overflow:ellipsis';
export const words = text => wordsHTML(text, escape);
export const writeWords = (element, text) => {
  if (element.textContent !== String(text ?? '')) element.innerHTML = words(text);
};
export const PROSE = 'white-space:pre-wrap;overflow-wrap:anywhere';

const factAttributes = (name, fact) => ` data-cell="${escape(name)}"${fact.title ? ` title="${escape(fact.title)}"` : ''}`
  + (fact.code ? ` data-reason="${escape(codeText(fact.code))}"` : '') + (fact.declared ? ` data-words="${escape(fact.declared)}"` : '');
const liveAttribute = fact => fact.live ? ` data-live="${escape(fact.live)}"` : '';
export function factHTML(name, fact, tier) {
  if ('reason' in fact) {
    const { reason, ...rest } = fact;
    return factHTML(name, tier === NAMES ? { ...rest, reading: '—', title: rest.title ?? reasonText(reason), code: reason }
      : { ...rest, words: reasonText(reason), title: rest.title ?? reasonText(reason), code: reason }, tier);
  }
  const at = factAttributes(name, fact);
  if ('rows' in fact) return `<div class="glance-rows"${at}>${fact.rows.map(([label, value, code, title]) =>
    `<p${code ? ` data-reason="${escape(codeText(code))}"` : ''}${code || title ? ` title="${escape(title ?? reasonText(code))}"` : ''}><span>${escape(label)}</span>${value ? `<b>${escape(value)}</b>` : ''}</p>`).join('')}</div>`;
  if ('spark' in fact) return `<canvas class="viewer-spark glance-spark"${at} width="480" height="130" aria-label="${escape(fact.spark)}"></canvas>`;
  if ('count' in fact) return `<p class="glance-words"${at}><b${liveAttribute(fact)}>${escape(fact.count)}</b>${fact.unit !== undefined ? escape(fact.unit)
    : ` ${tier === NAMES ? escape(fact.noun) : words(fact.noun)}`}</p>`;
  if ('words' in fact) return `<p class="glance-words"${at}>${tier === NAMES ? escape(fact.words) : words(fact.whole ?? fact.words)}</p>`;
  return `<p class="glance-reading${fact.lead ? ' lead' : ''}"${at}>${fact.caption ? `<small>${escape(fact.caption)}</small> ` : ''}<span${liveAttribute(fact)}>${escape(fact.reading)}</span></p>`;
}
const cellMarkup = new WeakMap();
const glanceCells = (glance, node, tier, t, source) => {
  const cells = glance.cells(node, t, source);
  let held = cellMarkup.get(cells);
  if (!held) { held = new Map(); cellMarkup.set(cells, held); }
  const names = glance[tier], key = `${tier}:${names.join()}`;
  if (!held.has(key)) held.set(key, names.filter(name => cells[name]).map(name => [name, factHTML(name, cells[name], tier)]));
  return held.get(key);
};
export const glanceHTML = (glance, node, tier, t = Infinity, source) =>
  `<div class="glance">${glanceCells(glance, node, tier, t, source).map(([, html]) => html).join('')}</div>`;
const drawnFacts = new WeakMap();
export function writeGlance(host, glance, node, t, source, tier) {
  const box = host?.querySelector?.('.node-viewer > .glance');
  if (!box) return;
  const cells = glanceCells(glance, node, tier, t, source), standing = [...box.children];
  if (cells.map(([name]) => name).join(' ') !== standing.map(element => element.dataset.cell).join(' ')) {
    box.innerHTML = cells.map(([, html]) => html).join('');
    for (const [i, element] of [...box.children].entries()) drawnFacts.set(element, cells[i][1]);
    return;
  }
  for (const [i, [, html]] of cells.entries()) {
    const element = standing[i];
    if (drawnFacts.get(element) === html) continue;
    const frame = box.ownerDocument.createElement('template');
    frame.innerHTML = html;
    const drawn = frame.content.firstElementChild;
    if (drawn.isEqualNode(element)) { drawnFacts.set(element, html); continue; }
    element.replaceWith(drawn);
    drawnFacts.set(drawn, html);
  }
}
export const readingAt = (tier, row = tier === NAMES) => tier === DETAIL ? { block: '', value: '', label: '' } : {
  block: ` style="flex-direction:row;${tier === NAMES ? '' : 'flex-wrap:wrap;'}align-items:baseline;gap:${tier === NAMES ? '6px' : '0 6px'}${row ? ';padding:0' : ''}"`,
  value: ` style="${row ? `flex:0 1 auto;${ONE_LINE};${ROW};color:var(--ink)` : `display:block;flex:0 1 auto;max-width:100%;${ONE_LINE}`}"`,
  label: ` style="${tier === NAMES ? `flex:1 1 0;${ONE_LINE};${ROW}` : WORDS}"`,
};
export const table = (columns, rows, cls = '') =>
  `<div class="viewer-table ${cls}"><div class="viewer-table-head">${columns.map(c => `<span>${c}</span>`).join('')}</div>${rows.map(r => `<div class="viewer-table-row">${r.map(c => cell(c)).join('')}</div>`).join('')}</div>`;
export const reasonCell = code => Object.freeze({ reason: code });
export function readViewPath(body, path) {
  let value = body;
  for (const segment of path) {
    const container = typeof segment === 'bigint'
      ? Array.isArray(value) && segment >= 0n && segment < BigInt(value.length)
      : typeof segment === 'string' && value !== null && typeof value === 'object' && !Array.isArray(value);
    if (!container || !Object.hasOwn(value, segment)) return { code: 'READ_UNAVAILABLE' };
    value = value[segment];
  }
  return value === undefined ? { code: 'READ_UNAVAILABLE' } : { value };
}
const cell = v => v && typeof v === 'object' && 'reason' in v
  ? `<span data-reason="${escape(codeText(v.reason))}" title="${escape(reasonText(v.reason))}">${escape(reasonText(v.reason))}</span>`
  : `<span>${escape(v)}</span>`;
export const resultRows = (headers, data, form = '', style = {}) => {
  const row = style.row ? ` style="${style.row}"` : '';
  return `<div class="result-table${form}"${style.table ? ` style="${style.table}"` : ''}>${headers ? `<div${row}>${headers.map(v => `<b>${escape(v)}</b>`).join('')}</div>` : ''}${data.map(r => `<div${row}>${r.map(cell).join('')}</div>`).join('')}</div>`;
};
export function writeFacts(line, facts) {
  const slots = [...(line.querySelectorAll?.('[data-fact]') ?? [])];
  const shown = facts.map(fact => fact?.[0] ? fact : null);
  for (const fact of shown.slice(slots.length)) {
    const free = shown.findIndex((own, i) => i < slots.length && !own);
    if (fact?.[1] && free >= 0) shown[free] = fact;
  }
  for (const [i, slot] of slots.entries()) {
    const [text, code] = shown[i] ?? ['', null];
    if (slot.textContent !== text) slot.textContent = text;
    if (code) slot.setAttribute('data-reason', code); else slot.removeAttribute?.('data-reason');
  }
}
export const empty = (code, action = '', tier = DETAIL, mark = '') =>
  `<div class="empty-state" data-reason="${escape(codeText(code))}"${styleAt(tier, '', 'gap:0')}>${mark}<span${styleAt(tier, '', `${ROW};${ONE_LINE}`)}>${escape(reasonText(code))}</span>${action}</div>`;
export const EMPTY_MARKS = Object.freeze({ projects: 'Layers', outputs: 'ArrowUpRight' });
const iconMarkup = shape => shape ? `<svg class="icon" aria-hidden="true" viewBox="0 0 24 24">${shape.map(([tag, attrs]) =>
  `<${tag} ${Object.entries(attrs).map(([k, v]) => `${k}="${escape(v)}"`).join(' ')}></${tag}>`).join('')}</svg>` : '';
export const objectMembers = availability => availability?.kind === 'Known'
  && availability.flow.item.kind === 'Object' ? availability.flow.item.fields : [];
export const bytesText = bytes => bytes == null ? '—' : bytes >= 1024 ? (bytes / 1024).toFixed(1) + ' KiB' : bytes + ' B';

export function formatReading(recorded, { fixed = false, label = '' } = {}) {
  const value = typeof recorded?.value === 'bigint' && Object.keys(recorded).length === 1 ? recorded.value : recorded;
  const full = typeof value === 'bigint' || typeof value === 'number' || typeof value === 'string'
    ? String(value) : null;
  if (full === null || !/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(full)) return null;
  let text;
  if (/^[+-]?\d+$/.test(full)) {
    const integer = BigInt(full);
    text = fixed && integer >= -9007199254740991n && integer <= 9007199254740991n ? `${full}.0` : full;
  } else {
    const numeric = Number(full);
    if (!Number.isFinite(numeric) || Math.abs(numeric) > Number.MAX_SAFE_INTEGER
      || numeric === 0 && /[1-9]/.test(full.split(/e/i)[0])) text = full;
    else {
      text = numeric.toFixed(1);
      if (numeric !== 0 && Number(text) === 0) text = numeric.toPrecision(2);
      else if (!fixed) text = text.replace(/\.0$/, '');
    }
  }
  return { full, text, title: [full, label].filter(Boolean).join(' · ') };
}

const durationUnits = [['h', 3600000], ['min', 60000], ['s', 1000], ['ms', 1]];
const recordedDurationUnit = durationUnits.at(-1)[0];
export function formatDuration(recorded) {
  const reading = formatReading(recorded);
  if (!reading) return null;
  const ms = Number(reading.full), magnitude = Math.abs(ms), title = `${reading.full} ${recordedDurationUnit}`;
  const [unit, size] = durationUnits.find(([, size]) => Math.round(magnitude / size * 100) >= 100) ?? durationUnits.at(-1);
  const printed = (Math.round(magnitude / size * 100) / 100).toFixed(2).replace(/\.?0+$/, '');
  const text = `${ms < 0 ? '-' : ''}${printed} ${unit}`;
  return { full: reading.full, text, title, detail: `${text} (${title})` };
}
export const DURATION_UNITS = Object.freeze([['ms', 1n], ['s', 1000n], ['min', 60000n]]);
export const durationUnitName = name => `${name}:unit`;
export function durationShown(text) {
  const typed = String(text ?? '').trim();
  if (!/^\d+$/.test(typed) || BigInt(typed) === 0n) return { unit: 'ms', text: typed };
  const ms = BigInt(typed), [unit, size] = DURATION_UNITS.findLast(([, size]) => ms % size === 0n);
  return { unit, text: String(ms / size) };
}
export function durationMs(text, unit = 'ms') {
  const typed = String(text ?? '').trim(), size = DURATION_UNITS.find(([name]) => name === unit)?.[1];
  if (unit === 'ms' || typed === '') return typed;
  return size !== undefined && /^\d+$/.test(typed) ? String(BigInt(typed) * size) : null;
}
export const durationUnitSelect = (name, unit, label) => `<select class="config-unit" name="${escape(name)}" data-duration-unit aria-label="${escape(label)} unit">`
  + DURATION_UNITS.map(([u]) => `<option value="${u}"${u === unit ? ' selected' : ''}>${u}</option>`).join('') + '</select>';

export function formatTime(recorded, spell, describe) {
  const reading = formatReading(recorded);
  if (!reading || !/^\d+$/.test(reading.full)) return null;
  const seconds = Number(reading.full) / 1000, ms = `${reading.full} ms`;
  const text = typeof spell === 'function' ? spell(seconds) : `${seconds.toFixed(3)} s`;
  return { full: reading.full, text, title: [ms, typeof describe === 'function' ? describe(seconds) : null].filter(Boolean).join(' · '),
    detail: `${text} (${ms})` };
}

export function formatRate(counted, code = null) {
  const count = formatReading(counted?.count);
  if (code || !count || !counted?.whole) {
    code ??= 'DENSITY_UNREAD';
    return { text: '—', title: reasonText(code), code };
  }
  return { ...count, title: `${count.full} ${count.full === '1' ? 'arrival' : 'arrivals'} recorded in the last ${RATE_SECONDS} s of recorded time`, code: null };
}

export function draw(canvas, values, paint) {
  const ctx = canvas.getContext('2d'), w = canvas.width, h = canvas.height,
    max = Math.max(4, ...values.filter(v => v != null)) * 1.15;
  ctx.clearRect(0, 0, w, h);
  ctx.strokeStyle = paint?.grid || '#dbe3d2';
  ctx.lineWidth = 1;
  for (const y of [h - 9, h * 0.5, 10]) {
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(w, y);
    ctx.stroke();
  }
  ctx.beginPath();
  let connected = false;
  values.forEach((v, i) => {
    if (v == null) { connected = false; return; }
    const x = (i * w) / (values.length - 1), y = h - 9 - (v / max) * (h - 18);
    if (connected) ctx.lineTo(x, y);
    else ctx.moveTo(x, y);
    connected = true;
  });
  ctx.lineJoin = 'round';
  ctx.strokeStyle = paint?.emissionHalo;
  ctx.lineWidth = 8;
  ctx.stroke();
  ctx.strokeStyle = paint?.emissionCore;
  ctx.lineWidth = 2.4;
  ctx.stroke();
}

const refusal = (code, detail) => Object.assign(new Error(code), { code, ...detail });

export const actorConfig = node => node?.declaration?.config ?? node?.config;
export const choiceConfig = node => node?.meantConfig ?? actorConfig(node);
const valueAtPath = (config, path) => {
  let value = config;
  for (const key of path) value = value?.[key];
  return value;
};
const matchesDefault = (rule, actorType, config) => typeof rule === 'string' ? rule === actorType
  : rule.actorType === actorType && rule.config.every(condition => {
    const value = valueAtPath(config, condition.path);
    return (!Object.hasOwn(condition, 'present') || (value !== undefined) === condition.present)
      && (!Object.hasOwn(condition, 'equals') || value === condition.equals);
  });
const eligible = (entry, type, config) => !entry.when || entry.when.some(rule => matchesDefault(rule, type, config));
const readsActor = (entry, node) => node.viewKind?.kind === entry.kind
  || Boolean(entry.when && eligible(entry, node.type, choiceConfig(node)));
export function viewRegistry(descriptors, surfaceRows = () => []) {
  const entries = new Map();
  for (const descriptor of descriptors) {
    if (entries.has(descriptor.kind)) throw refusal('VIEW_KIND_DUPLICATE', { kind: descriptor.kind });
    entries.set(descriptor.kind, Object.freeze({ ...descriptor, defaultFor: Object.freeze([...(descriptor.defaultFor ?? [])]),
      render: (node, own, tier = DETAIL, accepts = true) => tier !== DETAIL && descriptor.glance
        ? glanceHTML(descriptor.glance, node, tier) : descriptor.render(node, own, tier, accepts),
      input: (node, ctx) => ({ viewConfig: recordValue(node.viewConfig), ...descriptor.input?.(node, ctx) }),
      reads: descriptor.reads && Object.freeze([...descriptor.reads]),
      traits: Object.freeze({ ...(descriptor.traits ?? {}) }) }));
  }
  const registry = {
    has: kind => typeof kind === 'string' && entries.has(kind),
    of: kind => entries.get(kind) ?? entries.get('basic'),
    accepts: (kind, type, config) => entries.has(kind) && eligible(entries.get(kind), type, config),
    defaultFor(actorType, config) {
      for (const [kind, entry] of entries) if (eligible(entry, actorType, config) && entry.defaultFor.some(rule => matchesDefault(rule, actorType, config))) return { kind, code: null };
      return undefined;
    },
    readsLeftOut: (declared, actorType, config) => [...entries.values()].filter(entry => !declared || entry.kind === declared)
      .some(entry => [...(entry.when ?? []), ...(declared ? [] : entry.defaultFor)]
        .some(rule => typeof rule !== 'string' && rule.actorType === actorType
          && rule.config.some(condition => valueAtPath(config, condition.path) === undefined))),
    kinds: () => [...entries.keys()],
    all: () => [...entries.values()],
    choices(type, declared, shown, node) {
      const config = choiceConfig(node);
      return [...entries.values()].filter(entry => eligible(entry, type, config) && (entry.kind === shown || entry.defaultFor.some(rule => matchesDefault(rule, type, config))
        || entry.reads?.every(key => declared?.includes(key))
        || node?.out?.some(([, flow]) => flow?.kind === 'Available' && entry.acceptsOutput?.(flow.flow.shape))))
        .map(entry => entry.kind);
    },
    page(graph, page, only) {
      if (!page) return graph;
      return observeActors(graph, node => {
        let patch;
        for (const entry of entries.values()) {
          if (!entry.page || !readsActor(entry, node)) continue;
          const facts = entry.page(node, page);
          if (facts) {
            patch = { ...patch, ...facts };
            node = { ...node, ...facts };
          }
        }
        return patch;
      }, only);
    },
    async read(session, graph, page, lens, wireRows) {
      for (const entry of entries.values())
        if (entry.read) graph = await entry.read(session, graph, page, node => readsActor(entry, node), lens);
      const answers = await registry.inlets(session, graph, page, undefined, wireRows);
      return observeActors(graph, node => answers.get(node.id));
    },
    async inlets(session, graph, page, batch, wireRows) {
      const nodes = observedNodes(graph, batch?.touched), columns = batch?.columns ?? actorColumns(page);
      const rows = new Map();
      const surfacePage = batch && graph.exportMounts?.length
        ? { ...page, items: nodes.flatMap(node => columns.get(node.id) ?? []) } : page;
      const surface = batch ? { ...graph, nodes, journalPage: surfacePage } : graph;
      for (const [id, requested] of surfaceRows(surface, surfacePage, registry))
        rows.set(id, [...(rows.get(id) ?? []), ...requested]);
      return readInlets(session, nodes, node => {
        const column = { ...page, items: columns.get(node.id) ?? [] };
        const canvas = registry.of(node.viewKind?.kind)?.inlets?.(node, column), surface = rows.get(node.id);
        return canvas || surface ? [...(canvas ?? []), ...(surface ?? [])] : undefined;
      }, batch?.columns, wireRows);
    },
    rows: () => Math.max(0, ...[...entries.values()].map(entry => entry.rows ?? 0)),
    viewOf: (declared, actorType, config) => viewOf(declared, actorType, registry, config),
  };
  return Object.freeze(registry);
}

export const viewOf = (declared, actorType, registry, config) =>
  declared ? (registry.accepts(declared, actorType, config) ? { kind: declared, code: null }
    : { kind: 'basic', code: registry.has(declared) ? 'VIEW_ACTOR_TYPE_UNREGISTERED' : 'VIEW_KIND_UNREGISTERED' })
    : registry.defaultFor(actorType, config) ?? { kind: 'basic', code: 'VIEW_ACTOR_TYPE_UNREGISTERED' };

export function renderView(views, n, own = {}, selected = n.viewKind, tier = DETAIL, accepts = true) {
  const { kind, code } = selected;
  const body = views.of(kind).render(n, own, tier, accepts);
  return `<div class="node-viewer" data-viewer="${escape(kind)}"${code ? ` data-reason="${escape(code)}"` : ''}>${body}${code ? `<div class="viewer-message">${escape(reasonText(code))}</div>` : ''}</div>`;
}

