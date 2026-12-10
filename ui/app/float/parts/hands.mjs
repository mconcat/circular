import { reasonName, reasonText, refusalCode, codeText, severity, readFailureCode, rejectionNumber } from '../../renderer/reasons.mjs';
import { reasonReading, valueText } from '../../renderer/value-text.mjs';
import { inletWords, markReason } from '../faces/_kit.mjs';
import { wireWords, moreText } from '../../renderer/record-words.mjs';
import { formatDuration } from '../../renderer/view-registry.mjs';
import { DOUBLE_TAP_MS, HAND, LONG_PRESS_MS, SLOP, TAP_SLOP } from '../core.mjs';
import { form, formOf } from '../form.mjs';
import { choiceList } from './list.mjs';
import { flyToWindow } from './attention.mjs';

const NEAR = 8, PIN = 4;
const PILL_GAP = 12;
const CORNER = { mouse: 8, touch: 14 };
const RING = { r: 90, hub: 24, inner: 26, outer: 82, label: 56, edge: 92, rows: 8 };
const esc = text => String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
function arc(a0, a1, r0, r1) {
  const p = (r, a) => [(RING.r + r * Math.cos(a)).toFixed(1), (RING.r + r * Math.sin(a)).toFixed(1)];
  const [x0, y0] = p(r1, a0), [x1, y1] = p(r1, a1), [x2, y2] = p(r0, a1), [x3, y3] = p(r0, a0), large = a1 - a0 > Math.PI ? 1 : 0;
  return `M${x0},${y0}A${r1},${r1} 0 ${large} 1 ${x1},${y1}L${x2},${y2}A${r0},${r0} 0 ${large} 0 ${x3},${y3}Z`;
}
function room([a0, a1], h) {
  const am = (a0 + a1) / 2, cx = RING.label * Math.cos(am), cy = RING.label * Math.sin(am);
  const inside = (x, y) => {
    const d = ((Math.atan2(y, x) - a0) % (2 * Math.PI) + 2 * Math.PI) % (2 * Math.PI), r = Math.hypot(x, y);
    return d <= a1 - a0 && r >= RING.inner && r <= RING.outer;
  };
  const fits = w => [-h / 2, 0, h / 2].every(dy => Array.from({ length: 9 }, (_, k) => cx - w / 2 + w * k / 8).every(x => inside(x, cy + dy)));
  let lo = 0, hi = 2 * RING.outer;
  for (let step = 0; step < 16; step++) { const mid = (lo + hi) / 2; if (fits(mid)) lo = mid; else hi = mid; }
  return lo;
}
function span(n, i) {
  const start = -Math.PI / 2 - Math.PI / Math.max(1, n);
  return [start + i * 2 * Math.PI / n + .03, start + (i + 1) * 2 * Math.PI / n - .03];
}
function fit(text, label, span) {
  text.setAttribute('class', 'on');
  const width = room(span, text.getBBox().height);
  if (text.getComputedTextLength() <= width) return false;
  for (let k = label.length - 1; k > 0; k--) {
    text.textContent = `${label.slice(0, k).trimEnd()}…`;
    if (text.getComputedTextLength() <= width) break;
  }
  return true;
}
export function rimPoint(n, g, tx, ty, gap) {
  const dx = tx - g.x, dy = ty - g.y, hw = g.hw + gap, hh = g.hh + gap;
  const t = Math.min(hw / Math.abs(dx || 1e-6), hh / Math.abs(dy || 1e-6));
  return { x: g.x + dx * t, y: g.y + dy * t };
}

