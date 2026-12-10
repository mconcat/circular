import { faceWords, moreText } from '../../renderer/record-words.mjs';
import { markReason, reasonAttrs } from './_kit.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';

const LH = 9.5
const MIN_NOW = 4
const SPAN0 = 600000
const FIXED = 84

const tipOf = (h, code) => code ? `${h} <span class="mono">· ${code}</span>` : h;
const current = d => d.ok.find(row => row.now) ?? null;

function heroF(n, d, kit) {
  const base = Math.min(kit.heroSize(n), n.h * .3);
  if (!d.words.length) return Math.max(16, base);
  const probe = kit.el('div', 'cn-hero ins-hero');
  probe.style.cssText = '--hero:100px;position:absolute;width:max-content;visibility:hidden';
  for (const word of d.words) {
    const line = kit.el('div');
    line.textContent = word;
    probe.append(line);
  }
  n.face.firstElementChild.append(probe);
  const longest = parseFloat(kit.doc.defaultView.getComputedStyle(probe).width) / 100;
  probe.remove();
  return Math.max(16, Math.min(base, longest ? (n.w - 22) / longest : base));
}

function topLine(d, kit) {
  const esc = kit.esc, attr = kit.esc;
  const undeclared = `data-reason="UNDECLARED" data-tip="${attr(esc(reasonText('UNDECLARED')))}"`;
  const pred = d.predicate !== null ? `<span class="pr mono pred" data-tip="${attr(tipOf(esc(d.predicate), 'config.predicate'))}">${esc(d.predicate)}</span>`
    : `<span class="pr blank" ${undeclared}></span>`;
  const rec = `<span class="pr rec" ${d.recovery.code ? undeclared : `data-tip="${attr(tipOf(esc(d.recovery.tip), 'config.recovery_delay'))}"`}>${esc(d.recovery.text)}</span>`;
  return `<div class="cn-top">${pred}${rec}</div>`;
}

function view(d, kit) {
  const esc = kit.esc, attr = kit.esc, now = current(d), none = !now;
  const absent = none && { whole: d.noneWhole, text: d.noneText ?? reasonText(d.none), code: codeText(d.none) };
  const hero = none ? `<div class="cn-hero blank" ${reasonAttrs(absent)} data-tip="${attr(esc(absent.whole ?? absent.text))}"><span class="pr">${esc(absent.text)}</span><u></u></div>`
    : `<div class="cn-hero ins-hero" data-tip="${attr(tipOf(`${esc(faceWords.transition(now.n ?? '—'))} · ${esc(now.from ?? faceWords.noPrevious)} → ${now.to === '' ? esc(d.empty) : esc(now.to)}`, now.time === null ? esc(reasonText('TIME_UNRECORDED')) : ''))}">${now.to === '' ? `<u class="ew"></u><span class="pr ewt">${esc(d.empty)}</span>` : esc(now.to)}</div>`;
  const fr = !none && now.from !== null ? `<span class="fr" data-tip="${attr(esc(d.origin))}">${now.from === '' ? '<u class="ew"></u>' : esc(now.from)}<i>→</i></span>` : '';
  const cnt = none ? `<span class="n none" ${reasonAttrs(absent)}>×—</span>` : `<span class="n" data-tip="${attr(esc(faceWords.entered))}">×${d.entered}</span>`;
  const sub = none ? `<span class="none">${esc(faceWords.since('--:--:--'))}</span>${cnt}`
    : now.time === null ? `${fr}<span class="none" data-reason="TIME_UNRECORDED" data-tip="${attr(esc(reasonText('TIME_UNRECORDED')))}">${esc(faceWords.since('--:--:--'))}</span>${cnt}`
      : `${fr}<span>${esc(faceWords.since(now.time))}</span>${cnt}`;
  const f = d.fails, last = f.at(-1);
  const fail = f.length ? `<div class="cn-fail" ${reasonAttrs(last.fail)} data-tip="${attr(esc(last.fail.whole))}"><span class="why"><i></i>${esc(last.fail.text)} ×${f.length}</span>${last.time !== null ? `<span class="at">${esc(last.time)}</span>` : ''}</div>` : '';
  return `<div class="cn ins pane">${topLine(d, kit)}${hero}<div class="cn-sub">${sub}</div>${fail}`
    + `<div class="cn-strip"></div><div class="cn-ax"><span class="pr t0"></span></div>`
    + `<div class="cn-led"><div class="lr"></div></div></div>`;
}

