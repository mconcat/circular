import { reasonAttrs, markReason } from './_kit.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';
import { faceWords } from '../../renderer/record-words.mjs';

let A = null, CV = null;
const ctx = () => (CV || (CV = A.doc.createElement('canvas').getContext('2d')));
const ea = s => A.esc(s).replace(/"/g, '&quot;');

function digitMetrics(element) {
  const style = A.doc.defaultView.getComputedStyle(element), c = ctx();
  c.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const m = c.measureText('0');
  return {
    baseline: parseFloat(style.paddingTop) + (parseFloat(style.lineHeight) - m.fontBoundingBoxAscent - m.fontBoundingBoxDescent) / 2 + m.fontBoundingBoxAscent,
    h: m.actualBoundingBoxAscent,
    w: m.actualBoundingBoxLeft + m.actualBoundingBoxRight,
  };
}

function reading(d) {
  const last = d?.current;
  if (last && last.fail) return { fail: last.fail, last };
  if (!d || d.code) return { code: d ? d.code : 'READ_UNAVAILABLE', text: last && String(last.text ?? ''), last };
  return { v: last.v, last };
}

const PADX = 11, TOP = 6, HEAD = 15, FACT = 20, BARE = 8, LIFT = 4, GAP = 12, HERO_MIN = 28;

function fitList(box, items) {
  const print = visible => {
    const html = items.slice(0, visible).map(item => item.h).join(' · ');
    box.innerHTML = visible === items.length ? html : `${html} · <span class="more">+${items.length - visible}</span>`;
  };
  print(items.length);
  if (box.scrollWidth <= box.clientWidth) return [];
  let low = 1, high = items.length - 1;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    print(middle);
    if (box.scrollWidth <= box.clientWidth) low = middle;
    else high = middle - 1;
  }
  print(low);
  return items.slice(low).map(item => item.tip);
}

const cellText = e => {
  if (e.fail) return '✕';
  if (e.v != null) return e.v;
  const s = String(e.text ?? '');
  return s.length > 8 ? `${s.slice(0, 7)}…` : s;
};

function readout(e, tip = false) {
  const v = e.fail ? `<span class="k" ${reasonAttrs(e.fail)}>✕ ${A.esc(tip ? e.fail.whole : e.fail.text)}</span>`
    : e.v != null ? `<b>${A.esc(e.v)}</b>` : `<b class="t">${A.esc(String(e.text ?? ''))}</b>`;
  return `${v}${e.seq != null ? ` · #${A.esc(e.seq)}` : ''} · <b>${A.esc(e.at)}</b>`;
}

function arrivalsHTML(a) {
  if (a.code) return `<span class="w" data-reason="${ea(a.code)}">${A.esc(a.text)}</span>`;
  return a.text.startsWith(`${a.count} `) ? `<b>${A.esc(a.count)}</b>${A.esc(a.text.slice(a.count.length))}` : A.esc(a.text);
}

const numOf = e => e?.num ?? null;

function buildSpark(pts, w, h) {
  const W = Math.max(40, Math.round(w)), H = Math.max(20, Math.round(h));
  const y1 = Math.round(H * 0.22) + 0.5, y2 = Math.round(H * 0.5) + 0.5, y3 = Math.round(H * 0.78) + 0.5;
  let svg = `<svg viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" aria-hidden="true">`
    + `<line class="gr" x1="0" y1="${y1}" x2="${W}" y2="${y1}"/>`
    + `<line class="gr" x1="0" y1="${y2}" x2="${W}" y2="${y2}"/>`
    + `<line class="gr" x1="0" y1="${y3}" x2="${W}" y2="${y3}"/>`;
  if (pts.length >= 2) {
    const min = Math.min(...pts), max = Math.max(...pts);
    const span = max - min || Math.max(1, Math.abs(max) * 0.25);
    const padX = 4, padY = 5, uw = Math.max(1, W - 2 * padX), uh = Math.max(1, H - 2 * padY);
    const coords = pts.map((v, i) => [
      +(padX + (i / (pts.length - 1)) * uw).toFixed(1),
      +(H - padY - ((v - min) / span) * uh).toFixed(1),
    ]);
    const poly = coords.map(([x, y]) => `${x},${y}`).join(' ');
    const [fx] = coords[0], [lx, ly] = coords[coords.length - 1];
    const area = `${fx},${H - 2} ${poly} ${lx},${H - 2}`;
    svg += `<polygon class="area" points="${area}"/>`
      + `<polyline class="halo" points="${poly}"/>`
      + `<polyline class="core" points="${poly}"/>`
      + `<circle class="dot" cx="${lx}" cy="${ly}" r="2.6"/>`;
  } else if (pts.length === 1) {
    const lx = W - 6;
    svg += `<line class="ref" x1="4" y1="${y2}" x2="${lx}" y2="${y2}"/>`
      + `<circle class="dot" cx="${lx}" cy="${y2}" r="2.6"/>`;
  }
  return svg + '</svg>';
}

