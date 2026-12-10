
const helpKey = '?';
export const floatingShortcuts = Object.freeze([
  { action: 'undo', chords: ['Mod+Z'], label: 'Undo a canvas edit', short: 'Undo', repeat: true },
  { action: 'redo', chords: ['Shift+Mod+Z'], label: 'Redo a canvas edit', short: 'Redo', repeat: true },
  { action: 'cancel', chords: ['Escape'], label: 'Cancel a hand or clear selection' },
  { action: 'delete', chords: ['Backspace', 'Delete'], label: 'Delete the selected window' },
  { action: 'duplicate', chords: ['Mod+D'], label: 'Duplicate the selected window', short: 'Duplicate' },
  { action: 'create', chords: ['Tab', 'N'], label: 'Create at cursor', letterCase: true },
  { action: 'confirm', chords: ['Enter'], label: 'Enter the selected window' },
  { action: 'exit', chords: ['Mod+Escape'], label: 'Return keys to canvas', short: 'Done', anywhere: true },
  { action: 'fit-all', chords: ['0'], label: 'Fit all windows', short: 'Fit' },
  { action: 'journal', chords: ['J'], label: 'Toggle Journal & Replay', letterCase: true },
  { action: 'secrets', chords: ['S'], label: 'Toggle Secrets vault', short: 'Secrets', letterCase: true },
  { action: 'board', chords: ['T'], label: 'Switch board theme', letterCase: true },
  { action: 'help', chords: [helpKey], label: 'Show keyboard shortcuts' },
].map(row => Object.freeze({ ...row, chords: Object.freeze(row.chords) })));

export function owner(doc, element = doc.activeElement, { objects, groups, ground } = {}) {
  const dialog = doc.querySelector('dialog[open]');
  if (dialog) return { kind: 'dialog', element: dialog };
  for (const kind of ['list', 'form']) {
    const root = groups?.[kind] && element?.closest?.(groups[kind]);
    if (root) return { kind, element: root };
  }
  const object = objects && element?.closest?.(objects);
  const field = element?.closest?.('input:not([type="range"]), textarea, select, [contenteditable]:not([contenteditable="false"]), [data-hand], iframe');
  if (field || element?.isContentEditable)
    return { kind: field?.tagName === 'IFRAME' ? 'frame' : 'text', element: object || field || element };
  if (object) return { kind: element === object ? 'canvas' : 'object', element: object };
  if (!element || element === doc.body || element === doc.documentElement || ground?.(element))
    return { kind: 'canvas', element: element ?? doc.body };
  return { kind: 'control', element };
}
const keepsKeys = (doc, element) => !element.closest?.('input[type="range"]')
  && (Boolean(element.closest?.('button, [role="button"]')) || doc.defaultView.getComputedStyle(element).userSelect === 'none');

const parse = chord => {
  const parts = chord.split('+');
  return { key: parts.at(-1), mod: parts.includes('Mod'), shift: parts.includes('Shift') };
};
const keyName = key => key === ' ' ? 'Space' : key?.length === 1 ? key.toUpperCase() : key;
const pressed = (event, bound) => {
  const key = keyName(event.key), mod = Boolean(event.metaKey || event.ctrlKey);
  const shift = Boolean(event.shiftKey) && key !== '?';
  return event.altKey ? undefined : bound.find(chord => chord.key === key && chord.mod === mod && (chord.shift === shift || chord.row.letterCase && /^[A-Z]$/.test(key)))?.row;
};
const composing = event => event.isComposing === true || event.keyCode === 229;

const keyWords = { Space: 'Space', Escape: 'Esc', Enter: '↵', Backspace: '⌫', Delete: '⌦' };
const chordWords = chord => {
  const { key, mod, shift } = parse(chord);
  return `${shift ? '⇧' : ''}${mod ? '⌘' : ''}${keyWords[key] ?? key}`;
};
const escape = text => String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const keycap = chord => `<kbd>${escape(chordWords(chord))}</kbd>`;

export function shortcutList(table) {
  return table.map(row => `<div data-shortcut="${escape(row.action)}"><dt>${escape(row.label)}</dt>`
    + `<dd>${row.chords.map(keycap).join(' ')}</dd></div>`).join('');
}

export const shortcutWords = Object.freeze({
  title: 'Keyboard shortcuts', close: 'Close', reopen: `Press ${keycap(helpKey)} anytime to see this list again`,
});

/**
 * Installs the canvas's keys on `doc` and draws the help dialog's list (`[data-shortcut-list]`) from the
 * same table. `actions` is the page's action table; `active()` says whether the canvas is the view shown.
 * `key(event, owner, row)` handles the owner's local keys: true consumes, false keeps the browser's default,
 * undefined leaves the key to its element and, if still owned by the canvas, the table.
 * An action that answers false left the key alone where it was pressed (Tab off the canvas, Enter with
 * nothing to place or select): its default goes on. Every other press takes the key from the page's
 * default and from the shell's menu.
 */
export function bindShortcuts(doc, { actions, active, table = floatingShortcuts, objects, groups, ground, key }) {
  const roots = { objects, groups, ground };
  const bound = table.flatMap(row => row.chords.map(chord => ({ row, ...parse(chord) })));
  doc.addEventListener('mousedown', event => {
    if (active() && owner(doc, event.target, roots).kind === 'control' && keepsKeys(doc, event.target)) event.preventDefault();
  }, true);
  doc.addEventListener('keydown', event => {
    if (composing(event)) { event.stopImmediatePropagation(); return; }
    if (event.defaultPrevented || !active()) return;
    const row = pressed(event, bound), run = row?.anywhere && actions[row.action];
    if (run && (!event.repeat || row.repeat) && run(event) !== false) {
      event.preventDefault(); event.stopImmediatePropagation(); return;
    }
    const taken = key?.(event, owner(doc, undefined, roots), row);
    if (taken !== undefined) {
      if (taken) event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);
  doc.addEventListener('keydown', event => {
    if (event.defaultPrevented || !active()) return;
    const held = owner(doc, undefined, roots);
    const row = pressed(event, bound), run = row && !row.anywhere && actions[row.action];
    if (!run || held.kind !== 'canvas') return;
    if (event.repeat && !row.repeat) return;
    if (run(event) !== false) event.preventDefault();
  });
  const list = doc.querySelector('[data-shortcut-list]');
  if (list) list.innerHTML = shortcutList(table);
}
