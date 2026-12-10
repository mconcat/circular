import { formatReading } from '../../renderer/view-registry.mjs';
import { valueText, rowTone } from '../../renderer/value-text.mjs';
import { runWords, passedWords } from '../../renderer/record-words.mjs';
import { deadLetterReasonParts, detailText } from '../../renderer/reasons.mjs';
import { inletWords, markReason } from '../faces/_kit.mjs';
import { domId } from '../../renderer/query.mjs';
import { sameReading, joinCell } from '../../renderer/join-cell.mjs';

const K = {
  wMin: 1, sigW: 1.3, startGap: 4, side: 5, ctlMin: 46, ctlMax: 200,
  swBack: 34, swFront: 14, swAmp: 2.7, glowR: 13,
  headL: 9, headW: 4, headBack: 2.6, barOut: 1.4,
  barRest: 6.5, barHot: 9, barWRest: 2, barWHot: 2.6, hotMs: 420,
  recordLead: 220, stampMs: 950, stampRise: 7, stampHold: 560, glyphGap: 4,
  coreR: 3.2, coreMin: 1.6, stampZ: .3,
  bandH: 9, screenBandH: 20,
  chipZ: .3, chipH: 15, chipEnd: 58, txt: .9,
  stepGap: 4, markL: 7, markGap: 4,
};
const STEPS_AT = 'end';
const NP = 40;
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const easeQ = u => u < .5 ? 2 * u * u : 1 - Math.pow(-2 * u + 2, 2) / 2;
const easeC = u => 1 - Math.pow(1 - u, 3);
const reading = row => formatReading(row.index)?.text ?? String(row.index);
const textRole = value => value.startsWith('k-') ? `kt-${value.slice(2)}` : value;

