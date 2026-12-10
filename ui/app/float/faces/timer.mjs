import { markReason } from './_kit.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';

const ea = (kit, s) => kit.esc(s).replace(/"/g, '&quot;');

function sub(name, d) {
  if (!d) return '';
  return [name !== d.type ? d.type : '', d.decl?.code ? '' : `${d.decl?.key ?? ''} ${d.decl?.text ?? ''}`.trim()].filter(Boolean).join(' ');
}

function dialSVG(count, active) {
  const ticks = Array.from({ length: 12 }, (_, i) => {
    const a = (i * 30 - 90) * Math.PI / 180;
    const r1 = i % 3 === 0 ? 13.5 : 15, r2 = 17.5;
    return `<line class="tk${i % 3 === 0 ? ' mj' : ''}" x1="${(Math.cos(a) * r1).toFixed(1)}" y1="${(Math.sin(a) * r1).toFixed(1)}" x2="${(Math.cos(a) * r2).toFixed(1)}" y2="${(Math.sin(a) * r2).toFixed(1)}"/>`;
  }).join('');
  const step = active ? Number(BigInt(count) % 12n) : 0;
  const deg = step * 30;
  const rad = (deg - 90) * Math.PI / 180;
  const hx = (Math.cos(rad) * 11.5).toFixed(1), hy = (Math.sin(rad) * 11.5).toFixed(1);
  let arc = '';
  if (active) {
    const endDeg = deg === 0 ? 330 : deg;
    const endRad = (endDeg - 90) * Math.PI / 180;
    const r = 15.5;
    const ex = (Math.cos(endRad) * r).toFixed(1), ey = (Math.sin(endRad) * r).toFixed(1);
    const large = endDeg > 180 ? 1 : 0;
    arc = `<path class="arc" d="M 0 ${-r} A ${r} ${r} 0 ${large} 1 ${ex} ${ey}"/>`;
  }
  return `<svg class="tm-svg" viewBox="-20 -20 40 40" aria-hidden="true">`
    + `<circle class="bed" r="18.5"/>`
    + ticks
    + arc
    + `<line class="hand" x1="0" y1="0" x2="${hx}" y2="${hy}"/>`
    + `<circle class="hub" r="2.2"/>`
    + `</svg>`;
}

function lastFact(d, esc, full = false) {
  if (d.lastOut) {
    const { port, text, whole } = d.lastOut;
    return `${port ? esc(port) + ': ' : ''}<b>${esc(full ? whole ?? text : text)}</b>`;
  }
  return d.receivedAt ? `<b>${esc(d.receivedAt)}</b>` : '';
}

function render(n, kit) {
  const esc = kit.esc, d = n.data || {}, T = n.tm;
  if (!T) return;
  const { decl, head } = d;
  const { read } = head;
  const hasCount = !read.code && read.count != null;

  T.p.dataset.st = hasCount ? 'active' : read.code === 'EMISSION_UNOBSERVED' ? 'none' : 'unread';
  const reasonCode = read.code ? codeText(read.code) : decl.code ? codeText(decl.code) : null;
  if (reasonCode) {
    markReason(T.p, { code: reasonCode, text: reasonText(reasonCode) });
  } else {
    delete T.p.dataset.reason;
    T.p.removeAttribute('title');
  }
  n.sub = sub(n.name || n.id, d);

  T.dial.innerHTML = dialSVG(hasCount ? read.count : 0, hasCount);

  if (decl.code) {
    T.decl.innerHTML = `<span class="w" data-reason="${ea(kit, codeText(decl.code))}">${esc(reasonText(decl.code))}</span>`;
  } else {
    T.decl.innerHTML = `<span class="k">${esc(decl.key)}</span> <b>${esc(decl.text)}</b>`;
  }

  if (hasCount) {
    const at = head.time?.text ? `<span class="at">${esc(head.time.text)}</span>` : '';
    T.hero.innerHTML = `<b class="cnt">${esc(String(read.count))}</b><span class="lbl">${esc(head.label)}</span>${at}`;
  } else {
    const code = codeText(read.code);
    T.hero.innerHTML = `<i class="slot"></i><span class="why" data-reason="${ea(kit, code)}">${esc(reasonText(read.code))}</span>`;
  }

  const em = d.em || [];
  const slots = 12;
  const start = Math.max(0, slots - em.length);
  let stripHTML = '';
  for (let i = 0; i < slots; i++) {
    if (i < start) {
      stripHTML += '<i class="tk"></i>';
    } else {
      const idx = i - start;
      const fromEnd = em.length - 1 - idx;
      const age = fromEnd === 0 ? '0' : fromEnd <= 2 ? '1' : fromEnd <= 5 ? '2' : '3';
      const item = em[idx];
      const tip = item ? `#${esc(item.seq ?? '')} · ${esc(item.at ?? '')}` : '';
      stripHTML += `<i class="tk on" data-age="${age}" data-tip="${ea(kit, tip)}"></i>`;
    }
  }
  T.strip.innerHTML = stripHTML;

  const fact = lastFact(d, esc);
  T.fx.innerHTML = fact ? `<span class="out">${fact}</span>` : `<span class="dim">${esc(d.sub || d.type || '')}</span>`;
}

function tipHTML(n, kit) {
  const esc = kit.esc, d = n.data || {};
  const decl = d.decl || {}, head = d.head || {}, read = head.read || {};
  const l1 = `${esc(d.type ?? '')} · ${decl.code ? esc(reasonText(decl.code)) : `${esc(decl.key ?? '')} <b>${esc(decl.text ?? '')}</b>`}`;
  const l2 = read.code
    ? esc(reasonText(read.code))
    : `<b>${esc(String(read.count))}</b> ${esc(head.label ?? '')}${head.time ? ` · <span class="mono">${esc(head.time.text)}</span>` : ''}`;
  const l3 = lastFact(d, esc, true) || esc(d.sub || '');
  return l3 ? `${l1}<br>${l2}<br>${l3}` : `${l1}<br>${l2}`;
}

export default {
  css: new URL('./timer.css', import.meta.url).href,
  size: () => ({ w: 224, h: 88 }),
  crop: false,
  sub,
  build(n, kit) {
    kit.mat(n, 'paper');
    const p = kit.el('div', 'ins tmP');
    p.innerHTML = '<div class="tm-well"><div class="tm-dial"></div><div class="tm-col"><div class="tm-decl"></div><div class="tm-hero"></div><div class="tm-strip"></div></div></div><div class="tm-fx"></div>';
    n.face.append(p);
    const q = s => p.querySelector(s);
    n.tm = { p, dial: q('.tm-dial'), decl: q('.tm-decl'), hero: q('.tm-hero'), strip: q('.tm-strip'), fx: q('.tm-fx') };
    render(n, kit);
    p.addEventListener('pointermove', ev => {
      const tk = ev.target.closest?.('.tk.on[data-tip]');
      if (tk && tk.dataset.tip) {
        kit.tip(n, `<span class="mono">${tk.dataset.tip}</span>`, ev.clientX, ev.clientY);
        return;
      }
      kit.tip(n, tipHTML(n, kit), ev.clientX, ev.clientY);
    });
    p.addEventListener('pointerleave', () => kit.tipOff());
  },
  update(n, what, kit) {
    if (what === 'theme' || what === 'state' || !n.tm) return;
    render(n, kit);
    if (what === 'data') kit.plate(n);
  },
  draw(n, t, kit) { kit.far(n); },
};