export default function install(canvas, dragStrip) {
  const { signal } = canvas;
  const doc = canvas.stage.ownerDocument, win = doc.defaultView;
  const layer = canvas.el('div', 'float-hands');
  let drag = null, answer = null, line = null, pressed = null, rim = null, hover = null, moving = null;
  let ring = null, wireMenu = null, bridge = null, chosen = null;
  let selectMode = false, marquee = null, repForm = null;
  const selected = new Set();
  let selBar = null, selCount = null, selPipeBtn = null, selRepBtn = null, selDelBtn = null;
  function ensureSelBar() {
    if (selBar) return selBar;
    selBar = canvas.el('div', 'float-selbar');
    selBar.hidden = true;
    selCount = canvas.el('span', 'sel-count');
    const mkSelBtn = (label, fn) => {
      const b = canvas.el('button', '', label);
      b.type = 'button';
      b.addEventListener?.('click', e => { e.stopPropagation(); fn(); }, { signal });
      return b;
    };
    selPipeBtn = mkSelBtn('Group Pipeline', () => { void groupSelection('pipeline', 'fixed'); });
    selRepBtn = mkSelBtn('Group Replicator…', () => { void groupSelection('replicator', 'fixed'); });
    selDelBtn = mkSelBtn('Delete', () => { void deleteSelection('fixed'); });
    const selClearBtn = mkSelBtn('×', () => { clearSelection(); if (selectMode) setSelectMode(false); });
    selClearBtn.setAttribute?.('aria-label', 'Clear selection');
    selBar.append(selCount, selPipeBtn, selRepBtn, selDelBtn, selClearBtn);
    for (const type of ['pointerdown', 'dblclick']) selBar.addEventListener?.(type, e => e.stopPropagation(), { signal });
    return selBar;
  }
  function syncSelection() {
    for (const item of [...selected]) if (canvas.nodes.get(item.id) !== item) selected.delete(item);
    for (const n of canvas.nodes.values()) {
      const on = selected.has(n);
      n.el.classList.toggle('selected', on);
      n.plate.classList.toggle('selected', on);
    }
    const count = selected.size, readOnly = !!author()?.readOnly();
    const showBar = count >= 2 || selectMode;
    if (!selBar && !showBar) return;
    ensureSelBar().hidden = !showBar;
    if (showBar) {
      selCount.textContent = count ? `${count} selected` : 'Tap or drag to select';
      selPipeBtn.disabled = selRepBtn.disabled = count < 2 || readOnly;
      selDelBtn.disabled = count < 1 || readOnly;
    }
    canvas.redraw();
  }
  function clearSelection() {
    if (!selected.size) return false;
    selected.clear();
    syncSelection();
    return true;
  }
  function toggleSelected(n, seedFocused = false) {
    if (!n) return;
    if (seedFocused && !selected.size && canvas.focused && canvas.focused !== n && canvas.nodes.get(canvas.focused.id) === canvas.focused) {
      selected.add(canvas.focused);
    }
    if (selected.has(n)) selected.delete(n);
    else selected.add(n);
    syncSelection();
  }
  function setSelectMode(next = !selectMode) {
    selectMode = !!next;
    syncSelection();
    canvas.relayout();
    return selectMode;
  }
  function closeRepForm() {
    if (!repForm) return false;
    repForm.form.destroy();
    repForm = null;
    canvas.relayout();
    return true;
  }
  function selectionSpot(list, fallback) {
    const boxes = list.map(n => n.g).filter(Boolean);
    if (!boxes.length) return fallback && fallback !== 'fixed' ? { ...fallback, w: 0, h: 16 } : { x: canvas.W / 2, y: canvas.H / 2, w: 0, h: 16 };
    const x = boxes.reduce((s, g) => s + g.x, 0) / boxes.length;
    const y = Math.max(...boxes.map(g => g.y + g.hh)) + 8;
    return { x, y, w: 0, h: 16 };
  }
  function placeRepForm(layout) {
    if (!repForm) return;
    const spot = selectionSpot(repForm.nodes, repForm.at);
    const anchor = { y: spot.y, h: spot.h };
    repForm.form.place(layout, anchor, w => spot.x - w / 2, 8, 8);
  }
  async function groupSelection(kind, at = 'fixed') {
    const list = [...selected].filter(n => canvas.nodes.get(n.id) === n);
    const ids = list.map(n => n.node.id);
    if (ids.length < 2) { say({ refusal: { code: 'GROUP_REQUIRES_TWO_WINDOWS' } }, at); return; }
    if (kind === 'pipeline') {
      await reportEdit(at, async hand => {
        const res = await hand.groupIntoPipeline(ids);
        if (!res?.refusal) clearSelection();
        return res;
      });
      return;
    }
    closeRepForm();
    const hand = author(), drafted = hand?.replicatorDraft?.();
    if (!drafted || drafted.refusal) { say(drafted, at); return; }
    const f = form(doc, { entry: drafted.entry, start: drafted.config, name: 'replicator', action: 'Group', relayout: canvas.relayout });
    const h = { nodes: list, ids, form: f, at };
    f.on('submit', async () => {
      if (f.waiting || repForm !== h) return;
      const read = f.config();
      if (read.refusal) { f.refuse(read.refusal); return; }
      f.wait(true);
      const cur = author();
      const answered = await cur.groupIntoReplicator(h.ids, read.config);
      if (!currentAuthor(cur)) return;
      if (repForm === h) {
        f.wait(false);
        if (answered?.refusal) { f.refuse(answered.refusal); return; }
        closeRepForm();
      }
      clearSelection();
      say(answered, at);
    });
    f.on('cancel', () => { if (repForm === h) closeRepForm(); });
    repForm = h;
    layer.append(f.el);
    canvas.relayout();
  }
  async function deleteSelection(at = 'fixed') {
    const ids = [...selected].filter(n => canvas.nodes.get(n.id) === n).map(n => n.node.id);
    if (!ids.length) return;
    await reportEdit(at, async hand => {
      const res = await hand.removeMany(ids);
      if (!res?.refusal) clearSelection();
      return res;
    });
  }
  async function triggerWindow(n, at = 'fixed') {
    if (!n) return;
    await reportEdit(at, hand => hand.trigger(n.node.id));
  }
  async function duplicateWindow(n, at = 'fixed') {
    if (!n) return;
    const hand = author();
    if (!hand) return;
    let answered;
    try { answered = await hand.duplicate(n.node.id); }
    catch (cause) { answered = { refusal: { code: readFailureCode(cause), message: cause?.message } }; }
    if (!currentAuthor(hand)) return;
    if (answered?.placed) choose(answered.placed, { keys: false });
    else say(answered, at);
  }
  async function copyWebhookUrl(url, at = 'fixed') {
    const clip = win?.navigator?.clipboard;
    if (!clip?.writeText) { say({ refusal: { code: 'CLIPBOARD_UNAVAILABLE' } }, at); return; }
    try {
      await clip.writeText(url);
      say({ said: [{ code: 'URL_COPIED' }] }, at);
    } catch { say({ refusal: { code: 'CLIPBOARD_UNAVAILABLE' } }, at); }
  }
  function closeWireMenu(restore = false) {
    const closed = wireMenu?.close(restore) ?? false;
    wireMenu = null;
    return closed;
  }
  function clearBridge() {
    if (!bridge) return false;
    bridge = null;
    canvas.redraw();
    return true;
  }
  const isIncompatible = refusal => refusal?.code?.space === 'Declaration'
    && Number(refusal.code.code) === rejectionNumber('IncompatibleConnection', 'Declaration');
  const choose = (id, { reveal = false, keys = false } = {}) => {
    chosen = { id, reveal, keys };
    canvas.want();
  };
  let touched = null;
  const pins = new Map();
  const author = () => canvas.use('author');
  const currentAuthor = hand => !signal.aborted && author() === hand;
  async function reportEdit(at, edit) {
    const hand = author();
    let answer;
    try { answer = await edit(hand); }
    catch (cause) { answer = { refusal: { code: readFailureCode(cause), message: cause?.message } }; }
    if (currentAuthor(hand)) say(answer, at);
  }
  const point = event => {
    const rect = canvas.stage.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  };
  const plateWindow = plate => [...canvas.nodes.values()].find(n => n.plate === plate);

  function clearAnswer() {
    answer?.remove();
    answer = null;
  }
  function say(value, at) {
    const items = value?.said ?? (value?.refusal ? [{ code: refusalCode(value.refusal), message: value.refusal.message, logged: value.detail }] : null);
    if (!items?.length) return;
    clearAnswer();
    answer = canvas.el('div', 'float-answer');
    answer.dataset.reason = items.map(item => codeText(item.code)).join(' ');
    const words = [];
    for (const { code, detail, message, logged } of items) {
      const refused = severity(code) === 'failure';
      const why = reasonReading({ code });
      const line = canvas.el('div', refused ? 'x' : '', refused ? `× ${why.whole}` : why.whole);
      if (refused) answer.classList.add('refused');
      markReason(line, why);
      answer.append(line);
      if (detail) answer.append(canvas.el('div', '', detail));
      if (message) words.push(String(message));
      const told = [message, logged].filter(Boolean).map(String);
      if (told.length) console.info(code, ...told);
    }
    if (words.length) answer.title = words.join('\n');
    layer.append(answer);
    const W = canvas.W, H = canvas.H, w = answer.offsetWidth, h = answer.offsetHeight;
    if (at === 'fixed') {
      const ground = canvas.stage.querySelector('.float-observation');
      const box = ground && !ground.hidden && ground.getBoundingClientRect?.();
      const stage = box && canvas.stage.getBoundingClientRect?.();
      answer.style.left = `${stage ? box.left - stage.left : 9}px`;
      answer.style.top = `${Math.max(4, (stage ? box.top - stage.top - 3 : H - 9) - h)}px`;
    } else {
      answer.style.left = `${Math.max(4, Math.min(at.x + 10, W - w - 4))}px`;
      answer.style.top = `${Math.max(4, Math.min(at.y + 10, H - h - 4))}px`;
    }
  }

  function lift(n, on) {
    n.el.classList.toggle('dragging', on);
    n.plate.classList.toggle('dragging', on);
  }
  function begin(event, n, kind, holder) {
    drag = { kind, n, id: n.node.id, pointer: event.pointerId, sx: event.clientX, sy: event.clientY,
      x: n.x - n.w / 2, y: n.y - n.h / 2, w: n.w, h: n.h, s: canvas.cam.z * n.p, moved: false, at: null, holder };
    holder.setPointerCapture?.(event.pointerId);
  }
  function minimumY(n) {
    const bottom = dragStrip.getBoundingClientRect().bottom - canvas.stage.getBoundingClientRect().top;
    return canvas.unproj(0, bottom - n.py, n.p).y;
  }
  function follow(event) {
    const d = drag;
    if (!d || d.pointer !== event.pointerId) return;
    const dx = event.clientX - d.sx, dy = event.clientY - d.sy;
    if (!d.moved && Math.hypot(dx, dy) <= SLOP) return;
    if (d.kind === 'moves') {
      if (!d.moved) lift(d.n, true);
      d.at = { x: d.x + dx / d.s, y: Math.max(minimumY(d.n), d.y + dy / d.s) };
    } else {
      const min = d.n.node.min ?? { width: 0, height: 0 };
      d.at = { width: Math.max(min.width, d.w + dx / d.s), height: Math.max(min.height, d.h + dy / d.s) };
    }
    d.moved = true;
    author()?.hold(d.id, d.kind, d.at);
  }
  async function end(event) {
    const d = drag;
    if (!d || d.pointer !== event.pointerId) return;
    drag = null;
    if (!d.moved) return;
    const at = point(event), hands = author();
    if (d.kind === 'moves') lift(d.n, true);
    const answered = await (d.kind === 'moves' ? hands.move(d.id, d.at, minimumY(d.n)) : hands.resize(d.id, d.at));
    if (!currentAuthor(hands)) return;
    if (drag?.n !== d.n) lift(d.n, false);
    say(answered, at);
  }
  function releaseHand() {
    const taken = !!(line?.drawn || drag || stepDrag);
    if (line) {
      line.n.el.releasePointerCapture?.(line.pointer);
      line.over?.el.classList.remove('target');
      line = null;
    }
    const d = drag;
    if (d) {
      drag = null;
      d.holder.releasePointerCapture?.(d.pointer);
      lift(d.n, false);
      if (d.moved) author()?.release(d.id, d.kind);
    }
    const step = stepDrag;
    if (step) {
      stepDrag = null;
      canvas.use('wire').lift(step.e, step.index, null);
    }
    return taken;
  }
  function cancel() {
    if (closePipelines()) return true;
    if (line || drag || stepDrag) return releaseHand();
    if (canvas.use('fill')?.escape()) return true;
    if (closeWireMenu(true)) { clearBridge(); return true; }
    if (canvas.use('list')?.close()) return true;
    if (canvas.use('sheet')?.close()) return true;
    if (ring) { closeRing(); return true; }
    if (marquee) { marquee = null; canvas.redraw(); return true; }
    if (repForm) { closeRepForm(); return true; }
    if (stepForm) { closeStep(); clearBridge(); return true; }
    if (clearBridge()) return true;
    if (canvas.use('secrets')?.close()) return true;
    if (canvas.use('journal')?.close()) return true;
    if (clearSelection()) return true;
    if (selectMode) { setSelectMode(false); return true; }
    if (canvas.focused) { canvas.use('window').setFocus(null, { keys: false }); return true; }
    return false;
  }

  function windowAt(x, y) {
    const rect = canvas.stage.getBoundingClientRect(), hit = doc.elementFromPoint(x + rect.left, y + rect.top);
    const element = hit?.closest?.('.node');
    if (element) return canvas.nodes.get(element.dataset.id);
    const plate = hit?.closest?.('.plate');
    return plate ? plateWindow(plate) : undefined;
  }
  function portRows(pairs) {
    const outs = new Set(pairs.map(pair => pair.out)).size, ins = new Set(pairs.map(pair => pair.inlet)).size;
    const named = ({ out, inlet }) => outs > 1 && ins > 1 ? `${out} → ${inlet}` : outs > 1 ? out : inlet;
    return pairs.map(pair => ({ type: `${pair.out} ${pair.inlet}`, label: named(pair), enabled: true, out: pair.out, inlet: pair.inlet }));
  }
  function aim(n) {
    if (line.over === n) return;
    line.over?.el.classList.remove('target');
    line.over = n;
    n?.el.classList.add('target');
  }
  function stepMenuRows(read, outFlow) {
    if (read.code) return [{ type: '', label: reasonName(read.code), enabled: false, code: read.code }];
    const presets = [];
    const item = outFlow?.kind === 'Known' ? outFlow.flow.item : null;
    if (item?.kind === 'Object' && Array.isArray(item.fields)) {
      for (const field of item.fields.slice(0, 6)) {
        presets.push({ type: `map event.${field.name}`, label: wireWords.extract(field.name), group: wireWords.quickSteps,
          enabled: true, preset: { kind: 'map', config: { transform: `event.${field.name}` } } });
      }
    }
    presets.push(
      { type: 'encode json', label: wireWords.encodeJson, group: wireWords.quickSteps,
        enabled: true, preset: { kind: 'encode', config: { encoder: 'json' } } },
      { type: 'bang pulse', label: wireWords.pulseBang, group: wireWords.quickSteps,
        enabled: true, preset: { kind: 'bang', config: {} } },
    );
    const kinds = read.entries.map(({ kind }) => ({ type: kind, label: kind, group: wireWords.transformSteps, enabled: true, kind }));
    return [...presets, ...kinds];
  }
  async function openBridgeDraft(draft, at) {
    const hand = author(), context = overlayContext, read = await hand.kinds();
    if (!currentAuthor(hand) || overlayContext !== context) return;
    closeWireMenu();
    bridge = draft;
    canvas.redraw();
    const mid = () => {
      const ga = draft.from.g, gb = draft.to.g;
      return ga && gb ? { x: (ga.x + gb.x) / 2, y: (ga.y + gb.y) / 2 } : at;
    };
    const spot = mid();
    wireMenu = choiceList(canvas, {
      at: spot,
      rows: stepMenuRows(read, draft.outFlow),
      label: wireWords.bridge,
      search: wireWords.kinds,
      onClose: picked => { wireMenu = null; if (!picked && bridge === draft) clearBridge(); },
      pick: async (row, where) => {
        if (row.preset) {
          const done = await hand.connect(draft.from.node.id, draft.to.node.id, draft.out, draft.inlet, [row.preset]);
          clearBridge();
          if (currentAuthor(hand)) say(done, where);
          return;
        }
        await openStep(null, null, null, row.kind, where, draft);
      },
    });
  }
  async function connected(event) {
    const l = line;
    line = null;
    l.over?.el.classList.remove('target');
    const at = point(event);
    if (l.over) {
      const hand = author(), from = l.n.node.id, to = l.over.node.id;
      const ep = hand.endpoints(from, to);
      if (ep.refusal) { say(ep, at); return; }
      let answered;
      try { answered = await hand.connect(from, to, ep.out, ep.inlet); }
      catch (cause) { answered = { refusal: { code: readFailureCode(cause), message: cause?.message } }; }
      if (!currentAuthor(hand)) return;
      if (answered?.refusal && isIncompatible(answered.refusal)) {
        await openBridgeDraft({ from: l.n, to: l.over, out: ep.out, inlet: ep.inlet, outFlow: ep.outFlow }, at);
        return;
      }
      say(answered, at);
      return;
    }
    const rect = canvas.stage.getBoundingClientRect(), hit = doc.elementFromPoint(at.x + rect.left, at.y + rect.top);
    if (!hit?.closest?.('.node,.plate,.wpill,.float-answer')) canvas.use('list').open(at, l.n);
  }

  function closeRing() {
    if (!ring) return;
    canvas.relayout();
    ring.el.remove();
    ring = null;
  }
  let overlayContext = {};
  function closeOverlays() {
    overlayContext = {};
    chosen = null;
    clearAnswer();
    canvas.use('fill')?.drop();
    closeStep();
    closeRepForm();
    clearSelection();
    if (selectMode) selectMode = false;
    closeRing();
    closeWireMenu();
    clearBridge();
    canvas.use('list')?.close(false);
    canvas.use('menu')?.close(false);
    canvas.use('sheet')?.close();
    canvas.use('pipelines')?.close();
  }
  function prepareChoice() {
    const fill = canvas.use('fill');
    if (fill?.held() === 'touched') { fill.back(); return false; }
    if (stepForm?.form.touched()) { stepForm.form.back(); return false; }
    fill?.drop();
    closeStep();
    closeRepForm();
    clearSelection();
    if (selectMode) selectMode = false;
    closeRing();
    closeWireMenu();
    clearBridge();
    canvas.use('list')?.close();
    canvas.use('menu')?.close();
    return true;
  }
  function openRing(at, from, choice) {
    if (!prepareChoice()) return;
    const el = canvas.el('div', 'ring');
    el.tabIndex = -1;
    const coarse = () => doc.documentElement.classList.contains('hp-coarse');
    const input = canvas.el('input');
    input.setAttribute('aria-label', choice.name);
    input.setAttribute('role', 'combobox');
    input.setAttribute('aria-controls', 'float-ring-list');
    input.setAttribute('aria-expanded', 'true');
    input.placeholder = 'Search';
    input.spellcheck = false;
    input.autocomplete = 'off';
    ring = { el, input, at, from, choice, shown: [], sel: 0, rows: choice.rows };
    el.append(canvas.el('div', 'ring-face'), input);
    layer.append(el);
    canvas.relayout();
    filter();
    input.addEventListener('input', filter, { signal });
    el.addEventListener('keydown', event => {
      event.stopPropagation();
      const n = ring.shown.length;
      const step = d => {
        for (let t = 1; t <= n; t++) { const j = (ring.sel + d * t + n) % n; if (ring.shown[j].enabled) { ring.sel = j; break; } }
        paintRing();
      };
      const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1, Tab: event.shiftKey ? -1 : 1 }[event.key];
      if (event.key === 'Escape') closeRing();
      else if (d) { event.preventDefault(); if (n) step(d); }
      else if (event.key === 'Enter') void pick(ring.sel);
      else if (doc.activeElement !== input && event.key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey) input.focus({ preventScroll: true });
    }, { signal });
    el.addEventListener('pointermove', event => {
      const box = el.getBoundingClientRect(), dx = event.clientX - box.left - RING.r, dy = event.clientY - box.top - RING.r;
      const n = ring.shown.length;
      if (!n || Math.hypot(dx, dy) < RING.hub - 2) return;
      const start = -Math.PI / 2 - Math.PI / n;
      let a = Math.atan2(dy, dx) - start;
      a = (a % (2 * Math.PI) + 2 * Math.PI) % (2 * Math.PI);
      const i = Math.floor(a / (2 * Math.PI / n));
      if (ring.shown[i]?.enabled && i !== ring.sel) { ring.sel = i; paintRing(); }
    }, { signal });
    (coarse() ? el : input).focus({ preventScroll: true });
  }
  function filter() {
    const q = ring.input.value.trim().toLowerCase();
    const found = ring.rows.filter(row => !q || row.type.toLowerCase().includes(q) || row.label.toLowerCase().includes(q));
    ring.shown = found.length > RING.rows
      ? [...found.slice(0, RING.rows - 1), { type: '', label: moreText(found.length - RING.rows + 1), enabled: false }]
      : found;
    const n = ring.shown.length;
    let slices = '', names = '';
    ring.shown.forEach((row, i) => {
      const [a0, a1] = span(n, i), am = (a0 + a1) / 2;
      slices += `<path d="${arc(a0, a1, RING.inner, RING.outer)}" data-i="${i}" id="float-ring-${i}" role="option" aria-label="${esc(row.label)}"`
        + `${row.enabled ? '' : ' aria-disabled="true"'}${row.code ? ` data-reason="${esc(codeText(row.code))}"` : ''}><title></title></path>`;
      names += `<text x="${(RING.r + RING.label * Math.cos(am)).toFixed(1)}" y="${(RING.r + RING.label * Math.sin(am)).toFixed(1)}" data-i="${i}" aria-hidden="true">${esc(row.label)}</text>`;
    });
    ring.el.firstElementChild.innerHTML = `<svg width="${RING.r * 2}" height="${RING.r * 2}" viewBox="0 0 ${RING.r * 2} ${RING.r * 2}" id="float-ring-list" role="listbox" aria-label="${esc(ring.choice.name)}"><circle class="hub" cx="${RING.r}" cy="${RING.r}" r="${RING.hub}"/>`
      + `${slices}${names}<text class="k" x="${RING.r}" y="${RING.r - 12}" aria-hidden="true">${esc(ring.choice.center)}</text></svg>`;
    for (const text of ring.el.querySelectorAll('text[data-i]')) {
      const i = Number(text.dataset.i), row = ring.shown[i], held = ring.el.querySelector(`path[data-i="${i}"] title`);
      const title = [fit(text, row.label, span(n, i)) && row.label, row.code && reasonText(row.code)].filter(Boolean).join('\n');
      if (title) held.textContent = title;
      else held.remove();
    }
    if (!ring.shown[ring.sel]?.enabled) ring.sel = Math.max(0, ring.shown.findIndex(row => row.enabled));
    paintRing();
  }
  function paintRing() {
    for (const element of ring.el.querySelectorAll('[data-i]')) {
      const i = Number(element.dataset.i);
      element.setAttribute('class', !ring.shown[i].enabled ? 'off' : i === ring.sel ? 'on' : '');
      if (element.tagName === 'path') element.setAttribute('aria-selected', String(i === ring.sel));
    }
    if (ring.shown.length) ring.input.setAttribute('aria-activedescendant', `float-ring-${ring.sel}`);
    else ring.input.removeAttribute('aria-activedescendant');
  }
  async function pick(i) {
    const row = ring?.shown[i];
    if (!row?.enabled) return;
    const { choice } = ring, point = ring.point ?? ring.at();
    closeRing();
    if (point) await choice.pick(row, point);
  }
  async function pickActor(row, where, from) {
    const hand = author(), context = overlayContext, current = () => currentAuthor(hand) && overlayContext === context;
    const at = canvas.unproj(where.x, where.y);
    let filled = !!row.fill;
    let answered = filled ? await canvas.use('fill').open({ type: row.type, at, from: from?.node.id })
      : await hand.create(row.type, at, from?.node.id, undefined, current);
    if (current() && !filled && (answered?.missing || answered?.refusal?.at)) {
      filled = true;
      answered = await canvas.use('fill').open({ type: row.type, at, from: from?.node.id, admission: answered });
    }
    if (!current()) return;
    const coarse = doc.documentElement.classList.contains('hp-coarse');
    if (answered?.placed) choose(answered.placed, { keys: !filled && !coarse });
    else say(answered, where);
  }

  function wireAt(x, y) {
    const chip = canvas.use('wire').droppedAt(x, y);
    if (chip) return chip;
    let best = NEAR, found = null;
    for (const e of canvas.edges.values()) {
      if (!e.q) continue;
      for (let t = .02; t < 1; t += .02) {
        const p = e.q.at(t), d = Math.hypot(p.x - x, p.y - y);
        if (d < best) { best = d; found = e; }
      }
    }
    return found;
  }
  const name = id => canvas.nodes.get(id)?.name ?? id;
  const wirePorts = (id, side) => author()?.ports(id, side) ?? [];
  function pillAnchor(button) {
    const box = button.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
    return { x: box.left - stage.left, y: box.bottom - stage.top + 4 };
  }
  function syncEndpointSlot(pin, key, currentPort, list, onPick) {
    const cur = pin[key];
    if (list.length > 1) {
      const text = `${currentPort} ▾`;
      const button = cur.tagName === 'BUTTON' ? cur : canvas.el('button', 'wp-ep');
      button.type = 'button';
      if (button.textContent !== text) button.textContent = text;
      if (button !== cur) {
        button.addEventListener('click', () => onPick(button), { signal });
        cur.replaceWith(button);
        pin[key] = button;
      }
    } else {
      const text = list.length === 1 && list[0].primary && key === 'out' ? '' : (key === 'out' ? `.${currentPort}` : currentPort);
      if (cur.tagName === 'BUTTON') {
        const span = canvas.el('span', '', text);
        cur.replaceWith(span);
        pin[key] = span;
      } else if (cur.textContent !== text) cur.textContent = text;
    }
  }
  function writePill(e, pin) {
    const outs = wirePorts(e.from, 'out'), ins = wirePorts(e.to, 'in');
    pin.fromName.textContent = outs.length > 1 ? `${name(e.from)}.` : name(e.from);
    syncEndpointSlot(pin, 'out', e.out, outs, btn => openPortPicker(pin, 'out', btn));
    pin.arrow.textContent = ` → ${name(e.to)}.`;
    syncEndpointSlot(pin, 'inlet', e.in, ins, btn => openPortPicker(pin, 'in', btn));
    const last = e.last ?? { code: 'VALUE_READING' };
    const why = last.code && inletWords(last);
    const text = why ? why.head : valueText(last.body).text;
    if (pin.last.textContent !== text) pin.last.textContent = text;
    if (why) markReason(pin.last, why);
    else { delete pin.last.dataset.reason; pin.last.removeAttribute('title'); }
    const settings = author()?.wireSettings(e.id);
    if (settings) {
      const delShort = wireWords.deliveryShort[settings.delivery] ?? settings.delivery;
      const delLabel = `${delShort}${settings.capacity !== 64 ? ` (${settings.capacity})` : ''} ▾`;
      if (pin.delivery.textContent !== delLabel) pin.delivery.textContent = delLabel;
      const dText = settings.delayMs === 0 ? '0ms' : (formatDuration(settings.delayMs)?.text ?? `${settings.delayMs}ms`);
      const delayLabel = `delay ${dText} ▾`;
      if (pin.delay.textContent !== delayLabel) pin.delay.textContent = delayLabel;
    }
  }
  function pinAt(e, f) {
    const el = canvas.el('div', 'wpill'), first = canvas.el('div', 'wp-a'), controls = canvas.el('div', 'wp-c');
    const pin = {
      e, f, el,
      fromName: canvas.el('span'), out: canvas.el('span'),
      arrow: canvas.el('span'), inlet: canvas.el('span'),
      last: canvas.el('div', 'wp-b'),
      delivery: canvas.el('button', 'wp-ctl'), delay: canvas.el('button', 'wp-ctl'),
    };
    pin.delivery.type = 'button';
    pin.delay.type = 'button';
    pin.delivery.addEventListener('click', () => openDeliveryPicker(pin, pin.delivery), { signal });
    pin.delay.addEventListener('click', () => openDelayPicker(pin, pin.delay), { signal });
    first.append(pin.fromName, pin.out, pin.arrow, pin.inlet);
    controls.append(pin.delivery, pin.delay);
    const add = canvas.el('button', 'wp-add', '+');
    add.type = 'button';
    add.setAttribute('aria-label', wireWords.addStep);
    add.addEventListener('click', () => { void addStep(pin, add); }, { signal });
    el.append(first, pin.last, controls, add);
    layer.append(el);
    pins.set(e.id, pin);
    writePill(e, pin);
    canvas.relayout();
  }
  function pinNear(e, at) {
    const q = e.q;
    let best = Infinity, f = .5;
    for (let i = 0; i <= 100; i++) {
      const p = q.at(i / 100), d = Math.hypot(p.x - at.x, p.y - at.y);
      if (d < best) { best = d; f = i / 100; }
    }
    pinAt(e, f);
  }
  function unpin(id) {
    pins.get(id)?.el.remove();
    if (pins.delete(id)) canvas.relayout();
  }
  function placePills({ choose, reserve }) {
    const scale = canvas.zs();
    for (const pin of pins.values()) {
      const at = pin.e.q?.at(pin.f);
      pin.el.hidden = !at || at.x < 0 || at.x >= canvas.W || at.y < 0 || at.y >= canvas.H;
      if (pin.el.hidden) continue;
      const w = pin.el.offsetWidth * scale, h = pin.el.offsetHeight * scale, gap = PILL_GAP * scale;
      const x = at.x - w / 2;
      const rect = choose([{ x, y: at.y - h - gap }, { x, y: at.y + gap }], w, h, { inset: 4 });
      pin.el.style.transform = `translate(${rect.x}px,${rect.y}px) scale(${scale})`;
      reserve(rect);
    }
  }
  function placeRing({ choose, reserve }) {
    const at = ring.at();
    if (!at) { closeRing(); return; }
    const w = ring.el.offsetWidth, h = ring.el.offsetHeight;
    const rect = choose([{ x: at.x - w / 2, y: at.y - h / 2 }], w, h, { inset: RING.edge - RING.r });
    ring.point = { x: rect.x + w / 2, y: rect.y + h / 2 };
    ring.el.style.left = `${ring.point.x}px`;
    ring.el.style.top = `${ring.point.y}px`;
    reserve(rect);
  }
  async function retargetEndpoint(id, nextOut, nextIn, at) {
    const pin = pins.get(id), e = pin?.e;
    if (!e || !author() || (nextOut === e.out && nextIn === e.in)) return;
    const pair = { from: e.from, to: e.to, out: nextOut, in: nextIn, f: pin.f };
    moving = pair;
    const hand = author(), answered = await hand.retargetWire(id, nextOut, nextIn);
    if (!currentAuthor(hand)) return;
    if (answered?.refusal && moving === pair) moving = null;
    say(answered, at);
  }
  function openPortPicker(pin, side, btn) {
    const e = pin.e, list = wirePorts(side === 'out' ? e.from : e.to, side);
    if (list.length <= 1) return;
    closeWireMenu();
    const currentId = side === 'out' ? e.out : e.in;
    const rows = list.map(p => ({
      type: p.id,
      label: `${p.id === currentId ? '✓ ' : ''}${p.label !== p.id ? `${p.label} (${p.id})` : p.id}${p.primary ? ' · default' : ''}`,
      enabled: true,
      portId: p.id,
    }));
    wireMenu = choiceList(canvas, {
      at: pillAnchor(btn),
      rows,
      label: side === 'out' ? wireWords.outlets : wireWords.inlets,
      onClose: () => { wireMenu = null; },
      pick: (row, where) => retargetEndpoint(e.id, side === 'out' ? row.portId : e.out, side === 'in' ? row.portId : e.in, where),
    });
  }
  function openDeliveryPicker(pin, btn) {
    const e = pin.e, settings = author()?.wireSettings(e.id);
    if (!settings) return;
    closeWireMenu();
    const rows = [
      { type: 'Lossless', label: `${settings.delivery === 'Lossless' ? '✓ ' : ''}Lossless (never drop)`, group: 'Delivery', enabled: true, patch: { delivery: 'Lossless' } },
      { type: 'BestEffortDropOldest', label: `${settings.delivery === 'BestEffortDropOldest' ? '✓ ' : ''}Latest (drop oldest when full)`, group: 'Delivery', enabled: true, patch: { delivery: 'BestEffortDropOldest' } },
      { type: 'BestEffortDropNewest', label: `${settings.delivery === 'BestEffortDropNewest' ? '✓ ' : ''}Drop newest when full`, group: 'Delivery', enabled: true, patch: { delivery: 'BestEffortDropNewest' } },
      ...[16, 64, 256].map(cap => ({
        type: `capacity ${cap}`,
        label: `${settings.capacity === cap ? '✓ ' : ''}Buffer capacity ${cap}${cap === 64 ? ' · default' : ''}`,
        group: 'Buffer capacity',
        enabled: true,
        patch: { capacity: cap },
      })),
    ];
    wireMenu = choiceList(canvas, {
      at: pillAnchor(btn),
      rows,
      label: wireWords.deliveryMenu,
      onClose: () => { wireMenu = null; },
      pick: (row, where) => reportEdit(where, hand => hand.setWireSettings(e.id, row.patch)),
    });
  }
  function openDelayPicker(pin, btn) {
    const e = pin.e, settings = author()?.wireSettings(e.id);
    if (!settings) return;
    closeWireMenu();
    const choices = [[0, '0 ms (immediate)'], [100, '100 ms'], [200, '200 ms · default'], [500, '500 ms'], [1000, '1 s'], [2000, '2 s'], [5000, '5 s']];
    const rows = choices.map(([ms, text]) => ({
      type: `${ms}ms`,
      label: `${settings.delayMs === ms ? '✓ ' : ''}${text}`,
      enabled: true,
      delayMs: ms,
    }));
    wireMenu = choiceList(canvas, {
      at: pillAnchor(btn),
      rows,
      label: wireWords.delayMenu,
      onClose: () => { wireMenu = null; },
      pick: (row, where) => reportEdit(where, hand => hand.setWireSettings(e.id, { delayMs: row.delayMs })),
    });
  }
  async function removed(e, at) {
    await reportEdit(at, hand => hand.disconnect(e.id));
  }
  async function removeWindow(n, at) {
    if (!at) {
      const box = n.plate.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
      at = { x: box.left - stage.left, y: box.bottom - stage.top };
    }
    await reportEdit(at, hand => hand.remove(n.node.id));
  }

  let stepForm = null, stepDrag = null, stepAsked = null;
  const STEP_GAP = 8;
  function closeStep() {
    stepAsked = null;
    if (!stepForm) return;
    stepForm.form.destroy();
    stepForm = null;
    canvas.relayout();
  }
  async function openStep(e, index, hold, kind, at, bridgeDraft = null) {
    if (stepForm?.form.touched()) { stepForm.form.back(); return; }
    closeStep();
    const hand = author(), asked = stepAsked = {}, drafted = await hand.stepDraft(e ? e.id : null, hold, kind);
    if (!currentAuthor(hand) || stepAsked !== asked) return;
    stepAsked = null;
    if (drafted.refusal) { if (bridgeDraft) clearBridge(); say(drafted, at); return; }
    const f = form(doc, { entry: drafted.entry, start: drafted.config, name: kind, action: wireWords.apply, relayout: canvas.relayout });
    if (kind === 'map' || kind === 'filter') {
      const sample = hand.upstreamSample?.(e ? e.id : null, bridgeDraft?.from?.node?.id, bridgeDraft?.out);
      if (sample) {
        const hint = canvas.el('div', 'step-sample');
        const head = canvas.el('div', 'ss-head', `Upstream · ${sample.actorTitle}${sample.port ? `.${sample.port}` : ''}`);
        hint.append(head);
        if (sample.preview) {
          const pre = canvas.el('pre', 'ss-body', sample.preview);
          hint.append(pre);
        }
        if (sample.fields.length) {
          const chips = canvas.el('div', 'ss-chips');
          for (const fieldName of sample.fields) {
            const token = /^[A-Za-z_][A-Za-z0-9_]*$/.test(fieldName) ? `event.${fieldName}` : `event[${JSON.stringify(fieldName)}]`;
            const chip = canvas.el('button', 'ss-chip', token);
            chip.type = 'button';
            chip.addEventListener('click', ev => {
              ev.preventDefault();
              ev.stopPropagation();
              const input = f.el.querySelector('textarea, input[type="text"], input:not([type])');
              if (!input) return;
              const start = input.selectionStart ?? input.value.length;
              const end = input.selectionEnd ?? input.value.length;
              input.value = input.value.slice(0, start) + token + input.value.slice(end);
              const pos = start + token.length;
              input.focus({ preventScroll: true });
              input.setSelectionRange?.(pos, pos);
              input.dispatchEvent(new win.Event('input', { bubbles: true }));
            });
            chips.append(chip);
          }
          hint.append(chips);
        }
        f.el.prepend(hint);
      }
    }
    const h = { e, index, step: drafted.step, kind, form: f, bridge: bridgeDraft, at };
    f.on('submit', () => { void sendStep(h); });
    f.on('cancel', () => { if (stepForm === h) { closeStep(); if (h.bridge) clearBridge(); } });
    stepForm = h;
    layer.append(f.el);
    canvas.relayout();
  }
  const stepSpot = h => {
    if (h.bridge) {
      const ga = h.bridge.from.g, gb = h.bridge.to.g;
      return ga && gb ? { x: (ga.x + gb.x) / 2, y: (ga.y + gb.y) / 2, w: 0, h: 16 } : { ...h.at, w: 0, h: 16 };
    }
    return canvas.use('wire').stepAt(h.e, h.index ?? h.e.steps.length);
  };
  function placeStep(layout) {
    const spot = stepSpot(stepForm);
    if (!spot) return;
    const anchor = { y: spot.y - spot.h / 2, h: spot.h };
    stepForm.form.place(layout, anchor, w => spot.x - Math.min(w, spot.w || w) / 2, STEP_GAP, STEP_GAP);
  }
  async function sendStep(h) {
    if (h.form.waiting || stepForm !== h) return;
    const read = h.form.config();
    if (read.refusal) { h.form.refuse(read.refusal); return; }
    h.form.wait(true);
    const hand = author();
    const answered = h.bridge
      ? await hand.connect(h.bridge.from.node.id, h.bridge.to.node.id, h.bridge.out, h.bridge.inlet, [{ kind: h.kind, config: read.config }])
      : await hand.step(h.e.id, h.step, h.kind, read.config);
    if (!currentAuthor(hand)) return;
    if (stepForm === h) {
      h.form.wait(false);
      if (answered?.refusal) {
        h.form.refuse(answered.refusal);
        return;
      }
    }
    const spot = stepSpot(h);
    if (stepForm === h) closeStep();
    if (h.bridge) clearBridge();
    say(answered, spot ?? 'fixed');
  }
  async function restepped(e, hold, direction, at) {
    await reportEdit(at, hand => hand.restep(e.id, hold, direction));
  }
  async function addStep(pin, add) {
    const e = pin.e, context = overlayContext;
    const hand = author(), read = await hand.kinds();
    if (!currentAuthor(hand) || overlayContext !== context || pins.get(e.id) !== pin || pin.el.hidden) return;
    closeWireMenu();
    const outFlow = hand.wireSettings(e.id)?.outFlow ?? null;
    wireMenu = choiceList(canvas, {
      at: pillAnchor(add),
      rows: stepMenuRows(read, outFlow),
      label: wireWords.addStep,
      search: wireWords.kinds,
      onClose: () => { wireMenu = null; },
      pick: async (row, where) => {
        if (row.preset) {
          await reportEdit(where, h => h.step(e.id, null, row.preset.kind, row.preset.config));
          return;
        }
        await openStep(e, null, null, row.kind, where);
      },
    });
  }
  function followStep(event) {
    const d = stepDrag;
    if (d.pointer !== event.pointerId) return;
    if (!d.moved && Math.hypot(event.clientX - d.sx, event.clientY - d.sy) <= SLOP) return;
    d.moved = true;
    canvas.use('wire').lift(d.e, d.index, point(event));
  }
  function stepReleased(event) {
    const d = stepDrag;
    stepDrag = null;
    const at = point(event), wire = canvas.use('wire');
    if (canvas.edges.get(d.e.id) !== d.e) return;
    if (!d.moved) { void openStep(d.e, d.index, d.hold, d.kind, at); return; }
    wire.lift(d.e, d.index, null);
    const near = spot => spot ? Math.hypot(spot.x - at.x, spot.y - at.y) : Infinity;
    const own = near(d.origin);
    const before = d.index > 0 ? near(wire.stepAt(d.e, d.index - 1)) : Infinity;
    const after = d.index + 1 < d.e.steps.length ? near(wire.stepAt(d.e, d.index + 1)) : Infinity;
    const direction = after < own && after <= before ? 1 : before < own ? -1 : null;
    if (direction) void restepped(d.e, d.hold, direction, at);
  }
  function stepOutside(event) {
    if (repForm && !repForm.form.el.contains(event.target)) {
      if (repForm.form.touched()) repForm.form.away();
      else closeRepForm();
    }
    if (!stepForm || stepForm.form.el.contains(event.target)) return;
    if (stepForm.form.touched()) stepForm.form.away();
    else { const hadBridge = !!stepForm.bridge; closeStep(); if (hadBridge) clearBridge(); }
  }

  function cornerAt(event, at) {
    const reach = event.pointerType === 'touch' ? CORNER.touch : CORNER.mouse;
    let best = null;
    for (const n of canvas.nodes.values()) {
      const g = n.g;
      if (!g || n.off || !n.grip.getClientRects().length) continue;
      const x = g.x + g.hw, y = g.y + g.hh;
      if (Math.abs(at.x - x) > reach || at.y < y - reach || at.y > y + canvas.bandPx(n) + reach) continue;
      if (!best || n._z >= best._z) best = n;
    }
    if (!best) return null;
    const under = event.target;
    if (canvas.bare(under) || under.closest?.('.rim')) return best;
    return best.el.contains(under) && !under.closest(HAND) ? best : null;
  }
  function touch(event, n) {
    const next = event.pointerType === 'touch' ? n ?? null : null;
    if (next === touched) return;
    touched?.el.classList.remove('touched');
    touched = next;
    next?.el.classList.add('touched');
  }

  let answerPress = null;
  let pending = null, lastTap = null, suppressedPointer = null, doubleAt = -Infinity;
  function clearPending() {
    if (pending) win.clearTimeout(pending.timer);
    pending = null;
  }
  function abortTouch() {
    clearPending();
    lastTap = suppressedPointer = null;
    answerPress = pressed = null;
    releaseHand();
  }
  function longPress() {
    const lp = pending;
    if (!lp || canvas.pinching) return;
    if (!canvas.use('menu').open(lp.target, lp.at)) return;
    abortTouch();
    canvas.use('window')?.abortTouch();
    canvas.cancelPan();
    suppressedPointer = lp.id;
  }
  function startTouch(event) {
    const { target } = event, bare = canvas.bare(target);
    const textControl = target.closest?.('input, textarea, select, iframe, [contenteditable]:not([contenteditable="false"])');
    if (event.button || event.pointerType === 'mouse' || canvas.pinching || event.altKey || textControl ||
        (!bare && (!target.closest?.('.node,.plate,.rim,.wstep[data-wire]') || target.closest(HAND)))) {
      lastTap = null;
      return;
    }
    const at = point(event);
    const tap = bare && event.pointerType === 'touch' && !wireAt(at.x, at.y);
    if (!tap) lastTap = null;
    pending = { id: event.pointerId, target, sx: event.clientX, sy: event.clientY, at, tap,
      timer: win.setTimeout(longPress, LONG_PRESS_MS) };
  }
  function finishTouch(event) {
    if (pending?.id !== event.pointerId) return;
    const { tap, sx, sy } = pending;
    clearPending();
    if (!tap || event.type !== 'pointerup' || Math.hypot(event.clientX - sx, event.clientY - sy) > TAP_SLOP) {
      lastTap = null;
      return;
    }
    const at = point(event);
    if (lastTap && event.timeStamp - lastTap.time <= DOUBLE_TAP_MS && Math.hypot(at.x - lastTap.x, at.y - lastTap.y) <= 20) {
      lastTap = null;
      doubleAt = event.timeStamp;
      canvas.use('list').open(at);
    } else lastTap = { ...at, time: event.timeStamp };
  }
  function press(event) {
    if (!author()) return;
    const target = event.target;
    startTouch(event);
    canvas.use('window').pressed(target);
    canvas.use('sheet')?.pressed(target);
    if (answer && target.closest?.('.float-answer')) {
      answerPress = event.pointerId;
      event.stopImmediatePropagation();
      return;
    }
    if (target.closest?.('.wpill')) {
      clearAnswer();
      closeRing();
      chosen = null;
      event.stopImmediatePropagation();
      return;
    }
    const chip = target.closest?.('.wstep[data-step]');
    if (chip) {
      clearAnswer();
      closeRing();
      chosen = null;
      event.stopImmediatePropagation();
      event.preventDefault();
      const e = canvas.edges.get(chip.dataset.wire), index = Number(chip.dataset.step);
      if (!e || event.button !== 0 || drag || line) return;
      const hold = author().stepHold(e.id, index);
      if (event.altKey) { void restepped(e, hold, null, point(event)); return; }
      stepDrag = { e, index, hold, origin: canvas.use('wire').stepAt(e, index), kind: e.steps[index]?.kind, pointer: event.pointerId, sx: event.clientX, sy: event.clientY, moved: false };
      return;
    }
    if (ring && target.closest?.('.ring')) {
      event.stopImmediatePropagation();
      if (target === ring.input) return;
      event.preventDefault();
      const i = target.closest('[data-i]')?.dataset.i;
      if (i !== undefined && event.button === 0) void pick(Number(i));
      else (doc.documentElement.classList.contains('hp-coarse') && doc.activeElement !== ring.input ? ring.el : ring.input).focus({ preventScroll: true });
      return;
    }
    if (event.button > 1) return;
    clearAnswer();
    closeRing();
    chosen = null;
    if (event.button !== 0 || drag || line || target.closest?.('.float-observation, .float-touch-hands, .float-sheet, .float-list, .float-journal, .float-secrets, .float-selbar')) return;
    const at = point(event), corner = cornerAt(event, at);
    if ((event.shiftKey || selectMode) && !corner) {
      const hitNodeEl = target.closest?.('.node'), hitPlateEl = target.closest?.('.plate');
      const hitWin = hitNodeEl ? canvas.nodes.get(hitNodeEl.dataset.id) : hitPlateEl ? plateWindow(hitPlateEl) : null;
      if (hitWin && !target.closest?.(HAND)) {
        event.stopImmediatePropagation();
        event.preventDefault();
        clearPending();
        toggleSelected(hitWin, event.shiftKey);
        return;
      }
      if (canvas.bare(target) && !wireAt(at.x, at.y)) {
        event.stopImmediatePropagation();
        event.preventDefault();
        clearPending();
        if (!event.shiftKey && !selectMode) clearSelection();
        marquee = { pointer: event.pointerId, additive: event.shiftKey || selectMode, sx: event.clientX, sy: event.clientY, x0: at.x, y0: at.y, x1: at.x, y1: at.y, moved: false };
        canvas.stage.setPointerCapture?.(event.pointerId);
        return;
      }
    }
    if (!event.shiftKey && !selectMode && canvas.bare(target) && !wireAt(at.x, at.y)) clearSelection();
    const pressedNode = target.closest?.('.node'), pressedPlate = target.closest?.('.plate');
    touch(event, corner ?? (pressedNode ? canvas.nodes.get(pressedNode.dataset.id) : pressedPlate ? plateWindow(pressedPlate) : null));
    if (corner) {
      event.stopImmediatePropagation();
      event.preventDefault();
      canvas.raise(corner);
      begin(event, corner, 'sizes', corner.el);
      return;
    }
    const over = target.closest?.('.wstep[data-wire]');
    if (canvas.bare(target) || over) {
      const e = over ? canvas.edges.get(over.dataset.wire) : wireAt(at.x, at.y);
      if (!e) return;
      if (event.altKey) { event.stopImmediatePropagation(); canvas.setFocus(null); void removed(e, at); return; }
      pressed = { e, pointer: event.pointerId, at };
      return;
    }
    const plate = target.closest?.('.plate');
    if (plate) {
      const n = plateWindow(plate);
      if (!n || target.closest(HAND)) return;
      if (event.altKey) {
        event.stopImmediatePropagation();
        void removeWindow(n);
        return;
      }
      begin(event, n, 'moves', n.plate);
      return;
    }
    const element = target.closest?.('.node'), n = element && canvas.nodes.get(element.dataset.id);
    if (!n) return;
    if (target.closest('.rim')) {
      line = { n, pointer: event.pointerId, sx: event.clientX, sy: event.clientY, x: at.x, y: at.y, over: null, drawn: false };
      n.el.setPointerCapture?.(event.pointerId);
      return;
    }
    if (!target.closest('.face') || target.closest(HAND)) return;
    const held = canvas.owner();
    if (held.kind !== 'canvas' && held.element === n.el && target.closest('.node-viewer')) return;
    event.preventDefault();
    begin(event, n, 'moves', n.el);
  }
  function moved(event) {
    if (pending?.id === event.pointerId && Math.hypot(event.clientX - pending.sx, event.clientY - pending.sy) > TAP_SLOP) {
      clearPending();
      lastTap = null;
    }
    if (marquee?.pointer === event.pointerId) {
      const at = point(event);
      if (!marquee.moved && Math.hypot(event.clientX - marquee.sx, event.clientY - marquee.sy) > SLOP) marquee.moved = true;
      marquee.x1 = at.x;
      marquee.y1 = at.y;
      canvas.redraw();
      return;
    }
    if (stepDrag) { followStep(event); return; }
    if (drag) { follow(event); return; }
    const at = point(event);
    if (line) {
      if (line.pointer !== event.pointerId) return;
      if (!line.drawn && Math.hypot(event.clientX - line.sx, event.clientY - line.sy) <= SLOP) return;
      line.drawn = true;
      line.x = at.x;
      line.y = at.y;
      aim(windowAt(at.x, at.y) ?? null);
      return;
    }
    under(event, at);
  }
  function under(event, at = point(event)) {
    const element = event.target.closest?.('.rim') && event.target.closest('.node');
    const n = element && canvas.nodes.get(element.dataset.id);
    rim = n?.g ? rimPoint(n, n.g, at.x, at.y, 5) : null;
    const chip = !canvas.dragging && event.target.closest?.('.wstep[data-wire]');
    hover = chip ? canvas.edges.get(chip.dataset.wire) ?? null : canvas.bare(event.target) && !canvas.dragging ? wireAt(at.x, at.y) : null;
    canvas.stage.style.cursor = hover ? 'pointer' : '';
  }
  function released(event) {
    if (suppressedPointer === event.pointerId) { suppressedPointer = null; return; }
    finishTouch(event);
    if (answerPress === event.pointerId) { answerPress = null; clearAnswer(); }
    if (marquee?.pointer === event.pointerId) {
      const m = marquee;
      marquee = null;
      canvas.stage.releasePointerCapture?.(event.pointerId);
      if (m.moved) {
        const left = Math.min(m.x0, m.x1), right = Math.max(m.x0, m.x1);
        const top = Math.min(m.y0, m.y1), bottom = Math.max(m.y0, m.y1);
        if (!m.additive) selected.clear();
        for (const n of canvas.nodes.values()) {
          const g = n.g;
          if (!g || n.off) continue;
          if (g.x + g.hw >= left && g.x - g.hw <= right && g.y + g.hh >= top && g.y - g.hh <= bottom) {
            selected.add(n);
          }
        }
      } else if (!selectMode) {
        selected.clear();
      }
      syncSelection();
      return;
    }
    if (stepDrag?.pointer === event.pointerId) { stepReleased(event); return; }
    if (line?.pointer === event.pointerId) {
      if (line.drawn) void connected(event);
      else line = null;
      return;
    }
    if (pressed?.pointer === event.pointerId) {
      const p = pressed, at = point(event);
      pressed = null;
      if (Math.hypot(at.x - p.at.x, at.y - p.at.y) < PIN && canvas.edges.get(p.e.id) === p.e) {
        if (pins.has(p.e.id)) unpin(p.e.id);
        else pinNear(p.e, p.at);
      }
      return;
    }
    void end(event);
  }

  function drawOver(ctx) {
    if (line?.drawn && line.n.g) {
      const target = line.over?.g;
      const g = line.n.g, to = target ? rimPoint(line.over, target, g.x, g.y, 7) : { x: line.x, y: line.y };
      const from = rimPoint(line.n, g, to.x, to.y, 7);
      ctx.strokeStyle = ctx.fillStyle = canvas.color('ink', .85);
      ctx.lineWidth = 1.6;
      ctx.lineCap = 'round';
      ctx.setLineDash(target ? [] : [4, 4]);
      ctx.beginPath();
      ctx.moveTo(from.x, from.y);
      ctx.lineTo(to.x, to.y);
      ctx.stroke();
      ctx.setLineDash([]);
      const a = Math.atan2(to.y - from.y, to.x - from.x), ux = Math.cos(a), uy = Math.sin(a);
      ctx.beginPath();
      ctx.moveTo(to.x, to.y);
      ctx.lineTo(to.x - ux * 9 - uy * 3.8, to.y - uy * 9 + ux * 3.8);
      ctx.lineTo(to.x - ux * 9 + uy * 3.8, to.y - uy * 9 - ux * 3.8);
      ctx.closePath();
      ctx.fill();
    } else if (rim) {
      ctx.fillStyle = ctx.strokeStyle = canvas.color('ink');
      ctx.beginPath();
      ctx.arc(rim.x, rim.y, 3.4, 0, 7);
      ctx.fill();
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.arc(rim.x, rim.y, 7, 0, 7);
      ctx.stroke();
    }
    if (bridge?.from?.g && bridge?.to?.g) {
      const from = rimPoint(bridge.from, bridge.from.g, bridge.to.g.x, bridge.to.g.y, 7);
      const to = rimPoint(bridge.to, bridge.to.g, bridge.from.g.x, bridge.from.g.y, 7);
      ctx.strokeStyle = ctx.fillStyle = canvas.color('ink', .65);
      ctx.lineWidth = 1.6;
      ctx.lineCap = 'round';
      ctx.setLineDash([5, 4]);
      ctx.beginPath();
      ctx.moveTo(from.x, from.y);
      ctx.lineTo(to.x, to.y);
      ctx.stroke();
      ctx.setLineDash([]);
      const a = Math.atan2(to.y - from.y, to.x - from.x), ux = Math.cos(a), uy = Math.sin(a);
      ctx.beginPath();
      ctx.moveTo(to.x, to.y);
      ctx.lineTo(to.x - ux * 9 - uy * 3.8, to.y - uy * 9 + ux * 3.8);
      ctx.lineTo(to.x - ux * 9 + uy * 3.8, to.y - uy * 9 - ux * 3.8);
      ctx.closePath();
      ctx.fill();
    }
    if (ring?.from?.g) {
      const { x, y } = ring.point;
      const p = rimPoint(ring.from, ring.from.g, x, y, 7), dx = p.x - x, dy = p.y - y, d = Math.hypot(dx, dy) || 1;
      if (d >= RING.edge - 6) {
        ctx.setLineDash([4, 4]);
        ctx.strokeStyle = canvas.color('ink', .6);
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(p.x, p.y);
        ctx.lineTo(x + dx / d * (RING.outer + 2), y + dy / d * (RING.outer + 2));
        ctx.stroke();
        ctx.setLineDash([]);
      }
    }
    if (marquee?.moved) {
      const x = Math.min(marquee.x0, marquee.x1), y = Math.min(marquee.y0, marquee.y1);
      const w = Math.abs(marquee.x1 - marquee.x0), h = Math.abs(marquee.y1 - marquee.y0);
      ctx.fillStyle = canvas.color('ink', .06);
      ctx.strokeStyle = canvas.color('ink', .55);
      ctx.lineWidth = 1.2;
      ctx.setLineDash([4, 3]);
      ctx.beginPath();
      ctx.rect(x, y, w, h);
      ctx.fill();
      ctx.stroke();
      ctx.setLineDash([]);
    }
    if (hover?.q && canvas.edges.get(hover.id) === hover && !pins.has(hover.id) && !line && !drag) {
      const m = hover.q.c, text = `${name(hover.from)} → ${name(hover.to)}.${hover.in}`;
      ctx.font = canvas.font('term', { scale: .9 });
      const w = ctx.measureText(text).width + 12;
      ctx.fillStyle = canvas.color('ink');
      ctx.beginPath();
      ctx.roundRect(m.x - w / 2, m.y - 30, w, 16, 2);
      ctx.fill();
      ctx.fillStyle = canvas.color(canvas.theme() === 'dark' ? 'paper' : 'panel');
      ctx.textAlign = 'center';
      ctx.fillText(text, m.x, m.y - 18.5);
      ctx.textAlign = 'left';
    }
  }

  function init() {
    canvas.hand(() => ({ held: !!(drag || line || stepDrag?.moved || marquee?.moved), wire: hover }));
    layer.append(ensureSelBar());
    canvas.stage.append(layer);
    signal.addEventListener('abort', closeStep, { once: true });
    signal.addEventListener('abort', closeRepForm, { once: true });
    signal.addEventListener('abort', clearPending, { once: true });
    canvas.stage.addEventListener('pointerdown', press, { capture: true, signal });
    canvas.stage.addEventListener('contextmenu', event => {
      if (suppressedPointer !== null || canvas.pinching) { event.preventDefault(); return; }
      if (pending) { longPress(); event.preventDefault(); return; }
      if (canvas.use('menu').open(event.target, point(event))) event.preventDefault();
    }, { signal });
    win.addEventListener('pointerdown', event => {
      clearPending();
      suppressedPointer = null;
      if (event.pointerType === 'mouse') { doubleAt = -Infinity; lastTap = null; }
      stepOutside(event);
    }, { capture: true, signal });
    win.addEventListener('pointermove', moved, { signal });
    win.addEventListener('pointerover', event => { if (!drag && !line) under(event); }, { signal });
    win.addEventListener('pointerup', released, { signal });
    doc.addEventListener('mousedown', event => {
      if (event.timeStamp - doubleAt <= 100) event.preventDefault();
    }, { capture: true, signal });
    canvas.stage.addEventListener('dblclick', event => {
      if (!author() || event.altKey || event.timeStamp - doubleAt <= DOUBLE_TAP_MS) return;
      if (!canvas.bare(event.target)) return;
      canvas.use('list').open(point(event));
    }, { signal });
    win.addEventListener('pointercancel', event => {
      if (suppressedPointer === event.pointerId) suppressedPointer = null;
      finishTouch(event);
      if (answerPress === event.pointerId) { answerPress = null; clearAnswer(); }
      if (drag?.pointer === event.pointerId) cancel();
      if (line?.pointer === event.pointerId) { line.over?.el.classList.remove('target'); line = null; }
      if (pressed?.pointer === event.pointerId) pressed = null;
      if (marquee?.pointer === event.pointerId) { marquee = null; canvas.redraw(); }
      if (stepDrag?.pointer === event.pointerId) { canvas.use('wire').lift(stepDrag.e, stepDrag.index, null); stepDrag = null; }
    }, { signal });
  }
  canvas.part('hands', {
    init, drawOver,
    beforePlacement(t, refresh) {
      if (refresh) for (const pin of pins.values()) writePill(pin.e, pin);
    },
    measurePlacement(add) {
      if (pins.size) add(3, placePills);
      if (ring) add(4, placeRing);
      if (stepForm) add(4, placeStep);
      if (repForm) add(4, placeRepForm);
    },
    onFrame() {
      if (canvas.redrawn) for (const n of canvas.nodes.values()) {
        if (!n.cs) continue;
        const k = (1 / n.cs).toFixed(4);
        if (n.grip.style.getPropertyValue('--grip-k') !== k) n.grip.style.setProperty('--grip-k', k);
      }
      if (chosen) {
        const n = [...canvas.nodes.values()].find(held => held.node.id === chosen.id);
        if (n) {
          const { reveal, keys } = chosen;
          chosen = null;
          if (reveal) flyToWindow(canvas, n); else canvas.use('window').setFocus(n, { keys });
        }
      }
    },
    onFocus() { closeRing(); chosen = null; },
    onWire(e) {
      if (moving && e.from === moving.from && e.to === moving.to && e.out === moving.out && e.in === moving.in) {
        pinAt(e, moving.f);
        moving = null;
      }
    },
    onUnwire(e) {
      unpin(e.id);
      if (hover === e) hover = null;
      if (pressed?.e === e) pressed = null;
      if (stepDrag?.e === e) stepDrag = null;
      if (stepForm?.e === e && !stepForm.form.waiting) stepForm.form.refuse({ code: 'INLET_UNWIRED' });
    },
    onRemove(n) {
      if (selected.delete(n)) syncSelection();
      if (repForm?.nodes.includes(n)) closeRepForm();
      if (touched === n) touched = null;
      if (ring?.from === n) closeRing();
      if (bridge && (bridge.from === n || bridge.to === n)) { closeWireMenu(); closeStep(); clearBridge(); }
      if (drag?.n === n) drag = null;
      if (line?.n === n) line = null;
      else if (line?.over === n) line.over = null;
    },
  });
  function enter(n) {
    if (!n) return;
    if (n.off) canvas.use('attention').fly(n);
    if (canvas.use('window')?.canEditText?.(n.id)) {
      canvas.use('window').editText(n.id);
      return;
    }
    canvas.use('window').setFocus(n);
  }
  function closePipelines() {
    const pipelines = canvas.use('pipelines');
    if (!pipelines?.isOpen()) return false;
    pipelines.close();
    canvas.use('window').setFocus(canvas.focused, { keys: false });
    return true;
  }
  function exit() {
    const held = canvas.owner();
    if (held.kind === 'dialog') return false;
    if (closePipelines()) return true;
    if (held.kind === 'form') formOf(held.element)?.away();
    else if (held.kind === 'list') { closeRing(); closeWireMenu(); clearBridge(); canvas.use('list').close(false); canvas.use('menu').close(false); }
    else if (held.kind !== 'canvas') {
      const n = canvas.nodes.get(held.element?.dataset.id) ?? canvas.focused;
      canvas.use('window').setFocus(n, { keys: false });
    }
  }
  function key(event, held, row) {
    if (held.kind === 'dialog') return;
    if (row?.action === 'journal' && (held.kind === 'object' || held.kind === 'control'))
      return event.repeat || canvas.use('journal').toggle();
    if (row?.action === 'secrets' && (held.kind === 'object' || held.kind === 'control'))
      return event.repeat || canvas.use('secrets')?.toggle();
    if (row?.action === 'cancel' && (canvas.use('keys-sheet').close() || closePipelines())) return true;
    const nonTextHand = held.kind !== 'canvas' && held.kind !== 'text' && held.kind !== 'frame';
    if (row?.action === 'cancel' && (nonTextHand || held.element?.closest?.('.float-secrets')) && canvas.use('secrets')?.close()) {
      canvas.use('window').setFocus(canvas.focused, { keys: false });
      return true;
    }
    if (row?.action === 'cancel' && (nonTextHand || held.element?.closest?.('.float-journal')) && canvas.use('journal')?.close()) {
      canvas.use('window').setFocus(canvas.focused, { keys: false });
      return true;
    }
    if (event.key === 'Escape' && (drag || line || stepDrag)) { cancel(); return true; }
    if (held.kind === 'object') {
      if (event.key === 'Escape' && !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) { exit(); return true; }
      if (!event.metaKey && !event.ctrlKey && !event.altKey
        && (event.key.length === 1 || !event.shiftKey && ['Tab', 'Backspace', 'Delete'].includes(event.key))) return true;
      return;
    }
    if (held.kind !== 'canvas' || event.metaKey || event.ctrlKey || event.altKey || event.key.length !== 1) return;
    if (!row) return true;
  }
  async function undone(from) {
    await reportEdit('fixed', hand => hand ? hand[from]() : { said: [{ code: from === 'undo' ? 'UNDO_EMPTY' : 'REDO_EMPTY' }] });
  }
  canvas.provide('hands', { choose, prepareChoice, pickActor, windowAt, wireAt, removed, removeWindow,
    triggerWindow, duplicateWindow, copyWebhookUrl,
    selectedWindows: () => [...selected].filter(n => canvas.nodes.get(n.id) === n),
    selectMode: () => selectMode, setSelectMode, clearSelection, groupSelection, deleteSelection,
    closeRing, closeOverlays,
    abortTouch, removeStep: (e, hold, at) => restepped(e, hold, null, at),
    lit: e => hover === e || pins.has(e.id), say, key, actions: Object.freeze({
    undo: () => { void undone('undo'); },
    redo: () => { void undone('redo'); },
    cancel,
    delete: () => {
      if (selected.size >= 2) { void deleteSelection('fixed'); return; }
      const n = canvas.focused ?? [...selected][0];
      if (!n || !author()) return;
      if (n.off || n._pl?.vis === false || n._pl?.want === 0) say({ said: [{ code: 'DELETE_NOT_VISIBLE' }] }, 'fixed');
      else void removeWindow(n, 'fixed');
    },
    duplicate: () => {
      const n = canvas.focused ?? (selected.size === 1 ? [...selected][0] : null);
      if (n && author()) void duplicateWindow(n, 'fixed');
    },
    create: () => {
      if (!canvas.stopped && author()) canvas.use('list').open(canvas.mouse);
    },
    confirm: () => enter(canvas.focused),
    exit,
    'fit-all': () => canvas.fitAll(),
    journal: () => canvas.use('journal').toggle(),
    secrets: () => canvas.use('secrets')?.toggle(),
    board: () => canvas.theme(canvas.theme() === 'dark' ? 'light' : 'dark'),
    help: () => canvas.use('keys-sheet').open(),
  }) });
}
