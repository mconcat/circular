import { escape } from '../../renderer/view-registry.mjs';
import { passedWords } from '../../renderer/record-words.mjs';
import { reasonReading } from '../../renderer/value-text.mjs';
import { reasonText } from '../../renderer/reasons.mjs';
import { FAR, CROP_FAR } from '../core.mjs';

export function reasonAttrs({ code, text, whole = text }) {
  return `data-reason="${escape(code)}" title="${escape(whole)}"`;
}
export function markReason(element, { code, text, whole = text }) {
  element.dataset.reason = code;
  element.title = whole;
}

export const css = new URL('./_kit.css', import.meta.url).href;

export function inletWords(answer) {
  const reading = reasonReading(answer, parts => parts);
  return { ...reading, head: reading.head ?? passedWords[reading.code] ?? reading.text };
}

function painted(n) {
  const { x, y, hw, hh } = n.g;
  const height = 2 * hh;
  const h = n.el.dataset.material === 'grow'
    ? Math.min(height, (parseFloat(n.el.style.getPropertyValue('--occ-h')) || 0) * n.cs) : height;
  return { x: x - hw, y: n.el.dataset.anchor === 'top' ? y - hh : y + hh - h, w: 2 * hw, h };
}

export function faceKit(canvas, { marks, reasons, stream }) {
  const doc = canvas.stage.ownerDocument;
  let insTip = null, boxed = null;
  const signals = new WeakMap();
  const el = (tag, className, html) => {
    const element = doc.createElement(tag);
    if (className) element.className = className;
    if (html != null) element.innerHTML = html;
    return element;
  };
  const reasonsHTML = n => reasons(n).map(({ kind, code }) => `<br>${kind ? `<span class="mono">${escape(kind)}</span> · ` : ''}`
    + `${escape(reasonText(code))}`).join('');
  const reasonsText = n => reasons(n).map(({ kind, code }) => `\n${kind ? `${kind} · ` : ''}${reasonText(code)}`).join('');
  function fill() {
    const { n, content, place, box } = boxed;
    if (!n.el.isConnected || !n.g || n.off) { box.style.display = 'none'; return; }
    const text = content() + reasonsText(n);
    if (box.textContent !== text) box.textContent = text;
    box.style.display = 'block';
    const at = place(box.offsetWidth, box.offsetHeight);
    box.style.left = `${at.x}px`;
    box.style.top = `${at.y}px`;
  }
  function tip(n, content, x, y, { box, bottom: rowBottom } = {}) {
    if (box) {
      boxed = { n, content, place: x, box };
      fill();
      return;
    }
    if (!insTip) {
      insTip = el('div');
      insTip.id = 'ins-tip';
      canvas.stage.append(insTip);
    }
    const stage = canvas.stage.getBoundingClientRect();
    insTip.style.maxWidth = `${stage.width}px`;
    insTip.style.maxHeight = `${stage.height}px`;
    insTip.innerHTML = `<div>${content}${reasonsHTML(n)}</div>`;
    const { width, height } = insTip.getBoundingClientRect();
    const above = y - stage.top - height - 4, below = (rowBottom ?? y) - stage.top + 4;
    const useBelow = rowBottom != null ? below + height <= stage.height : above < 0;
    insTip.style.left = `${canvas.clamp(x - stage.left - width / 2, 0, stage.width - width)}px`;
    insTip.style.top = `${canvas.clamp(useBelow ? below : above, 0, stage.height - height)}px`;
    insTip.style.opacity = 1;
  }
  function tipOff(box, n) {
    if (!box) { if (insTip) insTip.style.opacity = 0; return; }
    if (boxed?.box !== box || (n && boxed.n !== n)) return;
    boxed = null;
    box.style.display = 'none';
  }
  const kit = {
    el, esc: escape, doc, marks, painted, pressable: canvas.pressable,
    color: canvas.color, num: canvas.num, clamp: canvas.clamp,
    font: (size, o = {}) => canvas.font(size, typeof size === 'number' ? { ...o, mono: o.mono ?? false } : o),
    get reduce() { return canvas.reduce; }, get W() { return canvas.W; }, get H() { return canvas.H; },
    get dragging() { return canvas.dragging; }, get focused() { return canvas.focused; },
    heroSize: n => Math.min(n.h * canvas.num('hero-kh'), n.w * canvas.num('hero-kw'), canvas.num('hero-max')),
    mat(n, material, anchor) {
      n.el.dataset.material = material;
      if (material === 'grow' && anchor === 'top') n.el.dataset.anchor = 'top';
      else delete n.el.dataset.anchor;
    },
    far(n) {
      const far = !!(n.g && (n.crop ? n.g.s <= CROP_FAR : n.g.s < FAR));
      if (far !== n._insFar) {
        n._insFar = far;
        n.el.classList.toggle('ins-far', far);
      }
      return far;
    },
    tip, tipOff,
    plate: n => canvas.call('plate', n),
    tone: canvas.tone,
    setFocus(n, { keys = true } = {}) {
      canvas.setFocus(n);
      if (!keys || !n?.view?.floating?.keys) {
        const active = doc.activeElement;
        if (active && active !== doc.body && active !== doc.documentElement) active.blur();
      } else if (n.t?.input) {
        if (doc.activeElement !== n.t.input) n.t.input.focus({ preventScroll: true });
      } else if (!stream(n)?.focus?.()) n.face.focus({ preventScroll: true });
      canvas.want();
    },
    signal(n) {
      if (!signals.has(n)) signals.set(n, new AbortController());
      return signals.get(n).signal;
    },
    sheet: n => canvas.use('sheet')?.toggle(n.id),
    enter: (n, address) => canvas.use('fly')?.enter(n, address),
  };
  const frame = () => { if (boxed) fill(); };
  function close(n) {
    signals.get(n)?.abort();
    signals.delete(n);
    if (boxed?.n === n) tipOff(boxed.box, n);
  }
  return { kit, frame, close };
}
