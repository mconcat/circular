import { floatingShortcuts, shortcutList, shortcutWords } from '../../renderer/shortcuts.mjs';

export default function install(canvas) {
  const layer = canvas.el('div', 'float-sheets');
  const sheet = canvas.el('section', 'float-sheet keys');
  sheet.setAttribute('aria-label', shortcutWords.title);
  sheet.innerHTML = `<div class="hd"><b>${shortcutWords.title}</b><button type="button" aria-label="${shortcutWords.close}">×</button></div>`
    + `<dl data-shortcut-list>${shortcutList(floatingShortcuts)}</dl><p>${shortcutWords.reopen}</p>`;
  layer.append(sheet);

  function close() {
    if (!layer.isConnected) return false;
    layer.remove();
    canvas.relayout();
    return true;
  }
  sheet.querySelector('button').addEventListener('click', close);
  for (const type of ['pointerdown', 'dblclick'])
    sheet.addEventListener(type, event => event.stopPropagation());
  sheet.addEventListener('wheel', event => {
    if (!event.ctrlKey && !event.metaKey && sheet.scrollHeight > sheet.clientHeight) event.stopPropagation();
  });

  function place(layout) {
    const w = sheet.offsetWidth, h = sheet.offsetHeight;
    let bottom;
    for (const n of canvas.nodes.values()) {
      if (n.off) continue;
      const plate = n._pl;
      for (const r of [plate?.body, plate?.vis && plate.pos]) {
        if (r && r.x < canvas.W && r.x + r.w > 0 && r.y < canvas.H && r.y + r.h > 0)
          bottom = Math.max(bottom ?? 0, r.y + r.h);
      }
    }
    const origin = { x: (canvas.W - w) / 2, y: bottom == null ? (canvas.H - h) / 2 : bottom + 8 };
    const rect = layout.choose([origin], w, h, { inset: 8 });
    sheet.style.transform = `translate(${Math.round(rect.x)}px, ${Math.round(rect.y)}px)`;
    layout.reserve(rect);
  }
  canvas.part('keys-sheet', {
    measurePlacement(add) { if (layer.isConnected) add(6, place); },
  });
  canvas.provide('keys-sheet', {
    open() {
      if (layer.isConnected) return;
      canvas.stage.append(layer);
      canvas.relayout();
    },
    close,
  });
}