function point(n, i) {
  const N = n.nm, e = n.data.em && n.data.em[i];
  if (!N || !e) return;
  let line = null;
  for (const o of N.lg.children) {
    const on = o._i === i;
    o.classList.toggle('h', on);
    if (on) line = o;
  }
  if (!N.fx.hidden) {
    N.fx.innerHTML = readout(e);
    N.fx.classList.add('rd');
  } else if (line) {
    const b = line.getBoundingClientRect();
    A.tip(n, readout(e, true), b.left + b.width / 2, b.top);
  }
}

function layout(n, what) {
  const kit = A, esc = kit.esc;
  const d = n.data || {}, r = reading(d), N = n.nm;
  const st = r.fail ? 'fail' : !r.code ? 'value' : r.last ? 'text' : r.code === 'EMISSION_UNOBSERVED' ? 'none' : 'unread';
  N.p.dataset.st = st;
  N.p.dataset.spark = d.spark ? 'true' : 'false';
  const label = d.label || (r.last && r.last.member) || d.sub || '';
  const earlier = d.em || [];
  const newest = r.last?.seq ?? null;
  const emit = what === 'data' && N.seq !== undefined && newest !== N.seq;
  N.seq = newest;
  const inner = Math.max(40, n.w - 2 * PADX);

  const fit = (head, facts) => {
    const top0 = head ? TOP + HEAD : TOP;
    const ruleY = n.h - (facts ? FACT : BARE);
    return { head, facts, top0, ruleY, F: ruleY - LIFT - top0 };
  };
  let L = fit(!!label, true);
  if (L.F < HERO_MIN && L.head) L = fit(false, true);
  if (L.F < HERO_MIN) L = fit(L.head, false);
  const { ruleY, top0 } = L;
  let F = Math.max(10, L.F);

  N.well.style.bottom = `${n.h - ruleY}px`;
  N.ln.style.top = `${ruleY}px`;
  N.hd.textContent = label;
  N.hd.hidden = !L.head;

  if (L.head && d.delta) {
    N.dl.textContent = d.delta.text;
    N.dl.dataset.dir = d.delta.dir;
    N.dl.hidden = false;
  } else {
    N.dl.hidden = true;
  }

  N.fx.hidden = !L.facts;
  N.fx.style.top = `${ruleY}px`;
  N.fx.style.height = `${n.h - ruleY}px`;

  N.hv.hidden = st !== 'value';
  N.slot.hidden = st !== 'none';
  N.on.hidden = st !== 'text' && st !== 'fail';
  N.on.removeAttribute('data-reason');
  N.on.removeAttribute('title');
  let markW = 0;
  N.hv.style.setProperty('--hero', `${F.toFixed(1)}px`);
  if (st === 'value') {
    N.hv.textContent = r.v;
    const maxHeroW = d.spark ? Math.max(64, inner * 0.56) : inner;
    const w0 = N.hv.offsetWidth;
    if (w0 > maxHeroW) {
      F = Math.max(14, F * maxHeroW / w0);
      N.hv.style.setProperty('--hero', `${F.toFixed(1)}px`);
    }
    N.hv.style.top = `${(ruleY - LIFT - digitMetrics(N.hv).baseline).toFixed(1)}px`;
    markW = N.hv.offsetWidth;
  } else if (st === 'none') {
    const g = digitMetrics(N.hv);
    const scale = Math.min(1, inner / g.w);
    Object.assign(N.slot.style, {
      width: `${Math.max(22, g.w * scale).toFixed(1)}px`,
      height: `${Math.max(26, g.h * scale).toFixed(1)}px`,
      top: `${(ruleY - LIFT - Math.max(26, g.h * scale)).toFixed(1)}px`,
    });
    markW = N.slot.offsetWidth;
  } else if (st === 'text' || st === 'fail') {
    N.on.className = `on ${st === 'text' ? 'v' : 'x'}`;
    N.on.innerHTML = st === 'text' ? esc(r.text) : `<i>✕</i><span class="xw"> ${esc(r.fail.text)}</span>`;
    markReason(N.on, r.fail ?? { code: codeText(r.code), text: reasonText(r.code) });
    N.on.style.maxWidth = `${inner}px`;
    N.on.style.top = `${(ruleY - LIFT - digitMetrics(N.on).baseline).toFixed(1)}px`;
    markW = N.on.offsetWidth;
  }

  N.lg.replaceChildren();
  N.says = new Map();
  N.lg.hidden = true;
  let lgW = 0;
  if (earlier.length && !d.spark) {
    const left = PADX + markW + GAP, avail = n.w - PADX - left;
    const headW = L.head ? N.hd.offsetWidth : 0;
    const top = L.head && headW > left - GAP ? TOP + HEAD : TOP;
    const lh = parseFloat(kit.doc.defaultView.getComputedStyle(N.lg).lineHeight);
    const lines = Math.min(earlier.length, Math.floor((ruleY - 4 - top) / lh));
    if (lines >= 2) {
      const sq = Math.max(...earlier.map(e => String(e.seq ?? '').length));
      const vw = Math.max(...earlier.map(e => cellText(e).length));
      const aw = Math.max(...earlier.map(e => String(e.at ?? '').length));
      for (let i = earlier.length - lines; i < earlier.length; i++) {
        const e = earlier[i], div = kit.doc.createElement('div');
        div._i = i;
        const value = cellText(e);
        const prefix = `#${String(e.seq).padStart(sq)}  ${' '.repeat(vw - value.length)}`;
        div.innerHTML = `<u class="seq">${esc(prefix)}</u><b>${esc(value)}</b><u class="at">  ${esc(String(e.at).padStart(aw))}</u>`;
        if (e.fail) {
          div.classList.add('k');
          markReason(div, e.fail);
          N.says.set(e.fail.code, e.fail.whole);
        }
        N.lg.append(div);
      }
      N.lg.style.top = `${ruleY - 3 - lines * lh}px`;
      N.lg.hidden = false;
      for (let columns = 3; columns > 0; columns--) {
        N.lg.dataset.columns = columns;
        const width = parseFloat(kit.doc.defaultView.getComputedStyle(N.lg).width);
        if (width <= avail) { lgW = width; break; }
      }
      N.lg.hidden = !lgW;
      if (lgW && emit && !kit.reduce) {
        const nw = N.lg.lastElementChild, win = kit.doc.defaultView;
        nw.classList.add('nw');
        win.requestAnimationFrame(() => win.requestAnimationFrame(() => {
          nw.classList.add('fd');
          nw.classList.remove('nw');
          win.setTimeout(() => nw.classList.remove('fd'), 650);
        }));
      }
    }
  }

  const pts = [...earlier, ...(r.last ? [r.last] : [])].map(numOf).filter(v => v !== null);
  const sparkLeft = PADX + markW + 10;
  const sparkRight = lgW ? PADX + lgW + 8 : PADX;
  const sparkW = n.w - sparkLeft - sparkRight;
  const sparkTop = top0 + 2;
  const sparkH = ruleY - sparkTop - 4;
  if (sparkW >= 44 && sparkH >= 20 && (pts.length >= 1 || d.spark)) {
    Object.assign(N.sp.style, { left: `${sparkLeft}px`, top: `${sparkTop}px`, width: `${sparkW}px`, height: `${sparkH}px` });
    N.sp.innerHTML = buildSpark(pts, sparkW, sparkH);
    N.sp.hidden = false;
  } else {
    N.sp.hidden = true;
    N.sp.innerHTML = '';
  }

  const items = [], it = (h, t, tip = t) => items.push({ h, tip });
  if (r.code) N.says.set(codeText(r.code), reasonText(r.code));
  if (r.code) it(`<span class="w" data-reason="${ea(codeText(r.code))}">${esc(reasonText(r.code))}</span>`, reasonText(r.code));
  if (d.previous && !lgW) {
    const pv = d.previous;
    if (pv.fail) {
      N.says.set(pv.fail.code, pv.fail.whole);
      it(`${esc(faceWords.before)} <span class="k" ${reasonAttrs(pv.fail)}>✕ ${esc(pv.fail.text)}</span>`, `${faceWords.before} ✕ ${pv.fail.text}`, `${faceWords.before} ✕ ${pv.fail.whole}`);
    } else {
      const t = pv.v != null ? pv.v : String(pv.text ?? '');
      it(`${esc(faceWords.before)} <b>${esc(t)}</b>`, `${faceWords.before} ${t}`);
    }
  }
  for (const [k, v] of (st === 'value' && r.last.detail) || []) it(`${esc(k)} <b>${esc(v)}</b>`, `${k} ${v}`);
  if (d.arrivals && !(st === 'unread' && d.arrivals.code)) it(arrivalsHTML(d.arrivals), d.arrivals.text);
  const t = d.newest || '—';
  it(`${esc(faceWords.newest)} <b>${esc(t)}</b>`, `${faceWords.newest} ${t}`);
  N.fx.classList.remove('rd');
  N.hidden = fitList(N.fx, items);
  N.fxHtml = N.fx.innerHTML;
}

