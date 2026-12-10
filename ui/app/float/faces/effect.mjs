import { escape as esc, formatReading } from '../../renderer/view-registry.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';
import { faceWords, moreText, passedWords } from '../../renderer/record-words.mjs';
import { reasonAttrs } from './_kit.mjs';
import { stageBox } from '../core.mjs';

const G = { pad: 12, head: 20, line: 16, rule: 8, row: 20, more: 16, rest: 36, nameMin: 48 };
const NAT = { body: 5, past: 3, rows: 6 };
const WIDTH = { named: 340, one: 312 };

const seqText = s => (s == null ? '' : `#${formatReading(s)?.text ?? String(s)}`);
const mk = p => (!p ? 'none' : !p.out ? 'pend' : p.out.st);
const sizeOf = o => (o && (o.st === 'ok' || o.st === 'exit') && o.sizeText ? o.sizeText : '');
const more = moreText;
const banded = n => n.h <= G.rest + 0.5;
const isEmpty = d => !d.top;
const boxOf = n => {
  const { w, h } = stageBox(n.w, n.h, n.g?.s ?? 1, n.cs ?? 1);
  return [w, h];
};
const boxKey = n => boxOf(n).map(v => Math.round(v)).join('x');

function anim(kit, fn, dur, delay = 0) {
  if (kit.reduce) { fn(1); return; }
  fn(0);
  const win = kit.doc.defaultView, t0 = win.performance.now() + delay * 1000;
  const step = now => { const p = Math.max(0, Math.min(1, (now - t0) / (dur * 1000))); fn(p); if (p < 1) win.requestAnimationFrame(step); };
  win.requestAnimationFrame(step);
}
const land = p => 1 - Math.pow(1 - p, 4);

