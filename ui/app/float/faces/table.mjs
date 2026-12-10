import { faceWords, moreText } from '../../renderer/record-words.mjs';
import { markReason } from './_kit.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';

let A = null, mctx = null;
const el = (t, c, h) => A.el(t, c, h);
const esc = (s) => A.esc(s);
const tipAttr = (html) => ` data-tip="${esc(html)}"`;
const mono = (s) => ` <span class="mono">· ${s}</span>`;
const more = moreText;

const PAD = 12, GAP = 8, ROW = 20, MINN = 46, MINT = 52, MINK = 72, MINW = 120, BAR = 9;
function typeWidths(host) {
  const sample = el('div', 'ins tp');
  sample.style.cssText = 'position:absolute;visibility:hidden';
  const cells = ['k', 'n', 'm', 'nl', 'na', 'e', 'x'];
  sample.innerHTML = '<div class="heads"><span></span><span class="grp"></span><span class="mc"></span><span class="at"></span></div>'
    + '<div class="sv"><span class="pr"></span><span class="at"></span></div>'
    + '<div class="fx"><span class="why"></span><span class="at"></span></div>'
    + '<div class="one"><span class="nx"></span></div><div class="slots"><em></em></div>'
    + cells.map(k => `<span class="c ${k}"></span>`).join('');
  host.append(sample);
  mctx ??= A.doc.createElement('canvas').getContext('2d');
  function width(selector) {
    const style = A.doc.defaultView.getComputedStyle(sample.querySelector(selector));
    const font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    const upper = style.textTransform === 'uppercase';
    const tracking = parseFloat(style.letterSpacing) || 0;
    const padding = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    return value => {
      const text = upper ? String(value).toUpperCase() : String(value);
      mctx.font = font;
      return mctx.measureText(text).width + [...text].length * tracking + padding;
    };
  }
  const F = { head: width('.heads>span'), group: width('.grp'), more: width('.mc'), at: width('.heads .at'),
    name: width('.sv .pr'), scalarAt: width('.sv .at'),
    failure: width('.fx .why'), failureAt: width('.fx .at'), unobserved: width('.nx'), slots: width('.slots em'),
    cell: Object.fromEntries(cells.map(k => [k, width('.c.' + k)])) };
  sample.remove();
  return F;
}
const cls = (c, i) => (c.code ? 'na' : c.t === 'num' ? 'n' : c.t === 'key' || (i === 0 && c.t === 'text') ? 'k' : c.t === 'bool' ? 'm' : c.t === 'null' ? 'nl' : c.t === 'empty' ? 'e' : 'x');
const keyish = (c, i) => c.t === 'key' || (i === 0 && c.t === 'text');

function cellTip(m, r, i) {
  const col = m.cols[i], c = r.cells[i], where = (m.keyed ? r.key + ' · ' : '#' + r.key + ' · ') + col.label;
  return `${esc(where)}${mono(esc(c.code ? reasonText(c.code) : c.text))}`;
}

