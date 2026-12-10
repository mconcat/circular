import { joinCell } from '../../renderer/join-cell.mjs';
const NEAR = 96, INSET = 16;

export function flyToWindow(canvas, n) {
  if (canvas.nodes.get(n.id) !== n) return;
  canvas.flyCam(n.x, n.y, canvas.clampZ(Math.min(1.25, Math.min(canvas.W / (n.w * 1.25), canvas.H / (n.h * 1.45)))));
  canvas.use('window').setFocus(n, { keys: false });
}

export default function install(canvas) {
  const layer = canvas.el('div', 'float-marks');
  const marks = new Map();
  function edge(n, W, H) {
    const cx = n.g.x - W / 2, cy = n.g.y - H / 2;
    const t = Math.min((W / 2 - INSET) / Math.abs(cx || 1e-9), (H / 2 - INSET) / Math.abs(cy || 1e-9));
    return { x: W / 2 + cx * t, y: H / 2 + cy * t };
  }
  function sign(kind, tone, keys) {
    if (keys) return canvas.el('span', tone === 'hum' ? 'hmw' : '', '▍');
    return kind === 'failed' || kind === 'innerFailed' ? canvas.el('span', 'blk', '▢') : canvas.el('span', 'hm', '◷');
  }
  function fill(mark, items) {
    const many = items.length > 1, parts = [];
    if (many) parts.push(canvas.el('span', 'cnt', String(items.length)));
    for (const { n, plate, keys } of items) {
      const one = canvas.el('span', 'mk');
      one.append(sign(plate.kind, plate.tone, keys));
      if (!many) one.append(canvas.el('b', '', n.name || n.id), canvas.el('em', plate.tone === 'hum' ? 'hmw' : keys ? '' : plate.call === 1 ? 'blk' : '', plate.mark ?? plate.word));
      parts.push(one);
    }
    if (many) parts.push(canvas.el('span', '', items.map(({ n }) => n.name || n.id).join(' · ')));
    mark.replaceChildren(...parts);
  }
  function fly(n) {
    canvas.call('settle');
    if (canvas.nodes.get(n.id) !== n) return;
    flyToWindow(canvas, n);
    canvas.use('sheet')?.toggle(n.id);
  }
  function placeMarks({ reserve }) {
    const plateOf = canvas.use('window')?.plate, W = canvas.W, H = canvas.H;
    const called = [], owned = canvas.owner();
    if (plateOf) for (const n of canvas.nodes.values()) {
      if (!n.off || !n.g) continue;
      const plate = plateOf(n);
      const keys = owned.kind !== 'canvas' && owned.element === n.el;
      if (plate.call != null || keys) called.push({ n, plate, keys });
    }
    called.sort((a, b) => (a.plate.call ?? 2) - (b.plate.call ?? 2));
    const groups = [];
    for (const item of called) {
      const at = edge(item.n, W, H), group = groups.find(held => Math.hypot(held.at.x - at.x, held.at.y - at.y) < NEAR);
      if (group) group.items.push(item);
      else groups.push({ at, items: [item] });
    }
    const seen = new Set();
    for (const { at, items } of groups) {
      const key = items.map(({ n }) => n.id).join('+');
      seen.add(key);
      let mark = marks.get(key);
      if (!mark) {
        mark = canvas.el('div', 'mark');
        mark.said = joinCell();
        mark.addEventListener('pointerdown', event => event.stopPropagation());
        mark.addEventListener('dblclick', event => event.stopPropagation());
        canvas.pressable(mark, { act: () => { if (mark.top) fly(mark.top); } });
        layer.append(mark);
        marks.set(key, mark);
      }
      mark.top = items[0].n;
      const said = items.map(({ n, plate, keys }) => [n.name, plate.kind, plate.word, plate.mark, plate.tone, keys]);
      if (mark.said.join(said)) fill(mark, items);
      const w = mark.offsetWidth || 80, h = mark.offsetHeight || 20;
      const cx = Math.max(w / 2 + 3, Math.min(W - w / 2 - 3, at.x));
      const cy = Math.max(h / 2 + 3, Math.min(H - h / 2 - 20, at.y));
      mark.style.left = `${cx}px`;
      mark.style.top = `${cy}px`;
      reserve({ x: cx - w / 2, y: cy - h / 2, w, h });
    }
    for (const [key, mark] of marks) if (!seen.has(key)) { mark.remove(); marks.delete(key); }
  }
  canvas.provide('attention', { fly });
  canvas.part('attention', {
    init() { canvas.stage.append(layer); },
    measurePlacement(add) { add(0.5, placeMarks); },
  });
}