function fitSub(n) {
  const s = n.face.querySelector('.cn-sub'); if (!s) return;
  s.classList.remove('nofr'); if (s.scrollWidth > s.clientWidth + .5) s.classList.add('nofr');
  const f = n.face.querySelector('.cn-fail'), why = f && f.querySelector('.why');
  if (f) { f.classList.remove('noat'); if (why.scrollWidth > why.clientWidth + .5) f.classList.add('noat'); }
}

function strip(n, d, kit) {
  const esc = kit.esc, box = n.face.querySelector('.cn-strip'); if (!box) return;
  const t0lab = n.face.querySelector('.cn-ax .t0'), W = box.clientWidth || n.w - 20;
  const now = current(d), ok = d.ok.filter((r) => r.ms !== null), bad = d.failed.filter((r) => r.ms !== null);
  n.cnNow = null;
  const timed = ok.length || bad.length;
  if (!timed) {
    box.textContent = ''; box.classList.remove('has'); box._k = '';
    const code = !now ? d.none : 'TIME_UNRECORDED';
    const text = (!now && (d.noneWhole ?? d.noneText)) || reasonText(code);
    markReason(box, { code: codeText(code), text }); box.dataset.tip = esc(text);
    t0lab.textContent = '--:--'; t0lab.classList.add('none'); return;
  }
  delete box.dataset.reason; delete box.dataset.tip; box.removeAttribute('title'); t0lab.classList.remove('none');
  const end = Math.max(...ok.map((r) => r.ms), ...bad.map((r) => r.ms));
  const first = Math.min(ok.length ? ok[0].ms : Infinity, bad.length ? bad[0].ms : Infinity);
  const S = Math.max(end - first, 1), t0 = first - Math.max(S * .1, SPAN0 - S, 0);
  const X = (t) => (t - t0) / (end - t0) * W;
  const word = (w) => w === '' ? esc(d.empty) : esc(w);
  const items = [];
  if (ok.length) {
    const shade = (w) => 's' + Math.min(2, Math.max(0, d.words.indexOf(w)));
    const segs = [];
    if (typeof ok[0].from === 'string') segs.push({ w: ok[0].from, a: t0, b: ok[0].ms, pre: true, until: ok[0].time });
    ok.forEach((r, k) => segs.push({ w: r.to, a: r.ms, b: k + 1 < ok.length ? ok[k + 1].ms : end, now: r.now, time: r.time, span: r.span }));
    for (const s of segs) {
      let x0 = X(s.a); const x1 = X(s.b); if (s.now && x1 - x0 < MIN_NOW) x0 = x1 - MIN_NOW;
      const wpx = Math.max(0, x1 - x0 - (s.now ? 0 : 1));
      items.push({ tag: 'I', cls: 'seg ' + (s.now ? 'now' : shade(s.w)) + (s.pre ? ' pre' : ''), left: x0, width: wpx, now: s.now,
        tip: s.pre ? `${word(s.w)} <span class="mono">· ${esc(faceWords.beforeFirst(s.until))}</span>`
          : `${word(s.w)} <span class="mono">· ${esc(faceWords.since(s.time))}${s.span ? ` · ${esc(s.span)}` : ''}</span>`,
        em: s.w });
    }
  }
  for (const r of bad) if (r.ms >= t0) items.push({ tag: 'U', cls: '', left: X(r.ms), fail: r.fail, tip: `${esc(r.fail.whole)} <span class="mono">· ${esc(r.time)}</span>` });
  const key = items.map((x) => x.tag + x.cls).join(',');
  if (box._k !== key) {
    box.textContent = ''; box._k = key;
    for (const x of items) box.append(kit.el(x.tag.toLowerCase(), x.cls || null));
  }
  box.classList.toggle('has', ok.length > 0);
  items.forEach((x, k) => {
    const g = box.children[k];
    g.style.left = x.left.toFixed(2) + 'px'; g.dataset.tip = x.tip;
    if (x.fail) { markReason(g, x.fail); return; }
    g.style.width = x.width.toFixed(2) + 'px';
    const em = g.firstElementChild;
    if (x.em && !em) { const e = kit.el('em'); e.textContent = x.em; g.append(e); } else if (!x.em && em) { em.remove(); } else if (em && em.textContent !== x.em) { em.textContent = x.em; }
    if (x.now) n.cnNow = g;
  });
  for (const label of box.querySelectorAll('.seg em')) {
    const width = parseFloat(kit.doc.defaultView.getComputedStyle(label).width);
    label.style.visibility = width + 7 <= parseFloat(label.parentElement.style.width) ? '' : 'hidden';
  }
  t0lab.textContent = d.time(t0) ?? '';
}