function nameHTML(t) {
  if (!t) return '';
  if (t.dir != null) return `<b>${esc(t.file)}</b>${t.dir ? `<span class="pr">${esc(t.dir)}</span>` : ''}`;
  const facts = (t.facts || []).filter(f => f[1] != null).map(f => `<span class="pr">${esc(f[0])} ${esc(f[1])}</span>`).join('');
  return `<b>${esc(t.label)}</b>${t.effect ? `<span class="pr">${esc(t.effect)}${t.approval ? ` · ${esc(t.approval)}` : ''}</span>` : ''}${facts}`;
}
function valueHTML(p) {
  const o = p && p.out;
  if (!o && p?.outCode) return `<span class="v" ${reasonAttrs({ code: p.outCode, text: reasonText(p.outCode) })}>${esc(reasonText(p.outCode))}</span>`;
  if (!o) return '<span class="v"><i class="na"></i></span>';
  if (o.st === 'ok') return `<span class="v">${esc(o.sizeText || '')}</span>`;
  if (o.st === 'exit') return `<span class="v exit">${esc(o.word)}</span>`;
  if (o.st === 'failed') return `<span class="v failed" ${reasonAttrs({ code: o.code, text: o.kindText })}><span>${esc(o.kindText)}</span></span>`;
  return `<span class="v"><span class="w">${esc(o.word)}</span></span>`;
}
function headHTML(t, p) {
  const o = p.out;
  const seal = o ? `<span class="seal ${o.st}" ${o.st === 'failed' ? reasonAttrs({ code: o.code, text: o.kindText }) : ''}>${esc(o.word)}</span>` : '<span class="seal wait"></span>';
  const who = p.loose ? `<span class="st1">${esc(reasonText(o.cut))}</span>` : nameHTML(t);
  return `<div class="g rec hd" data-k="${esc(p.key || '')}" data-s="${p.in.seq == null ? '' : p.in.seq}"><em class="pip ${mk(p)}"></em><span class="sq f">${seqText(p.in.seq)}</span>`
    + `<span class="nm">${who}${o ? `<span class="to f">→ ${seqText(o.seq)}</span>` : ''}</span>`
    + (p.outCode ? valueHTML(p) : `<span class="v"><span class="sz f">${esc(sizeOf(o))}</span>${seal}</span>`) + '</div>';
}
function bodyHTML(p, k, tl) {
  const L = p.in.lines || [], h = [];
  const first = L[0];
  const tx = s => (s === '' ? '&nbsp;' : esc(s));
  if (p.in.doc) {
    if (p.in.empty) return '<div class="g bl"><span></span><span class="sq no">01</span><span class="tx doc"><i class="empty"></i></span></div>';
    for (let i = 0; i < k; i++) h.push(`<div class="g bl"><span></span><span class="sq no">${String(i + 1).padStart(2, '0')}</span><span class="tx doc">${tx(L[i])}</span></div>`);
  } else if (p.in.title) {
    const kt = Math.min(k, tl);
    if (kt > 0) h.push(`<div class="g bl tt" style="height:${kt * G.line}px"><span></span><span></span><span class="tx sans title" ${lineAttrs(first)} style="-webkit-line-clamp:${kt}">${p.in.empty ? '<i class="empty"></i>' : esc(titleText(first))}</span></div>`);
    for (let i = 1; i <= k - kt; i++) h.push(`<div class="g bl"><span></span><span></span><span class="tx sans" ${lineAttrs(L[i])}>${esc(lineText(L[i]))}</span></div>`);
  } else if (k > 0) {
    h.push(`<div class="g bl"><span></span><span></span><span class="tx" ${lineAttrs(first)}>${p.in.empty ? '<i class="empty"></i>' : esc(L.map(lineText).join(' '))}</span></div>`);
  }
  return h.join('');
}
const lineText = line => line?.code ? passedWords[line.code] ?? line.text : line;
const titleText = line => passedWords[line?.code] ?? line?.whole ?? lineText(line);
const lineAttrs = line => line?.code ? reasonAttrs(line) : '';
const failureHTML = out => `<div class="g bl"><span></span><span></span><span class="tx failed" ${reasonAttrs({ code: out.code, text: out.kindText })}>${esc(out.kindText)}</span></div>`;
function moreHTML(k, hidden, pre = '') {
  let tail = '';
  if (hidden) {
    const bad = hidden.filter(p => p && p.out && p.out.st !== 'ok');
    if (bad.length) tail = ` · ${faceWords.notOk(`<span${bad.some(p => p.out.st !== 'int') ? ' class="bad"' : ''}>${bad.length}</span>`)}`;
  }
  return `<div class="g mo"><span></span><span></span><span class="mt">${pre}${more(k)}${tail}</span></div>`;
}
function ledgerRow(t, p, top, unread) {
  const cls = !p ? ' un' : p === top ? ' cur' : '';
  const v = unread ? `<span class="v"><span class="st1">${esc(reasonText(t.cut))}</span></span>` : valueHTML(p);
  return `<div class="g rec${cls}${unread ? ' unk' : ''}" data-k="${esc(t.key)}"><em class="pip ${unread ? 'unk' : mk(p)}"></em><span class="sq">${p ? seqText(p.in.seq) : ''}</span><span class="nm">${nameHTML(t)}</span>${v}</div>`;
}
function pastRow(p) {
  if (p.loose) return `<div class="g rec unk"><em class="pip ${mk(p)}"></em><span class="sq"></span><span class="nm"><span class="st1">${esc(reasonText(p.out.cut))}</span><span class="to">→ ${seqText(p.out.seq)}</span></span>${valueHTML(p)}</div>`;
  const L = p.in.lines || [];
  const tx = p.in.empty ? '<i class="empty"></i>' : esc(lineText(L[0]) || '');
  return `<div class="g rec" data-k="${esc(p.key)}" data-s="${p.in.seq}"><em class="pip ${mk(p)}"></em><span class="sq">${seqText(p.in.seq)}</span><span class="nm"><span ${lineAttrs(L[0])} class="tx${p.in.title ? ' sans' : ' doc'}">${tx}</span></span>${valueHTML(p)}</div>`;
}