function cols(m, maxW, F) {
  const cs = m.cols.map((c, i) => {
    const head = Math.ceil(F.head(c.leaf));
    let w = head;
    for (const r of m.rows) { const x = r.cells[i], k = cls(x, i); w = Math.max(w, F.cell[k](x.code ? '—' : x.text)); }
    const w0 = Math.ceil(w) + 2;
    if (c.t === 'num' && i > 0) w = Math.max(w, MINN);
    if (c.t === 'slots') w = Math.max(w, 8 * 11 + 6 + F.slots(faceWords.unreported));
    w = Math.ceil(w) + 2;
    const floor = keyish(c, i) ? MINK : c.t === 'text' ? MINT : w0;
    return { ...c, head, w, min: Math.min(w, Math.max(head, floor)) };
  });
  const inner = maxW - PAD * 2, sum = (a) => a.reduce((s, c) => s + c.w, 0) + GAP * Math.max(0, a.length - 1);
  for (const [start, end, group] of groups(cs)) {
    const tracks = cs.slice(start, end);
    let need = Math.ceil(F.group(group)) - GAP * (tracks.length - 1) - tracks.reduce((s, c) => s + c.min, 0);
    for (const c of tracks) {
      if (need <= 0) break;
      const keep = Math.min(need, c.w - c.min);
      c.min += keep;
      need -= keep;
    }
    if (need > 0) {
      cs[end - 1].min += need;
      cs[end - 1].w += need;
    }
  }
  const squeeze = (pick) => {
    const over = sum(cs) - inner; if (over <= 0) return;
    const shr = cs.map((c, i) => [c, pick(c, i)]).filter(([c, f]) => f != null && c.w > f), room = shr.reduce((a, [c, f]) => a + c.w - f, 0);
    if (room > 0) { const k = Math.min(1, over / room); shr.forEach(([c, f]) => { c.w = Math.floor(c.w - (c.w - f) * k); }); }
  };
  squeeze((c, i) => (c.t === 'num' && i > 0 ? c.min : null));
  squeeze((c, i) => (keyish(c, i) || c.t === 'text' ? c.min : null));
  const vis = cs.slice(); let hidden = 0;
  const left = () => hidden ? (vis.length ? GAP : 0) + F.more(more(hidden)) : 0;
  while (vis.length) {
    for (const [start, end, group] of groups(vis)) {
      const missing = Math.ceil(F.group(group)) - sum(vis.slice(start, end));
      if (missing > 0) vis[end - 1].w += missing;
    }
    if (sum(vis) + left() <= inner) break;
    vis.pop();
    hidden++;
  }
  return { cs: vis, hidden, all: cs.length, W: Math.ceil(sum(vis) + left()) + PAD * 2 };
}
function* groups(columns) {
  for (let start = 0; start < columns.length;) {
    const group = columns[start].group;
    let end = start + 1;
    while (end < columns.length && columns[end].group === group) end++;
    if (group) yield [start, end, group];
    start = end;
  }
}
const heroPx = (w, h) => Math.max(28, Math.min(Math.min((h || Infinity) * A.num('hero-kh'), w * A.num('hero-kw'), A.num('hero-max')), w * .16, 40));

