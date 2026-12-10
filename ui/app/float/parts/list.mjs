import { catalogGroup } from '../../renderer/catalog.mjs';
import { codeText, reasonText } from '../../renderer/reasons.mjs';

let nextId = 0;

export function choiceList(canvas, { at, rows, label, search, pick, onClose }) {
  const doc = canvas.stage.ownerDocument, win = doc.defaultView;
  const { signal } = canvas;
  const layer = canvas.el('div', 'float-hands'), el = canvas.el('div', 'float-list');
  const body = canvas.el('div', 'rows'), previous = doc.activeElement;
  const anchor = canvas.unproj(at.x, at.y), id = `float-list-${++nextId}`;
  const where = () => canvas.proj(anchor.x, anchor.y);
  let shown = [], buttons = [], selected = -1, closed = false, picked = false;
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-label', label);
  const input = search ? canvas.el('input') : null;
  const keys = input ?? body;
  const coarse = () => doc.documentElement.classList.contains('hp-coarse');
  body.id = id;
  body.tabIndex = -1;
  body.setAttribute('role', input ? 'listbox' : 'menu');
  body.setAttribute('aria-label', label);
  if (input) {
    input.setAttribute('aria-label', search);
    input.setAttribute('role', 'combobox');
    input.setAttribute('aria-controls', id);
    input.setAttribute('aria-expanded', 'true');
    input.setAttribute('aria-autocomplete', 'list');
    input.placeholder = 'Search';
    input.spellcheck = false;
    input.autocomplete = 'off';
    input.addEventListener('input', filter, { signal });
    el.append(input);
  }
  el.append(body);
  layer.append(el);

  function close(restore = true) {
    if (closed) return false;
    closed = true;
    const focused = el.contains(doc.activeElement);
    win.removeEventListener('pointerdown', outside, true);
    win.removeEventListener('blur', blurred);
    layer.remove();
    if (restore && focused && previous?.isConnected) previous.focus({ preventScroll: true });
    onClose?.(picked);
    return true;
  }
  function outside(event) { if (!el.contains(event.target)) close(false); }
  function blurred() { close(false); }
  function paint(scroll = false) {
    buttons.forEach((button, i) => {
      button.classList.toggle('on', i === selected);
      if (input) button.setAttribute('aria-selected', String(i === selected));
    });
    const button = buttons[selected];
    if (button) keys.setAttribute('aria-activedescendant', button.id);
    else keys.removeAttribute('aria-activedescendant');
    if (scroll) button?.scrollIntoView({ block: 'nearest' });
  }
  function choose(i) {
    const row = shown[i];
    if (!row?.enabled) return;
    picked = true;
    close();
    void pick(row, where());
  }
  function filter() {
    const query = input?.value.trim().toLowerCase() ?? '';
    shown = rows.filter(row => !query || `${row.label} ${row.type ?? ''}`.toLowerCase().includes(query));
    body.replaceChildren();
    buttons = [];
    let group;
    shown.forEach((row, i) => {
      if (row.group && row.group !== group) {
        group = row.group;
        const head = canvas.el('div', 'hd', group);
        head.setAttribute('role', 'presentation');
        body.append(head);
      }
      const button = canvas.el('button', 'r');
      button.type = 'button';
      button.tabIndex = -1;
      button.id = `${id}-${i}`;
      button.setAttribute('role', input ? 'option' : 'menuitem');
      button.disabled = !row.enabled;
      button.append(canvas.el('span', '', row.label));
      if (row.code) {
        button.dataset.reason = codeText(row.code);
        button.title = reasonText(row.code);
        if (!row.enabled) {
          const why = canvas.el('small', '', button.title);
          why.dataset.reason = button.dataset.reason;
          button.append(why);
        }
      }
      button.addEventListener('pointermove', () => {
        if (row.enabled) { selected = i; paint(); }
      }, { signal });
      button.addEventListener('click', () => choose(i), { signal });
      buttons.push(button);
      body.append(button);
    });
    if (!shown.length) {
      const empty = canvas.el('div', 'r empty', reasonText('PALETTE_NO_MATCH'));
      empty.dataset.reason = 'PALETTE_NO_MATCH';
      body.append(empty);
    }
    selected = shown.findIndex(row => row.enabled);
    paint();
    place();
  }
  function place() {
    if (closed) return;
    const spot = where(), top = canvas.stage.ownerDocument.querySelector('.window-drag')?.getBoundingClientRect().height ?? 0;
    const minTop = Math.max(0, top - 28);
    el.style.maxHeight = `${Math.max(0, canvas.H - minTop)}px`;
    el.style.maxWidth = `${canvas.W}px`;
    el.style.left = `${Math.max(0, Math.min(spot.x, canvas.W - el.offsetWidth))}px`;
    el.style.top = `${Math.max(minTop, Math.min(spot.y, canvas.H - el.offsetHeight))}px`;
  }
  el.addEventListener('keydown', event => {
    event.stopPropagation();
    const d = { ArrowDown: 1, ArrowUp: -1, Tab: event.shiftKey ? -1 : 1 }[event.key];
    if (event.key === 'Escape') { event.preventDefault(); close(); }
    else if (d) {
      event.preventDefault();
      const n = shown.length;
      const start = selected < 0 ? (d > 0 ? -1 : 0) : selected;
      for (let step = 1; step <= n; step++) {
        const i = (start + d * step + n) % n;
        if (shown[i].enabled) { selected = i; break; }
      }
      paint(true);
    } else if (event.key === 'Enter') { event.preventDefault(); choose(selected); }
    else if (input && doc.activeElement !== input && event.key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey) {
      input.focus({ preventScroll: true });
    }
  }, { signal });
  el.addEventListener('pointerdown', event => {
    event.stopPropagation();
    if (event.target !== input) {
      event.preventDefault();
      (coarse() && doc.activeElement !== input ? body : keys).focus({ preventScroll: true });
    }
  }, { signal });
  el.addEventListener('dblclick', event => event.stopPropagation(), { signal });
  el.addEventListener('wheel', event => {
    if (!event.ctrlKey && !event.metaKey && body.scrollHeight > body.clientHeight) event.stopPropagation();
  }, { signal });
  canvas.stage.append(layer);
  filter();
  win.addEventListener('pointerdown', outside, { capture: true, signal });
  win.addEventListener('blur', blurred, { signal });
  (coarse() ? body : keys).focus({ preventScroll: true });
  return { el, close, place, update(next) { rows = next; filter(); } };
}

export default function install(canvas) {
  let open = null;
  const close = (restore = true) => { const closed = open?.list.close(restore) ?? false; open = null; return closed; };
  canvas.provide('list', {
    close,
    open(at, from = null) {
      const author = canvas.use('author'), hands = canvas.use('hands');
      if (!author || !hands.prepareChoice()) return;
      const rows = author.rows(from?.node.id).map(row => ({ ...row,
        label: row.fill ? `${row.label}…` : row.label,
        ...catalogGroup(row.presentation_role),
      })).sort((a, b) => a.rank - b.rank || a.label.localeCompare(b.label));
      open = { from, list: choiceList(canvas, { at, rows, label: 'New actor', search: 'Search actors',
        pick: (row, where) => hands.pickActor(row, where, from) }) };
    },
  });
  canvas.part('list', {
    onFrame() { open?.list.place(); },
    onFocus() { close(); },
    onRemove(n) { if (open?.from === n) close(); },
  });
}
