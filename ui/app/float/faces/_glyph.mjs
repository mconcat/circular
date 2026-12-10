import { viewRecords, latestRow } from '../../renderer/arrivals.mjs';
import { formatReading } from '../../renderer/view-registry.mjs';

const BLOOM = 420, KICK = 200, TONGUE = 520;

export const arrivalIndex = node => latestRow(viewRecords(node, 'arrivals'))?.index ?? null;
export const seqText = index => `#${formatReading(index)?.text ?? String(index)}`;

const placeTip = (n, kit) => (w, h) => {
  const g = n.g;
  let x = g.x + g.hw + 12, y = g.y - g.hh - 6 - h;
  if (x + w > kit.W - 6) x = g.x - g.hw - 12 - w;
  if (y < 30) y = g.y + g.hh + 26;
  return { x, y };
};
const scale = n => n.cs || (n.g ? n.g.s : 1);
const boxes = new WeakMap();

export function glyph({ D, R, css, shape, body, sub, lines, reason = () => null, markData, leave }) {
  function bloom(n, role, kit) {
    if (kit.reduce || !n.kq) return;
    const s = scale(n), b = n.kq.bloom;
    b.setAttribute('stroke', kit.color(role));
    b.setAttribute('stroke-width', (1.6 / s).toFixed(2));
    b.animate([{ r: `${R + 2 / s}px`, opacity: .55 }, { r: `${R + 10 / s}px`, opacity: 0 }], { duration: BLOOM, easing: 'linear' });
  }
  function kick(n, an, kit) {
    if (kit.reduce || !n.kq) return;
    const k = 1.8 / scale(n), dx = Math.cos(an) * k, dy = Math.sin(an) * k;
    n.kq.mv.animate([{ transform: 'translate(0px,0px)' }, { transform: `translate(${dx.toFixed(2)}px,${dy.toFixed(2)}px)`, easing: 'ease-in' },
      { transform: 'translate(0px,0px)' }], { duration: KICK, easing: 'ease-out' });
  }
  function tongue(n, an, role, kit) {
    if (!n.kq || n.kq.lod === 'dot' || n.kq.lod === 'c') return;
    const s = scale(n), tg = n.kq.tg, p = n.kq.tongue;
    const d = length => `path("M ${(R * .5).toFixed(2)} ${(-3.2 / s).toFixed(2)} L ${(R + length / s).toFixed(2)} 0 L ${(R * .5).toFixed(2)} ${(3.2 / s).toFixed(2)} Z")`;
    tg.setAttribute('transform', `rotate(${(an * 180 / Math.PI).toFixed(1)})`);
    p.setAttribute('fill', kit.color(role));
    const frames = kit.reduce ? [{ d: d(9), opacity: 1 }, { d: d(9), opacity: 1, offset: .99 }, { d: d(9), opacity: 0 }]
      : [{ d: d(9), opacity: 1 }, { d: d(2), opacity: 1, offset: .98 }, { d: d(2), opacity: 0 }];
    p.animate(frames, { duration: TONGUE, easing: 'linear' });
  }
  function mark(n) {
    markData?.(n.kq.svg, n.data);
    const code = reason(n.data);
    if (code) {
      n.kq.svg.dataset.reason = code;
      n.kq.svg.setAttribute('title', lines(n));
    } else {
      delete n.kq.svg.dataset.reason;
      n.kq.svg.removeAttribute('title');
    }
    n.sub = sub(n.name || n.id, n.data, n.kq?.seq ?? n.data.seq);
  }
  return {
    css,
    round: true,
    size: () => ({ w: D, h: D }),
    crop: false,
    init(kit) {
      if (boxes.has(kit.marks)) return;
      const box = kit.el('div', 'fbk-tip');
      box.style.display = 'none';
      kit.marks.append(box);
      boxes.set(kit.marks, box);
    },
    build(n, kit) {
      kit.mat(n, 'glyph');
      const h = D / 2;
      n.face.innerHTML = `<svg class="gl ${shape}" viewBox="${-h} ${-h} ${D} ${D}" width="100%" height="100%"><g class="mv"><circle class="bloom" r="${R}" fill="none" stroke="none"/><g class="tg"><path class="tongue"/></g>${body(h)}<circle class="dot" r="${R}"/></g></svg>`;
      const q = selector => n.face.querySelector(selector);
      n.kq = { svg: q('svg'), mv: q('.mv'), bloom: q('.bloom'), tg: q('.tg'), tongue: q('.tongue'), dot: q('.dot'), lod: '', seq: n.data.seq };
      mark(n);
      const signal = kit.signal(n), box = boxes.get(kit.marks);
      for (const element of [n.el, n.plate]) {
        element.addEventListener('pointerenter', () => kit.tip(n, () => lines(n), placeTip(n, kit), null, { box }), { signal });
        element.addEventListener('pointerleave', () => kit.tipOff(box, n), { signal });
      }
    },
    update(n, what, kit) {
      if (what !== 'data' || !n.kq) return;
      n.kq.seq = n.data.seq;
      mark(n);
      kit.plate(n);
    },
    draw(n) {
      const G = n.kq, g = n.g;
      if (!G || !g) return;
      const s = scale(n), px = D * s, lod = px < 7 ? 'dot' : px < 10 ? 'c' : px < 14 ? 'b' : 'a';
      if (lod !== G.lod) { G.lod = lod; G.svg.setAttribute('class', `gl ${shape} lod-${lod}`); }
      if (lod === 'dot') G.dot.setAttribute('r', (Math.max(2, px * R / D) / s).toFixed(2));
    },
    landed(n, row, e, role, kit) {
      bloom(n, role, kit);
      if (e.q) kick(n, e.q.ang(1), kit);
      if (!n.kq) return;
      if (typeof row?.index === 'bigint') n.kq.seq = row.index;
      mark(n);
      kit.plate(n);
    },
    sent(n, e, role, kit) {
      if (!e.q) return;
      if (leave === 'bloom') bloom(n, role, kit);
      else tongue(n, e.q.ang(0), role, kit);
    },
    sub,
  };
}