function ledger(n, d, kit) {
  const esc = kit.esc, attr = kit.esc, led = n.face.querySelector('.cn-led'), lr = led && led.querySelector('.lr'); if (!lr) return;
  const prev = d.ok.filter((r) => !r.now).reverse(), slots = Math.floor((led.clientHeight + .5) / LH);
  if (slots <= 0 || !prev.length) { lr.innerHTML = ''; return; }
  const more = prev.length > slots ? prev.length - (slots - 1) : 0;
  lr.innerHTML = prev.slice(0, more ? slots - 1 : slots).map((r) => `<div class="ent" data-tip="${attr(`${esc(faceWords.transition(r.n ?? '—'))} <span class="mono">· ${esc(r.from ?? '—')} → ${esc(r.to === '' ? d.empty : r.to)} · ${esc(r.recorded ?? reasonText('TIME_UNRECORDED'))}</span>`)}"><i></i><span class="s">#${esc(r.n ?? '—')}</span><span class="t">${esc(r.time ?? '--:--:--')}</span><span class="w">${esc(r.from ?? '—')} → ${esc(r.to)}</span></div>`).join('')
    + (more ? `<div class="ent more"><span class="pr">${moreText(more)} · ${esc(faceWords.transitions(d.ok.length))}</span></div>` : '');
}

function fitTop(pane) {
  const predicate = pane.querySelector('.cn-top .pred'), recovery = pane.querySelector('.cn-top .rec');
  if (predicate && recovery.offsetTop > predicate.offsetTop) pane.querySelector('.cn-ax').append(recovery);
  return pane.querySelector('.cn-top').offsetHeight;
}

function paint(n, kit) {
  const d = n.data;
  n.face.innerHTML = view(d, kit);
  const pane = n.face.firstElementChild;
  fitTop(pane);
  pane.style.setProperty('--hero', heroF(n, d, kit) + 'px');
  fitSub(n);
  strip(n, d, kit);
  ledger(n, d, kit);
}
const marks = d => ({ now: current(d)?.seq ?? null, fail: d.fails[d.fails.length - 1]?.seq ?? null });

function hover(n, kit) {
  const signal = kit.signal(n);
  n.face.addEventListener('pointerover', (ev) => { const t = ev.target.closest && ev.target.closest('[data-tip]'); if (!t || !n.face.contains(t)) return; const b = t.getBoundingClientRect(); kit.tip(n, t.dataset.tip, b.left + b.width / 2, b.top); }, { signal });
  n.face.addEventListener('pointerout', (ev) => { const t = ev.target.closest && ev.target.closest('[data-tip]'); if (t && !t.contains(ev.relatedTarget)) kit.tipOff(); }, { signal });
}

export default {
  css: new URL('./condition.css', import.meta.url).href,
  size(d, kit) {
    const w = 236, box = kit.el('div', 'node'), pane = kit.el('div', 'cn ins pane', topLine(d, kit));
    box.style.cssText = `position:absolute;visibility:hidden;width:${w}px`;
    pane.append(kit.el('div', 'cn-ax'));
    box.append(pane);
    kit.doc.body.append(box);
    const top = fitTop(pane);
    box.remove();
    return { w, h: Math.round((FIXED + top) / .7) };
  },
  crop: false,
  build(n, kit) {
    kit.mat(n, 'paper'); hover(n, kit);
    paint(n, kit); n._cn = marks(n.data);
  },
  update(n, what, kit) {
    if (what === 'theme' || what === 'state') return;
    const was = n._cn || { now: null, fail: null };
    paint(n, kit);
    const c = marks(n.data);
    n._cn = c;
    if (what !== 'data' || kit.reduce) return;
    if (c.now !== null && c.now !== was.now) {
      n.cnNow?.animate([{ clipPath: 'inset(0 100% 0 0)' }, { clipPath: 'inset(0 0 0 0)' }], { duration: 220, easing: 'ease-out' });
      n.face.querySelector('.cn-led .lr')?.animate([{ transform: `translateY(-${LH}px)` }, { transform: 'none' }], { duration: 420, easing: 'cubic-bezier(.3,.7,.2,1)' });
      n.face.querySelector('.cn-led .ent')?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 260, easing: 'ease-out' });
    } else if (c.fail !== null && c.fail !== was.fail) {
      n.face.querySelector('.cn-fail')?.animate([{ backgroundColor: 'color-mix(in srgb,var(--k-block) 14%,transparent)' }, { backgroundColor: 'transparent' }], { duration: 500 });
    }
  },
  draw(n, t, kit) { kit.far(n); },
};
