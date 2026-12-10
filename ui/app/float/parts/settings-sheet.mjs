import { readSavedHarnesses } from '../../renderer/edit.mjs';
import { readFailureCode } from '../../renderer/reasons.mjs';
import { candidate, fact, failure, harnessList } from '../harnesses.mjs';
import { setupWords as words } from '../../renderer/record-words.mjs';
import { shortcutWords } from '../../renderer/shortcuts.mjs';

export function openSettings(canvas, facts, connect, closed, pathRead) {
  const layer = canvas.el('div', 'float-sheets'), sheet = canvas.el('section', 'float-sheet settings');
  const previousFocus = sheet.ownerDocument.activeElement;
  sheet.setAttribute('role', 'dialog');
  sheet.setAttribute('aria-label', words.settings);
  const head = canvas.el('div', 'hd'), closeButton = canvas.el('button', '', '×');
  closeButton.type = 'button';
  closeButton.setAttribute('aria-label', shortcutWords.close);
  head.append(canvas.el('b', '', words.settings), closeButton);

  const pathRow = canvas.el('div'), body = canvas.el('div'), foot = canvas.el('div', 'bt');
  const refresh = canvas.el('button', '', words.refresh);
  refresh.type = 'button';
  foot.append(refresh);
  sheet.append(head, pathRow, body, foot);

  let readingPath;
  async function showSavedPath() {
    const reading = readSavedHarnesses(facts.sessions.daemon);
    readingPath = reading;
    try {
      const { anchor } = await reading;
      if (readingPath !== reading) return;
      if (anchor.harness_path == null) {
        pathRow.replaceChildren();
        return;
      }
      pathRow.innerHTML = fact(words.searchPath, '', 'path');
      const value = pathRow.querySelector('.value');
      const parts = anchor.harness_path.split(':');
      parts.forEach((part, index) => {
        const hasSeparator = index < parts.length - 1;
        const piece = canvas.el('span', 'path-part'), names = (hasSeparator ? part + ':' : part).split('/');
        names.forEach((name, at) => {
          if (at > 0) piece.append(canvas.el('wbr'));
          piece.append(at < names.length - 1 ? name + '/' : name);
        });
        value.append(piece);
        if (hasSeparator) value.append(canvas.el('wbr'));
      });
    } catch (error) {
      if (readingPath === reading) pathRow.innerHTML = failure({ code: readFailureCode(error), message: error.message });
    }
  }

  const list = harnessList(() => {
    canvas.ground();
    if (sheet.isConnected) draw();
  }, pathRead);
  const choices = new Map();
  function draw() {
    const focused = sheet.ownerDocument.activeElement;
    const name = body.contains(focused) ? focused.dataset.name : undefined;
    const errors = list.readFailures();
    const rows = list.facts.boundError == null ? list.rows() : [];
    body.innerHTML = errors + rows.map(row => candidate(row, choices.get(row.name))).join('');
    if (!rows.length && !errors) body.append(canvas.el('p', 't', words.none));
    if (name !== undefined) {
      const button = [...body.querySelectorAll('button:enabled')].find(item => item.dataset.name === name
        && item.dataset.setting === focused.dataset.setting && item.dataset.value === focused.dataset.value);
      (button ?? refresh).focus();
    }
  }
  body.addEventListener('click', async event => {
    const cancelBtn = event.target.closest('button[data-cancel]');
    if (cancelBtn && !cancelBtn.disabled) {
      choices.delete(cancelBtn.dataset.cancel);
      draw();
      return;
    }
    const button = event.target.closest('button[data-name]');
    if (!button || button.disabled) return;
    const { name, setting, value } = button.dataset;
    const row = list.rows().find(item => item.name === name);
    if (setting !== undefined && button.getAttribute('aria-pressed') === 'true') return;
    choices.set(name, { pending: true });
    draw();
    let refusal, manual;
    try {
      const program = setting === undefined ? await connect({ choose: 'program', name }) : row.program;
      if (!sheet.isConnected) return;
      if (typeof program === 'string') {
        const settings = setting === undefined ? undefined : { ...row.binding.savedSettings, [setting]: value };
        const answer = await canvas.use('author').bind(name, program, settings);
        refusal = answer.refusal;
      } else if (program?.code === 'BRIDGE_UNAVAILABLE') {
        manual = row?.program ?? '';
      } else if (program !== null) refusal = program ?? { code: 'BRIDGE_UNAVAILABLE' };
    } catch (error) {
      if ((error.code ?? 'BRIDGE_UNAVAILABLE') === 'BRIDGE_UNAVAILABLE' && setting === undefined) manual = row?.program ?? '';
      else refusal = { code: error.code ?? 'BRIDGE_UNAVAILABLE', message: error.message, evidence: error.evidence };
    }
    if (!sheet.isConnected) return;
    if (manual !== undefined) {
      choices.set(name, { manual });
      draw();
      body.querySelector(`form.manual-path[data-name="${CSS.escape(name)}"] input`)?.focus();
      return;
    }
    if (refusal) choices.set(name, { refusal });
    else choices.delete(name);
    draw();
  });
  body.addEventListener('submit', async event => {
    const formEl = event.target.closest('form.manual-path[data-name]');
    if (!formEl) return;
    event.preventDefault();
    const name = formEl.dataset.name;
    const typed = formEl.querySelector('input')?.value?.trim() ?? '';
    if (!typed) return;
    choices.set(name, { manual: typed, pending: true });
    draw();
    let refusal;
    try {
      const answer = await canvas.use('author').bind(name, typed);
      refusal = answer.refusal;
    } catch (error) {
      refusal = { code: error.code ?? 'EDIT_UNAVAILABLE', message: error.message, evidence: error.evidence };
    }
    if (!sheet.isConnected) return;
    if (refusal) choices.set(name, { manual: typed, refusal });
    else choices.delete(name);
    draw();
  });
  refresh.addEventListener('click', async () => {
    await list.refresh();
    if (sheet.isConnected) await showSavedPath();
  });

  function close() {
    const held = sheet.contains(sheet.ownerDocument.activeElement);
    layer.remove();
    if (held) previousFocus?.focus();
    closed();
    return true;
  }
  closeButton.addEventListener('click', close);
  for (const type of ['pointerdown', 'dblclick'])
    sheet.addEventListener(type, event => event.stopPropagation());

  sheet.addEventListener('wheel', event => {
    if (!event.ctrlKey && !event.metaKey && sheet.scrollHeight > sheet.clientHeight) event.stopPropagation();
  });

  showSavedPath();
  list.project(facts);
  draw();
  layer.append(sheet);
  canvas.stage.append(layer);
  closeButton.focus();
  return {
    close,
    project(next) {
      if (next.sessions !== facts.sessions) close();
      else if (list.project(next)) draw();
    },
  };
}
