import { faceWords, sideWords, passedWords } from '../../renderer/record-words.mjs';
import { reasonText, codeText, deadLetterReasonParts, deadLetterReasonText } from '../../renderer/reasons.mjs';
import { markReason } from './_kit.mjs';

const ROW = 20, PAD = 6, LINE2 = 16, SIDE = 12, MARK = 7, GAP = 7, HEAD_MAX = 104, HEAD_K = 0.3, VAL_MIN = 96;
const EMPTY = 'ARRIVAL_UNOBSERVED';
const faceRows = d => d.none && d.rows.length
  ? [{ none: true, code: d.none, value: reasonText(d.none) }, ...d.rows] : d.rows;
const said = r => r.fail ? deadLetterReasonParts(r.fail).text : passedWords[r.code] ?? (r.value || reasonText(r.code));
const SIDES = sideWords;

function headMode(rows) {
  rows = rows.filter(r => !r.none);
  if (rows.some(r => r.title != null)) return 'title';
  if (rows.some(r => r.kind)) return 'kind';
  return new Set(rows.map(r => r.side + ':' + r.port)).size > 1 ? 'port' : 'none';
}
const headText = (r, mode) => (r.none ? '' : mode === 'title' ? r.title ?? '' : mode === 'kind' ? r.kind || '' : mode === 'port' ? (r.side === 'out' ? '→ ' : '← ') + (r.port ?? '—') : '');
const headNone = (r, mode) => !r.none && mode === 'port' && r.port == null;
const ixText = r => (r.index == null ? '#—' : '#' + r.index);
const NL = '↵';
const toks = r => (r.value ? [{ c: 'vl', s: r.value }] : []);
const valHTML = (list, esc) => list.map(t => String(t.s).split('\n').map(s => (s ? `<span class="${t.c}">${esc(s)}</span>` : '')).join(`<span class="nl">${NL}</span>`)).join('');
const tokText = list => (list || []).map(t => t.s).join('');

function rowTip(r, esc) {
  if (r.none) return slotTip(r.code, esc);
  const ix = r.index == null ? '#— ' + esc(reasonText('LOCAL_INDEX_UNRECORDED')) : '#' + r.index;
  const at = r.time == null ? esc(reasonText('TIME_UNRECORDED')) : esc(r.time);
  const port = r.port == null ? esc(reasonText('PORT_UNRECORDED')) : esc(r.port);
  const head = `${ix} · ${at} · ${SIDES[r.side === 'out' ? 'out' : 'in']} ${port}${r.kind ? ' · ' + esc(r.kind) : ''}${r.title ? ' · ' + esc(r.title) : ''}`;
  let body;
  if (r.fail) body = esc(`${faceWords.emissionFailed} · ${deadLetterReasonText(r.fail)}`);
  else if (r.code) body = esc(r.whole || r.value || reasonText(r.code));
  else if (r.valueCode) body = esc(r.whole ?? tokText(toks(r)));
  else body = toks(r).length ? esc(tokText(toks(r))).replace(/\n/g, '<br>') : esc(r.kind || r.title || '');
  return `<div class="tk-tip"><span class="mono" style="color:var(--ink3)">${head}</span><br>${body}</div>`;
}
const slotTip = (code, esc) => `<div class="tk-tip">${esc(reasonText(code))}</div>`;

