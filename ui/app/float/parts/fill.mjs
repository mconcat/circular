import { form } from '../form.mjs';
import { domId } from '../../renderer/query.mjs';
import { rimPoint } from './hands.mjs';

const EDGE = 16, HOLD = 8, GAP = 9, STILL = 4, PASS = 420;
const SVG = 'http://www.w3.org/2000/svg';
const ACTION = 'Create';
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));

export default function install(canvas) {
  const { signal } = canvas;
  const doc = canvas.stage.ownerDocument, win = doc.defaultView;
  const world = canvas.el('div', 'float-fill-world');
  const layer = canvas.el('div', 'float-fill');
  let live = null, down = null;
  const author = () => canvas.use('author');

  function drop() {
    const h = live;
    if (!h) return;
    live = null;
    canvas.relayout();
    h.form.destroy();
    const { print, sk } = h;
    if (h.answer && print && !canvas.reduce) {
      h.line.remove();
      win.setTimeout(() => { print.close(); sk.remove(); }, PASS);
    } else {
      print?.close();
      sk.remove();
    }
    h.done(h.answer);
  }
  function screen(h) {
    const b = h.box, p = canvas.depth(domId(b.id)), s = canvas.cam.z * p;
    const c = canvas.proj(b.x + b.width / 2, b.y + b.height / 2, p);
    return { x: c.x, y: c.y, hw: b.width * s / 2, hh: b.height * s / 2, p, s };
  }
  function moveIn(h, config) {
    const { x: cx, y: cy, hw, hh, p } = screen(h), W = canvas.W, H = canvas.H;
    const x = 2 * (hw + EDGE) > W ? W / 2 : clamp(cx, EDGE + hw, W - EDGE - hw);
    const y = 2 * (hh + EDGE) > H ? H / 2 : clamp(cy, EDGE + hh, H - EDGE - hh);
    if (Math.abs(x - cx) <= .5 && Math.abs(y - cy) <= .5) return;
    h.at = canvas.unproj(x, y, p);
    h.box = author().box(h.type, h.at, config);
  }
  function project(h) {
    const g = screen(h), w = g.hw * 2, hh = g.hh * 2, sx = g.x - g.hw, sy = g.y - g.hh;
    h.screen = g;
    const key = `${sx.toFixed(1)} ${sy.toFixed(1)} ${w.toFixed(1)} ${hh.toFixed(1)}`;
    if (h.key !== key) {
      canvas.relayout();
      h.key = key;
      const W = Math.max(2, w), H = Math.max(2, hh);
      h.sk.style.transform = `translate(${sx.toFixed(1)}px,${sy.toFixed(1)}px)`;
      h.sk.style.width = `${W.toFixed(1)}px`;
      h.sk.style.height = `${H.toFixed(1)}px`;
      h.line.setAttribute('width', W.toFixed(1));
      h.line.setAttribute('height', H.toFixed(1));
    }
  }
  function outline(h) {
    const body = h.painted = h.print.painted(), W = Math.max(2, body.w);
    const y = body.y - (h.screen.y - h.screen.hh), tall = body.h;
    const key = `${W.toFixed(1)} ${y.toFixed(1)} ${tall.toFixed(1)}`;
    if (h.edge === key) return;
    h.edge = key;
    const rect = h.line.firstChild;
    rect.setAttribute('y', (y + .5).toFixed(1));
    rect.setAttribute('width', (W - 1).toFixed(1));
    rect.setAttribute('height', Math.max(0, tall - 1).toFixed(1));
  }
  function rebox(h, config) {
    h.box = author().box(h.type, h.at, config);
    h.key = '';
    return reprint(h);
  }
  function reprint(h) {
    canvas.relayout();
    project(h);
    const print = h.box.print(h.sk, h.screen, canvas.t);
    if (!print) return drop();
    h.print?.close();
    h.print = print;
    outline(h);
    return print;
  }
  function latestDraft(h) {
    const revision = h.form.revision, request = ++h.request;
    return () => live === h && h.form.revision === revision && h.request === request;
  }
  function finishOpening(h) {
    if (h.form.waiting === 'open') h.form.wait(false);
  }
  async function review(h, config, opening = 'edit') {
    const current = latestDraft(h);
    if (opening === 'edit') finishOpening(h);
    const answer = await author().admit(h.type, { local: h.local, config });
    if (opening === 'open') finishOpening(h);
    if (current()) showAdmission(h, answer, opening);
  }
  async function send(h) {
    if (h.form.waiting || live !== h) return;
    const current = latestDraft(h), read = h.form.config();
    if (read.refusal) { h.form.refuse(read.refusal); return; }
    h.form.wait(true);
    const answer = await author().create(h.type, h.at, h.from, read.config, current);
    if (live !== h) return;
    h.form.wait(false);
    if (answer === undefined) return;
    if (answer.missing || answer.refusal) { showAdmission(h, answer); return; }
    h.answer = answer;
    drop();
  }
  function showAdmission(h, answer, opening) {
    if (answer.refusal) h.form.refuse(answer.refusal, true);
    else h.form.missing(answer.missing ?? [], opening);
  }
  async function open({ type, at, from, admission }) {
    drop();
    const hands = author(), start = hands.draft(type, from);
    if (start.refusal) return start;
    const h = { type, at: { ...at }, from, local: start.local, request: 0, key: '', edge: '', answer: undefined };
    const ended = new Promise(resolve => { h.done = resolve; });
    h.form = form(doc, { entry: start.entry, start: start.config, name: start.local, kind: type, action: ACTION, relayout: canvas.relayout });
    h.form.wait('open');
    h.box = hands.box(type, h.at, start.config);
    moveIn(h, start.config);
    h.sk = canvas.el('div', 'fill-sk');
    h.line = doc.createElementNS(SVG, 'svg');
    const rect = doc.createElementNS(SVG, 'rect');
    rect.setAttribute('x', '.5');
    h.line.append(rect);
    h.sk.append(h.line);
    h.sk.addEventListener('pointerdown', event => {
      if (event.button) return;
      event.stopPropagation();
      event.preventDefault();
      if (live === h) h.form.press();
    }, { signal });
    h.sk.addEventListener('dblclick', event => event.stopPropagation(), { signal });
    h.form.on('change', needsAdmission => {
      if (live !== h) return;
      const read = h.form.config();
      if (read.config && !rebox(h, read.config)) return;
      if (needsAdmission) {
        if (read.refusal) h.form.refuse(read.refusal);
        else void review(h, read.config);
      }
    });
    h.form.on('submit', () => { void send(h); });
    h.form.on('cancel', () => { if (live === h) drop(); });
    world.append(h.sk);
    layer.append(h.form.el);
    live = h;
    if (!reprint(h)) return ended;
    if (admission) { finishOpening(h); showAdmission(h, admission, 'open'); }
    else await review(h, start.config, 'open');
    return ended;
  }
  const inHand = target => !!live && (live.form.el.contains(target) || live.sk.contains(target));
  const onScreen = h => [h.form.el, h.sk].some(element => {
    const r = element.getBoundingClientRect();
    return r.width > 0 && r.right > 0 && r.left < canvas.W && r.bottom > 0 && r.top < canvas.H;
  });
  function outside(event) {
    down = null;
    if (!live || inHand(event.target)) return;
    down = { x: event.clientX, y: event.clientY, h: live };
    if (live.form.touched()) live.form.away();
  }
  function released(event) {
    const d = down;
    down = null;
    if (!d || live !== d.h) return;
    if (!d.h.form.touched() && Math.hypot(event.clientX - d.x, event.clientY - d.y) < STILL) drop();
    else d.h.form.away();
  }

  function drawOver(ctx) {
    const h = live;
    if (!h?.screen || h.from === undefined) return;
    const a = canvas.nodes.get(domId(h.from));
    if (!a?.g) return;
    const { x: tx, y: ty } = rimPoint(null, h.screen, a.g.x, a.g.y, 5);
    const p = rimPoint(a, a.g, tx, ty, 7);
    if (Math.hypot(p.x - tx, p.y - ty) < 2) return;
    ctx.setLineDash([4, 4]);
    ctx.strokeStyle = canvas.color('ink', .6);
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(p.x, p.y);
    ctx.lineTo(tx, ty);
    ctx.stroke();
    ctx.setLineDash([]);
  }

  canvas.part('fill', {
    init() {
      canvas.nodesEl.before(world);
      canvas.stage.append(layer);
      signal.addEventListener('abort', drop, { once: true });
      win.addEventListener('pointerdown', outside, { capture: true, signal });
      win.addEventListener('pointerup', released, { capture: true, signal });
    },
    drawOver,
    beforePlacement(t, refresh) { if (live && refresh) project(live); },
    measurePlacement(add) {
      if (!live) return;
      live.print.place(live.screen, canvas.t);
      outline(live);
      const body = live.painted;
      add(0, ({ reserve }) => reserve(body));
      add(5, layout => live.form.place(layout, body, () => body.x + 1, GAP, HOLD));
    },
    cellCut(ctx) {
      if (!live?.painted) return;
      const { x, y, w, h } = live.painted;
      if (h > 0) ctx.rect(x, y, w, h);
    },
    onFocus(n) {
      if (!live || !n || down || canvas.owner().kind !== 'frame') return;
      if (live.form.touched()) live.form.away();
      else drop();
    },
    onRemove(n) {
      if (!live || live.from === undefined || n.node?.id !== live.from) return;
      if (!live.form.waiting) live.form.refuse({ code: 'CONNECT_PORT_REQUIRED' });
    },
  });
  canvas.provide('fill', {
    open,
    held: () => !live ? null : live.form.touched() ? 'touched' : 'untouched',
    back: () => { live?.form.back(); },
    drop,
    escape() {
      if (!live || !live.form.isAway || canvas.focused || !onScreen(live)) return false;
      drop();
      return true;
    },
  });
}
