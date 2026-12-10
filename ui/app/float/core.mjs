
import { reasonText } from '../renderer/reasons.mjs';
import { owner } from '../renderer/shortcuts.mjs';
import { READ } from '../renderer/layout.mjs';

export const HAND = 'input,button,a,select,textarea,[data-hand]';
export const SLOP = 3;
export const TAP_SLOP = 6;
export const DOUBLE_TAP_MS = 300;
export const LONG_PRESS_MS = 440;
export const FAR = .62;
export const CROP_FAR = .085;
export function pressable(el, { act, role = 'button', name, state } = {}) {
  if (!Object.hasOwn(el.dataset, 'press')) {
    el.dataset.press = '';
    if (el.tagName !== 'BUTTON' || role !== 'button') el.setAttribute('role', role);
    if (act) el.addEventListener('click', act);
  }
  if (name != null) el.setAttribute('aria-label', name);
  for (const [key, value] of Object.entries(state ?? {}))
    if (value == null) el.removeAttribute(`aria-${key}`); else el.setAttribute(`aria-${key}`, String(value));
  return el;
}
export const stageBox = (w, h, s, cs) => ({ w: Math.round(w * s / cs * 100) / 100, h: Math.round(h * s / cs * 100) / 100 });
const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
const smooth = (low, high, value) => {
  const t = clamp((value - low) / (high - low), 0, 1);
  return t * t * (3 - 2 * t);
};

function depth(id) {
  let hash = 2166136261;
  for (const char of id) hash = Math.imul(hash ^ char.codePointAt(0), 16777619);
  return .955 + (hash >>> 0) / 4294967295 * .075;
}

function parseColor(value) {
  if (value.startsWith('#')) {
    let hex = value.slice(1);
    if (hex.length === 3) hex = hex.replace(/./g, '$&$&');
    return [0, 2, 4].map(i => parseInt(hex.slice(i, i + 2), 16))
      .concat(hex.length === 8 ? parseInt(hex.slice(6, 8), 16) / 255 : 1);
  }
  const fields = value.match(/-?[\d.]+/g);
  return fields?.length >= 3 ? [+fields[0], +fields[1], +fields[2], +(fields[3] ?? 1)] : null;
}