function heads(w, m, L, p, opt, F) {
  const tpl = L.cs.map((c) => c.w + 'px').join(' '), hs = el('div', 'heads'); hs.style.gridTemplateColumns = L.hidden ? (tpl + ' 1fr').trim() : tpl;
  if (opt.tip) hs.dataset.tip = opt.tip;
  const grouped = L.cs.some((c) => c.group);
  let x = 0, reach = 0;
  L.cs.forEach((c, i) => {
    const s = el('span', c.t === 'num' ? 'n' : ''); s.textContent = c.leaf;
    s.dataset.tip = c.t === 'key' ? esc(c.label) : c.t === 'slots' ? `${esc(c.label)}${mono(m.asm.slots)}`
      : esc(c.label) + (c.path && c.path.length ? mono(esc(c.path.join('.'))) : '');
    if (grouped) s.style.gridRow = 2; s.style.gridColumn = i + 1; hs.append(s);
    reach = Math.max(reach, x + (c.t === 'num' ? c.w : c.head));
    x += c.w + GAP;
  });
  for (const [start, end, group] of groups(L.cs)) {
    const s = el('span', 'grp');
    s.textContent = group;
    s.style.gridColumn = `${start + 1}/${end + 1}`;
    s.dataset.tip = esc(group);
    hs.append(s);
  }
  const inner = w - PAD * 2;
  if (L.hidden) {
    const mc = el('span', 'mc hidden-count');
    mc.style.gridColumn = L.cs.length + 1;
    mc.style.gridRow = grouped ? 2 : 1;
    mc.textContent = more(L.hidden); mc.dataset.tip = esc(faceWords.columnsShown(L.cs.length, L.all)); hs.append(mc);
  } else if (opt.right) {
    const r = el('span', 'mc', opt.right); for (const t of r.querySelectorAll('[title]')) t.removeAttribute('title'); r.dataset.tip = opt.rightTip || ''; hs.append(r);
  } else if (opt.at && reach + 10 + F.at(opt.at) <= inner) {
    const a = el('span', 'at'); a.textContent = opt.at; a.dataset.tip = hs.dataset.tip || ''; hs.append(a);
  }
  p.append(hs); return tpl;
}
function table(m, L, p, tpl, opt) {
  const rows = el('div', 'rows' + (opt.sunk ? ' sunk' : '')); p.append(rows);
  const k = L.cs.length, bump = 'var(--ink2)';
  m.rows.forEach((r, j) => {
    const any = opt.fresh && r.cells.slice(0, k).some((c) => c.up);
    const rr = el('div', 'rec' + (j === m.rows.length - 1 ? ' last' : '') + (any ? ' fl' : '')); rr.style.gridTemplateColumns = tpl; rows.append(rr);
    r.cells.slice(0, k).forEach((c, i) => {
      const kk = cls(c, i), s = el('span', 'c ' + kk + (kk === 'na' && m.cols[i].t === 'num' ? ' rn' : '')); s.textContent = c.code ? '—' : c.text; s.dataset.tip = cellTip(m, r, i);
      if (c.code) markReason(s, { code: c.code, text: reasonText(c.code) });
      if (opt.fresh && c.up) { s.classList.add('up'); s.style.setProperty('--bump', bump); }
      rr.append(s);
    });
  });
  return rows;
}
function fit(rows) {
  if (!rows) return;
  const H = rows.clientHeight, rs = [...rows.querySelectorAll('.rec')];
  let vis = rs.findIndex((r) => r.offsetTop + r.offsetHeight > H + .5); if (vis < 0) return;
  while (vis > 0 && rs[vis - 1].offsetTop + rs[vis - 1].offsetHeight + 18 > H + .5) vis--;
  rs.slice(vis).forEach((r) => (r.style.display = 'none')); if (vis > 0) rs[vis - 1].classList.add('last');
  const mo = el('div', 'more'); mo.textContent = more(rs.length - vis); mo.dataset.tip = esc(faceWords.rowsShown(vis, rs.length)); rows.append(mo);
}
function blank(rows, tpl) {
  if (!rows || rows.querySelector('.more')) return;
  let used = 0; for (const e of rows.children) if (e.style.display !== 'none') used += e.offsetHeight;
  const k = Math.floor((rows.clientHeight - used) / ROW); if (k <= 0) return;
  const lastRow = rows.querySelector('.rec.last'); if (lastRow) lastRow.classList.remove('last');
  for (let j = 0; j < k; j++) { const rr = el('div', 'rec prt' + (j === k - 1 ? ' last' : '')); rr.style.gridTemplateColumns = tpl; rows.append(rr); }
}
function heroGlyphs(box, from, to) {
  const k = Math.max(from.length, to.length), a = from.padStart(k), b = to.padStart(k);
  [...b].forEach((ch, i) => {
    const s = el('s'); s.textContent = ch;
    if (a[i] !== ch && !A.reduce) { s.className = 'f'; s.dataset.was = a[i]; s.style.setProperty('--d', i * 45 + 'ms'); }
    box.append(s);
  });
}
function hero(w, h, t, p, opt) {
  const px = heroPx(w, h), hd = el('div', 'hd');
  const hv = el('span', 'ins-hero'); hv.style.setProperty('--hero', px.toFixed(1) + 'px');
  if (t.code) { const v = el('i', 'vac'); v.style.width = (px * .56).toFixed(1) + 'px'; v.style.height = (px * .72).toFixed(1) + 'px'; markReason(v, { code: codeText(t.code), text: t.text }); v.dataset.tip = `${esc(t.label)} · ${esc(t.text)}`; hd.append(v); }
  else {
    const was = opt.was ?? null;
    if (was != null && was !== t.text) heroGlyphs(hv, was, t.text); else hv.textContent = t.text;
    hv.dataset.tip = `${esc(t.label)}${mono(esc(t.text))}`; hd.append(hv);
  }
  const lb = el('span', 'pr'); lb.textContent = t.label; hd.append(lb);
  p.append(hd, el('div', 'rule'));
}
function build(d, w, h, host, opt, F = typeWidths(host)) {
  const m = d.m, inner = w - PAD * 2;
  const p = el('div', 'pane ins tp'); p.style.width = w + 'px';
  if (h != null) p.style.height = h + 'px';
  host.append(p);
  if (d.total && m.state !== 'assembly') hero(w, h, d.total, p, opt);
  if (m.state === 'failed' || m.state === 'scalar') {
    const at = m.at ? esc(m.at) : '', failedOn = esc(faceWords.failedOn(d.port ?? ''));
    if (m.state === 'failed') {
      const fx = el('div', 'fx');
      markReason(fx, m.err);
      const showTime = at && F.failureAt(m.at) <= inner - BAR;
      fx.innerHTML = `<span class="why"${tipAttr(esc(m.err.whole))}>${esc(m.err.whole)}</span>${showTime ? `<span class="at"${tipAttr(failedOn + mono(at))}>${at}</span>` : ''}`;
      if (at && !showTime) fx.dataset.tip = failedOn + mono(at);
      p.append(fx);
    } else {
      const k = cls(m.value, 1), need = F.name(m.name) + 6 + F.cell[k](m.value.text) + 6 + F.scalarAt(m.at || '');
      const sv = el('div', 'sv'); sv.innerHTML = `<span class="pr">${esc(m.name)}</span><span class="v c ${k}">${esc(m.value.text)}</span>${need <= inner && at ? `<span class="at">${at}</span>` : ''}`;
      sv.dataset.tip = esc(m.source);
      p.append(sv);
    }
    const tip = m.state === 'failed' ? failedOn + mono(at) : esc(m.source);
    const pm = d.prev;
    if (!pm) {
      if (!opt.measuring && h != null && m.cols.length) { const L = cols(m, w, F), tpl = heads(w, m, L, p, { tip }, F), rows = el('div', 'rows'); p.append(rows); blank(rows, tpl); }
      return { p, m };
    }
    const PL = cols(pm, w, F);
    const cap = el('div', 'prev'); cap.innerHTML = `<span class="pr">${esc(faceWords.previousRecord)}</span><span class="at">${esc(pm.at ?? '')}</span>`; cap.dataset.tip = esc(faceWords.previousTable) + (m.state === 'scalar' ? mono(esc(faceWords.notTable)) : ''); p.append(cap);
    const tpl = heads(w, pm, PL, p, { tip: esc(pm.source ?? '') }, F), rows = table(pm, PL, p, tpl, { sunk: true }); if (!opt.measuring) { fit(rows); blank(rows, tpl); } return { p, m };
  }
  if (m.state === 'assembly') {
    const rightTip = m.asm.declared ? `${esc(faceWords.declared)} ${esc(m.asm.key)}${mono(esc(m.asm.declared))}` : `${esc(reasonText('UNDECLARED'))}`;
    const L = cols(m, w, F), tpl = heads(w, m, L, p, { right: m.asm.window, rightTip }, F);
    const rows = el('div', 'rows'); p.append(rows);
    const rr = el('div', 'rec last'); rr.style.gridTemplateColumns = tpl; rows.append(rr);
    rr.innerHTML = ['<span class="c na">—</span>', `<span class="c slots" data-reason="${esc(m.asm.code)}"${tipAttr(`${m.asm.slots} · ${esc(m.asm.reason)}`)}>${'<b></b>'.repeat(Math.max(0, +m.asm.capacity || 0))}<em>${esc(faceWords.unreported)}</em></span>`].slice(0, L.cs.length).join('');
    return { p, m };
  }
  const L = cols(m, w, F), tpl = heads(w, m, L, p, { at: m.at, tip: m.source ? esc(m.source) : '' }, F);
  if (m.state === 'rows') { const rows = table(m, L, p, tpl, opt); if (!opt.measuring) { fit(rows); blank(rows, tpl); } }
  else {
    const rows = el('div', 'rows'); p.append(rows);
    const k = m.state === 'zero' ? 1 : 2;
    for (let j = 0; j < k; j++) {
      const rr = el('div', 'rec' + (j === k - 1 ? ' last' : '')); rr.style.gridTemplateColumns = tpl; rows.append(rr);
      if (m.state === 'zero') rr.innerHTML = `<span class="one"><span>${esc(m.zero)}</span></span>`;
      else if (j === 0) rr.innerHTML = `<span class="one"><span class="nx" data-reason="${esc(codeText(m.code))}"${tipAttr(esc(reasonText(m.code)))}>${esc(reasonText(m.code))}</span></span>`;
    }
    if (m.state === 'zero' && !opt.measuring && h != null) blank(rows, tpl);
  }
  return { p, m };
}