const drawn = m => Math.ceil(parseFloat(m.ownerDocument.defaultView.getComputedStyle(m).width));
function measure(n, items) {
  const { p, m } = n.tk; p.append(m); let w = 0;
  for (const [c, t] of items) { m.className = 'kf-m ' + c; m.textContent = t; w = Math.max(w, drawn(m)); }
  m.remove(); return w;
}
function render(n, kit) {
  const { el, esc } = kit;
  const { p } = n.tk, rows = faceRows(n.data), L = n.h - 2 * PAD;
  const declared = !!n.data.declared || n.tk.sized || Math.floor(L / ROW) > 1;
  p.style.width = n.w + 'px'; p.style.height = n.h + 'px';
  p.textContent = ''; n.tk.rows = [];
  kit.mat(n, 'paper');
  if (!rows.length) {
    const code = n.data.none ?? EMPTY;
    markReason(p, { code: codeText(code), text: reasonText(code) });
    const k = declared ? Math.max(1, Math.floor(L / ROW)) : 1;
    for (let i = 0; i < k; i++) {
      const s = el('div', 'slot' + (declared ? ' ruled' : ''), i ? '' : `<i class="a o"></i><span class="ix">#—</span><span class="pr">${esc(reasonText(code))}</span>`);
      if (!i) s.dataset.slotReason = codeText(code);
      p.append(s);
    }
    return;
  }
  delete p.dataset.reason; p.removeAttribute('title');
  const mode = headMode(rows);
  const ixw = measure(n, rows.map(r => [r.index == null ? 'ix no' : 'ix', ixText(r)]));
  let hw = mode === 'none' ? 0 : Math.min(HEAD_MAX, (n.w - 2 * SIDE) * HEAD_K, measure(n, rows.map(r => [headNone(r, mode) ? 'hd no' : 'hd', headText(r, mode)])));
  const valW = h => n.w - 2 * SIDE - MARK - GAP - ixw - GAP - (h ? h + GAP : 0);
  const headless = mode !== 'none' && valW(hw) < VAL_MIN;
  if (headless) hw = 0;
  hw = Math.ceil(hw);
  const cols = `${MARK}px ${ixw}px ${hw ? hw + 'px ' : ''}minmax(0,1fr)`;
  const fit = Math.max(1, Math.floor(L / ROW)), over = rows.length > fit;
  let show = over ? Math.max(1, fit - 1) : rows.length;
  const hidden = () => rows.length - show;
  const moreText = () => { const h = hidden(), a = rows[rows.length - 1], b = rows[show]; return `${faceWords.olderRows(h)} · ` + (h === 1 ? ixText(a) : `${ixText(a)}–${ixText(b)}`); };
  const rightOf = () => (over && fit === 1 ? moreText() : '');
  const make = (r, k) => {
    const e = el('div', 'rec'); e.dataset.k = k;
    const right = k === 0 ? rightOf() : '';
    e.style.gridTemplateColumns = cols + (right ? ' auto' : '');
    const a = el('i', 'a' + (r.fail ? ' x' : r.code ? ' o' : ''));
    if (!r.fail && !r.code && !r.none) a.dataset.age = k === 0 ? '0' : k <= 2 ? '1' : k <= 5 ? '2' : '3';
    const ix = el('span', 'ix' + (r.index == null ? ' no' : '')); ix.textContent = ixText(r);
    if (r.index == null && !r.none) ix.dataset.reason = 'LOCAL_INDEX_UNRECORDED';
    e.append(a, ix);
    const role = mode === 'kind' ? kit.tone(r.tone) : null;
    if (hw) {
      const hd = el('span', 'hd' + (headNone(r, mode) ? ' no' : '')); hd.textContent = headText(r, mode);
      if (role) hd.style.setProperty('--hc', `var(--kt-${role})`);
      if (headNone(r, mode)) hd.dataset.reason = 'PORT_UNRECORDED';
      e.append(hd);
    }
    const v = el('span', 'v'), list = toks(r);
    if (r.fail) { v.classList.add('fail'); const why = deadLetterReasonParts(r.fail); v.textContent = why.text; markReason(v, why); }
    else if (r.code) { v.classList.add('pr'); v.textContent = said(r); markReason(v, { code: codeText(r.code), text: r.whole || r.value || reasonText(r.code) }); }
    else {
      if (headless && !list.length && headText(r, mode)) {
        v.innerHTML = `<span class="hdv">${esc(headText(r, mode))}</span>`;
        if (role) v.style.setProperty('--hc', `var(--kt-${role})`);
      } else v.innerHTML = valHTML(list, esc);
      if (r.valueCode) markReason(v, { code: r.valueCode, text: r.whole ?? r.value });
    }
    e.append(v);
    if (right) e.append(el('span', 'ago', esc(right)));
    p.append(e);
    return { r, e, a, v };
  };
  const built = [];
  for (let k = 0; k < show; k++) built.push(make(rows[k], k));
  const tv = built[0].v, ov = tv.scrollWidth > tv.clientWidth + 0.5;
  let two = false;
  if (ov && fit > 1) {
    if (!over && L - show * ROW >= LINE2) two = true;
    else if (over && L >= ROW + LINE2 + ROW) {
      two = true;
      const s2 = 1 + Math.floor((L - ROW - (ROW + LINE2)) / ROW);
      while (built.length > s2) built.pop().e.remove();
      show = built.length;
    }
  }
  if (two) {
    const { e, r, v } = built[0];
    e.classList.add('two');
    if (r.whole && r.whole !== r.value) {
      if (r.code || r.fail) v.textContent = r.whole;
      else v.innerHTML = valHTML(toks({ value: r.whole }), esc);
    }
  }
  if (over && fit > 1) p.append(el('div', 'more', esc(moreText())));
  else if (!over) {
    const left = Math.floor((L - show * ROW - (two ? LINE2 : 0)) / ROW);
    for (let i = 0; i < left; i++) p.append(el('div', 'slot ruled'));
  }
  n.tk.rows = built;
}
const topKey = n => { const r = (n.data.rows || [])[0]; return r ? r.index + '|' + r.at : ''; };

