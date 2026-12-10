import { markReason } from './_kit.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';
import { faceWords, moreText, sideWords, initialWord } from '../../renderer/record-words.mjs';

const ROW = 20, MAX_H = 195, WORD = 24, TEXT_LINES = 6, FAIL_LINES = 3, BAND = 36;
const HANGUL = /[ᄀ-ᇿ㄰-㆏가-힯]/;
const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

const composite = m => m.t === 'rec' || m.t === 'list';
const prose = m => m.t === 'text' && (HANGUL.test(m.s) || /\s/.test(m.s));
const kindClass = m => (m.t === 'text' ? (prose(m) ? 'prose' : 'mono') : m.t === 'empty' ? 'emp' : m.t === 'bytes' ? 'prose' : 'mono');
const vcls = (vm, s) => (composite(vm) && HANGUL.test(s) ? 'prose' : kindClass(vm));
const firstLine = s => { const i = s.indexOf('\n'); return i < 0 ? { text: s, cut: false } : { text: s.slice(0, i), cut: true }; };
function fitKeys(root) {
  root.classList.add('measure-keys');
  const keys = [...root.querySelectorAll('.row .k')];
  const width = Math.max(24, ...keys.map(k => parseFloat(k.ownerDocument.defaultView.getComputedStyle(k).width)));
  root.classList.remove('measure-keys');
  root.style.setProperty('--kw', Math.ceil(Math.min(132, width)) + 1 + 'px');
}
const factTip = (d, side, name) => esc(name ? name + ' ' : '') + '<span class="mono">· ' + (side === 'in' ? sideWords.in : sideWords.out) + ' '
  + esc(d.port ?? '') + (d.seq ? ' · #' + esc(d.seq) : '') + (d.at != null ? ' · ' + esc(d.at) : '') + '</span>';
const codeTip = code => (code ? ' <span class="mono">· ' + esc(code) + '</span>' : '');
const more = moreText;

const FULL_CSS = 'display:block;max-width:380px;white-space:pre-wrap;margin-bottom:3px;font-variant-ligatures:none';
const cutIn = t => t.dataset.cut === '1' || [t, ...t.querySelectorAll('.v,.t,.w,.row1,.ini')].some(e => e.scrollWidth > e.clientWidth + 1 || e.scrollHeight > e.clientHeight + 1);
function hover(n, ev, kit) {
  const root = n.fv.root, t = ev.target.closest && ev.target.closest('[data-tip]');
  if (!t || !root.contains(t)) { kit.tipOff(); return; }
  const html = (t.dataset.full != null && cutIn(t) ? `<span style="${FULL_CSS}">${esc(t.dataset.full)}</span>` : '') + t.dataset.tip;
  kit.tip(n, html, ev.clientX, ev.clientY);
}

const noneOf = d => d.none || (d.value === undefined && !d.fail ? (d.side === 'in' ? 'ARRIVAL_UNOBSERVED' : 'EMISSION_UNOBSERVED') : null);
function draw(n, kit, bump, nat) {
  const S = n.fv, root = S.root, d = n.data || {};
  root.removeAttribute('data-reason'); root.removeAttribute('title');
  root.className = 'fval print-ladder' + (nat ? ' nat' : ''); root.removeAttribute('style'); root.textContent = '';
  if (!nat) root.style.width = n.w + 'px';
  const side = d.side === 'in' ? 'in' : 'out';
  const none = noneOf(d);
  if (!nat) { kit.mat(n, 'paper'); S.seq = d.seq; S.at = d.at; }
  const C = { n, d, side, kit, S, root, el: kit.el, fixed: !nat, maxH: nat ? MAX_H : n.h };
  if (none) rest(C, none);
  else {
    const shown = d.fail ? failed(C) : filled(C, bump);
    if (!nat) {
      const occ = root.offsetHeight;
      if (n.h - occ >= ROW) { kit.mat(n, 'grow', 'top'); root.classList.add('cap', 'fill'); n.el.style.setProperty('--occ-h', occ + 'px'); }
      else n.el.style.removeProperty('--occ-h');
      blanks(C, shown || null);
    }
  }
  if (!nat) root.style.height = n.h + 'px';
}

function blanks(C, shown) {
  const { d, root, el, n } = C;
  if (root.querySelector('.more')) return;
  const k = Math.floor((n.h - root.offsetHeight) / ROW); if (k <= 0) return;
  const names = shown ? (d.declared || []).filter(x => !shown.has(x)).slice(0, k) : [];
  if (!names.length) return;
  root.classList.add('fill');
  for (const name of names) root.append(el('div', 'row prt', `<span class="k p">${esc(name)}</span><i class="hair"></i><span class="vr"><i class="slot"></i></span>`));
  fitKeys(root);
}