const isRound = n => n.el.dataset.material === 'glyph';
const bandH = material => material === 'glyph' ? 0 : material === 'screen' ? K.screenBandH : K.bandH;
const screenRect = (n, g, canvas) => ({ x0: g.x - g.hw, x1: g.x + g.hw, y0: g.y - g.hh, y1: g.y + g.hh + canvas.bandPx(n) });
function exitPt(n, g, rect, ox, oy, dx, dy, gap) {
  if (isRound(n)) {
    const r = g.hw + gap, fx = ox - g.x, fy = oy - g.y, b = fx * dx + fy * dy, c = fx * fx + fy * fy - r * r;
    const t = -b + Math.sqrt(Math.max(0, b * b - c)), x = ox + dx * t, y = oy + dy * t;
    const length = Math.hypot(x - g.x, y - g.y) || 1, nx = (x - g.x) / length, ny = (y - g.y) / length;
    return { x, y, nx, ny, sd: Math.abs(nx) > Math.abs(ny) ? (nx > 0 ? 1 : 3) : (ny > 0 ? 2 : 0), round: true };
  }
  const x0 = rect.x0 - gap, x1 = rect.x1 + gap, y0 = rect.y0 - gap, y1 = rect.y1 + gap;
  let tx = 1e9, ty = 1e9;
  if (dx > 1e-6) tx = (x1 - ox) / dx;
  else if (dx < -1e-6) tx = (x0 - ox) / dx;
  if (dy > 1e-6) ty = (y1 - oy) / dy;
  else if (dy < -1e-6) ty = (y0 - oy) / dy;
  const t = Math.max(0, Math.min(tx, ty));
  return tx < ty
    ? { x: ox + dx * t, y: oy + dy * t, nx: Math.sign(dx) || 1, ny: 0, sd: dx > 0 ? 1 : 3 }
    : { x: ox + dx * t, y: oy + dy * t, nx: 0, ny: Math.sign(dy) || 1, sd: dy > 0 ? 2 : 0 };
}
function tangent(end, g, ux, uy) {
  let rx = end.x - g.x, ry = end.y - g.y;
  const radial = Math.hypot(rx, ry) || 1;
  rx /= radial;
  ry /= radial;
  let tx = end.nx * .55 + rx * .45, ty = end.ny * .55 + ry * .45;
  let length = Math.hypot(tx, ty) || 1;
  tx /= length;
  ty /= length;
  const dot = tx * ux + ty * uy;
  if (dot < .3) {
    tx += ux * (.7 - dot);
    ty += uy * (.7 - dot);
    length = Math.hypot(tx, ty) || 1;
    tx /= length;
    ty /= length;
  }
  return [tx, ty];
}
function sampled(start, end, c1x, c1y, c2x, c2y) {
  const x = new Float32Array(NP + 1), y = new Float32Array(NP + 1), cl = new Float32Array(NP + 1);
  for (let i = 0; i <= NP; i++) {
    const t = i / NP, u = 1 - t;
    x[i] = u * u * u * start.x + 3 * u * u * t * c1x + 3 * u * t * t * c2x + t * t * t * end.x;
    y[i] = u * u * u * start.y + 3 * u * u * t * c1y + 3 * u * t * t * c2y + t * t * t * end.y;
    cl[i] = i ? cl[i - 1] + Math.hypot(x[i] - x[i - 1], y[i] - y[i - 1]) : 0;
  }
  const q = { x, y, cl, len: cl[NP] || 1, start, end,
    p0: { x: start.x, y: start.y }, p1: { x: end.x, y: end.y }, c: { x: x[NP >> 1], y: y[NP >> 1] } };
  q.at = t => at(q, t * q.len);
  q.ang = t => { const p = at(q, t * q.len); return Math.atan2(p.ty, p.tx); };
  return q;
}
function loopPath(ga, canvas, lane) {
  const gz = clamp(canvas.cam.z, .5, 1), kz = Math.max(.35, canvas.cam.z), reach = K.ctlMin * kz * (1 + lane);
  const inset = Math.min(K.ctlMin * kz / 2, ga.hw, ga.hh);
  const start = { x: ga.x + ga.hw + K.startGap * gz, y: ga.y - ga.hh + inset, nx: 1, ny: 0, sd: 1 };
  const end = { x: ga.x + ga.hw - inset, y: ga.y - ga.hh, nx: 0, ny: -1, sd: 0 };
  return sampled(start, end, start.x + reach, start.y, end.x, end.y - reach);
}
function wirePath(e, a, b, ga, gb, canvas, lane = 0) {
  if (a === b) return loopPath(ga, canvas, lane);
  const gz = clamp(canvas.cam.z, .5, 1), kz = Math.max(.35, canvas.cam.z);
  let ux = gb.x - ga.x, uy = gb.y - ga.y;
  const distance = Math.hypot(ux, uy) || 1;
  ux /= distance;
  uy /= distance;
  const rx = -uy, ry = ux;
  const side = K.side * gz * (1 + 2 * lane);
  const sa = Math.min(side, ga.hw * .6, ga.hh * .6);
  const sb = Math.min(side, gb.hw * .6, gb.hh * .6);
  const ra = screenRect(a, ga, canvas), rb = screenRect(b, gb, canvas);
  const start = exitPt(a, ga, ra, ga.x + rx * sa, ga.y + ry * sa, ux, uy, (isRound(a) ? K.glyphGap : K.startGap) * gz);
  const end = exitPt(b, gb, rb, gb.x + rx * sb, gb.y + ry * sb, -ux, -uy, (isRound(b) ? K.glyphGap : 0) * gz);
  const d = Math.hypot(end.x - start.x, end.y - start.y) || 1;
  const length = Math.min(d * .62, clamp(d * .45, K.ctlMin * kz, K.ctlMax * kz));
  const ta = tangent(start, ga, ux, uy), tb = tangent(end, gb, -ux, -uy);
  const c1x = start.x + ta[0] * length, c1y = start.y + ta[1] * length;
  const c2x = end.x + tb[0] * length, c2y = end.y + tb[1] * length;
  return sampled(start, end, c1x, c1y, c2x, c2y);
}
function at(path, s) {
  s = clamp(s, 0, path.len);
  let lo = 0, hi = NP;
  while (hi - lo > 1) {
    const middle = (lo + hi) >> 1;
    if (path.cl[middle] <= s) lo = middle;
    else hi = middle;
  }
  const segment = path.cl[hi] - path.cl[lo] || 1;
  const t = (s - path.cl[lo]) / segment;
  const dx = path.x[hi] - path.x[lo], dy = path.y[hi] - path.y[lo], length = Math.hypot(dx, dy) || 1;
  return { x: path.x[lo] + dx * t, y: path.y[lo] + dy * t, tx: dx / length, ty: dy / length };
}
function line(ctx, path, s0, s1) {
  s0 = Math.max(0, s0);
  s1 = Math.min(path.len, s1);
  ctx.beginPath();
  if (s1 <= s0) return;
  const a = at(path, s0);
  ctx.moveTo(a.x, a.y);
  for (let i = 1; i < NP; i++) if (path.cl[i] > s0 && path.cl[i] < s1) ctx.lineTo(path.x[i], path.y[i]);
  const b = at(path, s1);
  ctx.lineTo(b.x, b.y);
}