export default {
  css: new URL('./transcript.css', import.meta.url).href,
  size(d, kit) {
    const { el, esc } = kit;
    const rows = faceRows(d), box = el('div', 'node'), p = el('div', 'tk-k ins pane'), m = el('span', 'kf-m');
    box.style.cssText = 'left:-9999px;top:0;visibility:hidden'; p.append(m); box.append(p); kit.doc.body.append(box);
    const wOf = (c, html) => { m.className = 'kf-m ' + c; m.innerHTML = html; return drawn(m); };
    const most = xs => xs.reduce((a, b) => Math.max(a, b), 0);
    let w;
    if (!rows.length) w = 2 * SIDE + MARK + GAP + wOf('ix no', '#—') + GAP + wOf('pr', esc(reasonText(d.none ?? EMPTY)));
    else {
      const mode = headMode(rows);
      const ixw = most(rows.map(r => wOf(r.index == null ? 'ix no' : 'ix', esc(ixText(r)))));
      const hw = mode === 'none' ? 0 : Math.min(HEAD_MAX, most(rows.map(r => wOf(headNone(r, mode) ? 'hd no' : 'hd', esc(headText(r, mode))))));
      const vw = most(rows.map(r => (r.fail ? wOf('v fail', esc(said(r))) : r.code ? wOf('v pr', esc(said(r))) : wOf('v', valHTML(toks(r), esc)))));
      w = Math.max(2 * SIDE + MARK + GAP + ixw + GAP + (hw ? hw + GAP : 0) + Math.max(VAL_MIN, vw), hw ? 2 * SIDE + hw / HEAD_K : 0);
    }
    box.remove();
    const k = rows.length ? d.k || rows.length : 1;
    return { w: Math.min(380, Math.max(170, Math.ceil(w))), h: 2 * PAD + ROW * k };
  },
  crop: true,
  build(n, kit) {
    n.face.textContent = '';
    const p = kit.el('div', 'tk-k ins pane'); n.face.append(p);
    n.tk = { p, m: kit.el('span', 'kf-m'), rows: [], top: null, sized: false };
    const signal = kit.signal(n);
    n.face.addEventListener('pointermove', ev => {
      if (kit.dragging) { kit.tipOff(); return; }
      const s = ev.target.closest('[data-slot-reason]');
      if (s) { kit.tip(n, slotTip(n.data.none ?? s.dataset.slotReason, kit.esc), ev.clientX, ev.clientY); return; }
      const e = ev.target.closest('.rec'), r = e && faceRows(n.data)[+e.dataset.k];
      if (r) kit.tip(n, rowTip(r, kit.esc), ev.clientX, ev.clientY); else kit.tipOff();
    }, { signal });
    n.face.addEventListener('pointerleave', () => kit.tipOff(), { signal });
    render(n, kit);
    n.tk.top = topKey(n);
  },
  update(n, what, kit) {
    if (!n.tk || what === 'theme' || what === 'state') return;
    if (what === 'resize') n.tk.sized = true;
    render(n, kit);
    if (what === 'fonts' || what === 'resize') return;
    const k = topKey(n);
    if (k !== n.tk.top) {
      n.tk.top = k;
      const f = n.tk.rows.find(b => !b.r.none)?.e; if (k && f && !kit.reduce) f.classList.add('fresh');
    }
  },
  draw(n, t, kit) { kit.far(n); },
};
