import { address } from './edit.mjs';
import { GAP, GRID, footprint } from './layout.mjs';
import { place } from './placement.mjs';
import { captionBoxes, chipBox, chipRoom, stepRoom } from './card-size.mjs';
import { readQueryCatalog } from './session.mjs';
import { actorCreateInputSlotFromValue, sameValue } from '@circular/protocol';
import { slotFromAnswer } from './config-fields.mjs';
import { DEFAULT_EDGE_ATTRS } from '@circular/protocol/declaration';
import { valueText } from './value-text.mjs';
import { formatDuration } from './view-registry.mjs';
import { deliveryWords, wireWords } from './record-words.mjs';

export function chipPlaces(inlet, steps, placed, cards, room) {
  if (!inlet || steps === 0) return [];
  const front = Math.min(inlet.x, ...(inlet.card ? captionBoxes(inlet.card) : []).filter(box => box.side === 'in').map(box => box.x));
  const step = Math.ceil(stepRoom(room) / GRID) * GRID;
  const asked = Array.from({ length: steps }, (_, i) => chipBox({
    x: front - GAP / 2 - step / 2 - (steps - 1 - i) * step, y: inlet.y }, room));
  const at = place(asked, [...cards.map(n => footprint(n)), ...placed.map(at => chipBox(at, room))])
    .map(p => ({ x: p.x + room.w / 2, y: p.y + room.h / 2 }));
  placed.push(...at);
  return at;
}

export function placedChips({ nodes, edges, notes = [] }, metrics) {
  const placed = [], room = chipRoom(metrics);
  return edges.map(edge => {
    if (!edge.combinators?.length) return edge;
    const card = nodes.find(n => n.id === edge.to), inlet = card?.in.find(p => p[0] === edge.in);
    const at = chipPlaces(inlet && { x: card.x, y: card.y + inlet[2], card }, edge.combinators.length, placed, [...nodes, ...notes], room);
    return { ...edge, combinators: edge.combinators.map((c, i) => ({ ...c, ...at[i] })) };
  });
}

export function changeCombinator(edge, index, direction) {
  const preprocess = [...(edge.attributes.preprocess ?? [])];
  if (!Number.isInteger(index) || index < 0 || index >= preprocess.length) return null;
  if (direction === null) preprocess.splice(index, 1);
  else {
    if (direction !== -1 && direction !== 1) return null;
    const next = index + direction;
    if (next < 0 || next >= preprocess.length) return null;
    [preprocess[index], preprocess[next]] = [preprocess[next], preprocess[index]];
  }
  return {kind:'UpsertEdge', edge:address(edge.address),
    declaration:{...edge.address, attrs:{...edge.attributes, preprocess}}};
}

export function changeStep(edge, index, kind, config, kinds) {
  const preprocess = [...(edge.attributes.preprocess ?? [])];
  const refuse = code => { throw Object.assign(new Error(code), { code }); };
  if (index === null) {
    if (!kinds.includes(kind)) refuse('EDGE_PREPROCESS_STEP');
    preprocess.push({ kind, config });
  } else if (preprocess[index]?.kind === kind) preprocess[index] = { kind, config };
  else refuse('EDIT_UNAVAILABLE');
  return {kind:'UpsertEdge', edge:address(edge.address),
    declaration:{...edge.address, attrs:{...edge.attributes, preprocess}}};
}

export async function readPreprocess(session) {
  return Promise.all((await readQueryCatalog(session)).anchor.preprocess.map(async ({ kind, slots, draft }) =>
    ({ kind, draft, slots: await Promise.all(slots.map(slot => slotFromAnswer(actorCreateInputSlotFromValue(slot)))) })));
}
export const deliveryName = delivery => typeof delivery === 'string' ? delivery : delivery.mode + delivery.onFull;
export const stepText = step => Object.values(step.config ?? {}).map(value => valueText(value).text).join(' · ');
export function inletSettings({ delay, policy }) {
  const said = [];
  if (!sameValue(delay, DEFAULT_EDGE_ATTRS.delay)) {
    const ms = delay.num * 1000n, whole = ms % delay.den === 0n;
    const shown = formatDuration(whole ? ms / delay.den : Number(ms) / Number(delay.den));
    said.push({ text: wireWords.delay(shown.text), title: wireWords.delay(whole ? shown.title : `${delay.num}/${delay.den} s`) });
  }
  if (!sameValue(policy, DEFAULT_EDGE_ATTRS.policy)) {
    const name = deliveryName(policy.delivery), word = Object.hasOwn(deliveryWords, name) ? deliveryWords[name] : name;
    said.push({ text: word, title: word });
    if (policy.capacity !== undefined) said.push({ text: wireWords.capacity(policy.capacity), title: wireWords.capacity(policy.capacity) });
  }
  return said.length ? said : null;
}
