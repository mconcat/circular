import { floatingShortcuts } from '../../renderer/shortcuts.mjs';
import { runWords, setupWords } from '../../renderer/record-words.mjs';
import { holder } from '../hold.mjs';

const wordOf = action => floatingShortcuts.find(row => row.action === action)?.short ?? action;

export default function install(canvas) {
  const { signal } = canvas;
  const doc = canvas.stage.ownerDocument;
  const { hand, letGo } = holder(canvas);
  signal.addEventListener('abort', letGo, { once: true });

  const bar = canvas.el('div', 'float-touch-hands');
  bar.hidden = true;
  bar.setAttribute('role', 'toolbar');
  bar.setAttribute('aria-label', runWords.canvasActions);

  const handsPart = () => canvas.use('hands');
  const actions = () => handsPart()?.actions;
  const tap = (action, run) => hand(wordOf(action), run ?? (() => actions()?.[action]?.()), { held: false });
  const done = tap('exit', () => {
    const active = doc.activeElement;
    actions()?.exit();
    if (active?.matches('iframe,input,textarea')) active.blur();
    canvas.want();
  });
  const add = hand('＋ Actor', () => canvas.use('list')?.open({ x: canvas.W / 2, y: canvas.H / 2 }), { held: false });
  const selectBtn = hand('Select', () => {
    handsPart()?.setSelectMode?.();
    sync();
  }, { held: false });
  const undo = tap('undo');
  const redo = tap('redo');
  const journal = hand('Journal', () => actions()?.journal?.(), { held: false });
  const secrets = hand('Secrets', () => actions()?.secrets?.(), { held: false });
  const fit = tap('fit-all');
  const settings = hand(setupWords.settings, () => doc.defaultView?.Product?.actions?.settings?.(), { held: false });
  const help = hand('?', () => actions()?.help?.(), { held: false });
  bar.append(done, add, selectBtn, undo, redo, journal, secrets, fit, settings, help);

  for (const type of ['pointerdown', 'dblclick']) bar.addEventListener(type, event => event.stopPropagation(), { signal });

  let standing = false;
  function sync() {
    const next = standing && !canvas.stopped;
    if (bar.hidden === next) {
      bar.hidden = !next;
      canvas.relayout();
    }
    if (bar.hidden) return;
    const canvasKeys = canvas.stage.dataset.owner === 'canvas';
    const readOnly = !canvas.use('author') || !!canvas.use('journal')?.historical;
    const selecting = !!handsPart()?.selectMode?.();
    selectBtn.setAttribute('aria-pressed', String(selecting));
    if (done.hidden !== canvasKeys || undo.hidden !== readOnly) {
      done.hidden = canvasKeys;
      add.hidden = selectBtn.hidden = undo.hidden = redo.hidden = settings.hidden = readOnly;
      canvas.relayout();
    }
  }

  signal.addEventListener('abort', () => { bar.hidden = true; }, { once: true });
  canvas.part('touch-hands', {
    init() { canvas.stage.append(bar); },
    onPipeline(value) { standing = !!value && !value.ended; sync(); },
    beforePlacement: sync,
    measurePlacement(add) {
      if (bar.hidden || !doc.documentElement.classList.contains('hp-coarse')) return;
      add(0.2, ({ reserve }) => {
        const box = bar.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
        if (box.width > 0 && box.height > 0)
          reserve({ x: box.left - stage.left, y: box.top - stage.top, w: box.width, h: box.height });
      });
    },
  });
}
