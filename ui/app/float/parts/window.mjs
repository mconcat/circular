import { sameReading } from '../../renderer/join-cell.mjs';
import { renderView } from '../../renderer/view-registry.mjs';
import { views } from '../../renderer/views.mjs';
import { display } from '../../renderer/record-text.mjs';
import fallback from '../faces/fallback.mjs';
import { faceKit, markReason, css as kitCss } from '../faces/_kit.mjs';
import { domId } from '../../renderer/query.mjs';
import { DOUBLE_TAP_MS, FAR, HAND, SLOP, TAP_SLOP, stageBox } from '../core.mjs';
import { runWords } from '../../renderer/record-words.mjs';
import { pauseLabel, forcePauseLabel, reasonText, deadLetterReasonParts, detailText, healthIssueCode } from '../../renderer/reasons.mjs';

const SURFACES = {
  alive: { standing: 'raised', rank: 3 },
  idle: { standing: 'raised', rank: 3 },
  waiting: { standing: 'raised', rank: 0 },
  backpressure: { standing: 'raised', rank: 0 },
  paused: { standing: 'raised', rank: 3 },
  bypassed: { standing: 'raised', rank: 3 },
  muted: { standing: 'raised', rank: 3 },
  retired: { standing: 'sunken', rank: 3 },
  dead: { standing: 'sunken', rank: 1 },
  failed: { standing: 'sunken', rank: 1 },
  not_standing: { standing: 'sunken', rank: 1 },
  unobserved: { standing: 'outline', rank: 3 },
  empty: { standing: 'raised', rank: 3 },
  prototype: { standing: 'raised', rank: 3 },
  inside_failed: { standing: 'raised', rank: 1 },
};
const OUTLINE = { standing: 'outline', rank: 3 };
const RESTING = new Set(['alive', 'idle', 'empty']);
const droppedSub = s => {
  if (!s.dropped) return;
  const why = deadLetterReasonParts(s.dropped.reason);
  return { sub: runWords.dropped(s.dropped.count, why.head), dropped: why };
};
const PLATES = [
  { kind: 'retired', holds: s => s.retirement, word: s => s.retirement.word },
  { kind: 'failed', holds: s => s.state === 'failed', word: s => s.code, sub: s => s.issue ? reasonText(s.issue.code) : '', call: 1 },
  { kind: 'innerFailed', holds: s => !s.last && s.inner?.failed > 0, call: 1, word: s => runWords.innerFailed(s.inner.failed) },
  { kind: 'innerApproval', holds: s => !s.last && s.inner?.approval > 0, call: 0, mark: runWords.approval, word: s => runWords.innerApproval(s.inner.approval), tone: 'hum' },
  { kind: 'unobserved', holds: s => s.state === 'unobserved', word: s => s.code },
  { kind: 'binding', holds: s => s.state === 'waiting' && s.reasons.includes('harness_unbound'), word: () => runWords.waitingBinding, mark: runWords.binding, tone: 'hum', call: 0 },
  { kind: 'updateHarness', holds: s => s.state === 'waiting' && s.reasons.includes('harness_version_unsupported'), word: () => runWords.updateHarness, mark: runWords.updateHarness, tone: 'hum', call: 0 },
  { kind: 'approval', holds: s => s.state === 'waiting' && s.asks > 0, word: () => runWords.waitingApproval, mark: runWords.approval, tone: 'hum', call: 0 },
  { kind: 'forced', holds: s => s.run?.force === true && (RESTING.has(s.state) || (s.state === 'waiting' && !s.reasons.length)),
    word: () => forcePauseLabel, sub: s => s.interrupted ? runWords.interrupted(s.interrupted) : '' },
  { kind: 'paused', holds: s => s.run?.force === false && RESTING.has(s.state), word: () => pauseLabel, detail: droppedSub },
  { kind: 'resting', holds: s => RESTING.has(s.state), word: () => '', detail: droppedSub },
];
function plateOf(s) {
  const row = s && PLATES.find(held => held.holds(s));
  return row ? { kind: row.kind, word: row.word(s), mark: row.mark, sub: row.sub?.(s) ?? '', tone: row.tone ?? '', call: row.call, ...row.detail?.(s) }
    : { kind: '', word: s?.code ?? '', sub: s?.phrase ?? '', tone: '' };
}
const CARRY = 3.4;
const GAP = 9, JUMP = 120;
const sameFaceReading = (a, b) => sameReading(a, b, true);

