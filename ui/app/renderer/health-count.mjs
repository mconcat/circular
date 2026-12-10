import { healthState, lifeLabel, NOT_STANDING, EMPTY, INSIDE_FAILED } from './reasons.mjs';
import { identity } from './query.mjs';
import { runPause } from './scene.mjs';
import { containerCardinality } from './catalog.mjs';

const under = (scope, root) => root.length <= scope.length
  && root.every((segment, n) => identity(segment) === identity(scope[n]));
export const structural = node => containerCardinality(node.registration) === 'one';

export function healthSet(graph, root = []) {
  const counts = { alive: 0, dead: 0, [NOT_STANDING]: 0, unobserved: 0 };
  const members = new Set();
  if (root === null) return null;
  for (const node of graph?.nodes ?? []) {
    if (structural(node) || !under(node.address.scope, root) || members.has(node.id)) continue;
    members.add(node.id);
    counts[healthState(node.health?.state)]++;
  }
  return { counts, members };
}

export const countsText = (counts, word = state => state) =>
  ['alive', 'dead', ...[NOT_STANDING, 'unobserved'].filter(state => counts[state])]
    .map(state => `${word(state)} ${counts[state]}`).join(' · ');
const setState = counts => !Object.values(counts).some(Boolean) ? EMPTY
  : counts.dead ? 'dead' : counts[NOT_STANDING] ? NOT_STANDING : counts.unobserved ? 'unobserved' : 'alive';
export function healthReading(set, page, code) {
  const held = set && page ? set.counts : null, last = held ? setState(held) : null;
  const pause = code == null ? runPause(page) : null;
  return { state: code != null ? 'unobserved' : page?.anchor?.storage != null ? NOT_STANDING : pause ? 'paused' : last ?? 'unobserved', held, last, pause };
}
const scopeSet = (graph, node) => {
  const scope = identity([...node.address.scope, { name: node.address.local }]);
  return healthSet(graph, graph.scopes.find(s => s.id === scope)?.address ?? null);
};
export function containerHealth(graph, node) {
  if (!structural(node)) return undefined;
  return healthReading(scopeSet(graph, node), graph.healthPage, null).last ?? 'unobserved';
}
export function insideContainer(container, scope) {
  const base = container.address.scope, segment = scope[base.length];
  return segment && (segment.name ?? segment.of) === container.address.local && under(scope, base);
}

export function containerInside(graph, node) {
  if (!containerCardinality(node.registration)) return;
  const children = graph.nodes.filter(child => !structural(child) && insideContainer(node, child.address.scope));
  const failures = children.filter(child => healthState(child.health?.state) === 'dead');
  const requests = (graph.approvals ?? []).filter(row => row.state === 'requested' && row.emitter && insideContainer(node, row.emitter.scope));
  const last = containerHealth(graph, node);
  return { failures, requests, state: last === 'dead' ? INSIDE_FAILED : last };
}
export const heldText = ({ held, last }) => !held ? null : last === EMPTY ? lifeLabel(EMPTY) : countsText(held, lifeLabel);
export const lastObservation = seen => `last observation ${seen ?? 'unrecorded'}`;
export const lastObservedText = (reading, seen) => !reading.held ? null : `${lastObservation(seen)} · ${heldText(reading)}`;