export function createCanvas(stage, { theme = 'light' } = {}) {
  const doc = stage.ownerDocument;
  const win = doc.defaultView;
  const root = doc.documentElement;
  const el = (tag, className, text) => {
    const element = doc.createElement(tag);
    if (className) element.className = className;
    if (text != null) element.textContent = text;
    return element;
  };
  stage.classList.add('float-stage');
  const bg = el('canvas', 'layer float-bg');
  const wiresLayer = el('canvas', 'layer float-wires');
  const fg = el('canvas', 'layer float-fg');
  const nodesEl = el('div', 'float-nodes');
  const observation = el('div', 'float-observation');
  observation.hidden = true;
  stage.append(bg, wiresLayer, fg, nodesEl, observation);
  const bare = target => target === stage || target === bg || target === wiresLayer || target === fg;
  const keyRoots = { objects: '.node', groups: { list: '.ring, .float-list', form: '.float-form, .setup-walk' }, ground: bare };
  const keyOwner = () => owner(doc, undefined, keyRoots);
  let paintedOwner = null;
  const bx = bg.getContext('2d');
  const wx = wiresLayer.getContext('2d');
  const fx = fg.getContext('2d');
  const nodes = new Map();
  const edges = new Map();
  const parts = new Map();
  const handles = new Map();
  const base = {};
  const reduce = win.matchMedia('(prefers-reduced-motion: reduce)').matches;
  let W = stage.clientWidth, H = stage.clientHeight, DPR = 1;
  let started = false, fitted = false, homeHeld = false, zTop = 2000, focused = null;
  let panDrag = null, pressed = null, frameT = 0, frameDt = 16, last = null;
  let pinch = null;
  let asked = false, painting = false, rewired = false, viewed = null;
  let touched = true, stale = true, calm = false, redrawn = true;
  let hand = () => ({ held: false, wire: null });
  const still = () => !!panDrag || !!pinch || hand().held;
  let linkStatus = { observation: null, arrivals: null }, stopped = null, shown = null;
  const drawing = new AbortController();
  const { signal } = drawing;
  const cam = { x: 0, y: 0, z: .78, tx: 0, ty: 0, tz: .78 };
  const mouse = { x: 0, y: 0, nx: 0, ny: 0, sx: 0, sy: 0, in: false, bare: false };

  function ground() {
    if (stopped) {
      observation.className = 'float-observation';
      observation.hidden = false;
      observation.textContent = stopped.text;
      observation.dataset.reason = stopped.code;
      return;
    }
    call('ground', observation, linkStatus.observation, shown);
  }
  base.ground = (element, said) => {
    element.hidden = !said;
    element.textContent = said?.text ?? '';
    if (said) element.dataset.reason = said.code;
    else delete element.dataset.reason;
  };
  function displayFailed(error) {
    if (stopped) return;
    stopped = { code: 'DISPLAY_FAILED', text: reasonText('DISPLAY_FAILED') };
    drawing.abort(stopped);
    console.error(stopped.code, error);
    ground();
  }
  function call(hook, ...args) {
    if (stopped) return;
    want();
    const owner = [...parts.values()].reverse().find(def => typeof def[hook] === 'function') ?? base;
    try { return owner[hook]?.(...args, canvas); }
    catch (error) { displayFailed(error); }
  }
  function emit(hook, ...args) {
    want();
    for (const def of parts.values()) {
      if (stopped) return;
      if (typeof def[hook] !== 'function') continue;
      try { def[hook](...args, canvas); }
      catch (error) { displayFailed(error); }
    }
  }
  function part(name, def) {
    parts.delete(name);
    parts.set(name, def);
    if (def.init) {
      try { def.init(canvas); }
      catch (error) { displayFailed(error); }
    }
    return def;
  }

  const roles = ['req', 'pass', 'block', 'moved', 'hum', 'sig'];
  const tones = { request: 'req', pass: 'pass', block: 'block', change: 'moved', human: 'hum', signal: 'sig' };
  const tone = name => (typeof name === 'string' && Object.hasOwn(tones, name) ? tones[name] : null);
  const colors = new Map();
  let numbers = new Map(), fonts;
  const css = name => win.getComputedStyle(root).getPropertyValue(`--${name}`).trim();
  const tokenName = name => {
    const key = name.replace(':', '-').replace(/[A-Z]/g, c => `-${c.toLowerCase()}`);
    return roles.includes(key) ? `k-${key}` : key;
  };
  function color(name, alpha) {
    if (!colors.has(name)) {
      const raw = css(tokenName(name));
      const rgba = parseColor(raw);
      if (!rgba) throw new Error(`Missing floating canvas color token: ${name}`);
      colors.set(name, { raw, rgba });
    }
    const { raw, rgba } = colors.get(name);
    if (alpha == null) return raw;
    return `rgba(${rgba[0]},${rgba[1]},${rgba[2]},${(rgba[3] * alpha).toFixed(3)})`;
  }
  function num(name) {
    if (!numbers.has(name)) numbers.set(name, parseFloat(css(name)) || 0);
    return numbers.get(name);
  }
  function readTokens() {
    colors.clear();
    numbers = new Map();
    fonts = { sans: css('sans'), mono: css('mono') };
  }
  function font(tier, options = {}) {
    const size = typeof tier === 'number' ? tier : num(`fs-${tier}`);
    const mono = options.mono ?? tier !== 'read';
    return `${options.w || 400} ${(size * (options.scale || 1)).toFixed(2)}px ${mono ? fonts.mono : fonts.sans}`;
  }
  function board(name) {
    if (name === undefined) return root.dataset.theme;
    root.dataset.theme = name;
    readTokens();
    stale = true;
    for (const n of nodes.values()) {
      call('plate', n);
      call('band', n, 'theme');
    }
    emit('onTheme', name);
    return name;
  }

  const proj = (x, y, p = 1) => ({ x: W / 2 + (x - cam.x) * cam.z * p, y: H / 2 + (y - cam.y) * cam.z * p });
  const unproj = (x, y, p = 1) => ({ x: (x - W / 2) / (cam.z * p) + cam.x, y: (y - H / 2) / (cam.z * p) + cam.y });
  const clampZ = z => clamp(z, .07, 2.6);
  function fly(x, y, z) {
    cam.tx = x;
    cam.ty = y;
    if (z != null) cam.tz = z;
  }
  function flyCam(x, y, z, info = {}) { call('flyCam', x, y, z ?? cam.tz, info); }
  base.flyCam = fly;
  function zoomAt(x, y, factor) {
    const before = unproj(x, y);
    cam.tz = cam.z = clampZ(cam.tz * factor);
    const after = unproj(x, y);
    cam.x += before.x - after.x;
    cam.y += before.y - after.y;
    cam.tx = cam.x;
    cam.ty = cam.y;
  }
  function fitAll() {
    call('settle');
    if (!nodes.size) return;
    const all = framing();
    flyCam(all.x, all.y, all.z, { why: 'fit' });
    setFocus(null);
  }
  function framing() {
    let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity;
    for (const n of nodes.values()) {
      x0 = Math.min(x0, n.x - n.w / 2);
      x1 = Math.max(x1, n.x + n.w / 2);
      y0 = Math.min(y0, n.y - n.h / 2);
      y1 = Math.max(y1, n.y + n.h / 2);
    }
    return { x: (x0 + x1) / 2, y: (y0 + y1) / 2, z: clampZ(Math.min(W / (x1 - x0), H / (y1 - y0)) * .86) };
  }
  function home() {
    if (fitted || homeHeld || stopped || !nodes.size) return;
    fitted = true;
    const all = framing();
    cam.x = cam.tx = all.x;
    cam.y = cam.ty = all.y;
    cam.z = cam.tz = Math.min(all.z, clampZ(Math.min(W / READ.w, H / READ.h)));
    redraw();
  }
  function holdHome(held) {
    if (homeHeld === held) return;
    homeHeld = held;
    if (!held) home();
  }
  base.parallax = n => ({ x: clamp(-(n.p - 1) * 120 * mouse.sx, -6, 6), y: clamp(-(n.p - 1) * 120 * mouse.sy, -6, 6) });
  base.zoomStage = (n, g) => n.crop && g.s > CROP_FAR && g.s < FAR ? Math.min(FAR, g.s * 1.75) : g.s;
  function geom(n) {
    const s = cam.z * n.p, point = proj(n.x, n.y, n.p);
    return { x: point.x + n.px, y: point.y + n.py, hw: n.w * s / 2, hh: n.h * s / 2, s };
  }
  const bandPx = n => n.bandH * (n.cs ?? cam.z * n.p);
  function curve(e) {
    const a = nodes.get(e.from), b = nodes.get(e.to);
    return a && b ? call('wirePath', e, a, b, geom(a), geom(b)) : null;
  }
  const zs = () => clamp(cam.z, .5, 1.1);

  function raise(n) {
    if (n._z !== zTop) n.el.style.zIndex = String(n._z = ++zTop);
  }
  function setFocus(n) {
    if (n) raise(n);
    if (focused === n) return;
    const previous = focused;
    previous?.el.classList.remove('focused');
    focused = n;
    n?.el.classList.add('focused');
    emit('onFocus', n, previous);
  }
  const keyWindow = () => {
    const element = keyOwner().element?.closest?.('.node');
    return element ? nodes.get(element.dataset.id) ?? null : null;
  };
  function press(n, event, chooses) {
    if (event.button) {
      if (event.button === 2 && event.target.closest?.('.face') && !event.target.closest(HAND)) event.preventDefault();
      return;
    }
    raise(n);
    pressed = null;
    const hand = !!event.target.closest?.(HAND), holder = hand ? null : keyWindow();
    if (hand) canvas.use('window').setFocus(n);
    if (chooses || holder) pressed = { n, id: event.pointerId, x: event.clientX, y: event.clientY, chooses, hand, holder, moved: false };
  }
  function createWindow(actor, i, first, went) {
    const n = { id: actor.id, p: depth(actor.id), px: 0, py: 0, rows: [], state: actor.state ?? null };
    n.el = el('div', 'node');
    n.el.dataset.id = n.id;
    n.el.setAttribute('role', 'group');
    n.el.setAttribute('aria-labelledby', `window-name-${n.id}`);
    n.rim = el('div', 'rim');
    n.viewport = el('div', 'window-body');
    n.face = el('div', 'face');
    n.viewport.append(n.face);
    n.band = el('div', 'band');
    n.bandH = 0;
    n.plate = el('div', 'plate');
    n.grip = el('div', 'grip');
    n._z = Math.round(n.p * 1000);
    n.el.style.zIndex = String(n._z);
    n.el.append(n.rim, n.viewport, n.band, n.grip, n.plate);
    nodesEl.append(n.el);
    nodes.set(n.id, n);
    n.el.addEventListener('pointerdown', event => press(n, event, !event.target.closest('.rim,.grip')), { capture: true, signal });
    n.el.addEventListener('pointerdown', event => event.stopPropagation(), { signal });
    n.plate.addEventListener('pointerdown', event => {
      event.stopPropagation();
      if (!event.button) raise(n);
    }, { signal });
    updateWindow(n, actor, true);
    call('opening', n, { boot: first, i, went });
    return n;
  }
  function updateWindow(n, actor, fresh = false) {
    const previous = n.actor, resized = !fresh && (n.w !== actor.w || n.h !== actor.h);
    n.actor = actor;
    n.name = actor.name;
    n.x = actor.x + actor.w / 2;
    n.y = actor.y + actor.h / 2;
    n.w = actor.w;
    n.h = actor.h;
    n.inlets = actor.inlets;
    n.node = actor.node;
    n.context = actor.context;
    n.view = actor.view;
    n.face.style.width = `${n.w}px`;
    n.face.style.height = `${n.h}px`;
    if (fresh) call('buildWindow', n);
    else call('updateWindow', n, previous);
    if (resized) emit('onResize', n);
    call('plate', n);
    call('band', n, fresh ? 'build' : 'actors');
  }
  function place(id, box) {
    const n = nodes.get(id);
    if (!n || stopped) return;
    want();
    const resized = n.w !== box.w || n.h !== box.h;
    n.x = box.x + box.w / 2;
    n.y = box.y + box.h / 2;
    n.w = box.w;
    n.h = box.h;
    n.face.style.width = `${n.w}px`;
    n.face.style.height = `${n.h}px`;
    if (resized) emit('onResize', n);
  }
  function actors(list, { went = false } = {}) {
    if (stopped) return;
    const ids = new Set(list.map(actor => actor.id));
    for (const [id, n] of nodes) {
      if (ids.has(id)) continue;
      emit('onRemove', n);
      if (focused === n) setFocus(null);
      n.el.remove();
      n.plate.remove();
      nodes.delete(id);
    }
    for (const [i, actor] of list.entries()) {
      if (stopped) return;
      const n = nodes.get(actor.id);
      if (n) updateWindow(n, actor);
      else createWindow(actor, i, !fitted, went);
    }
    home();
  }
  function update(list, readings = []) {
    for (const actor of list) {
      if (stopped) return;
      const n = nodes.get(actor.id);
      if (n) updateWindow(n, actor);
    }
    for (const reading of readings) {
      const e = edges.get(reading.id);
      if (!e || stopped) continue;
      Object.assign(e, reading);
      want();
    }
  }
  function wires(list) {
    if (stopped) return;
    stale = true;
    const ids = new Set(list.map(wire => wire.id));
    for (const [id, e] of edges) {
      if (ids.has(id)) continue;
      emit('onUnwire', e);
      edges.delete(id);
      rewired = true;
    }
    for (const wire of list) {
      let e = edges.get(wire.id);
      if (e && (e.from !== wire.from || e.to !== wire.to || e.in !== wire.in || e.out !== wire.out || e.plane !== wire.plane)) {
        emit('onUnwire', e);
        edges.delete(wire.id);
        e = null;
      }
      if (e) Object.assign(e, wire);
      else {
        e = { ...wire, bow: 1, fly: [], q: null };
        edges.set(e.id, e);
        emit('onWire', e);
        rewired = true;
      }
    }
    for (const n of nodes.values()) call('band', n, 'wires');
  }
  function records(id, rows) {
    const n = nodes.get(id);
    if (!n || stopped) return;
    n.rows = rows;
    call('band', n, 'records');
  }
  function state(id, value) {
    const n = nodes.get(id);
    if (!n || stopped) return;
    n.state = value;
    stale = true;
    emit('onState', n);
    call('plate', n);
    call('band', n, 'state');
  }
  function link(status) {
    linkStatus = status;
    stale = true;
    ground();
    for (const n of nodes.values()) call('band', n, 'link');
  }
  function pipeline(value) {
    if (stopped) return;
    shown = value;
    stale = true;
    ground();
    emit('onPipeline', value);
  }
  const swayAim = () => reduce || !mouse.in ? { x: 0, y: 0 } : { x: mouse.nx, y: mouse.ny };
  const parallaxAim = n => n === focused ? null : reduce ? { x: 0, y: 0 } : call('parallax', n);
  const placeAt = v => v.toFixed(2), scaleAt = v => v.toFixed(4);
  function placeNodes() {
    let moved = false;
    for (const n of nodes.values()) {
      const p = !still() && parallaxAim(n);
      if (p) {
        n.px += (p.x - n.px) * .25;
        n.py += (p.y - n.py) * .25;
      }
      const g = geom(n), cs = call('zoomStage', n, g);
      const { w: bw, h: bh } = stageBox(n.w, n.h, g.s, cs);
      const left = g.x - g.hw, top = g.y - g.hh;
      const transform = `translate(${placeAt(left)}px,${placeAt(top)}px) scale(${scaleAt(cs)})`;
      const off = left > W + 40 || top > H + 60 || left + g.hw * 2 < -40 || top + g.hh * 2 < -40;
      const band = `${n.bandH} ${n.el.dataset.material}`;
      if (n.g && n._tf === transform && n._bw === bw && n._bh === bh && n.off === off && n._band === band) continue;
      moved = true;
      n.g = g;
      n.cs = cs;
      n._band = band;
      if (n._bw !== bw || n._bh !== bh) {
        n._bw = bw;
        n._bh = bh;
        n.el.style.width = `${bw}px`;
        n.el.style.height = `${bh}px`;
      }
      if (n.rim.style.getPropertyValue('--kcs') !== String(cs)) n.rim.style.setProperty('--kcs', String(cs));
      if (n._tf !== transform) n.el.style.transform = n._tf = transform;
      if (n.off !== off) n.el.style.opacity = (n.off = off) ? '0' : '';
    }
    return moved;
  }

  const sway = () => ({ x: mouse.sx * 4, y: mouse.sy * 3 });
  const shownView = () => {
    const origin = proj(0, 0), lean = sway();
    return `${placeAt(origin.x)} ${placeAt(origin.y)} ${scaleAt(cam.z)} ${placeAt(lean.x)} ${placeAt(lean.y)}`;
  };
  const tiers = [60, 240, 960, 3840], columns = 'ABCDEFGHIJKLMN';
  const gridRef = (i, j) => columns[((i + 7) % 14 + 14) % 14] + (j + 5 > 0 ? j + 5 : `0${j + 5}`);
  base.drawBg = ctx => {
    if (shown?.ended) {
      ctx.fillStyle = color('paper');
      ctx.fillRect(0, 0, W, H);
      return;
    }
    const gradient = ctx.createRadialGradient(W * .5, H * .45, Math.min(W, H) * .15, W * .5, H * .5, Math.max(W, H) * .78);
    gradient.addColorStop(0, color('vig-in'));
    gradient.addColorStop(1, color('vig-out'));
    ctx.fillStyle = gradient;
    ctx.fillRect(0, 0, W, H);
    const z = cam.z * .72, origin = proj(0, 0, .72), lean = sway();
    const ox = origin.x + lean.x, oy = origin.y + lean.y, gridK = num('grid-k');
    for (const tier of tiers) {
      const spacing = tier * z;
      const alpha = smooth(7, 42, spacing) * (1 - smooth(1100, 2600, spacing)) * .088 * gridK;
      if (alpha < .004) continue;
      ctx.strokeStyle = color('ink', alpha);
      ctx.lineWidth = 1;
      ctx.beginPath();
      for (let x = ((ox % spacing) + spacing) % spacing; x < W; x += spacing) {
        const px = Math.round(x) + .5;
        ctx.moveTo(px, 0);
        ctx.lineTo(px, H);
      }
      for (let y = ((oy % spacing) + spacing) % spacing; y < H; y += spacing) {
        const py = Math.round(y) + .5;
        ctx.moveTo(0, py);
        ctx.lineTo(W, py);
      }
      ctx.stroke();
    }
    ctx.save();
    for (const def of parts.values()) {
      if (!def.cellCut) continue;
      ctx.beginPath();
      ctx.rect(0, 0, W, H);
      try { def.cellCut(ctx, canvas); }
      catch (error) { displayFailed(error); }
      ctx.clip('evenodd');
    }
    const spacing = 960 * z, alpha = smooth(70, 170, spacing) * .5 * gridK;
    if (alpha > .02) {
      ctx.font = font('grain', { w: 500 });
      ctx.textBaseline = 'top';
      ctx.fillStyle = color('ink', alpha);
      for (let i = Math.floor(-ox / spacing) - 1; i <= Math.ceil((W - ox) / spacing) + 1; i++) {
        for (let j = Math.floor(-oy / spacing) - 1; j <= Math.ceil((H - oy) / spacing) + 1; j++) {
          const x = ox + i * spacing, y = oy + j * spacing;
          if (x < -40 || y < -20 || x > W || y > H) continue;
          ctx.fillText(gridRef(i, j), x + 4, y + 3);
        }
      }
    }
    if (mouse.in && mouse.bare && !hand().wire && !still()) {
      const tier = tiers.find(value => value * z >= 26) || 3840, cell = tier * z;
      const ci = Math.floor((mouse.x - ox) / cell), cj = Math.floor((mouse.y - oy) / cell);
      ctx.fillStyle = color('ink', .05 * gridK);
      ctx.fillRect(ox + ci * cell, oy + cj * cell, cell, cell);
      const si = Math.floor((mouse.x - ox) / spacing), sj = Math.floor((mouse.y - oy) / spacing);
      const per = Math.max(1, Math.round(960 / tier));
      const sub = tier < 960 ? ` · ${((ci % per) + per) % per + 1}-${((cj % per) + per) % per + 1}` : '';
      ctx.font = font('grain', { w: 500 });
      ctx.textBaseline = 'alphabetic';
      ctx.fillStyle = color('ink', .5 * gridK);
      ctx.fillText(`${gridRef(si, sj)}${sub}`, ox + ci * cell + 4, oy + cj * cell + cell - 4);
    }
    ctx.restore();
  };
  function resize() {
    placementNeeded = true;
    W = stage.clientWidth;
    H = stage.clientHeight;
    DPR = Math.min(win.devicePixelRatio || 1, 2);
    for (const layer of [bg, wiresLayer, fg]) {
      layer.width = W * DPR;
      layer.height = H * DPR;
    }
    stale = true;
    emit('onViewport', W, H);
  }
  const position = event => {
    const rect = stage.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  };
  function cancelPan() {
    pressed = null;
    panDrag = null;
    stage.classList.remove('panning');
  }
  function bindStage() {
    const touches = new Map();
    let hadPinch = false, ignoreClick = false, firstButton = null;
    const capture = { capture: true, passive: false, signal };
    const anchor = () => {
      const [a, b] = touches.values();
      return { mx: (a.x + b.x) / 2, my: (a.y + b.y) / 2, dist: Math.max(1, Math.hypot(b.x - a.x, b.y - a.y)) };
    };
    const clearTouches = () => {
      touches.clear();
      pinch = firstButton = null;
      hadPinch = false;
      cancelPan();
    };
    const consume = event => { event.preventDefault(); event.stopImmediatePropagation(); };
    const coarse = on => root.classList.toggle('hp-coarse', on);
    coarse(win.matchMedia('(any-pointer: coarse)').matches);
    win.addEventListener('pointerdown', event => {
      if (!event.target.closest?.('.float-touch-hands')) coarse(event.pointerType !== 'mouse');
      ignoreClick = false;
      if (!stage.contains(event.target)) return;
      if (event.pointerType === 'touch') {
        if (event.isTrusted && event.isPrimary && touches.size) {
          for (const id of touches.keys()) if (id < 100000) touches.delete(id);
          if (!touches.size) { pinch = firstButton = null; hadPinch = false; cancelPan(); }
        }
        touches.set(event.pointerId, position(event));
        if (touches.size >= 2) {
          consume(event);
          hadPinch = ignoreClick = true;
          const firstId = touches.keys().next().value;
          if (firstButton?.hasPointerCapture(firstId)) firstButton.releasePointerCapture(firstId);
          firstButton = null;
          cancelPan();
          canvas.use('hands')?.abortTouch();
          canvas.use('window')?.abortTouch();
          cam.tz = cam.z;
          pinch = anchor();
          redraw();
          return;
        }
        firstButton = event.target.closest('button');
        if (event.target.tagName === 'IFRAME') {
          event.stopImmediatePropagation();
          return;
        }
      }
    }, capture);
    win.addEventListener('pointermove', event => {
      if (!touches.has(event.pointerId)) return;
      const point = position(event);
      touches.set(event.pointerId, point);
      if (!hadPinch) {
        if (event.target.tagName === 'IFRAME') event.stopImmediatePropagation();
        return;
      }
      consume(event);
      if (pinch) {
        const next = anchor();
        cam.x = cam.tx = cam.x - (next.mx - pinch.mx) / cam.z;
        cam.y = cam.ty = cam.y - (next.my - pinch.my) / cam.z;
        if (pinch.dist > 8 && next.dist > 8) zoomAt(next.mx, next.my, next.dist / pinch.dist);
        pinch = next;
      } else panTo(point);
      redraw();
    }, capture);
    const end = event => {
      if (!touches.delete(event.pointerId)) return;
      if (!touches.size) firstButton = null;
      if (!hadPinch) {
        if (event.target.tagName === 'IFRAME') event.stopImmediatePropagation();
        return;
      }
      consume(event);
      pinch = touches.size >= 2 ? anchor() : null;
      if (touches.size === 1) {
        const [[id, point]] = touches;
        panDrag = { id, sx: point.x, sy: point.y, x: cam.x, y: cam.y };
        stage.classList.add('panning');
      } else if (!touches.size) {
        cancelPan();
        hadPinch = false;
      }
      redraw();
    };
    for (const type of ['pointerup', 'pointercancel']) win.addEventListener(type, end, capture);
    doc.addEventListener('visibilitychange', () => { if (doc.hidden) clearTouches(); }, { signal });
    for (const type of ['click', 'dblclick']) stage.addEventListener(type, event => {
      if (ignoreClick && event.detail) consume(event);
    }, capture);
    for (const type of ['gesturestart', 'gesturechange']) stage.addEventListener(type, event => event.preventDefault(), { passive: false, signal });
    const vv = win.visualViewport;
    if (vv) {
      let previous = 0;
      const update = () => {
        if (Math.abs(vv.scale - 1) > .01) return;
        if (win.scrollX || win.scrollY) win.scrollTo(0, 0);
        const bottom = vv.offsetTop + vv.height;
        const inset = Math.max(0, Math.round(root.clientHeight - bottom));
        if (inset === previous) return;
        if (inset > 40 && inset > previous) {
          const keys = keyOwner();
          if (keys.kind !== 'canvas' && keys.element && !keys.element.closest('.float-journal, .float-secrets, .setup-walk')) {
            const rect = keys.element.getBoundingClientRect();
            if (rect.bottom > bottom - 16) cam.y = cam.ty = cam.y + (rect.bottom - bottom + 24) / cam.z;
          }
        }
        previous = inset;
        root.style.setProperty('--vv-bottom', `${inset}px`);
        relayout();
      };
      vv.addEventListener('resize', update, { signal });
      vv.addEventListener('scroll', update, { signal });
      update();
    }
  }
  function panTo(point) {
    cam.x = cam.tx = panDrag.x - (point.x - panDrag.sx) / cam.z;
    cam.y = cam.ty = panDrag.y - (point.y - panDrag.sy) / cam.z;
  }
  function bindStageControls() {
    stage.addEventListener('pointerdown', event => {
      if (event.button > 1 || event.target.closest('.node,.plate')) return;
      const point = position(event);
      setFocus(null);
      panDrag = { id: event.pointerId, sx: point.x, sy: point.y, x: cam.x, y: cam.y };
      stage.setPointerCapture(event.pointerId);
      stage.classList.add('panning');
    }, { signal });
    win.addEventListener('pointermove', event => {
      const point = position(event);
      mouse.x = point.x;
      mouse.y = point.y;
      mouse.nx = (point.x / W - .5) * 2;
      mouse.ny = (point.y / H - .5) * 2;
      mouse.in = point.x >= 0 && point.y >= 0 && point.x <= W && point.y <= H;
      if (pressed?.id === event.pointerId && Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y) > SLOP) pressed.moved = true;
      if (panDrag?.id === event.pointerId) panTo(point);
    }, { signal });
    const releasePointer = event => {
      if (pressed?.id === event.pointerId) {
        const { n, chooses, hand, holder, moved } = pressed, stands = m => !!m && nodes.get(m.id) === m, keys = keyOwner();
        pressed = null;
        if (event.type === 'pointerup' && chooses && !moved && stands(n)) canvas.use('window').setFocus(n, { keys: event.pointerType === 'mouse' });
        else if (!hand && (keys.kind === 'canvas' || keys.kind === 'object' && keys.element === n.el)) {
          if (stands(holder)) {
            canvas.use('window').setFocus(holder);
            if (holder !== n && stands(n)) raise(n);
          } else if (keys.kind === 'object' && stands(n)) canvas.use('window').setFocus(n, { keys: false });
        }
      }
      if (panDrag?.id === event.pointerId) {
        panDrag = null;
        stage.classList.remove('panning');
      }
    };
    win.addEventListener('pointerup', releasePointer, { signal });
    win.addEventListener('pointercancel', releasePointer, { signal });
    win.addEventListener('pointerover', event => { mouse.bare = bare(event.target); }, { signal });
    stage.addEventListener('pointerleave', () => { mouse.in = false; redraw(); }, { signal });
    stage.addEventListener('wheel', event => {
      if (!event.ctrlKey && !event.metaKey && event.target.closest('.node[data-key-owner] .node-viewer')) return;
      event.preventDefault();
      const point = position(event);
      const wheel = event.deltaMode === 1 || (Math.abs(event.deltaY) >= 100 && event.deltaX === 0 && Number.isInteger(event.deltaY));
      if (event.ctrlKey || event.metaKey || wheel) {
        zoomAt(point.x, point.y, Math.exp(-event.deltaY * (event.ctrlKey ? .011 : .0016)));
      } else {
        cam.x = cam.tx = cam.x + event.deltaX / cam.z;
        cam.y = cam.ty = cam.y + event.deltaY / cam.z;
      }
    }, { passive: false, signal });
    win.addEventListener('resize', resize, { signal });
    doc.addEventListener('visibilitychange', () => { if (doc.hidden) emit('onHidden'); }, { signal });
  }
  let placementNeeded = true;
  function relayout() {
    placementNeeded = true;
    want();
  }
  function placeFrame() {
    const occupied = [], passes = [];
    const reserve = r => { if (r.w > 0 && r.h > 0) occupied.push(r); };
    const overlap = (a, b) => Math.max(0, Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x))
      * Math.max(0, Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y));
    function choose(origins, w, h, { inset, controls } = {}) {
      function limits(size, extent, offset, length) {
        if (inset == null) return [-Infinity, Infinity];
        if (size <= extent - 2 * inset) return [inset, extent - inset - size];
        const lo = inset - offset, hi = extent - inset - offset - length;
        return [Math.min(lo, hi), Math.max(lo, hi)];
      }
      const [left, right] = limits(w, W, controls?.x ?? 0, controls?.w ?? w);
      const [top, bottom] = limits(h, H, controls?.y ?? 0, controls?.h ?? h);
      let best, loss = Infinity;
      for (const origin of origins) {
        const r = { ...origin, x: clamp(origin.x, left, right), y: clamp(origin.y, top, bottom), w, h };
        const area = occupied.reduce((sum, other) => sum + overlap(r, other), 0);
        if (!area) return r;
        if (area < loss) { best = r; loss = area; }
      }
      function nearestFree(box) {
        const start = best, rows = new Set([start.y]);
        for (const r of occupied) {
          rows.add(clamp(r.y - box.y - box.h, top, bottom));
          rows.add(clamp(r.y + r.h - box.y, top, bottom));
        }
        let distance = Infinity, free = null;
        for (const y of [...rows].sort((a, b) => Math.abs(a - start.y) - Math.abs(b - start.y))) {
          const dy = (y - start.y) ** 2;
          if (dy >= distance) break;
          const intervals = occupied.filter(r => y + box.y < r.y + r.h && y + box.y + box.h > r.y)
            .sort((a, b) => a.x - b.x);
          let lo = left;
          const gap = hi => {
            if (lo > hi) return;
            const x = clamp(start.x, lo, hi), d = dy + (x - start.x) ** 2;
            if (d < distance) { free = { ...start, x, y }; distance = d; }
          };
          for (const r of intervals) {
            gap(Math.min(right, r.x - box.x - box.w));
            lo = Math.max(lo, r.x + r.w - box.x);
            if (lo > right) break;
          }
          gap(right);
        }
        return free;
      }
      return nearestFree({ x: 0, y: 0, w, h }) ?? (controls && nearestFree(controls)) ?? best;
    }
    emit('measurePlacement', (order, place) => passes.push({ order, place }), wx);
    const layout = { choose, reserve, intersects: r => occupied.some(other => overlap(r, other) > 0) };
    for (const pass of passes.sort((a, b) => a.order - b.order)) pass.place(layout);
  }
  function paint(t) {
    frameDt = last == null ? 16 : Math.min(64, t - last);
    frameT = last = t;
    const keys = keyOwner();
    if (keys.kind !== paintedOwner?.kind || keys.element !== paintedOwner?.element) {
      paintedOwner?.element?.removeAttribute('data-key-owner');
      stage.dataset.owner = keys.kind;
      if (keys.kind !== 'canvas') keys.element?.setAttribute('data-key-owner', '');
      paintedOwner = keys;
      stale = true;
      placementNeeded = true;
    }
    const ease = 1 - Math.pow(.0015, frameDt / 1000 * 3.2);
    if (!panDrag && !pinch) {
      cam.x += (cam.tx - cam.x) * ease;
      cam.y += (cam.ty - cam.y) * ease;
      cam.z += (cam.tz - cam.z) * ease;
    }
    if (!still()) {
      const aim = swayAim();
      mouse.sx += (aim.x - mouse.sx) * .07;
      mouse.sy += (aim.y - mouse.sy) * .07;
    }
    const view = shownView(), swayed = view !== viewed, held = still();
    viewed = view;
    let moved = false;
    if (touched || swayed || !calm || held) {
      moved = placeNodes();
      for (const e of edges.values()) {
        const a = nodes.get(e.from)?.g, b = nodes.get(e.to)?.g;
        if (!rewired && e.ga === a && e.gb === b) continue;
        e.ga = a;
        e.gb = b;
        e.q = curve(e);
      }
    }
    emit('advanceFrame', t);
    if (moved || rewired) placementNeeded = true;
    redrawn = stale || moved || rewired || swayed || held || placementNeeded;
    emit('beforePlacement', t, touched || redrawn);
    if (placementNeeded) {
      placementNeeded = false;
      placeFrame();
      redrawn = true;
    }
    touched = stale = rewired = false;
    for (const ctx of redrawn ? [bx, wx, fx] : [fx]) {
      ctx.setTransform(DPR, 0, 0, DPR, 0, 0);
      ctx.clearRect(0, 0, W, H);
    }
    if (redrawn) {
      bx.save();
      call('drawBg', bx);
      bx.restore();
    }
    emit('drawUnder', wx);
    for (const e of edges.values()) {
      if (!e.q) continue;
      if (redrawn) {
        wx.save();
        call('drawWire', e, e.q, wx);
        call('drawWireEnd', e, e.q, wx);
        wx.restore();
      }
      for (const passage of e.fly) {
        fx.save();
        call('drawMessage', e, passage, e.q, fx);
        fx.restore();
      }
    }
    fx.save();
    emit('drawOver', fx);
    fx.restore();
    emit('onFrame', t, frameDt);
    calm = !moved;
    if (moved || swayed || held || [...parts.values()].some(def => typeof def.moving === 'function' && def.moving(canvas))) return true;
    return settle() && (touched = true);
  }
  function settle() {
    let moved = false;
    const to = (held, name, value) => { if (held[name] !== value) { held[name] = value; moved = true; } };
    to(cam, 'x', cam.tx);
    to(cam, 'y', cam.ty);
    to(cam, 'z', cam.tz);
    const aim = swayAim();
    to(mouse, 'sx', aim.x);
    to(mouse, 'sy', aim.y);
    for (const n of nodes.values()) {
      const p = parallaxAim(n);
      if (p) { to(n, 'px', p.x); to(n, 'py', p.y); }
    }
    return moved;
  }
  function frame(t) {
    asked = false;
    if (stopped) return;
    let moving = false;
    painting = true;
    try { moving = paint(t); }
    catch (error) { displayFailed(error); }
    painting = false;
    if (moving || stale || placementNeeded) ask();
    else last = null;
  }
  function want() {
    if (!painting) touched = true;
    ask();
  }
  function redraw() {
    stale = true;
    want();
  }
  function ask() {
    if (asked || painting || !started || stopped) return;
    asked = true;
    win.requestAnimationFrame(frame);
  }
  function start() {
    if (started) return;
    started = true;
    resize();
    bindStageControls();
    doc.fonts?.ready.then(() => { readTokens(); emit('onFonts'); relayout(); });
    for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'pointerover', 'wheel', 'keydown', 'dblclick'])
      win.addEventListener(type, redraw, { capture: true, passive: true, signal });
    want();
  }
  const canvas = {
    ground,
    actors, update, wires, records, state, link, pipeline, place, relayout, want: redraw, redraw, hand: read => { hand = read; },
    transit(wireId, pair) {
      if (doc.hidden) return;
      const edge = edges.get(wireId);
      if (edge && nodes.has(edge.from) && nodes.has(edge.to)) emit('onTransit', edge, pair);
    },
    part, call, emit, provide: (name, value) => handles.set(name, value), use: name => handles.get(name),
    start, theme: board, fit: fitAll, fitAll, holdHome, nodes, edges, stage, nodesEl,
    color, tone, num, font, el, pressable, clamp, ss: smooth,
    cam, mouse, proj, unproj, fly, flyCam, zoomAt, clampZ, geom, curve, zs, bandPx, depth, bare,
    owner: keyOwner, keyRoots, signal, cancelPan, get pinching() { return !!pinch; },
    setFocus, raise, band: (n, why) => call('band', n, why),
    get W() { return W; }, get H() { return H; }, get DPR() { return DPR; },
    get t() { return frameT; }, get dt() { return frameDt; }, get reduce() { return reduce; },
    get focused() { return focused; }, get dragging() { return still(); }, get redrawn() { return redrawn; },
    get linkStatus() { return linkStatus; }, get stopped() { return !!stopped; },
  };
  board(theme);
  bindStage();
  resize();
  return canvas;
}