export default {
  css: new URL('./number.css', import.meta.url).href,
  size: d => ({ w: 248, h: d?.spark ? 112 : 96 }),
  crop: false,
  build(n, kit) {
    A = kit;
    kit.mat(n, 'paper');
    const p = kit.el('div', 'ins nmP');
    p.innerHTML = '<div class="nm-well"></div><span class="hd pr"></span><span class="dl"></span><div class="sp"></div><div class="lg"></div><i class="slot"></i><div class="hv ins-hero"></div><span class="on"></span><div class="ln"></div><div class="fx"></div>';
    n.face.append(p);
    const q = s => p.querySelector(s);
    const N = n.nm = {
      p, well: q('.nm-well'), hd: q('.hd'), dl: q('.dl'), sp: q('.sp'), lg: q('.lg'),
      slot: q('.slot'), hv: q('.hv'), on: q('.on'), ln: q('.ln'), fx: q('.fx'),
      fxHtml: '', hidden: [], says: new Map(), seq: undefined,
    };
    const answer = (e, box) => {
      if (!N.fx.hidden) {
        N.fx.innerHTML = readout(e);
        N.fx.classList.add('rd');
        return;
      }
      const b = box.getBoundingClientRect();
      A.tip(n, readout(e, true), b.left + b.width / 2, b.top);
    };
    const quiet = () => {
      N.fx.innerHTML = N.fxHtml;
      N.fx.classList.remove('rd');
      for (const o of N.lg.children) o.classList.remove('h');
      A.tipOff();
    };
    N.hv.addEventListener('pointerenter', () => { const r = reading(n.data); if (r.last) answer(r.last, N.hv); });
    N.hv.addEventListener('pointerleave', quiet);
    N.on.addEventListener('pointerenter', () => {
      const r = reading(n.data);
      if (!r.last) return;
      if (r.fail) {
        const b = N.on.getBoundingClientRect();
        A.tip(n, `${A.esc(r.fail.whole)} <span class="mono">${r.last.seq != null ? ` · #${A.esc(r.last.seq)}` : ''} · ${A.esc(r.last.at)}</span>`, b.left + b.width / 2, b.top);
      } else answer(r.last, N.on);
    });
    N.on.addEventListener('pointerleave', quiet);
    N.lg.addEventListener('pointerover', ev => { const l = ev.target.closest('div'); if (l && l._i != null) point(n, l._i); });
    N.lg.addEventListener('pointerleave', quiet);
    N.fx.addEventListener('pointerover', ev => {
      const t = ev.target, w = t.closest('[data-reason]'), m = t.closest('.more');
      if (!w && !m) return;
      const b = (w || m).getBoundingClientRect(), code = w && w.dataset.reason;
      A.tip(n, w ? A.esc(N.says.get(code) ?? reasonText(code)) : N.hidden.map(x => A.esc(x)).join(' · '), b.left + b.width / 2, b.top);
    });
    N.fx.addEventListener('pointerout', ev => { if (ev.target.closest('[data-reason],.more')) A.tipOff(); });
    p.addEventListener('pointerenter', () => {
      const r = reading(n.data);
      if (!N.fx.hidden || !r.code) return;
      const b = p.getBoundingClientRect();
      A.tip(n, A.esc(reasonText(r.code)), b.left + b.width / 2, b.top);
    });
    p.addEventListener('pointerleave', () => { if (N.fx.hidden) A.tipOff(); });
    layout(n, 'build');
  },
  update(n, what, kit) {
    A = kit;
    if (what === 'theme' || !n.nm) return;
    layout(n, what);
  },
  draw(n, t, kit) { kit.far(n); },
};