function seqWidth(pane, pairs, kit) {
  const index = kit.el('span', 'sq');
  index.style.cssText = 'position:absolute;width:max-content;visibility:hidden';
  index.textContent = pairs.reduce((longest, p) => {
    const seq = seqText(p.in.seq);
    return seq.length > longest.length ? seq : longest;
  }, seqText(0));
  pane.append(index);
  const width = parseFloat(kit.doc.defaultView.getComputedStyle(index).width);
  index.remove();
  return Math.ceil(width);
}
function fitWidth(pane, sqw, named) {
  const vw = named ? 128 : 92;
  pane.style.setProperty('--sqw', `${sqw}px`);
  pane.style.removeProperty('--vw'); pane.classList.remove('nsq');
  let name = pane.clientWidth - 20 - 7 - sqw - vw - 18;
  if (name >= G.nameMin) return;
  pane.classList.add('nsq'); name += sqw;
  if (name < G.nameMin) pane.style.setProperty('--vw', `${Math.max(40, vw - (G.nameMin - name))}px`);
}
function titleLines(kit, pane, p) {
  if (!p.in.title || p.in.empty) return 1;
  const probe = kit.el('div', 'g bl tt', `<span></span><span></span><span class="tx sans title" style="-webkit-line-clamp:3">${esc(titleText(p.in.lines[0]) || '')}</span>`);
  probe.style.cssText = 'position:absolute;left:10px;right:10px;top:0;height:auto;visibility:hidden';
  pane.append(probe);
  const k = Math.max(1, Math.min(3, Math.round(probe.querySelector('.tx').offsetHeight / G.line)));
  probe.remove();
  return k;
}
const bodyCount = (p, tl) => (p.loose ? 0 : p.in.doc ? Math.max(1, p.in.empty ? 1 : p.in.lines.length) : p.in.title ? tl + Math.max(0, p.in.lines.length - 1) : 1);
function layoutOf(named, B, failureLines, R, avail, natural) {
  const H = (kb, kp) => G.head + G.line * kb + G.line * failureLines + (kp > 0
    ? (kb < B ? G.more : 0) + G.rule + G.row * kp + (kp < R ? G.more : 0)
    : (R > 0 ? G.rule : 0) + (kb < B || R > 0 ? G.more : 0));
  if (natural) { const kb = Math.min(B, NAT.body), kp = Math.min(R, named ? NAT.rows : NAT.past); return { kb, kp, h: H(kb, kp) }; }
  const kb0 = Math.min(B, 1);
  for (let res = Math.min(R, NAT.past); res >= 0; res--) {
    let kb = -1;
    for (let k = B; k >= kb0; k--) { if (k === B - 1 && B > 1) continue; if (H(k, res) <= avail) { kb = k; break; } }
    if (kb < 0) continue;
    let kp = res;
    if (kb === B) while (kp < R && H(kb, kp + 1) <= avail) kp++;
    return { kb, kp, h: H(kb, kp) };
  }
  if (H(0, 0) <= avail) return { kb: 0, kp: 0, h: H(0, 0) };
  return { kb: 0, kp: 0, h: H(0, 0), over: true };
}
function fitHead(box) {
  const nm = box.querySelector('.rec.hd .nm');
  if (nm && nm.scrollWidth > nm.clientWidth + 0.5) nm.classList.add('nto');
}

