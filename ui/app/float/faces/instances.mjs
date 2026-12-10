import { reasonText } from '../../renderer/reasons.mjs';
import { faceWords, moreText } from '../../renderer/record-words.mjs';

const W = 250, H = 150;

function fit(s) {
  const rows = [...s.cells.children].filter(row => !row.classList.contains('leaving')).reverse();
  for (const row of rows) row.hidden = false;
  s.more.hidden = true;
  for (let hidden = 0; hidden < rows.length && s.root.scrollHeight > s.root.clientHeight + 1; hidden++) {
    rows[hidden].hidden = true;
    s.more.textContent = moreText(hidden + 1);
    s.more.hidden = false;
  }
}

function draw(n, kit) {
  const d = n.data ?? {}, s = n.frp, cells = d.cells ?? [];
  s.count.textContent = d.code ? '—' : String(d.count);
  s.count.title = d.code ? reasonText(d.code) : '';
  if (d.code) s.count.dataset.reason = d.code; else delete s.count.dataset.reason;
  s.label.textContent = d.countLabel ?? '';
  s.retired.textContent = d.retiredText ?? '';
  s.policy.textContent = [d.capacity && `Max ${d.capacity}`, d.ttl && `Retire after ${d.ttl} idle`].filter(Boolean).join(' · ');
  s.policy.hidden = !s.policy.textContent;
  s.prototype.disabled = !d.prototype;
  if (d.prototype) delete s.prototype.dataset.reason;
  else s.prototype.dataset.reason = d.code ?? 'READ_UNAVAILABLE';

  const previously = s.keys, retired = new Set(d.retiredKeys);
  const keys = new Set(cells.map(cell => cell.id));
  for (const [key, row] of s.rows) {
    if (keys.has(key)) continue;
    s.rows.delete(key);
    if (retired.has(key) && !row.hidden && !kit.reduce && n.context?.live) {
      row.disabled = true;
      row.querySelector('i').textContent = 'Retired';
      row.dataset.tone = 'faint';
      row.classList.add('leaving');
      row.addEventListener('animationend', () => {
        row.remove();
        fit(s);
      }, { once: true });
    } else row.remove();
  }
  for (const cell of cells) {
    let row = s.rows.get(cell.id);
    if (!row) {
      row = kit.el('button', 'frp-k');
      row.type = 'button';
      row.dataset.hand = '';
      row.innerHTML = '<span></span><i></i><u>↗</u>';
      s.rows.set(cell.id, row);
      if (previously && !previously.has(cell.id) && n.context?.live) row.classList.add('minted');
    }
    row.dataset.key = cell.id;
    row.dataset.tone = cell.tone ?? '';
    row.firstElementChild.textContent = cell.key;
    row.querySelector('i').textContent = cell.state;
    row.title = reasonText(cell.code ?? cell.phase);
    row.dataset.reason = cell.code ?? cell.phase;
    row.disabled = Boolean(cell.code);
    s.cells.append(row);
  }
  s.keys = d.code ? null : keys;
  fit(s);
}

export default {
  css: new URL('./instances.css', import.meta.url).href,
  size: () => ({ w: W, h: H }),
  crop: false,
  build(n, kit) {
    kit.mat(n, 'paper');
    const root = kit.el('div', 'pane fsc frp');
    root.innerHTML = '<div class="fsc-n"><b></b><span></span><em></em></div><div class="frp-policy"></div><div class="frp-cells"></div><button class="frp-more" type="button" data-hand hidden></button>'
      + `<button type="button" class="fsc-in" data-hand>${kit.esc(faceWords.enterPrototype)}</button>`;
    n.face.append(root);
    const S = n.frp = { root, rows: new Map(), count: root.querySelector('b'), label: root.querySelector('.fsc-n span'),
      retired: root.querySelector('em'), policy: root.querySelector('.frp-policy'), more: root.querySelector('.frp-more'), cells: root.querySelector('.frp-cells'), prototype: root.querySelector('.fsc-in') };
    root.addEventListener('click', event => {
      const pressed = event.target.closest?.('button');
      if (!pressed || !root.contains(pressed) || pressed.disabled) return;
      event.stopPropagation();
      const d = n.data || {};
      if (pressed === S.more) { kit.sheet(n); return; }
      const address = pressed === S.prototype ? d.prototype : d.cells?.find(cell => cell.id === pressed.dataset.key)?.address;
      if (address) kit.enter(n, address);
    });
    draw(n, kit);
  },
  update(n, what, kit) {
    if (what === 'theme' || what === 'state' || !n.frp) return;
    draw(n, kit);
  },
};