function rest(C, none) {
  const { d, root, el, maxH } = C;
  root.classList.add('rest');
  const word = d.noneText ?? reasonText(none), stateTip = esc(word);
  markReason(root, { code: codeText(none), text: word });
  if (d.initial === undefined && d.declared && d.declared.length) {
    const R = d.roles || {}, heads = [R.title, R.status].filter(k => k && d.declared.includes(k));
    if (heads.length === d.declared.length) {
      root.classList.add('ln1', 'keys');
      root.innerHTML = `<span class="l">${heads.map(k => `<span class="pr">${esc(k)}</span><i class="slot"></i>`).join('')}</span><span class="fst" data-tip="${esc(stateTip)}">${esc(word)}</span>`;
      return;
    }
    root.classList.add('form');
    const names = d.declared, cap = !C.fixed || 15 + names.length * ROW > maxH ? Math.max(1, Math.floor((maxH - 15 - (C.fixed ? 16 : 0)) / ROW) + (C.fixed ? 1 : 0)) : names.length;
    const shown = names.length > cap ? names.slice(0, cap - 1) : names;
    shown.forEach((name, i) => {
      const r = el('div', 'row', `<span class="k p">${esc(name)}</span><i class="hair"></i><span class="vr"><i class="slot"></i>${i === 0 ? `<span class="fst">${esc(word)}</span>` : ''}</span>`);
      if (i === 0) r.querySelector('.fst').dataset.tip = stateTip;
      root.append(r);
    });
    fitKeys(root);
    if (names.length > shown.length) root.append(el('div', 'more', esc(more(names.length - shown.length))));
    return;
  }
  root.classList.add('ln1');
  let left = '';
  if (d.initial !== undefined) {
    const im = d.initial, s = im.s, fl = firstLine(s);
    left = `<span class="l" data-tip="${esc(initialWord + codeTip('initial'))}" data-full="${esc(s)}"${fl.cut ? ' data-cut="1"' : ''}><span class="pr">${esc(initialWord)}</span><span class="ini ${vcls(im, s)}">${esc(fl.text)}</span></span>`;
  }
  root.innerHTML = `${left}<span class="fst" data-tip="${esc(stateTip)}">${esc(word)}</span>`;
}

function failed(C) {
  const { d, side, root, el } = C, f = d.fail;
  root.classList.add('fail');
  const r1 = el('div', 'row1', `<b>${esc(f.sentence ?? f.reason)}</b>${f.detail ? ` · ${esc(f.reason)}` : ''}`);
  r1.dataset.tip = factTip(d, side, ''); r1.dataset.full = f.whole;
  markReason(r1, f);
  root.append(r1);
  fitLines(C, r1, FAIL_LINES);
}

function filled(C, bump) {
  const { d, side, root, el, kit, maxH } = C;
  const m = d.value;
  const rk = kit.tone(d.tone);
  root.style.setProperty('--pick', rk ? `var(--k-${rk})` : 'var(--ink2)');
  root.style.setProperty('--pickt', rk ? `var(--kt-${rk})` : 'var(--ink)');
  const mom = bump ? ' bump' : '';
  const tipAttr = (name, extra) => esc(factTip(d, side, name) + codeTip(extra));

  if (m.t === 'rec' || m.t === 'list') {
    root.classList.add('rec');
    const ch = new Set(d.changed || []), used = new Set();
    let head = null;
    if (m.t === 'rec') {
      const R = d.roles || {}, H = d.heads || {};
      const ti = R.title !== undefined && H.title !== undefined ? { name: R.title, s: H.title } : null;
      const st = R.status !== undefined && H.status !== undefined ? { name: R.status, s: H.status } : null;
      if (ti || st) {
        const sk = st ? kit.tone(d.statusTone) : null;
        head = el('div', 'hd2' + (ti ? '' : ' solo'),
          (ti ? `<b data-tip="${tipAttr(ti.name)}" data-full="${esc(ti.s)}">${esc(ti.s)}</b>` : '')
          + (st ? `<span class="stw" style="color:${sk ? `var(--kt-${sk})` : 'var(--ink2)'}" data-tip="${tipAttr(st.name)}" data-full="${esc(st.s)}">${esc(st.s)}</span>` : ''));
        root.append(head);
        if (ti) used.add(ti.name); if (st) used.add(st.name);
      }
    }
    const rows = m.t === 'rec' ? m.flat.filter(x => !used.has(x.path)) : m.items.map((x, i) => ({ path: String(i), m: x, idx: true }));
    const all = [...rows.map(x => x.path), ...used];
    const marks = m.t === 'rec' && ch.size > 0 && !all.every(p => ch.has(p)) ? ch : new Set();
    if (head && [...used].some(p => marks.has(p))) head.className += ' pick' + mom;
    const headH = head ? ROW : 0;
    const fits = k => 15 + headH + k * ROW <= maxH;
    const cap = !C.fixed ? Math.max(1, Math.floor((maxH - 15 - headH) / ROW)) : fits(rows.length) ? rows.length : Math.max(1, Math.floor((maxH - 15 - headH - 16) / ROW) + 1);
    const shown = rows.length > cap ? rows.slice(0, cap - 1) : rows.slice();
    const rowEls = shown.map(x => { const r = row(C, x.path, x.m, marks.has(x.path), factTip(d, side, x.path), x.idx ? 'idx' : '', mom); root.append(r); return r; });
    fitKeys(root);
    let count = null;
    const setMore = () => {
      const hidden = rows.slice(rowEls.length);
      if (!hidden.length) { if (count) count.remove(); count = null; return; }
      if (!count) { count = el('div', 'more'); root.append(count); }
      count.textContent = more(hidden.length);
      const hid = hidden.filter(x => marks.has(x.path));
      count.className = 'more' + (hid.length ? ' pick' : '');
      count.dataset.tip = esc(m.t === 'list' ? faceWords.hiddenItems(hidden.length) : faceWords.hiddenFields(hidden.length))
        + (hid.length ? ` · ${esc(faceWords.changed)} ` + hid.map(x => '<b style="font-weight:600">' + esc(x.path) + '</b>').join(', ') : '');
    };
    setMore();
    if (C.fixed) {
      for (const r of [...rowEls].reverse()) { if (root.offsetHeight <= maxH) break; if (r.classList.contains('pick')) r.classList.add('one'); }
      while (rowEls.length > 1 && root.offsetHeight > maxH) { rowEls.pop().remove(); setMore(); }
    }
    return m.t === 'rec' ? new Set([...used, ...shown.map(x => x.path.split(' · ')[0])]) : new Set();
  }

  const isText = (m.t === 'text' && (prose(m) || m.s.includes('\n') || m.s.length > WORD)) || (m.t === 'num' && m.s.length > WORD);
  if (isText) {
    root.classList.add('txt');
    const p = el('p', 't' + (prose(m) ? '' : ' mono')); p.textContent = m.s; p.dataset.tip = factTip(d, side, ''); p.dataset.full = m.s; root.append(p);
    if (!C.fixed) { clampLines(C, p, Math.max(1, Math.min(TEXT_LINES, Math.floor((maxH - 20 - 16) / 16)))); return; }
    fitLines(C, p, TEXT_LINES);
    return;
  }

  root.classList.add('one', 'word');
  root.innerHTML = `<span class="w${m.t === 'empty' ? ' emp' : ''}" data-tip="${tipAttr('', m.code)}">${esc(m.s)}</span>`;
}