function paint(n, kit, natural) {
  const d = n.data || {}, pairs = d.pairs || [], fx = n.efx;
  const pane = kit.el('div', `pane ins efx ${d.named ? 'named' : 'one'}`);
  const [bw, bh] = boxOf(n);
  pane.style.width = `${bw}px`;
  if (!natural) pane.style.height = `${bh}px`;
  n.face.replaceChildren(pane);
  fx.pane = pane; fx.peekP = null; fx.box = natural ? null : boxKey(n);
  fx.empty = isEmpty(d);
  kit.mat(n, 'paper');
  if (fx.empty) {
    pane.dataset.reason = codeText(d.undeclared || d.unobserved || '');
    if (natural || banded(n)) return paintRest(n, pane);
    return paintBare(n, kit, pane, natural);
  }
  const named = !!d.named;
  const top = d.top;
  fx.top = top;
  fx.sig = { key: top.key, out: top.out ? { seq: top.out.seq, st: top.out.st } : null };
  const tTop = top.loose ? null : named ? d.targets.find(t => t.key === top.key) || { key: top.key, label: top.key } : d.targets[0];
  fitWidth(pane, seqWidth(pane, pairs, kit), named);
  const rows = named ? d.targets : d.past || [];
  const R = rows.length;
  const tl = titleLines(kit, pane, top);
  const B = bodyCount(top, tl), failureLines = top.out?.st === 'failed' ? 1 : 0;
  const L = layoutOf(named, B, failureLines, R, natural ? Infinity : pane.clientHeight - G.pad, natural);
  const lineCut = L.kb < B ? B - L.kb : 0, fold = L.kp === 0 && R > 0;
  const showFailure = failureLines && !L.over;
  fx.topHTML = headHTML(tTop, top) + bodyHTML(top, L.kb, tl) + (lineCut && !fold ? moreHTML(lineCut) : '') + (showFailure ? failureHTML(top.out) : '');
  fx.topH = G.head + G.line * (L.kb + (lineCut && !fold ? 1 : 0) + Number(showFailure));
  const shown = rows.slice(0, L.kp), hidden = rows.slice(L.kp);
  let bot = named ? shown.map(t => ledgerRow(t, t.pair, top, t.unread)).join('') : shown.map(p => pastRow(p)).join('');
  const pre = fold && lineCut ? `${more(lineCut)} · ` : '';
  if (hidden.length) bot += named ? moreHTML(hidden.length, hidden.map(t => t.pair), pre) : moreHTML(hidden.length, hidden, pre);
  else if (lineCut && fold) bot += moreHTML(lineCut);
  let blanks = 0;
  if (!natural && !named && !hidden.length && !lineCut && !L.over) blanks = Math.max(0, Math.floor((pane.clientHeight - G.pad - L.h - (R ? 0 : G.rule)) / G.row));
  bot += '<div class="g rec prt"><em class="pip none"></em><span class="sq"></span><span class="nm"></span><span class="v"></span></div>'.repeat(blanks);
  pane.innerHTML = `<div class="top" style="height:${fx.topH}px">${fx.topHTML}</div>${R || blanks ? '<div class="rule"></div>' : ''}<div class="bot">${bot}</div>`;
  fitHead(pane);
  hands(n, kit, pane);
  return L.h + G.pad;
}
function paintRest(n, pane) {
  const d = n.data;
  pane.classList.add('rest');
  if (d.undeclared) { pane.innerHTML = `<span class="who"><i class="blank"></i></span><span class="st">${esc(reasonText(d.undeclared))}</span>`; return G.rest; }
  const names = (d.targets || []).map(t => t.label || t.file || '');
  pane.innerHTML = `<span class="who"></span><span class="st">${esc(reasonText(d.unobserved))}</span>`;
  const who = pane.querySelector('.who');
  for (let k = names.length; k >= 0; k--) {
    who.innerHTML = names.slice(0, k).map(s => esc(s)).join(' · ') + (k < names.length ? `<span class="mt">${more(names.length - k)}</span>` : '');
    if (who.scrollWidth <= who.clientWidth + 0.5) break;
  }
  return G.rest;
}
function paintBare(n, kit, pane, natural) {
  const d = n.data;
  pane.classList.add('bare');
  fitWidth(pane, seqWidth(pane, [], kit), !!d.named);
  const st = esc(reasonText(d.undeclared || d.unobserved));
  if (d.undeclared || !d.named) {
    const t = d.undeclared ? null : d.targets[0];
    pane.innerHTML = `<div class="top"><div class="g rec un"><em class="pip none"></em><span class="sq"></span><span class="nm">${t ? nameHTML(t) : '<i class="blank"></i>'}</span><span class="v"><span class="st1">${st}</span></span></div></div>`;
    return G.head + G.pad;
  }
  const T = d.targets, avail = natural ? Infinity : pane.clientHeight - G.pad;
  let kp = natural ? Math.min(T.length, NAT.rows) : T.length;
  while (kp > 0 && G.head + G.rule + G.row * kp + (kp < T.length ? G.more : 0) > avail) kp--;
  pane.innerHTML = `<div class="top"><div class="g rec"><span></span><span class="sq"></span><span class="nm"></span><span class="v"><span class="st1">${st}</span></span></div></div><div class="rule"></div>`
    + `<div class="bot">${T.slice(0, kp).map(t => ledgerRow(t, null, null)).join('')}${kp < T.length ? moreHTML(T.length - kp) : ''}</div>`;
  return G.head + G.rule + G.row * kp + (kp < T.length ? G.more : 0) + G.pad;
}

