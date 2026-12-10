import { faceWords, recordKinds } from '../../renderer/record-words.mjs';
import { codeText, reasonText } from '../../renderer/reasons.mjs';
import { markReason } from './_kit.mjs';
import { seqText } from './_glyph.mjs';

const W = 216, HD = 24, ROW = 22, PAD = 6;
const diamond = r => `M0,${-r}L${r},0L0,${r}L${-r},0Z`;

function sub(name, d, seq = d?.seq) {
  return [name !== d?.type ? d?.type : '', seq != null ? seqText(seq) : ''].filter(Boolean).join(' ');
}
function lines(n) {
  const d = n.data, seq = n.rt?.seq ?? d.seq;
  return [`${d.type}${seq != null ? ` · ${recordKinds.actor_arrival} ${seqText(seq)}` : ''}`,
    ...(d.code ? [reasonText(d.code)]
      : (d.outlets || []).map(({ port, cell, reason, newest }) => `→ ${port}  ${cell ?? reasonText(reason)}${newest ? ` · ${faceWords.newest}` : ''}`))].join('\n');
}

function render(n, kit) {
  const { el, esc } = kit, d = n.data || {}, p = n.rt.p;
  const seq = n.rt.seq ?? d.seq;
  kit.mat(n, 'paper');
  p.textContent = '';
  p.style.width = n.w + 'px';
  p.style.height = n.h + 'px';

  const outlets = d.outlets || [];
  const reasons = outlets.filter(o => o.reason != null).map(({ port, reason }) => [port, codeText(reason)]);
  if (reasons.length) p.dataset.outletReasons = JSON.stringify(reasons);
  else delete p.dataset.outletReasons;
  if (d.code) markReason(p, { code: codeText(d.code), text: reasonText(d.code) });
  else { delete p.dataset.reason; p.removeAttribute('title'); }
  n.sub = sub(n.name || n.id, d, seq);

  const maxCount = Math.max(1, ...outlets.map(o => o.count ?? 0));

  const hd = el('div', 'rt-hd');
  const ico = `<svg class="rt-ico" viewBox="-8 -8 16 16" width="13" height="13" aria-hidden="true"><path class="body" d="${diamond(6.8)}"/><path class="inner" d="${diamond(3.1)}" fill="none" stroke-width="1.3"/></svg>`;
  const tp = d.type ? `<span class="rt-tp">${esc(d.type)}</span>` : '';
  const sq = seq != null ? `<span class="rt-seq" data-tip="${esc(`${recordKinds.actor_arrival} ${seqText(seq)}`)}">${esc(seqText(seq))}</span>` : '';
  hd.innerHTML = `${ico}${tp}${sq}`;
  p.append(hd);

  const list = el('div', 'rt-rows');
  if (d.code) {
    const r = el('div', 'rt-empty');
    markReason(r, { code: codeText(d.code), text: reasonText(d.code) });
    r.dataset.tip = esc(reasonText(d.code));
    r.innerHTML = `<i class="rt-pip off"></i><span class="rt-why">${esc(reasonText(d.code))}</span>`;
    list.append(r);
  } else {
    outlets.forEach(o => {
      const hasVal = o.cell != null && o.reason == null;
      const width = o.count > 0 ? `max(1px, ${o.count / maxCount * 100}%)` : '0';
      const row = el('div', 'rt-row' + (o.newest ? ' new' : hasVal ? ' on' : ' off'));
      row.dataset.port = o.port;
      const tipText = `→ ${o.port} · ${o.cell ?? reasonText(o.reason)}${o.newest ? ` · ${faceWords.newest}` : ''}`;
      row.dataset.tip = esc(tipText);
      if (o.reason != null) markReason(row, { code: codeText(o.reason), text: reasonText(o.reason) });
      const pipCls = o.newest ? 'new' : hasVal ? 'on' : 'off';
      const valHTML = hasVal
        ? `<span class="rt-val">${esc(o.cell)}</span>`
        : `<span class="rt-val na" data-reason="${esc(codeText(o.reason))}">—</span>`;
      row.innerHTML = `<i class="rt-pip ${pipCls}"></i><span class="rt-port"><span class="arr">→</span>${esc(o.port)}</span>`
        + `<span class="rt-trk"><i class="rt-fill" style="width:${width}"></i></span>${valHTML}`;
      list.append(row);
    });
  }
  p.append(list);
}

export default {
  css: new URL('./route.css', import.meta.url).href,
  size(d) {
    const rows = d?.code ? 1 : Math.max(1, (d?.outlets || []).length);
    return { w: W, h: HD + PAD + rows * ROW };
  },
  crop: true,
  sub,
  build(n, kit) {
    n.face.textContent = '';
    const p = kit.el('div', 'pane ins rt');
    n.face.append(p);
    n.rt = { p, seq: n.data?.seq ?? null };
    const signal = kit.signal(n);
    p.addEventListener('pointermove', ev => {
      if (kit.dragging) { kit.tipOff(); return; }
      const t = ev.target.closest?.('[data-tip]');
      if (t && p.contains(t) && t.dataset.tip) {
        const b = t.getBoundingClientRect();
        kit.tip(n, t.dataset.tip, ev.clientX, b.top);
      } else {
        kit.tip(n, kit.esc(lines(n)), ev.clientX, ev.clientY);
      }
    }, { signal });
    p.addEventListener('pointerleave', () => kit.tipOff(), { signal });
    render(n, kit);
  },
  update(n, what, kit) {
    if (!n.rt || what === 'theme' || what === 'state') return;
    n.rt.seq = n.data?.seq ?? n.rt.seq;
    render(n, kit);
    kit.plate(n);
  },
  draw(n, t, kit) { kit.far(n); },
  landed(n, row, e, role, kit) {
    if (!n.rt) return;
    if (typeof row?.index === 'bigint') n.rt.seq = row.index;
    render(n, kit);
    kit.plate(n);
    if (!kit.reduce) {
      n.rt.p.querySelector('.rt-ico')?.animate(
        [{ transform: 'scale(1.22)' }, { transform: 'scale(1)' }],
        { duration: 240, easing: 'ease-out' }
      );
    }
  },
  sent(n, e, role, kit) {
    if (!n.rt || kit.reduce) return;
    const port = e?.out;
    const target = (port && n.rt.p.querySelector(`.rt-row[data-port="${CSS.escape(port)}"]`)) || n.rt.p.querySelector('.rt-row.new') || n.rt.p;
    target?.animate(
      [{ backgroundColor: 'var(--em-fill)' }, { backgroundColor: 'transparent' }],
      { duration: 360, easing: 'ease-out' }
    );
  },
};