function row(C, k, vm, pick, tip, cls, mo) {
  const r = C.el('div', 'row' + (cls ? ' ' + cls : '') + (pick ? ' pick' + (mo || '') : ''));
  const s = vm.s, fl = pick ? { text: s, cut: false } : firstLine(s);
  r.dataset.tip = tip; r.dataset.full = s; if (fl.cut) r.dataset.cut = '1';
  r.innerHTML = `<span class="k">${esc(k)}</span><i class="hair"></i><span class="v ${vcls(vm, s)}">${esc(fl.text)}${fl.cut ? '<span class="cutm">…</span>' : ''}</span>`;
  return r;
}

function clampTo(C, p, cap, total) {
  let count = p.nextElementSibling && p.nextElementSibling.classList.contains('more') ? p.nextElementSibling : null;
  if (cap >= total) { p.classList.remove('clamp'); p.style.webkitLineClamp = ''; if (count) count.remove(); return; }
  p.classList.add('clamp'); p.style.webkitLineClamp = String(cap);
  if (!count) { count = C.el('div', 'more'); p.after(count); }
  count.textContent = more(total - cap);
}
const linesOf = p => p._total ?? (p._total = Math.round(p.offsetHeight / 16));
function clampLines(C, p, max) { const total = linesOf(p); if (total > max) clampTo(C, p, max, total); }
function fitLines(C, p, max) {
  const total = linesOf(p);
  let cap = Math.min(max, total);
  clampTo(C, p, cap, total);
  if (C.fixed) while (cap > 1 && C.root.offsetHeight > C.maxH) clampTo(C, p, --cap, total);
}

export default {
  css: new URL('./value.css', import.meta.url).href,
  size(d, kit) {
    const box = kit.el('div', 'node'), root = kit.el('div', 'fval');
    box.style.cssText = 'left:-9999px;top:0;visibility:hidden';
    box.append(root);
    kit.doc.body.append(box);
    draw({ data: d, fv: { root }, w: 0, h: 0 }, kit, false, true);
    const cs = kit.doc.defaultView.getComputedStyle(root);
    const size = { w: Math.ceil(parseFloat(cs.width) - 0.01), h: Math.ceil(parseFloat(cs.height) - 0.01) };
    box.remove();
    return size;
  },
  crop: n => n.h > BAND,
  build(n, kit) {
    const root = kit.el('div', 'fval'); n.face.append(root);
    n.fv = { root };
    root.addEventListener('pointermove', ev => hover(n, ev, kit));
    root.addEventListener('pointerleave', () => kit.tipOff());
    draw(n, kit, false);
  },
  update(n, what, kit) {
    if (what === 'theme' || what === 'state' || !n.fv) return;
    const d = n.data || {}, S = n.fv;
    const fresh = what === 'data' && (d.seq !== S.seq || d.at !== S.at);
    draw(n, kit, fresh && !kit.reduce);
  },
};
