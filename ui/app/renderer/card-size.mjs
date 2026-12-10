import { DETAIL, TIERS, wordSegments } from './tier.mjs';
import { MARGIN } from './placement.mjs';
import { TRACK } from './layout.mjs';

export const noteSize = (declared) => ({ width: Number(declared?.w ?? 230), height: Number(declared?.h ?? 120),
  min: { width: 80, height: 60 } });
export const WIRE_PADDING = Object.freeze({ x: 12, y: 14 });

const BODY_WIDTH = 244;
const MIN_WIDTH = 180;

function linesIn(segments, room) {
  let lines = 1, used = 0;
  for (const { glyphs, width, hang } of segments) {
    if (used > 0 && used + width > room) { lines++; used = 0; }
    if (used + width <= room) used += width;
    else for (const advance of glyphs) {
      if (used > 0 && used + advance > room) { lines++; used = 0; }
      used += advance;
    }
    used += hang;
  }
  return lines;
}
const segmentsOf = (text, advance, segments = wordSegments) => segments(text).map(segment => {
  const glyphs = [...segment.trimEnd()].map(advance);
  return { glyphs, width: glyphs.reduce((sum, width) => sum + width, 0), hang: advance(segment) - advance(segment.trimEnd()) };
});
const textLines = (text, advance, room) => text.split('\n').reduce((lines, part) => lines + linesIn(segmentsOf(part, advance), room), 0);

export function size(spec, card, metrics, declared) {
  const { config } = card;
  const count = Math.max(card.in?.length ?? 0, card.out?.length ?? 0);
  const { head, rise } = captionRise(metrics);
  const first = Math.ceil(head + rise), step = Math.ceil(TRACK / 2 + Math.max(TRACK / 2, rise));
  const bottom = Math.max(TRACK / 2, metrics.inset + metrics.portFoot, spec.traits?.portsAtFoot ? 39 : 0);
  const foot = count ? first + (count - 1) * step + bottom : 0;
  const w = Math.ceil(spec.size.width ?? BODY_WIDTH);
  const textBody = config?.[spec.size.words], words = typeof textBody === 'string' && textBody.length ? metrics.words(spec.kind) : undefined;
  let h = spec.size.height;
  if (words && !declared) {
    const room = (w - 2 * metrics.inset) - (words.chrome - 2 * metrics.inset);
    h = Math.max(h, metrics.line + metrics.head('reduced') + words.frame + (textLines(textBody, words.advance, room) - 1) * words.line + 2 * metrics.inset);
  }
  const box = { width: Number(declared?.w ?? w), height: Number(declared?.h ?? Math.ceil(Math.max(h, foot))),
    min: { width: MIN_WIDTH, height: Math.ceil(Math.max(spec.size.min, foot)) }, captions: [], left: 0, right: 0 };
  for (const side of ['in', 'out']) box[side] = (card[side] ?? []).map((row, i, rows) => {
    const [id, flow, , label = id, caption = label] = row;
    const slot = declared?.[side]?.[i]?.[2] ?? (spec.traits?.portsAtFoot
      ? box.height - bottom - (rows.length - 1 - i) * step : first + i * step);
    const y = slot + metrics.inset, room = captionRoom(metrics, side, caption);
    if (room) {
      box.captions.push({ side, ...room, x: (side === 'in' ? 0 : box.width) + room.x, y: y + room.y });
      const edge = side === 'in' ? 'left' : 'right';
      box[edge] = Math.max(box[edge], side === 'in' ? -room.x : room.x + room.w);
    }
    return [id, flow, y, label, caption, ...row.slice(5)];
  });
  return box;
}

export function drawnBox(card, at = card) {
  const x = Number(at.x) - (card.left ?? 0), y = Number(at.y);
  return { x, y, w: Number(card.width) + (card.left ?? 0) + (card.right ?? 0), h: Number(card.height) + (card.below ?? 0) };
}

export function fitFrame(cards, boxes, room, pad, most) {
  const all = [...cards.map(card => drawnBox(card)), ...boxes.map(b => ({ x: b.x, y: b.y, w: b.width, h: b.height }))];
  const left = Math.min(...all.map(b => b.x)), top = Math.min(...all.map(b => b.y));
  const width = Math.max(...all.map(b => b.x + b.w)) - left + pad.right,
    height = Math.max(...all.map(b => b.y + b.h)) - top + pad.bottom;
  const zoom = Math.min(most, width > 0 ? room.width / width : Infinity, height > 0 ? room.height / height : Infinity);
  return { zoom, left: left * zoom, top: top * zoom, width: width * zoom, height: height * zoom };
}

const NO_CHIP = Object.freeze({ w: 0, h: 0, face: { x: 0, y: 0, w: 0, h: 0 }, edit: { x: 0, y: 0 } });
export const UNMEASURED = Object.freeze({ line: 0, head: () => 0, chip: () => NO_CHIP,
  port: () => null, caption: () => 0, inset: 0, portFoot: 0, words: () => undefined });

export function chipRoom(metrics) {
  const room = { w: 0, h: 0 };
  for (const tier of TIERS) {
    const { w, h } = metrics.chip(tier);
    room.w = Math.max(room.w, w);
    room.h = Math.max(room.h, h);
  }
  return room;
}
export const stepRoom = room => room.w + MARGIN;
export const chipBox = (at, room) => ({ x: at.x - room.w / 2, y: at.y - room.h / 2, w: room.w, h: room.h });
export function chipGeometry(metrics) {
  const { face, edit } = metrics.chip(DETAIL);
  return { face, edit };
}

const plane = flow => !flow?.flow ? null : flow.flow.kind === 'Signal' ? 'signal' : 'event';
export function portCaption([id, flow, , label]) {
  const name = label ?? id;
  return name === plane(flow) ? '' : name;
}

export function captionRoom(metrics, side, caption) {
  if (!caption) return null;
  let room = null;
  for (const tier of TIERS) {
    const at = metrics.port(tier);
    if (!at) continue;
    const w = Math.min(at.frame + metrics.caption(caption), at.max), edge = at[side];
    const box = { x: side === 'in' ? edge.edge - w : edge.edge, y: edge.top, w, h: edge.h };
    room = room === null ? box : union(room, box);
  }
  return room;
}
const union = (a, b) => {
  const x = Math.min(a.x, b.x), y = Math.min(a.y, b.y);
  return { x, y, w: Math.max(a.x + a.w, b.x + b.w) - x, h: Math.max(a.y + a.h, b.y + b.h) - y };
};

export const captionBoxes = (card, at = card) => (card.captions ?? []).map(b => ({ ...b, x: at.x + b.x, y: at.y + b.y }));

function captionRise(metrics) {
  let head = 0, rise = 0;
  for (const tier of TIERS) {
    const at = metrics.port(tier);
    if (!at) continue;
    head = Math.max(head, at.head);
    rise = Math.max(rise, -at.in.top, -at.out.top);
  }
  return { head, rise };
}
