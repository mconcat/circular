import { faceWords, runWords } from './record-words.mjs';
import instancesFace from '../float/faces/instances.mjs';
import { scopeIdentityValue } from '@circular/protocol/establishment';
import { identity, domId } from './query.mjs';
import { healthSet, healthReading, countsText } from './health-count.mjs';
import { codeText, reasonText, lifeLabel, runningLabel, readFailureCode } from './reasons.mjs';
import { escape, kicker, formatReading, formatDuration, formAt, places, readingAt } from './view-registry.mjs';
import { DETAIL } from './tier.mjs';
import { decodeInstanceTransitions, projectActiveInstanceFacts } from '@circular/protocol';
import { readInstanceTransitions } from './session.mjs';

const containerOf = address => scopeIdentityValue([...address.scope, { name: address.local }]);

export async function readInstances(session, limit, lens) {
  try {
    const page = await readInstanceTransitions(session, limit, lens);
    const rows = decodeInstanceTransitions(page.items);
    const containers = new Map(rows.filter(row => row.container).map(row => [identity(row.container), row.container]));
    const tables = new Map();
    const minted = new Map(rows.filter(row => row.kind === 'Minted')
      .map(row => [identity([row.container, row.key]), row]));
    for (const [id, container] of containers)
      tables.set(id, projectActiveInstanceFacts(page.anchor, page.items, container).rows
        .map(row => minted.get(identity([container, row.key]))));
    return { rows, tables, diagnostic: null };
  } catch (error) {
    return { rows: [], tables: new Map(), diagnostic: readFailureCode(error) };
  }
}

export function instanceFacts(address, instances) {
  if (!instances || instances.diagnostic) return { code: instances?.diagnostic ?? 'READ_UNAVAILABLE' };
  const container = identity(containerOf(address)), base = scopeIdentityValue(address.scope);
  const current = instances.tables.get(container) ?? [];
  const history = instances.rows.filter(row => row.container && identity(row.container) === container);
  const retired = history.filter(row => row.kind === 'Retired').length;
  const phases = new Map();
  for (const row of instances.rows) {
    if (row.container && identity(row.container) === container) phases.delete(identity(row.key));
    if (!row.phase) continue;
    const segment = row.actor.scope[base.length];
    if (segment?.[0] !== 2n || segment[1] !== address.local || identity(row.actor.scope.slice(0, base.length)) !== identity(base)) continue;
    const held = phases.get(identity(segment[2]));
    if (!held || row.generation >= held.generation) phases.set(identity(segment[2]), row);
  }
  return { current: current.map(({ key }) => ({ id: identity(key), key: String(key), phase: phases.get(identity(key))?.phase ?? null,
    address: [...address.scope, { of: address.local, key }],
    scope: domId(identity([...address.scope, { of: address.local, key }])) })), retired,
    history: history.map(row => ({ id: identity(row.key), key: String(row.key), kind: row.kind })) };
}