function render(n, data, fresh) {
  const d = n.data;
  n.face.textContent = '';
  build(d, n.w, n.h, n.face, { was: data ? n.tp.total : null, fresh });
  n.tp.total = d.total && !d.total.code ? d.total.text : null;
  n.tp.seq = d.seq;
  A.mat(n, 'paper');
}

export default {
  css: new URL('./table.css', import.meta.url).href,
  size(d, kit) {
    A = kit;
    const box = el('div', 'node'); box.style.cssText = 'left:-9999px;top:0;visibility:hidden'; A.doc.body.append(box);
    const F = typeWidths(box);
    const maxW = 460, m = d.m, L = cols(m, maxW, F);
    let w = Math.max(MINW, L.W);
    if (m.state === 'unobserved') w = Math.max(w, Math.ceil(PAD * 2 + F.unobserved(reasonText(m.code))));
    if (d.total && m.state !== 'assembly') {
      const pane = el('div', 'ins tp');
      box.append(pane);
      hero(w, 0, d.total, pane, {});
      const line = pane.querySelector('.hd');
      line.style.width = 'max-content';
      w = Math.max(w, Math.ceil(line.getBoundingClientRect().width));
      pane.remove();
    }
    if (m.state === 'failed') w = Math.max(w, Math.min(maxW, Math.ceil(PAD * 2 + BAR + Math.max(F.failure(m.err.whole), F.failureAt(m.at || '')))));
    if (m.state === 'scalar') w = Math.max(w, Math.min(maxW, Math.ceil(PAD * 2 + F.name(m.name) + 6 + F.cell[cls(m.value, 1)](m.value.text) + 6 + F.scalarAt(m.at || ''))));
    if ((m.state === 'failed' || m.state === 'scalar') && d.prev) w = Math.max(w, cols(d.prev, maxW, F).W);
    w = Math.min(Math.max(w, MINW), Math.max(maxW, MINW));
    const { p } = build(d, w, null, box, { measuring: true }, F);
    const h = Math.ceil(p.getBoundingClientRect().height); box.remove();
    return { w, h };
  },
  crop: true,
  build(n, kit) {
    A = kit;
    const f = n.face, signal = kit.signal(n); n.tp = { seq: null, total: null };
    f.addEventListener('pointermove', (ev) => {
      const t = ev.target.closest && ev.target.closest('[data-tip]');
      if (!t || !f.contains(t) || !t.dataset.tip) { kit.tipOff(); return; }
      kit.tip(n, t.dataset.tip, ev.clientX, t.getBoundingClientRect().top);
    }, { signal });
    f.addEventListener('pointerleave', () => kit.tipOff(), { signal });
    render(n, false, false);
  },
  update(n, what, kit) {
    A = kit;
    if (what === 'theme' || what === 'state') return;
    render(n, what === 'data', what === 'data' && n.data.seq !== n.tp.seq);
  },
  draw(n, t, kit) { kit.far(n); },
};
