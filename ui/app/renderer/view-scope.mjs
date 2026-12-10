import { reasonText, NOT_STANDING } from './reasons.mjs';
import { identity } from './query.mjs';
import { healthSet } from './health-count.mjs';
import { escape, kicker, formatReading, formAt, places, readingAt, empty } from './view-registry.mjs';
import { DETAIL, NAMES } from './tier.mjs';
import { containerCardinality } from './catalog.mjs';
import scopeFace from '../float/faces/scope.mjs';

const summaryOf = (graph, address) => {
  const {counts, members} = healthSet(graph, address);
  return {count:members.size, attention:counts.dead + counts[NOT_STANDING], unobserved:counts.unobserved};
};
export function scopeSummaries(graph) {
  return new Map(graph.scopes.map(scope => [scope.id, summaryOf(graph, scope.address)]));
}

const childScope = (node, graph) => {
  const child = identity([...node.address.scope, { name: node.address.local }]);
  return graph.scopes.find(scope => scope.id === child);
};
export function scopeInput(node, { graph }) {
  const scope = childScope(node, graph);
  return { scopeSummary: scope ? summaryOf(graph, scope.address) : { count: null, attention: null, unobserved: null },
    scopeBoundary: { code: node.portsUnavailableReason,
      ports: ['in', 'out'].flatMap(side => (node[side] ?? []).map(([id, , , label]) =>
        ({ direction: side === 'in' ? 'input' : 'output', label: label ?? id }))) } };
}

export function scopeFaceData(node, { graph }) {
  const scope = childScope(node, graph), count = node.scopeSummary?.count ?? null, boundary = node.scopeBoundary;
  const labels = direction => boundary.code ? [] : boundary.ports.filter(port => port.direction === direction).map(port => port.label);
  return { count, countLabel: node.viewConfig?.count_label, code: count === null ? 'READ_UNAVAILABLE' : null,
    containers: scope ? graph.nodes.filter(held => held.scope === scope.id && containerCardinality(held.registration) === 'one').length : 0,
    ins: labels('input'), outs: labels('output'), boundaryCode: boundary.code ?? (boundary.ports.length ? null : 'BOUNDARY_PORTS_UNDECLARED'),
    address: scope && count !== null ? scope.address : null, sub: '' };
}

const label = reasonText;
const countTitle = (count, words) => count == null ? label('READ_UNAVAILABLE') : [formatReading(count).full, words].filter(Boolean).join(' ');
const attentionText = (summary, words) => summary?.attention == null ? label('unobserved')
  : [words, summary.attention ? `${formatReading(summary.attention).text} need attention`
    : summary.unobserved ? null : 'no issues observed',
    summary.unobserved ? `${label('unobserved')} ${formatReading(summary.unobserved).text}` : null].filter(Boolean).join(' · ');

function boundaryMarkup(boundary) {
  const code = boundary?.code ?? (boundary ? null : 'READ_UNAVAILABLE');
  if (code) return `<p class="scope-boundary" data-reason="${escape(code)}" style="margin:0">${escape(reasonText(code))}</p>`;
  if (!boundary.ports.length) return empty('BOUNDARY_PORTS_UNDECLARED');
  return `<ul class="scope-boundary" aria-label="Boundary ports" style="list-style:none;margin:0;padding:0">${boundary.ports.map(port =>
    `<li style="display:flex;align-items:baseline;gap:8px;padding:2px 0"><span aria-hidden="true">•</span><span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;color:var(--ink)">${escape(port.label)}</span><small>${port.direction}</small></li>`).join('')}</ul>`;
}

export function updateScopeView(element, node) {
  const summary = node.scopeSummary;
  const count = element?.querySelector('.scope-summary strong');
  const attention = element?.querySelector('.scope-summary span');
  if (count) {
    count.textContent = formatReading(summary?.count)?.text ?? '—';
    count.setAttribute('aria-disabled', String(summary?.count == null));
    count.title = countTitle(summary?.count, node.viewConfig?.count_label);
    if (summary?.count == null) count.setAttribute('data-reason', 'READ_UNAVAILABLE'); else count.removeAttribute?.('data-reason');
  }
  if (attention) {
    attention.textContent = attentionText(summary, node.viewConfig?.count_label);
    attention.setAttribute('aria-disabled', String(summary?.attention == null));
    attention.title = summary?.attention == null || summary.unobserved ? label('unobserved') : '';
    if (summary?.attention == null || summary.unobserved) attention.setAttribute('data-reason', 'unobserved'); else attention.removeAttribute?.('data-reason');
  }
}

export default {
  kind: 'scope',
  render: (n, own, tier, accepts = true) => {
    const s = n.scopeSummary, line = readingAt(tier, true), words = n.viewConfig?.count_label;
    const summary = `<div class="scope-summary${formAt(tier)}"${line.block}><strong${s?.count == null ? ' data-reason="READ_UNAVAILABLE"' : ''}${line.value} title="${escape(countTitle(s?.count, words))}">${escape(formatReading(s?.count)?.text ?? '—')}</strong><span${s?.attention == null || s.unobserved ? ' data-reason="unobserved"' : ''}${line.label}>${escape(attentionText(s, words))}</span></div>`;
    const boundary = `<div class="scope-description" style="margin:0;display:flex;flex-direction:column;gap:8px;pointer-events:auto">${boundaryMarkup(n.scopeBoundary)}</div>`;
    const enter = face => `<button class="scope-enter" data-enter="${escape(n.scope ?? '')}"${n.scope ? '' : ` disabled data-reason="READ_UNAVAILABLE" title="${escape(label('READ_UNAVAILABLE'))}"`}${face}<span>↗</span></button>`;
    return tier === DETAIL ? kicker(n.viewConfig?.heading) + summary + boundary + enter('>Enter scope ')
      : (accepts ? places(summary + enter(' style="align-self:flex-start" aria-label="Enter scope">')) : summary) + (tier === NAMES ? '' : boundary);
  },
  defaultFor: ['pipeline_actor'],
  traits: { inlineSettings: false },
  size: { height: 250, min: 220 },
  input: scopeInput,
  update: updateScopeView,
  floating: { face: scopeFace, data: scopeFaceData },
};