function tipOf(d, t, p, cut) {
  const head = `<b>${esc((t && (t.label || t.file)) || '')}</b>`;
  if (cut) return `${head} · ${esc(reasonText(cut))}`;
  if (!p) return `${head} <span class="mono">· ${esc((t && t.effect) || '')} · ${esc(reasonText(d.unobserved))}</span>`;
  const o = p.out;
  const tail = p.outCode ? reasonText(p.outCode) : !o ? (d.unsettled ? reasonText(d.unsettled) : faceWords.unsettled)
    : [o.word, o.kindText, o.sizeText || null].filter(Boolean).join(' · ');
  return `${head} <span class="mono">· ${seqText(p.in.seq)}${o ? ` → ${seqText(o.seq)}` : ''} · ${esc(tail)}</span>`;
}
function tipBelow(n, kit, r, html) {
  const b = r.getBoundingClientRect();
  kit.tip(n, html, b.left + b.width / 2, b.top, { bottom: b.bottom });
}
function hands(n, kit, pane) {
  const d = n.data;
  const bind = (r, onEnter, onLeave) => { r.addEventListener('mouseenter', onEnter); r.addEventListener('mouseleave', onLeave); };
  const off = () => kit.tipOff();
  const bindHead = () => {
    const r = pane.querySelector('.top .rec.hd'); if (!r) return;
    bind(r, () => {
      const top = n.efx.top;
      if (top.loose) tipBelow(n, kit, r, `<span class="mono">${seqText(top.out.seq)} · ${esc(top.out.word)}</span> · ${tipOf(d, null, null, top.out.cut || d.cut)}`);
      else tipBelow(n, kit, r, tipOf(d, d.named ? d.targets.find(t => t.key === top.key) : d.targets[0], top));
    }, off);
  };
  n.efx.bindHead = bindHead;
  bindHead();
  pane.querySelectorAll('.bot .rec[data-k]').forEach(r => {
    const t = d.named ? d.targets.find(x => x.key === r.dataset.k) : d.targets[0];
    const p = d.named ? (t && t.pair) || null : d.pairs.find(x => String(x.in.seq) === r.dataset.s);
    const unk = r.classList.contains('unk');
    bind(r, () => { tipBelow(n, kit, r, unk ? tipOf(d, t, p, t && t.cut) : tipOf(d, t, p)); peek(n, kit, p); }, () => { off(); peek(n, kit, null); });
  });
}
function peek(n, kit, p) {
  const fx = n.efx, box = fx.pane && fx.pane.querySelector('.top');
  if (!box || fx.empty) return;
  const q = p && p !== fx.top ? p : null;
  if (fx.peekP === q) return;
  fx.peekP = q;
  if (!q) { box.classList.remove('pk'); box.innerHTML = fx.topHTML; fitHead(box); fx.bindHead(); return; }
  const d = n.data;
  const t = d.named ? d.targets.find(x => x.key === q.key) : d.targets[0];
  const slots = Math.round((fx.topH - G.head) / G.line);
  const tl = titleLines(kit, fx.pane, q), B = bodyCount(q, tl);
  let kb = Math.min(B, slots), rest = 0;
  if (kb < B && slots > 1) { kb = slots - 1; rest = B - kb; }
  const showFailure = q.out?.st === 'failed' && slots > kb + (rest ? 1 : 0);
  box.innerHTML = headHTML(t, q) + bodyHTML(q, kb, tl) + (rest ? moreHTML(rest) : '') + (showFailure ? failureHTML(q.out) : '');
  box.classList.add('pk');
  fitHead(box);
}