export default function install(canvas) {
  const bands = new WeakMap();
  const pending = new WeakMap();
  const stamps = [];
  const heads = new WeakMap();
  const path = e => e.q?.x ? e.q : null;
  function tint(n, row, wire) {
    if (wire?.plane === 'signal') return 'k-sig';
    const role = canvas.tone(rowTone(n.node, row));
    return role ? `k-${role}` : 'ink2';
  }
  let lanes = null;
  function lane(e) {
    if (!lanes) {
      lanes = new Map();
      const pairs = new Map();
      for (const wire of canvas.edges.values()) {
        const pair = `${wire.from}\n${wire.to}`;
        if (!pairs.has(pair)) pairs.set(pair, []);
        pairs.get(pair).push(wire.id);
      }
      for (const ids of pairs.values()) ids.sort().forEach((id, i) => lanes.set(id, i));
    }
    return lanes.get(e.id) ?? 0;
  }

  function band(n, why) {
    let b = bands.get(n);
    if (!b) {
      b = { ticks: new Map(), tk: canvas.el('div', 'wb-tk'), cnt: canvas.el('span', 'wb-n'), end: canvas.el('span', 'wb-end') };
      n.band.classList.add('wb');
      n.band.replaceChildren(b.tk, b.cnt, b.end);
      bands.set(n, b);
    }
    n.band.style.display = isRound(n) ? 'none' : '';
    n.bandH = bandH(n.el.dataset.material);
    n.el.style.setProperty('--band-h', `${n.bandH}px`);
    const waiting = pending.get(n);
    const visible = n.rows.filter(row => !waiting?.has(row.index));
    const indices = new Set(visible.map(row => row.index));
    for (const [index, tick] of b.ticks) {
      if (indices.has(index)) continue;
      tick.remove();
      b.ticks.delete(index);
    }
    const into = new Map();
    for (const inlet of n.actor.incoming?.values() ?? []) {
      const edge = canvas.edges.get(domId(inlet.id));
      if (edge && !into.has(edge.in)) into.set(edge.in, edge);
    }
    let next = b.tk.firstElementChild;
    for (const row of visible) {
      let tick = b.ticks.get(row.index);
      if (!tick) {
        tick = canvas.el('i', !canvas.reduce && (why === 'records' || why === 'landed') ? 'n' : '');
        tick.dataset.index = String(row.index);
        b.ticks.set(row.index, tick);
      }
      const wire = into.get(row.port);
      tick.style.background = canvas.color(tint(n, row, wire));
      tick.title = [row.port, row.body_unreadable ? detailText(row.body_unreadable) : valueText(row.body).text].filter(Boolean).join(' · ');
      if (tick !== next) b.tk.insertBefore(tick, next);
      next = tick.nextElementSibling;
    }
    const latest = visible.at(-1);
    b.cnt.textContent = latest ? `#${reading(latest)}` : '';
    const ending = canvas.linkStatus.arrivals;
    b.end.textContent = ending?.text ?? '';
    b.end.title = ending?.whole ?? ending?.text ?? '';
    if (ending) b.end.dataset.reason = ending.code;
    else delete b.end.dataset.reason;
  }
  function clearPending(passage) {
    const rows = pending.get(passage.n);
    if (rows?.get(passage.row.index) === passage) {
      rows.delete(passage.row.index);
      if (!rows.size) pending.delete(passage.n);
      canvas.band(passage.n, 'landed');
      canvas.emit('onRecorded', passage.n, passage.row);
    }
  }
  function transit(e, pair) {
    const n = canvas.nodes.get(e.to);
    let rows = pending.get(n);
    if (!rows) { rows = new Map(); pending.set(n, rows); }
    const passage = { e, n, pair, row: pair.row, role: tint(n, pair.row, e), t: 0, landed: null };
    rows.set(pair.row.index, passage);
    e.fly.push(passage);
    canvas.band(n, 'transit');
    canvas.emit('onSent', e, passage.role);
  }
  function advanceDrawing() {
    for (const e of canvas.edges.values()) {
      if (!e.q) continue;
      if (e.dropped && e.fly.length) canvas.redraw();
      for (let i = e.fly.length - 1; i >= 0; i--) {
        const passage = e.fly[i];
        passage.t += canvas.dt * .42 / Math.max(90, e.q.len);
        if (passage.t < 1) continue;
        e.fly.splice(i, 1);
        passage.t = 1;
        passage.landed = canvas.t;
        stamps.push(passage);
        heads.set(e, { at: canvas.t, role: passage.role });
        canvas.emit('onLanded', passage.n, passage.row, e, passage.role);
      }
    }
    for (const stamp of stamps) {
      if (canvas.t - stamp.landed >= K.recordLead) clearPending(stamp);
    }
  }
  const lit = e => !!canvas.use('hands')?.lit(e);
  function drawWire(e, q, ctx) {
    const p = path(e);
    if (!p) return;
    const zs = canvas.zs(), zw = Math.max(.7, zs), act = lit(e);
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    line(ctx, p, 0, p.len - K.headL * zs * .6);
    ctx.lineWidth = (e.plane === 'signal' ? K.sigW : K.wMin) * zw;
    ctx.strokeStyle = e.plane === 'signal'
      ? canvas.color('k-sig', (canvas.theme() === 'dark' ? .1 : .12) + (act ? .15 : 0))
      : canvas.color('wire', clamp(canvas.num('wire-a') + (act ? .3 : 0), 0, 1));
    const windows = canvas.use('window');
    if (windows?.isGhost(canvas.nodes.get(e.from)) || windows?.isGhost(canvas.nodes.get(e.to))) ctx.setLineDash([1, 3]);
    ctx.stroke();
    ctx.setLineDash([]);
  }
  function drawWireEnd(e, q, ctx) {
    const p = path(e);
    if (!p) return;
    const zs = canvas.zs(), end = p.end, tip = at(p, p.len), act = lit(e);
    const dx = tip.tx, dy = tip.ty;
    const tx = end.x - dx * K.headBack * zs, ty = end.y - dy * K.headBack * zs;
    const bx = end.x - dx * K.headL * zs, by = end.y - dy * K.headL * zs, hw = K.headW * zs;
    ctx.fillStyle = e.plane === 'signal' ? canvas.color('k-sig', act ? .6 : .4) : canvas.color('ink', act ? 1 : .82);
    ctx.beginPath();
    ctx.moveTo(tx, ty);
    ctx.lineTo(bx - dy * hw, by + dx * hw);
    ctx.lineTo(bx + dy * hw, by - dx * hw);
    ctx.closePath();
    ctx.fill();
    wall(ctx, p, null, act);
    if (canvas.cam.z <= K.chipZ) {
      if (groups.has(e)) marks(e, p, ctx);
    } else if (e.deadChip) chip(e, p, ctx, act);
  }
  function wall(ctx, p, head, act) {
    const zs = canvas.zs(), end = p.end;
    const angle = end.round ? Math.atan2(end.nx, -end.ny) : end.sd % 2 === 0 ? 0 : Math.PI / 2;
    const half = (head ? K.barHot : K.barRest) * zs;
    const cx = end.x + end.nx * K.barOut * zs, cy = end.y + end.ny * K.barOut * zs;
    const ux = Math.cos(angle), uy = Math.sin(angle);
    ctx.lineCap = 'butt';
    ctx.strokeStyle = head ? canvas.color(head.role) : canvas.color('ink', act ? 1 : .82);
    ctx.lineWidth = Math.max(1, (head ? K.barWHot : K.barWRest) * zs);
    ctx.beginPath();
    ctx.moveTo(cx - ux * half, cy - uy * half);
    ctx.lineTo(cx + ux * half, cy + uy * half);
    ctx.stroke();
  }
  function drawHot(ctx) {
    for (const e of canvas.edges.values()) {
      const head = heads.get(e);
      if (!head) continue;
      const age = canvas.t - head.at;
      if (age >= K.hotMs) { heads.delete(e); continue; }
      const p = age >= 0 && !canvas.reduce && e.q && path(e);
      if (!p) continue;
      ctx.save();
      wall(ctx, p, head, lit(e));
      ctx.restore();
    }
  }
  const droppedText = e => runWords.dropped(e.dropped.count, deadLetterReasonParts(e.dropped.reason).head);
  function deadWidth(text, ctx) {
    const zs = canvas.zs();
    ctx.font = canvas.font('term', { scale: zs * K.txt });
    return Math.ceil(ctx.measureText(text).width) + 12 * zs;
  }
  function chip(e, p, ctx, act) {
    const zs = canvas.zs(), { text, w, rect, s: along } = e.deadChip;
    const box = [rect.x, rect.y, w, rect.h];
    ctx.font = canvas.font('term', { scale: zs * K.txt });
    const busy = e.fly.find(passage => Math.abs(passage.t * p.len - along) < w / 2 + 2);
    const away = !!canvas.linkStatus.observation;
    ctx.fillStyle = canvas.color('panel');
    ctx.fillRect(...box);
    ctx.strokeStyle = away ? canvas.color('ink', .42) : busy ? canvas.color(busy.role) : act ? canvas.color('ink') : canvas.color('ink', .45);
    ctx.lineWidth = busy && !away ? 1.6 : 1;
    if (away) ctx.setLineDash([1, 3]);
    ctx.strokeRect(...box);
    ctx.setLineDash([]);
    ctx.fillStyle = canvas.color('ink2');
    ctx.textAlign = 'center';
    ctx.fillText(text, box[0] + box[2] / 2, box[1] + 10 * zs);
    ctx.textAlign = 'left';
  }
  const layer = canvas.el('div', 'wsteps');
  const groups = new Map();
  let far = null, away = null;
  const says = e => e.steps?.length > 0 || !!e.settings;
  const chipsOf = g => g.mark ? [...g.els, g.mark] : g.els;
  function drop(e) {
    for (const el of chipsOf(groups.get(e) ?? { els: [] })) el.remove();
    if (groups.delete(e)) canvas.relayout();
  }
  function measure(g) {
    for (const el of g.els) el.classList.remove('short');
    g.w = g.els.map(el => el.offsetWidth);
    for (const el of g.els) el.classList.add('short');
    g.ws = g.els.map(el => el.offsetWidth);
    for (const el of g.els) el.classList.toggle('short', !!g.short);
    if (g.mark) g.mw = g.mark.offsetWidth;
  }
  function build(e) {
    drop(e);
    const g = { steps: e.steps, settings: e.settings, verdict: joinCell(null), els: [], mark: null, mw: 0, w: [], zs: null, from: null, aim: null, at: [], judgedSpot: null, busy: null, lit: null };
    e.steps.forEach((step, i) => {
      const el = canvas.el('div', 'wstep');
      el.dataset.wire = e.id;
      el.dataset.step = String(i);
      el.append(canvas.el('b', '', step.kind));
      if (step.text) el.append(canvas.el('span', '', step.text));
      el.title = [step.kind, step.text].filter(Boolean).join(' ');
      canvas.pressable(el, { name: el.title });
      g.els.push(el);
    });
    for (const part of e.settings ?? []) {
      const el = canvas.el('div', 'wstep wset', part.text);
      el.dataset.wire = e.id;
      el.title = part.title;
      g.els.push(el);
    }
    layer.append(...g.els);
    measure(g);
    groups.set(e, g);
    canvas.relayout();
    return g;
  }
  function judge(e, g) {
    if (!g.verdict.join(e.judged)) return;
    const { code, step, held } = e.judged ?? {};
    const reading = e.judged && inletWords(e.judged);
    const index = step == null ? -1 : Number(step.index);
    g.els.slice(0, e.steps.length).forEach((el, i) => {
      const title = el.getAttribute('aria-label');
      el.classList.toggle('failed', i === index && !held);
      if (i === index) {
        el.dataset.reason = reading.code;
        const label = [step.kind, e.steps[i].text].filter(Boolean).join(' ');
        el.title = `${label}\n${reading.whole}`;
      } else {
        delete el.dataset.reason;
        el.title = title;
      }
    });
    if (!e.judged || !held && index >= 0 && index < e.steps.length) {
      if (g.mark) {
        g.mark.remove();
        g.mark = null;
        g.judgedSpot = null;
        canvas.relayout();
      }
      return;
    }
    if (!g.mark) {
      g.mark = canvas.el('div', 'wstep wjudged');
      g.mark.dataset.wire = e.id;
      g.mark.hidden = !!g.hidden;
      g.mark.classList.toggle('lit', !!g.lit);
      layer.append(g.mark);
      canvas.relayout();
    }
    g.mark.textContent = reading.head;
    g.mark.classList.toggle('failed', !passedWords[code]);
    markReason(g.mark, reading);
    const width = g.mark.offsetWidth;
    if (width !== g.mw) canvas.relayout();
    g.mw = width;
  }
  function group(e) {
    let g = groups.get(e);
    if (!says(e)) { if (g) drop(e); return null; }
    if (g && (g.steps !== e.steps || g.settings !== e.settings)) {
      if (sameReading(g.steps, e.steps) && sameReading(g.settings, e.settings)) {
        g.steps = e.steps;
        g.settings = e.settings;
      } else g = null;
    }
    g ??= build(e);
    judge(e, g);
    return g;
  }
  const span = (aim, w, h) => Math.abs(aim.tx) * w + Math.abs(aim.ty) * h;
  function lay(g, p, layout) {
    const zs = canvas.zs();
    g.zs = zs;
    const h = K.chipH * zs, gap = K.stepGap * zs, end = Math.max(0, p.len - K.chipEnd * zs), aim = g.aim = at(p, STEPS_AT === 'mid' ? p.len / 2 : end);
    const along = w => span(aim, w * zs, h);
    const length = widths => widths.reduce((sum, w) => sum + along(w), 0) + gap * (widths.length - 1);
    const room = STEPS_AT === 'mid' ? p.len : end, short = length(g.w) > room;
    if (short !== !!g.short) { g.short = short; for (const el of g.els) el.classList.toggle('short', short); }
    const widths = short ? g.ws : g.w;
    let n = 0, total = -gap;
    while (n < widths.length && total + gap + along(widths[n]) <= p.len) total += gap + along(widths[n++]);
    let s = STEPS_AT === 'mid' ? (p.len - total) / 2 : end - total;
    if (s < 0) s = (p.len - total) / 2;
    g.from = n < widths.length ? 0 : s;
    g.at = widths.map((w, i) => {
      if (i >= n) return { s: Infinity, x: 0, y: 0, w: w * zs, h };
      const middle = s + along(w) / 2, point = at(p, middle);
      s += along(w) + gap;
      return { s: middle, x: point.x, y: point.y, w: w * zs, h };
    });
    g.centre = n ? g.at.slice(0, n) : [{ ...at(p, p.len / 2), w: 0 }];
    g.at.slice(0, n).forEach((spot, i) => placeChip(layout, spot, h, g.lifted?.i === i && g.lifted.point));
    across(g, g.at.slice(n), g.centre, h, gap, layout, n);
    g.at.forEach((spot, i) => { g.els[i].style.transform = shift(spot.rect, zs); });
  }
  const shift = (rect, zs) => `translate(${rect.x}px,${rect.y}px) scale(${zs})`;
  function ahead(g, p, dead, layout) {
    const zs = canvas.zs(), h = K.chipH * zs, gap = K.stepGap * zs;
    const mark = g?.mark ? { w: g.mw * zs } : null;
    const stand = (chip, s) => { const point = at(p, s); Object.assign(chip, { s, x: point.x, y: point.y }); };
    if (!g) {
      if (dead) {
        const end = p.len - K.chipEnd * zs;
        stand(dead, Math.max(p.len * .5, end - span(at(p, end), dead.w, h) / 2));
        placeChip(layout, dead, h);
      }
      return mark;
    }
    const train = [mark, dead].filter(Boolean);
    let room = g.from - gap, i = train.length;
    for (; i > 0; i--) {
      const chip = train[i - 1], l = span(g.aim, chip.w, h);
      if (room < l) break;
      stand(chip, room - l / 2);
      placeChip(layout, chip, h);
      room -= l + gap;
    }
    if (i > 0) across(g, train.slice(0, i).reverse(), [...g.at, ...train.slice(i)], h, gap, layout);
    return mark;
  }
  function placeChip(layout, spot, h, lifted) {
    const { x, y } = lifted || spot, w = spot.w;
    const origin = { x: x - w / 2, y: y - h / 2 };
    const onScreen = x >= 0 && x <= canvas.W && y >= 0 && y <= canvas.H;
    const rect = lifted ? { ...origin, w, h } : layout.choose([origin], w, h, { inset: onScreen ? 0 : undefined });
    if (lifted || rect.x !== origin.x || rect.y !== origin.y) spot.s = Infinity;
    Object.assign(spot, { x: rect.x + w / 2, y: rect.y + h / 2, h, rect });
    layout.reserve(rect);
  }
  function across(g, row, on, h, gap, layout, first) {
    const wide = Math.abs(g.aim.tx) >= Math.abs(g.aim.ty);
    const low = Math.min(...g.centre.map(c => wide ? c.x - c.w / 2 : c.y - h / 2));
    const high = Math.max(...g.centre.map(c => wide ? c.x + c.w / 2 : c.y + h / 2));
    const mid = (low + high) / 2;
    let edge = Math.min(...(on.length ? on : g.centre).map(c => wide ? c.y - h / 2 : c.x - c.w / 2));
    row.forEach((chip, i) => {
      chip.s = Infinity;
      chip.x = wide ? mid : edge - gap - chip.w / 2;
      chip.y = wide ? edge - gap - h / 2 : mid;
      placeChip(layout, chip, h, first != null && g.lifted?.i === first + i && g.lifted.point);
      edge = wide ? chip.rect.y : chip.rect.x;
    });
  }
  function stepAt(e, i) {
    const g = groups.get(e), steps = e.steps?.length ?? 0, zs = canvas.zs(), h = K.chipH * zs;
    if (!e.q) return null;
    if (far && steps) return { ...markPoint(e.q, steps, i, zs), w: 0, h };
    if (g?.at[i] && i < steps) return g.at[i];
    const last = g?.at[steps - 1];
    if (last) return { x: last.x + last.w / 2 + K.stepGap * zs + h, y: last.y, w: 0, h };
    const point = at(e.q, Math.max(0, e.q.len - K.chipEnd * zs));
    return { x: point.x, y: point.y, w: 0, h };
  }
  function lift(e, i, point) {
    const g = groups.get(e);
    if (!g?.els[i]) return;
    g.els[i].classList.toggle('moving', !!point);
    g.lifted = point && { i, point };
    canvas.relayout();
  }
  function rims(e, g, p, act) {
    const els = chipsOf(g), spots = g.mark ? [...g.at, g.judgedSpot] : g.at;
    let busy = null;
    for (const passage of e.fly) {
      const i = spots.findIndex(c => c && Math.abs(passage.t * p.len - c.s) < c.w / 2 + 2);
      if (i >= 0) { busy = { el: els[i], role: passage.role }; break; }
    }
    if (busy?.el !== g.busy?.el || busy?.role !== g.busy?.role) {
      g.busy?.el.classList.remove('busy');
      if (busy) {
        busy.el.classList.add('busy');
        busy.el.style.setProperty('--wstep-rim', canvas.color(busy.role));
      }
      g.busy = busy;
    }
    if (act !== g.lit) { for (const el of els) el.classList.toggle('lit', act); g.lit = act; }
  }
  function markPoint(p, n, i, zs) {
    const end = STEPS_AT === 'mid' ? p.len / 2 + (n - 1) * K.markGap / 2 : Math.max(p.len * .5, p.len - K.chipEnd * zs);
    return at(p, end - (n - 1 - i) * K.markGap);
  }
  function marks(e, p, ctx) {
    const n = e.steps.length, zs = canvas.zs(), half = K.markL / 2;
    if (!n) return;
    ctx.strokeStyle = canvas.color('ink', .72);
    ctx.lineWidth = 1.2;
    ctx.lineCap = 'butt';
    ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const point = markPoint(p, n, i, zs);
      ctx.moveTo(point.x - point.ty * half, point.y + point.tx * half);
      ctx.lineTo(point.x + point.ty * half, point.y - point.tx * half);
    }
    ctx.stroke();
  }
  function measurePlacement(add, ctx) {
    for (const e of canvas.edges.values()) {
      const g = groups.get(e), p = path(e);
      const dead = e.deadChip;
      if (!p || far || !g && !dead) continue;
      if (dead) dead.w = deadWidth(dead.text, ctx);
      add(1, layout => {
        if (g) lay(g, p, layout);
        const mark = ahead(g, p, dead, layout);
        if (mark) {
          g.judgedSpot = mark;
          g.mark.style.transform = shift(mark.rect, g.zs);
        }
      });
    }
  }
  function prepareChips(t, refresh) {
    if (!refresh) return;
    const nowFar = canvas.cam.z <= K.chipZ, nowAway = !!canvas.linkStatus.observation;
    if (nowFar !== far) {
      layer.style.visibility = (far = nowFar) ? 'hidden' : '';
      canvas.relayout();
    }
    if (nowAway !== away) layer.classList.toggle('away', away = nowAway);
    for (const e of canvas.edges.values()) {
      const g = group(e);
      const text = !far && path(e) && e.dropped ? droppedText(e) : undefined;
      if (text !== e.deadChip?.text) {
        e.deadChip = text === undefined ? null : { text };
        canvas.relayout();
      }
      if (!g) continue;
      const hidden = !e.q;
      if (g.hidden !== hidden) {
        for (const el of chipsOf(g)) el.hidden = hidden;
        if (g.hidden && !hidden) measure(g);
        g.hidden = hidden;
      }
    }
  }
  function chips() {
    if (far) return;
    for (const [e, g] of groups) {
      if (!g.hidden && path(e) && (canvas.redrawn || e.fly.length || g.busy)) rims(e, g, path(e), lit(e));
    }
  }
  function droppedAt(x, y) {
    for (const e of canvas.edges.values()) {
      const r = e.deadChip?.rect;
      if (r && x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h) return e;
    }
    return null;
  }
  function swell(ctx, p, distance, base, zs) {
    const back = K.swBack * zs, front = K.swFront * zs, amp = K.swAmp * zs;
    const left = [], right = [];
    for (let s = distance - back; s <= distance + front; s += 2) {
      if (s < 0 || s > p.len) continue;
      const point = at(p, s), dx = s - distance;
      const shape = .5 + .5 * Math.cos(Math.PI * dx / (dx < 0 ? back : front));
      const half = base / 2 + amp * shape * shape;
      left.push({ x: point.x - point.ty * half, y: point.y + point.tx * half });
      right.push({ x: point.x + point.ty * half, y: point.y - point.tx * half });
    }
    if (left.length < 2) return;
    ctx.beginPath();
    ctx.moveTo(left[0].x, left[0].y);
    for (const point of left.slice(1)) ctx.lineTo(point.x, point.y);
    for (const point of right.reverse()) ctx.lineTo(point.x, point.y);
    ctx.closePath();
    ctx.fillStyle = canvas.color('wire', .9);
    ctx.fill();
  }
  function drawMessage(e, passage, q, ctx) {
    const p = path(e);
    if (!p) return;
    const zs = canvas.zs(), dark = canvas.theme() === 'dark';
    const distance = passage.t * p.len, point = at(p, distance);
    if (canvas.cam.z >= .085) {
      const base = (e.plane === 'signal' ? K.sigW : K.wMin) * Math.max(.7, zs);
      swell(ctx, p, distance, base, zs);
      const r = K.glowR * zs, glow = ctx.createRadialGradient(point.x, point.y, 0, point.x, point.y, r);
      glow.addColorStop(0, canvas.color(passage.role, dark ? .32 : .25));
      glow.addColorStop(1, canvas.color(passage.role, 0));
      ctx.save();
      if (dark) ctx.globalCompositeOperation = 'lighter';
      ctx.fillStyle = glow;
      ctx.fillRect(point.x - r, point.y - r, r * 2, r * 2);
      ctx.restore();
    }
    ctx.fillStyle = canvas.color(passage.role);
    ctx.beginPath();
    ctx.arc(point.x, point.y, Math.max(K.coreMin, K.coreR * zs), 0, 7);
    ctx.fill();
  }
  function stampTarget(n, row) {
    const b = bands.get(n);
    if (!b || !n.g) return null;
    const tick = b.ticks.get(row.index);
    const box = (tick ?? b.cnt).getBoundingClientRect();
    const stage = canvas.stage.getBoundingClientRect();
    return { x: (tick ? box.left + box.width / 2 : box.left - 3 * n.cs) - stage.left,
      y: box.top + box.height / 2 - stage.top };
  }
  function haloText(ctx, text, x, y) {
    ctx.save();
    ctx.strokeStyle = canvas.color('paper2');
    ctx.lineWidth = 3;
    ctx.lineJoin = 'round';
    ctx.globalAlpha *= .9;
    ctx.strokeText(text, x, y);
    ctx.restore();
    ctx.fillText(text, x, y);
  }
  function drawStamps(ctx) {
    const zs = canvas.zs();
    for (let i = stamps.length - 1; i >= 0; i--) {
      const stamp = stamps[i], age = canvas.t - stamp.landed, t = age / K.stampMs;
      if (t >= 1) { clearPending(stamp); stamps.splice(i, 1); continue; }
      if (canvas.cam.z <= K.stampZ || canvas.reduce && t > .6) continue;
      const p = path(stamp.e);
      if (!p) continue;
      const end = p.end, side = end.sd;
      const rise = canvas.reduce ? 0 : K.stampRise * zs * easeC(Math.min(1, age / K.recordLead));
      let x = side === 3 ? end.x - 4 * zs : side === 1 ? end.x + 4 * zs : end.x + 7 * zs;
      let y = side === 0 ? end.y - 5 * zs - rise : side === 2 ? end.y + 13 * zs + rise : end.y - 8 * zs - rise;
      let size = canvas.num('fs-term') * zs;
      let align = side === 3 ? 'right' : 'left';
      if (!canvas.reduce && age > K.stampHold) {
        const target = stampTarget(stamp.n, stamp.row);
        if (target) {
          const progress = easeQ(clamp((age - K.stampHold) / (K.stampMs - K.stampHold), 0, 1));
          x += (target.x - x) * progress;
          y += (target.y + 3 * zs - y) * progress;
          size += (canvas.num('fs-grain') * zs - size) * progress;
          if (progress > .5) align = 'right';
        }
      }
      ctx.globalAlpha = t < .7 ? 1 : (1 - t) / .3;
      ctx.font = canvas.font(size, { mono: true, w: 600 });
      ctx.fillStyle = canvas.color(textRole(stamp.role));
      ctx.textAlign = align;
      haloText(ctx, `#${reading(stamp.row)}`, x, y);
      ctx.globalAlpha = 1;
      ctx.textAlign = 'left';
    }
  }
  function discard(e) {
    for (const passage of e.fly) clearPending(passage);
    e.fly.length = 0;
    for (let i = stamps.length - 1; i >= 0; i--) {
      if (stamps[i].e !== e) continue;
      clearPending(stamps[i]);
      stamps.splice(i, 1);
    }
    heads.delete(e);
  }
  canvas.provide('wire', { inFlight: n => pending.has(n), bandH, stepAt, lift, droppedAt });
  canvas.part('wire', {
    wirePath: (e, a, b, ga, gb) => wirePath(e, a, b, ga, gb, canvas, lane(e)),
    band, drawWire, drawWireEnd, drawMessage,
    advanceFrame: advanceDrawing, beforePlacement: prepareChips, measurePlacement, drawOver: ctx => { drawHot(ctx); drawStamps(ctx); },
    moving: () => stamps.length > 0 || [...canvas.edges.values()].some(e => e.fly.length > 0),
    onTransit: transit,
    onWire() { lanes = null; },
    onUnwire(e) { lanes = null; discard(e); drop(e); },
    init() { canvas.stage.insertBefore(layer, canvas.nodesEl); },
    onFrame: chips,
    onFonts() { for (const g of groups.values()) measure(g); },
    onHidden() { for (const e of canvas.edges.values()) discard(e); },
    onRemove(n) {
      for (const e of canvas.edges.values()) if (e.from === n.id || e.to === n.id) { discard(e); drop(e); }
      pending.delete(n);
      bands.delete(n);
    },
  });
}