const faceFor = view => view?.floating ? view.floating.face ?? null : fallback;
const joined = (node, ctx, input = views.of(node.viewKind.kind).input) => ({ config: display(node.declaration?.config), ...node,
  ...input?.(node, ctx) });
function faceData(node, ctx) {
  const view = views.of(node.viewKind.kind), face = faceFor(view);
  if (!face) return { face, d: null };
  if (face === fallback) return { face, d: fallback.data(node) };
  return { face, d: view.floating.data(joined(node, ctx, view.floating.input), ctx) };
}
const cropOf = (face, n) => typeof face.crop === 'function' ? !!face.crop(n) : !!face.crop;
function drawScreen(n, view, card) {
  n.el.dataset.material = view.floating.material;
  n.crop = !!view.floating.crop;
  n.face.innerHTML = renderView(views, card);
}
const ASIDE = new Set(['VIEW_KIND_UNREGISTERED', 'VIEW_ACTOR_TYPE_UNREGISTERED']);
function viewReasons(node, face) {
  const code = node.viewKind?.code, kind = node.presentation?.view?.kind ?? null;
  return [...(face === fallback && !ASIDE.has(code) ? ['VIEW_NOT_ON_FLOATING_CANVAS'] : []), ...(code ? [code] : [])]
    .map(reason => ({ kind, code: reason }));
}