function flapHead(kit, hd, before) {
  let k = 0;
  hd.querySelectorAll('.f').forEach((cellBox, j) => {
    const from = before[j], to = cellBox.textContent;
    if (from == null || from === to || !to) return;
    const w = Math.max(from.length, to.length), a = from.padStart(w), b = to.padStart(w);
    const nb = c => (c === ' ' ? ' ' : c);
    cellBox.innerHTML = [...b].map(c => `<i class="c">${esc(nb(c))}</i>`).join('');
    const cells = cellBox.querySelectorAll('i.c');
    let left = 0;
    [...b].forEach((c, i) => {
      if (a[i] === c) return;
      left++;
      const cell = cells[i];
      cell.textContent = nb(a[i]);
      anim(kit, p => {
        const s = 1 - 0.94 * (1 - Math.abs(2 * p - 1));
        cell.style.transform = p > 0 && p < 1 ? `scaleY(${s.toFixed(3)})` : '';
        if (p >= 0.5) cell.textContent = nb(c);
        if (p >= 1 && --left === 0) cellBox.textContent = to;
      }, 0.18, (k++) * 0.045);
    });
  });
}
function onData(n, kit) {
  const fx = n.efx, prev = fx.empty ? null : fx.sig;
  const before = prev && fx.pane ? [...fx.pane.querySelectorAll('.top .rec.hd .f')].map(e => e.textContent) : null;
  paint(n, kit, false);
  const top = fx.empty ? null : fx.top;
  if (!prev || !top || !top.out) return;
  if (prev.out && prev.out.seq === top.out.seq && prev.key === top.key) return;
  const hd = fx.pane.querySelector('.top .rec.hd');
  if (!hd) return;
  if (prev.key === top.key && prev.out && prev.out.st === top.out.st && before) { flapHead(kit, hd, before); return; }
  const seal = hd.querySelector('.seal');
  if (seal) anim(kit, p => { const k = land(p); seal.style.transform = `translateY(${(-5 * (1 - k)).toFixed(2)}px)`; seal.style.opacity = k.toFixed(3); }, 0.22);
  anim(kit, p => { hd.classList.toggle('fl', p < 1); }, 0.5);
}

export default {
  css: new URL('./effect.css', import.meta.url).href,
  size(d, kit) {
    const w = d.named ? WIDTH.named : WIDTH.one;
    if (isEmpty(d)) return { w, h: G.rest };
    const box = kit.el('div', 'node');
    box.style.cssText = 'left:-9999px;top:0;visibility:hidden';
    const face = kit.el('div', 'face');
    box.append(face);
    kit.doc.body.append(box);
    const h = paint({ data: d, w, h: 0, el: box, face, efx: {} }, kit, true);
    box.remove();
    return { w, h };
  },
  crop: true,
  build(n, kit) {
    n.efx = {};
    paint(n, kit, false);
  },
  update(n, what, kit) {
    if (!n.efx) return;
    if (what === 'data') return onData(n, kit);
    if (what === 'resize' || what === 'fonts') paint(n, kit, false);
  },
  draw(n, t, kit) {
    kit.far(n);
    if (n.efx && boxKey(n) !== n.efx.box) paint(n, kit, false);
  },
};
