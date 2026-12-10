import { reasonText } from '../../renderer/reasons.mjs';
import { faceWords } from '../../renderer/record-words.mjs';

const W = 230, H = 116;

const said = (kit, code) => `<span class="said" data-reason="${kit.esc(code)}">${kit.esc(reasonText(code))}</span>`;

function draw(n, kit) {
  const d = n.data || {}, S = n.fsc, esc = kit.esc;
  S.head.innerHTML = d.code ? `<b data-reason="${esc(d.code)}" title="${esc(reasonText(d.code))}">—</b>`
    : `<b>${esc(String(d.count))}</b><span>${esc(d.countLabel ?? '')}</span>`
      + (d.containers ? `<em>${esc(faceWords.containers(d.containers))}</em>` : '');
  const side = (word, labels) => labels?.length
    ? `<p><span class="k">${esc(word)}</span><span class="v">${esc(labels.join(', '))}</span></p>` : '';
  S.boundary.innerHTML = d.boundaryCode ? `<p class="refused">${said(kit, d.boundaryCode)}</p>`
    : side(faceWords.boundaryIn, d.ins) + side(faceWords.boundaryOut, d.outs);
  S.enter.disabled = !d.address;
  if (d.address) delete S.enter.dataset.reason;
  else S.enter.dataset.reason = d.code ?? 'READ_UNAVAILABLE';
}

export default {
  css: new URL('./scope.css', import.meta.url).href,
  size: () => ({ w: W, h: H }),
  crop: false,
  build(n, kit) {
    kit.mat(n, 'paper');
    const root = kit.el('div', 'pane fsc');
    root.innerHTML = '<div class="fsc-n"></div><div class="fsc-bd"></div>'
      + `<button type="button" class="fsc-in" data-hand>${kit.esc(faceWords.enter)}</button>`;
    n.face.append(root);
    const S = n.fsc = { root, head: root.querySelector('.fsc-n'), boundary: root.querySelector('.fsc-bd'), enter: root.querySelector('.fsc-in') };
    S.enter.addEventListener('click', event => {
      event.stopPropagation();
      if (n.data?.address) kit.enter(n, n.data.address);
    });
    n.el.addEventListener('dblclick', event => {
      if (event.target.closest('button, .grip') || !n.data?.address) return;
      kit.enter(n, n.data.address);
    }, { signal: kit.signal(n) });
    draw(n, kit);
  },
  update(n, what, kit) {
    if (what !== 'data' || !n.fsc) return;
    draw(n, kit);
  },
};