export default function install(canvas) {
  const { signal } = canvas;
  const doc = canvas.stage.ownerDocument;
  const layer = canvas.el('div', 'window-plates');
  canvas.nodesEl.after(layer);
  const windows = new WeakMap();
  const openings = new Map();
  const surface = state => state?.retirement ? SURFACES.retired : Object.hasOwn(SURFACES, state?.state) ? SURFACES[state.state] : OUTLINE;
  const tone = state => plateOf(state).tone;
  function fillPlate(el, { name, state, sub, fail, refused }) {
    const plate = plateOf(state);
    el.dataset.standing = surface(state).standing;
    if (plate.kind) el.dataset.plate = plate.kind;
    else delete el.dataset.plate;
    el.dataset.tone = plate.tone;
    el.title = [state?.text, plate.kind === 'failed' && state.issue?.detail && detailText(state.issue.detail), plate.dropped?.whole, fail?.whole, refused?.whole].filter(Boolean).join(' · ');
    el.dataset.reason = plate.dropped?.code ?? (plate.kind === 'failed' && state.issue ? healthIssueCode(state.issue) : null) ?? (state?.reasons ?? []).join(' ');
    if (!el.firstElementChild) el.append(canvas.el('b'), canvas.el('span', 'st'), canvas.el('span', 'ph'), canvas.el('i'), canvas.el('i', 'x'), canvas.el('i', 'role'));
    const heading = sub?.toLowerCase() === name.toLowerCase() ? '' : sub;
    const flags = state?.flags?.filter(word => word !== plate.word) ?? [];
    const detail = [plate.sub, fail?.head, ...flags].filter(Boolean).join(' · ');
    const slots = [name, plate.word, detail, heading, refused ? `× ${refused.text}` : '', state?.boundary && runWords.boundary(state.boundary)].map(text => text ?? '');
    const letters = [...el.children].filter(slot => !slot.matches('input'));
    letters.forEach((slot, i) => { if (slot.textContent !== slots[i]) slot.textContent = slots[i]; });
    if (refused) markReason(letters[4], refused);
    else { delete letters[4].dataset.reason; letters[4].removeAttribute('title'); }
  }
  function plateSize(words) {
    const probe = canvas.el('div', 'plate');
    probe.style.visibility = 'hidden';
    fillPlate(probe, words);
    layer.append(probe);
    const size = { w: probe.offsetWidth, h: probe.offsetHeight };
    probe.remove();
    return size;
  }
  const { kit, frame: followTip, close: closeKit } = faceKit(canvas, { marks: layer,
    reasons: n => windows.get(n)?.reasons ?? [], stream: n => windows.get(n)?.handle });
  const win = doc.defaultView;
  let held = null;
  let releasedPlate = null;
  let lastTap = null, renamedAt = -Infinity;
  function abortTouch() {
    held = releasedPlate = lastTap = null;
  }
  const hold = (event, n) => {
    const slop = event.pointerType === 'touch' ? TAP_SLOP : SLOP;
    held = n && !event.button ? { n, id: event.pointerId, x: event.clientX, y: event.clientY, slop, touch: event.pointerType === 'touch' } : null;
  };
  const plateOwner = plate => plate && [...canvas.nodes.values()].find(n => n.plate === plate);
  layer.addEventListener('pointerdown', event => {
    releasedPlate = null;
    if (event.pointerType !== 'touch') { lastTap = null; renamedAt = -Infinity; }
    hold(event, !event.target.closest?.(HAND) && plateOwner(event.target.closest?.('.plate')));
  }, { capture: true, signal });
  win.addEventListener('pointermove', event => {
    if (held?.id === event.pointerId && Math.hypot(event.clientX - held.x, event.clientY - held.y) > held.slop) abortTouch();
  }, { signal });
  const pressEnd = event => {
    if (held?.id !== event.pointerId) return;
    const { n, x, y, slop, touch } = held;
    held = null;
    if (event.type !== 'pointerup' || canvas.nodes.get(n.id) !== n || Math.hypot(event.clientX - x, event.clientY - y) > slop) {
      lastTap = null;
      return;
    }
    kit.setFocus(n, { keys: false });
    releasedPlate = { n, touch };
  };
  win.addEventListener('pointerup', pressEnd, { signal });
  win.addEventListener('pointercancel', pressEnd, { signal });
  layer.addEventListener('click', event => {
    const released = releasedPlate;
    releasedPlate = null;
    if (!released || event.target.closest?.('.plate') !== released.n.plate) return;
    const { n, touch } = released;
    if (touch) {
      if (lastTap?.n === n && event.timeStamp - lastTap.time <= DOUBLE_TAP_MS) {
        lastTap = null;
        renamedAt = event.timeStamp;
        canvas.use('sheet')?.close();
        startRename(n.plate, n);
      } else {
        lastTap = { n, time: event.timeStamp };
        canvas.use('sheet')?.toggle(n.id);
      }
      return;
    }
    if (event.detail === 1) canvas.use('sheet')?.toggle(n.id);
  }, { signal });
  let naming = null;
  const unname = () => {
    if (!naming) return;
    const { n, field } = naming;
    naming = null;
    field.remove();
    if (n._pl) n._pl.dirty = true;
    canvas.want();
  };
  function acceptName() {
    if (!naming) return;
    const { n, field } = naming;
    const typed = field.value, box = n.plate.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
    unname();
    const author = canvas.use('author');
    if (!author || canvas.nodes.get(n.id) !== n) return;
    void author.rename(n.node.id, typed).then(answer =>
      canvas.use('hands').say(answer, { x: box.left - stage.left, y: box.bottom - stage.top }));
  }
  function startRename(plate, n) {
    if (!n || !canvas.use('author') || n.el.classList.contains('gh')) return;
    acceptName();
    const shown = plate.querySelector(':scope > b')?.textContent ?? '', field = canvas.el('input');
    field.value = n.node.presentation?.label ?? '';
    field.placeholder = shown;
    field.spellcheck = false;
    field.enterKeyHint = 'done';
    field.setAttribute('aria-label', 'Name');
    plate.prepend(field);
    naming = { n, field };
    if (n._pl) n._pl.dirty = true;
    canvas.want();
    field.focus({ preventScroll: true });
    field.select();
    field.addEventListener('blur', acceptName, { signal });
    field.addEventListener('keydown', key => {
      if (key.key !== 'Enter' && key.key !== 'Escape') return;
      key.preventDefault();
      key.stopPropagation();
      if (key.key === 'Escape') unname();
      else acceptName();
    }, { signal });
  }
  layer.addEventListener('dblclick', event => {
    if (event.timeStamp - renamedAt <= DOUBLE_TAP_MS) return;
    const plate = !event.target.closest?.(HAND) && event.target.closest?.('.plate');
    startRename(plate, plateOwner(plate));
  }, { signal });

  let editingText = null;
  function closeTextEditor() {
    if (!editingText) return false;
    const { wrap } = editingText;
    editingText = null;
    wrap.remove();
    canvas.want();
    return true;
  }
  const canEditText = id => {
    const n = canvas.nodes.get(id), author = canvas.use('author');
    return !!(n?.node?.type === 'text' && n.node.declaration && author && !author.readOnly() && !n.el.classList.contains('gh'));
  };
  function editText(id) {
    const n = canvas.nodes.get(id);
    if (!canEditText(id)) return false;
    if (editingText?.n === n) { editingText.area.focus({ preventScroll: true }); return true; }
    closeTextEditor();
    const cfg = n.node.declaration.config ?? {}, format = cfg.format === 'json' ? 'json' : 'text';
    const wrap = canvas.el('div', 'inline-text-editor');
    wrap.dataset.hand = '';
    wrap.dataset.format = format;
    const area = canvas.el('textarea');
    area.value = typeof cfg.text === 'string' ? cfg.text : '';
    area.spellcheck = format !== 'json';
    area.placeholder = format === 'json' ? '{\n  "key": "value"\n}' : 'Enter text…';
    const bar = canvas.el('div', 'ite-bar');
    const badge = canvas.el('span', 'ite-badge', format);
    const err = canvas.el('span', 'ite-err');
    err.hidden = true;
    const spacer = canvas.el('span', 'ite-spacer');
    const cancelBtn = canvas.el('button', '', 'Cancel');
    cancelBtn.type = 'button';
    const saveBtn = canvas.el('button', 'primary', 'Save');
    saveBtn.type = 'button';
    bar.append(badge, err, spacer, cancelBtn, saveBtn);
    wrap.append(area, bar);
    for (const type of ['pointerdown', 'dblclick', 'wheel']) wrap.addEventListener(type, e => e.stopPropagation());
    let saving = false;
    const save = async () => {
      if (saving) return;
      const author = canvas.use('author');
      if (!author || canvas.nodes.get(n.id) !== n) { closeTextEditor(); return; }
      saving = true;
      saveBtn.disabled = cancelBtn.disabled = true;
      err.hidden = true;
      const currentCfg = n.node.declaration.config ?? {};
      const nextCfg = { ...currentCfg, text: area.value };
      const answer = await author.configure(n.node.id, n.node.declaration, nextCfg, n.node.declaration.configRefs);
      saving = false;
      if (editingText?.wrap !== wrap) return;
      saveBtn.disabled = cancelBtn.disabled = false;
      if (answer?.refusal) {
        err.textContent = answer.refusal.message || reasonText(answer.refusal.code);
        err.title = err.textContent;
        err.hidden = false;
        return;
      }
      closeTextEditor();
      canvas.use('window').setFocus(n, { keys: false });
    };
    cancelBtn.addEventListener('click', () => {
      closeTextEditor();
      canvas.use('window').setFocus(n, { keys: false });
    });
    saveBtn.addEventListener('click', () => { void save(); });
    area.addEventListener('keydown', e => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeTextEditor();
        canvas.use('window').setFocus(n, { keys: false });
      } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        e.stopPropagation();
        void save();
      }
    });
    n.face.append(wrap);
    editingText = { n, wrap, area };
    canvas.want();
    area.focus({ preventScroll: true });
    return true;
  }
  canvas.nodesEl.addEventListener('dblclick', event => {
    const el = event.target.closest?.('.node');
    if (!el || event.target.closest?.('.rim') || event.target.closest?.(HAND)) return;
    const n = canvas.nodes.get(el.dataset.id);
    if (n && canEditText(n.id)) {
      event.preventDefault();
      event.stopPropagation();
      editText(n.id);
    }
  }, { signal });

  const sheets = [kitCss, fallback.css, ...new Set(views.all().map(entry => entry.floating?.face?.css).filter(Boolean))];
  const ready = Promise.all(sheets.map(href => new Promise((resolve, reject) => {
    const link = doc.createElement('link');
    link.rel = 'stylesheet';
    link.href = href;
    link.onload = resolve;
    link.onerror = () => reject(Object.assign(new Error(`stylesheet not loaded: ${href}`), { code: 'DISPLAY_FAILED' }));
    doc.head.append(link);
  })));
  const inited = new Set();
  const inFlight = n => !!canvas.use('wire')?.inFlight(n);

  function material(n) {
    const plate = plateOf(n.state);
    n.el.dataset.standing = surface(n.state).standing;
    if (n.state?.state) n.el.dataset.state = n.state.state;
    else delete n.el.dataset.state;
    if (plate.kind) n.el.dataset.plate = plate.kind;
    else delete n.el.dataset.plate;
    const depth = Math.max(.75, Math.min(1.4, .75 + (n.p - .955) / .095 * .65));
    n.el.style.setProperty('--dk', depth.toFixed(3));
  }
  function dataOf(n, face) {
    const { d } = faceData(n.node, n.actor.viewContext);
    return n.onType && !n.context.live ? { ...d, code: n.context.code ?? 'READ_UNAVAILABLE' } : d;
  }
  function writeView(n, w, d) {
    n.crop = cropOf(w.face, n);
    w.reasons = viewReasons(n.node, w.face);
    if (w.reasons.length) n.el.dataset.reason = w.reasons.map(({ code }) => code).join(' ');
    else delete n.el.dataset.reason;
    if (!w.face.sub) n.sub = d?.sub ?? '';
  }
  const streamContext = n => ({ ...n.context, enter: () => kit.setFocus(n),
    stood: () => {
      const held = canvas.owner();
      if (held.element === n.el && (held.kind === 'frame' || doc.activeElement === n.face)) kit.setFocus(n);
    },
    exit: () => canvas.use('hands').actions.exit() });
  function buildWindow(n) {
    if (n.view?.floating?.keys) n.face.tabIndex = -1; else n.face.removeAttribute('tabindex');
    const face = faceFor(n.view);
    const w = { face, handle: null, joined: null, next: null, reasons: [] };
    windows.set(n, w);
    if (!face) {
      delete n.el.dataset.anchor;
      delete n.el.dataset.reason;
      w.joined = joined(n.node, n.actor.viewContext);
      drawScreen(n, n.view, w.joined);
      material(n);
      if (!n.context?.historical) w.handle = n.view.stream?.(n.el, w.joined, streamContext(n));
      if (w.handle) signal.addEventListener('abort', () => {
        w.handle.update(w.joined, { ...streamContext(n), live: false, code: signal.reason.code });
      }, { once: true, signal: kit.signal(n) });
      n.view.update?.(n.el, w.joined, 0, { viewStream: () => n.context });
      return;
    }
    if (!inited.has(face)) { inited.add(face); face.init?.(kit); }
    n.onType = face !== fallback && n.view.submit ? entered => n.context.inject(entered) : undefined;
    n.onMount = face !== fallback && n.view.traits?.injects ? () => n.context.ensureMount() : undefined;
    n.data = dataOf(n, face);
    writeView(n, w, n.data);
    material(n);
    face.build(n, kit);
  }
  function closeBody(n) {
    const w = windows.get(n);
    w?.handle?.close();
    closeKit(n);
    n.onType = undefined;
    n.onMount = undefined;
    n.data = undefined;
    n.sub = undefined;
    n.t = undefined;
    n.face.replaceChildren();
    n.el.classList.remove('ins-far', 'void');
    n.el.style.removeProperty('--occ-h');
    n._insFar = undefined;
  }
  function updateWindow(n, previous) {
    const sameView = previous.view?.kind === n.view?.kind;
    const changedStream = n.view?.stream && previous.context?.historical !== n.context?.historical;
    if (changedStream || (previous.view !== n.view && !(sameView && n.face.contains(doc.activeElement)))) {
      closeBody(n);
      buildWindow(n);
      return;
    }
    material(n);
    const w = windows.get(n);
    if (!w.face) {
      w.joined = joined(n.node, n.actor.viewContext);
      w.handle?.update(w.joined, streamContext(n));
      n.view.update?.(n.el, w.joined, 0, { viewStream: () => n.context });
      return;
    }
    const d = dataOf(n, w.face);
    writeView(n, w, d);
    if (inFlight(n)) { w.next = d; return; }
    w.next = null;
    hand(n, w, d);
  }
  let faceChanged = false;
  function hand(n, w, d) {
    const same = sameFaceReading(d, n.data);
    n.data = d;
    if (!same) {
      w.face.update(n, 'data', kit);
      faceChanged = true;
    }
  }
  const faceOf = n => windows.get(n)?.face;
  function writePlate(n) {
    fillPlate(n.plate, { name: n.name || n.id, state: n.state, sub: n.sub, fail: n.data?.fail, refused: canvas.use('sheet')?.refusal(n.id) });
    if (n.plate.parentNode !== layer) {
      n.plate.querySelector('b').id = n.el.getAttribute('aria-labelledby');
      layer.append(n.plate);
      canvas.pressable(n.plate, { state: { pressed: canvas.focused === n } });
    }
    n._pl ??= { k: null, pos: null, vis: null, lw: 0, lh: 0, a: null };
    n._pl.dirty = true;
  }
  let lineH = null;
  const plateH = n => lineH ??= plateSize({ name: n.name || n.id, state: n.state, sub: n.sub, fail: n.data?.fail }).h;
  const platesMove = () => [...canvas.nodes.values()].some(n => n._pl?.vis && (n._pl.jump || n._pl.dirty || n._pl.a !== n._pl.want));
  function lead(ctx, l, opacity) {
    ctx.globalAlpha = opacity;
    ctx.strokeStyle = ctx.fillStyle = l.color;
    ctx.beginPath();
    ctx.moveTo(l.wx, l.wy);
    ctx.lineTo(l.lx, l.ly);
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(l.wx, l.wy, l.r, 0, 7);
    ctx.fill();
  }
  function bodies({ reserve }) {
    for (const n of canvas.nodes.values()) {
      if (!n.g || n.off) continue;
      reserve(n._pl.body);
      if (n.bandH && !n.el.classList.contains('gh')) {
        reserve({ x: n.g.x - n.g.hw, y: n.g.y + n.g.hh, w: 2 * n.g.hw, h: canvas.bandPx(n) });
      }
    }
  }
  function measurePlate(n) {
    const q = n._pl, w = n.plate.offsetWidth, h = n.plate.offsetHeight;
    const changed = w !== q.lw || h !== q.lh;
    Object.assign(q, { lw: w, lh: h, dirty: false });
    return changed;
  }
  function measurePlates() {
    const still = canvas.dragging || canvas.reduce;
    for (const n of canvas.nodes.values()) {
      const q = n._pl, g = n.g;
      if (!q || !g) continue;
      const cs = n.cs ?? g.s;
      const far = g.s < FAR, called = plateOf(n.state).call != null || canvas.focused === n;
      const ps = far ? 1 : cs < 1 ? Math.min(1, 1.6 * cs) : cs;
      const want = !far || called || 2 * Math.min(g.hw, g.hh) >= CARRY * plateH(n) ? 1 : 0;
      const step = canvas.dt / JUMP;
      q.want = want;
      q.a = n.off || still || q.a == null ? want : Math.max(q.a - step, Math.min(q.a + step, want));
      const opacity = (g.s < .12 ? called ? .75 : 0 : g.s < .2 ? .75 : 1) * q.a;
      const visible = !n.off && opacity > 0;
      if (visible !== q.vis) {
        canvas.relayout();
        q.vis = visible;
        n.plate.style.display = visible ? '' : 'none';
        if (visible) q.dirty = true;
        else { q.k = null; q.pos = null; q.leader = null; }
      }
      if (!visible) continue;
      const resized = q.dirty && measurePlate(n);
      if (resized || q.ps !== ps || q.jump) canvas.relayout();
      q.ps = ps;
      n.plate.style.opacity = String(opacity);
    }
  }
  function placePlates({ choose, reserve, intersects }) {
    const still = canvas.dragging || canvas.reduce;
    const items = [...canvas.nodes.values()].filter(n => n._pl?.vis)
      .sort((a, b) => surface(a.state).rank - surface(b.state).rank);
    for (const n of items) {
      const q = n._pl, { body: r, ps } = q;
      const round = n.el.dataset.material === 'glyph';
      const lw = q.lw * ps, lh = q.lh * ps, gap = GAP * Math.max(.6, Math.min(1, ps));
      const candidates = [
        [r.x, r.y + r.h + gap], [r.x + r.w - lw, r.y + r.h + gap],
        [r.x + r.w + gap, r.y + r.h - lh], [r.x + r.w + gap, r.y],
        [r.x - lw - gap, r.y + r.h - lh], [r.x, r.y - lh - gap],
        [r.x + 24 * ps, r.y + r.h + gap + lh + 4], [r.x - lw - gap, r.y],
      ];
      if (round) candidates.unshift([r.x + r.w / 2 - lw / 2, r.y + r.h + gap]);
      const origins = candidates.map(([x, y], k) => ({ x, y, k }));
      if (origins[q.k]) origins.unshift(...origins.splice(q.k, 1));
      const best = choose(origins, lw, lh, { inset: 4 }), bestIndex = best.k;
      if (q.k != null && q.k !== bestIndex && q.pos && !still) {
        q.jump = { dx: q.pos.x - best.x, dy: q.pos.y - best.y, at: canvas.t };
      }
      q.k = bestIndex;
      let x = best.x, y = best.y;
      if (q.jump) {
        const u = (canvas.t - q.jump.at) / JUMP;
        if (u >= 1 || still) q.jump = null;
        else {
          x += q.jump.dx * (1 - u) * (1 - u);
          y += q.jump.dy * (1 - u) * (1 - u);
        }
      }
      if (q.jump && intersects({ x, y, w: lw, h: lh })) {
        q.jump = null;
        x = best.x;
        y = best.y;
      }
      q.pos = { x, y, w: lw, h: lh };
      reserve(q.pos);
      n.plate.style.transform = `translate(${x}px,${y}px) scale(${ps})`;
      const lx = Math.max(x, Math.min(r.x + r.w / 2, x + lw));
      const ly = Math.max(y, Math.min(r.y + r.h / 2, y + lh));
      let wx = Math.max(r.x, Math.min(lx, r.x + r.w));
      let wy = Math.max(r.y, Math.min(ly, r.y + r.h));
      if (round) {
        const cx = r.x + r.w / 2, cy = r.y + r.h / 2, d = Math.hypot(lx - cx, ly - cy) || 1;
        wx = cx + (lx - cx) / d * r.w / 2;
        wy = cy + (ly - cy) / d * r.w / 2;
      }
      const role = tone(n.state);
      q.leader = Math.hypot(lx - wx, ly - wy) > 2
        ? { wx, wy, lx, ly, color: canvas.color(role ? `k-${role}` : 'ink3'), r: 2 * Math.max(.6, Math.min(1, ps)) } : null;
    }
  }
  function drawLeaders(ctx) {
    ctx.lineWidth = 1;
    for (const n of canvas.nodes.values()) if (n._pl?.vis && n._pl.leader) lead(ctx, n._pl.leader, Number(n.plate.style.opacity));
    ctx.globalAlpha = 1;
  }
  function opening(n, info) {
    if (canvas.reduce || info.went) return;
    n.el.classList.add('gh');
    n.plate.classList.add('gh-p');
    openings.set(n, { at: info.boot ? null : performance.now() + 240, lit: false, kids: null });
  }
  function frame(t) {
    let shown = 0;
    for (const [n, opening] of openings) if (opening.at === null) opening.at = n.g && !n.off && n.g.s >= FAR ? t + 260 + shown++ * 70 : t;
    for (const [n, opening] of openings) {
      if (t < opening.at) continue;
      if (!opening.lit) {
        opening.lit = true;
        canvas.relayout();
        n.el.classList.remove('gh');
        n.plate.classList.remove('gh-p');
        n._pl.dirty = true;
        n.el.classList.add('l1');
        const box = n.face.children.length === 1 && n.face.firstElementChild.children.length
          ? n.face.firstElementChild : n.face;
        opening.kids = [...box.children].slice(0, 12);
      }
      if (t < opening.at + 50) continue;
      n.el.classList.remove('l1');
      opening.kids.forEach((child, i) => {
        child.style.opacity = t >= opening.at + 50 + 40 + i * 40 ? '' : '0';
      });
      if (t >= opening.at + 50 + 40 + (opening.kids.length - 1) * 40) openings.delete(n);
    }
  }
  function measureFaces(t, refresh) {
    refresh ||= faceChanged || platesMove();
    faceChanged = false;
    if (refresh) for (const n of canvas.nodes.values()) {
      if (!n.g) continue;
      n.el.classList.toggle('z-far', n.g.s < .2);
      n.el.classList.toggle('z-crop', n.cs > n.g.s);
      const vis = String(n.g.s / n.cs);
      if (n.el.style.getPropertyValue('--vis') !== vis) n.el.style.setProperty('--vis', vis);
      const face = faceOf(n);
      if (face?.draw && !n.off) face.draw(n, t, kit);
      const q = n._pl;
      const body = kit.painted(n), last = q.body;
      if (!last || last.x !== body.x || last.y !== body.y || last.w !== body.w || last.h !== body.h) {
        n._pl.body = body;
        canvas.relayout();
      }
    }
    if (refresh) measurePlates();
    followTip();
  }
  function print(card, ctx, size, into, g, t) {
    const view = views.of(card.viewKind.kind), face = faceFor(view);
    const p = { id: card.id, name: card.name, node: card, w: size.width, h: size.height, g: null, cs: 1, bw: 0, bh: 0 };
    p.el = canvas.el('div', 'node ins-print');
    p.el.inert = true;
    p.el.setAttribute('aria-hidden', 'true');
    p.viewport = canvas.el('div', 'window-body');
    p.face = canvas.el('div', 'face');
    p.plate = canvas.el('div', 'plate');
    p.face.style.width = `${p.w}px`;
    p.face.style.height = `${p.h}px`;
    p.viewport.append(p.face);
    p.el.append(p.viewport);
    into.append(p.el);
    let caret = null;
    if (!face) {
      drawScreen(p, view, joined(card, ctx));
      caret = view.floating.caret?.(p.face) ?? null;
    } else {
      if (!inited.has(face)) { inited.add(face); face.init?.(kit); }
      p.data = faceData(card, ctx).d;
      p.crop = cropOf(face, p);
      face.build(p, kit);
    }
    const printed = {
      el: p.el,
      place(g, t) {
        p.g = g;
        p.cs = canvas.call('zoomStage', p, g);
        const box = stageBox(p.w, p.h, g.s, p.cs);
        if (p.bw !== box.w || p.bh !== box.h) {
          p.bw = box.w;
          p.bh = box.h;
          p.el.style.width = `${box.w}px`;
          p.el.style.height = `${box.h}px`;
        }
        p.el.style.transform = `scale(${p.cs.toFixed(4)})`;
        face?.draw?.(p, t, kit);
      },
      painted: () => kit.painted(p),
      close() {
        caret?.();
        closeKit(p);
        p.el.remove();
      },
    };
    printed.place(g, t);
    return printed;
  }
  const told = (n, what) => { const face = faceOf(n); if (face && n.data) face.update(n, what, kit); };
  canvas.part('window', {
    buildWindow, updateWindow, plate: writePlate, opening, print,
    advanceFrame: frame, beforePlacement: measureFaces,
    measurePlacement(add) { add(0, bodies); add(2, placePlates); },
    drawOver: drawLeaders,
    moving: () => openings.size > 0 || platesMove(),
    onState(n) { material(n); told(n, 'state'); canvas.relayout(); },
    onTheme() {
      canvas.relayout();
      for (const n of canvas.nodes.values()) {
        const w = windows.get(n);
        if (!w) continue;
        if (w.face) { told(n, 'theme'); continue; }
        w.handle?.update(w.joined, streamContext(n));
        n.view.update?.(n.el, w.joined, 0, { viewStream: () => n.context });
      }
    },
    onFonts() {
      lineH = null;
      for (const n of canvas.nodes.values()) {
        if (n._pl) n._pl.dirty = true;
        told(n, 'fonts');
      }
    },
    onResize(n) {
      const w = windows.get(n);
      if (!w?.face) return;
      n.crop = cropOf(w.face, n);
      told(n, 'resize');
    },
    onLanded(n, row, e, role) { const face = faceOf(n); if (face?.landed && n.data) face.landed(n, row, e, role, kit); },
    onRecorded(n) {
      const w = windows.get(n);
      if (!w?.next) return;
      const d = w.next;
      w.next = null;
      hand(n, w, d);
      writePlate(n);
    },
    onSent(e, role) {
      const n = canvas.nodes.get(e.from), face = n && faceOf(n);
      if (face?.sent && n.data && e.q) face.sent(n, e, role, kit);
    },
    onFocus(n, previous) {
      canvas.relayout();
      if (previous) canvas.pressable(previous.plate, { state: { pressed: false } });
      if (n) canvas.pressable(n.plate, { state: { pressed: true } });
    },
    onRemove(n) {
      if (naming?.n === n) unname();
      if (editingText?.n === n) closeTextEditor();
      canvas.relayout();
      openings.delete(n);
      closeBody(n);
      windows.delete(n);
      n.plate.remove();
    },
    size(node, ctx, state, prior) {
      const { face, d } = faceData(node, ctx);
      const declared = !!node.presentation?.size, name = node.title || domId(node.id), round = !!face?.round;
      const sub = face?.sub ? face.sub(name, d) : face ? d?.sub ?? '' : '';
      const refused = canvas.use('sheet')?.refusal(domId(node.id));
      const was = prior?.face, said = prior?.plate;
      const body = !face ? null : was && was.face === face && was.declared === declared && sameFaceReading(was.d, d) ? was
        : { face, d, declared, ...(declared ? {} : face.size(d, kit)) };
      const words = { name, state, sub, fail: d?.fail, refused };
      const plate = said && Object.keys(words).every(key => sameFaceReading(said[key], words[key])) ? said
        : { ...words, ...plateSize(words) };
      if (prior && body === (prior.face ?? null) && plate === said) return prior;
      const material = round ? 'glyph' : face ? null : views.of(node.viewKind.kind).floating.material;
      return { ...(face ? { face: body, min: floor(face) } : {}), plate, round, band: canvas.use('wire').bandH(material) };
    },
  });
  function floor(face) {
    if (!face.round) return { width: 60, height: 44 };
    const { w, h } = face.size();
    return { width: w, height: h };
  }
  canvas.provide('window', {
    abortTouch,
    canEditText,
    editText,
    closeTextEditor,
    pressed(target) {
      if (lastTap && !lastTap.n.plate.contains(target)) lastTap = null;
      if (naming && target !== naming.field) acceptName();
      if (editingText && !editingText.wrap.contains(target)) closeTextEditor();
    },
    isGhost: n => !!n?.el.classList.contains('gh'),
    plate: n => plateOf(n.state),
    setFocus: kit.setFocus,
    room(width, plate, { round, band }) {
      const below = band + GAP + plate.h, wider = Math.max(0, plate.w - width);
      return round ? { left: wider / 2, right: wider / 2, below } : { left: 0, right: wider, below };
    },
    ready,
  });
}