export function instancesInput(node, { instances, graph }) {
  const view = instanceFacts(node.address, instances);
  if (graph && view.current?.length) {
    const counts = { alive: 0, dead: 0, not_standing: 0, unobserved: 0 };
    for (const cell of view.current) {
      cell.code = instances.cells?.get(identity(cell.address))?.code;
      const set = healthSet(graph, cell.address);
      const state = healthReading(set, graph.healthPage, graph.healthDiagnostic ?? cell.code).state;
      const asks = graph.approvals?.some(row => row.state === 'requested' && row.emitter && set.members.has(identity(row.emitter)));
      if (state === 'dead') Object.assign(cell, { state: 'Failed', tone: 'block' });
      else if (asks) Object.assign(cell, { state: runWords.waitingApproval, tone: 'hum' });
      else {
        cell.state = state === 'alive' ? runningLabel : state === 'paused' ? runWords.pause : lifeLabel(state);
        cell.tone = state === 'unobserved' ? 'faint' : '';
      }
      for (const [state, count] of Object.entries(set.counts)) counts[state] += count;
    }
    view.healthCode = graph.healthDiagnostic ?? view.current.find(cell => cell.code)?.code;
    view.health = view.healthCode ? reasonText(codeText(view.healthCode)) : countsText(counts, lifeLabel);
  }
  return { instancesView: view };
}
export function instancesFaceData(node, { graph, instances }) {
  const view = node.instancesView, code = readCode(view), scopes = new Set(graph.scopes.map(scope => scope.id));
  const capacity = formatReading(node.declaration?.config?.capacity), ttl = formatDuration(node.declaration?.config?.ttl);
  const countLabel = node.viewConfig?.count_label, retired = code ? [] : view.history.filter(row => row.kind === 'Retired');
  const cells = code ? [] : view.current.map(cell => {
    const blocked = cell.code ? codeText(cell.code) : scopes.has(identity(cell.address)) ? null : 'INSTANCE_SCOPE_UNAVAILABLE';
    const phase = cell.phase ? `INSTANCE_PHASE_${cell.phase}` : 'INSTANCE_PHASE_UNOBSERVED';
    return { id: cell.id, key: cell.key, address: cell.address, phase, code: blocked,
      state: blocked ? reasonText(blocked) : cell.state, tone: blocked ? 'faint' : cell.tone };
  });
  const count = code ? null : cells.length;
  const counted = [count ?? '—', countLabel].filter(part => part !== undefined && part !== null).join(' ');
  const retiredText = code ? null : faceWords.retiredCells(view.retired);
  const sheetRows = cells.map(cell => cell.code
    ? { k: cell.key, v: cell.state, code: cell.code, mono: true, tone: cell.tone }
    : { jump: { name: cell.key, note: cell.state, tone: cell.tone, address: cell.address, title: reasonText(cell.phase) } });
  if (retired.length) sheetRows.push({ t: 'Retired' }, ...retired.map(row => ({ v: row.key, mono: true, tone: 'faint' })));
  return { countLabel, capacity: capacity?.full, ttl: ttl?.text, retiredKeys: retired.map(row => row.id),
    code: code ? codeText(code) : null, count, retiredText, cells, sheetRows,
    sheetHeading: { text: [counted, retiredText].filter(Boolean).join(' · '), code: code ? codeText(code) : null },
    prototype: instances ? [...node.address.scope, { name: node.address.local }] : null, sub: '' };
}
export function instancesLine(view) {
  if (readCode(view)) return reasonText(readCode(view));
  return [`${formatReading(view.retired).text} retired`, view.health && `Cell actors: ${view.health}`].filter(Boolean).join(' · ');
}
const readCode = view => view?.code ?? (view?.current ? null : 'READ_UNAVAILABLE');
const countReading = view => readCode(view) ? null : formatReading(view.current.length);
const currentTitle = (view, label) => readCode(view) ? reasonText(readCode(view))
  : [countReading(view).full, label].filter(Boolean).join(' ');
const reasonAttribute = code => code ? ` data-reason="${escape(codeText(code))}"` : '';

const write = (element, text) => { if (element && element.textContent !== text) element.textContent = text; };
const titled = (element, text) => { if (element && element.title !== text) element.title = text; };
const attributed = (element, code) => {
  if (code) element?.setAttribute('data-reason', codeText(code));
  else element?.removeAttribute('data-reason');
};

export function updateInstancesView(card, node) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="instances"]');
  if (!viewer) return;
  const view = node?.instancesView;
  const count = viewer.querySelector('[data-instances-current]');
  write(count, countReading(view)?.text ?? '—');
  titled(count, currentTitle(view, node.viewConfig?.count_label));
  attributed(count, readCode(view));
  const status = viewer.querySelector('[data-instances-status]');
  write(status, instancesLine(view));
  titled(status, instancesLine(view));
  attributed(status, readCode(view) ?? view.healthCode);
}

export default {
  kind: 'instances',
  render: (n, own, tier, accepts = true) => {
    const view = n.instancesView, line = readingAt(tier, true), label = n.viewConfig?.count_label;
    const summary = `<div class="instance-summary${formAt(tier)}"${line.block}><strong data-instances-current${reasonAttribute(readCode(view))}${line.value} title="${escape(currentTitle(view, label))}">${escape(countReading(view)?.text ?? '—')}</strong>${label ? `<span${line.label}>${escape(label)}</span>` : ''}</div>`;
    const show = face => `<button class="viewer-action" data-show-instances="${escape(n.id)}"${face}</button>`;
    return tier === DETAIL
      ? kicker(n.viewConfig?.heading) + summary + `<div class="viewer-message" data-instances-status${reasonAttribute(readCode(view) ?? view?.healthCode)} title="${escape(instancesLine(view))}">${escape(instancesLine(view))}</div>` + show('>View instances ↗')
      : accepts ? places(summary + show(' style="align-self:flex-start" aria-label="View instances">↗')) : summary;
  },
  defaultFor: ['replicator'],
  size: { height: 248, min: 174 },
  input: instancesInput,
  update: updateInstancesView,
  floating: { face: instancesFace, data: instancesFaceData },
};
