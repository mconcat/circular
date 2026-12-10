const HELD_MS = 700, SENT_MS = 200, SLIDE = 4;

/**
 * One maker of hands for one surface. `hand(label, act, { held, cls })` is a button whose label is `label` and whose
 * press — or hold, when `held` — runs `act()`; `cls` is a class beside `hp-op`. `letGo()` cancels every hold of the
 * buttons made since the last `letGo`: a surface drawn again takes its buttons out of the page, and a button out of
 * the page gets no let-go (its pointer capture ends at the document), so a hold the surface took away runs nothing.
 */
export function holder(canvas) {
  const holds = new Set();
  const letGo = () => { for (const cancel of holds) cancel(); holds.clear(); };
  function hand(label, act, { held = true, cls = '' } = {}) {
    const button = canvas.el('button', ['hp-op', held ? '' : 'tap', cls].filter(Boolean).join(' '));
    button.type = 'button';
    button.setAttribute('aria-label', label);
    const fill = canvas.el('span', 'sw'), inner = canvas.el('span', 'swi');
    fill.setAttribute('aria-hidden', 'true');
    inner.append(canvas.el('b', '', label));
    fill.append(inner);
    button.append(fill, canvas.el('b', '', label));
    button.addEventListener('pointerdown', event => event.stopPropagation());
    button.addEventListener('dblclick', event => event.stopPropagation());
    if (!held) {
      button.addEventListener('click', event => { event.stopPropagation(); void act(); });
      return button;
    }
    let timer = null;
    const cancel = () => {
      if (!timer) return;
      clearTimeout(timer);
      timer = null;
      button.classList.remove('hold');
    };
    holds.add(cancel);
    button.addEventListener('pointerdown', event => {
      if (event.button) return;
      event.preventDefault();
      button.setPointerCapture?.(event.pointerId);
      button.style.setProperty('--opw', `${button.clientWidth}px`);
      button.classList.add('hold');
      timer = setTimeout(() => {
        if (event.pointerType === 'touch' && !button.hasPointerCapture(event.pointerId)) return cancel();
        timer = null;
        button.classList.remove('hold');
        button.classList.add('done');
        setTimeout(() => { button.classList.remove('done'); void act(); }, SENT_MS);
      }, HELD_MS);
    });
    button.addEventListener('pointermove', event => {
      if (!timer) return;
      const box = button.getBoundingClientRect();
      const padX = event.pointerType === 'mouse' ? SLIDE : 10, padY = event.pointerType === 'mouse' ? SLIDE : 16;
      if (event.clientX < box.left - padX || event.clientX > box.right + padX || event.clientY < box.top - padY || event.clientY > box.bottom + padY) cancel();
    });
    for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) button.addEventListener(type, cancel);
    button.addEventListener('click', event => event.stopPropagation());
    return button;
  }
  return { hand, letGo };
}
