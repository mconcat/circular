import { createPipeline, renamePipeline, retirePipeline } from '@circular/client';
import { transitionAnswer } from '../../renderer/session.mjs';
import { rootSite } from '../../renderer/records.mjs';
import { hex } from '../../renderer/query.mjs';
import { faceWords, runWords } from '../../renderer/record-words.mjs';
import { unstoodActorsText } from '../../renderer/scene.mjs';
import { codeText, detailText, forcePauseLabel, inSpace, lifecycleLabel, pauseLabel, readFailureCode, reasonText, runningLabel } from '../../renderer/reasons.mjs';
import { holder } from '../hold.mjs';

export function pipelineStep(project, list) {
  if (!project) return { name: runWords.pipeline };
  const short = project.slice(0, 12), row = list.items?.find(item => rootSite(item) === project);
  const code = list.code == null ? undefined : codeText(list.code);
  if (!row) return { name: '', hex: short, code };
  if (!row.name) return { name: faceWords.unnamed, hex: short, unnamed: true, code };
  return { name: row.name, hex: list.items.some(item => item !== row && item.name === row.name) ? short.slice(0, 6) : '', code };
}

const retired = row => row?.execution === 'retiring' || row?.execution === 'retired';
function stateWord(row) {
  if (row.execution !== 'standing') return row.execution.charAt(0).toUpperCase() + row.execution.slice(1);
  if (row.pause) return row.pause.force ? forcePauseLabel : pauseLabel;
  return row.lifecycle === 'standing' ? runningLabel : lifecycleLabel(row.lifecycle);
}

export function pipelineChooser(canvas) {
  const el = canvas.el, doc = canvas.stage.ownerDocument;
  const panel = el('section', 'float-list pipeline-list'), heading = el('div', 'hd'), rows = el('div', 'rows');
  const actions = el('form', 'pipeline-actions');
  panel.setAttribute('aria-label', 'Pipelines');
  panel.id = 'floating-pipelines';
  const button = (label, act, cls = 'r') => {
    const node = el('button', cls, label);
    node.type = 'button';
    node.addEventListener('click', act);
    return node;
  };
  const add = button('＋ New pipeline', () => void send('create'));
  panel.append(heading, rows, actions, add);
  for (const event of ['pointerdown', 'dblclick', 'wheel']) panel.addEventListener(event, e => e.stopPropagation());
  const { hand, letGo } = holder(canvas);
  let source, opened = false, managing, pending, refusal, editorRow, opening;
  const active = () => source?.list.items?.find(row => rootSite(row) === source.project);
  function placement() {
    const line = canvas.stage.querySelector('.float-observation');
    if (!opened || !line) return;
    const bottom = canvas.H - (line.getBoundingClientRect().top - canvas.stage.getBoundingClientRect().top) + 8;
    panel.style.bottom = bottom + 'px';
    panel.style.maxHeight = Math.max(0, canvas.H - bottom - 8) + 'px';
  }
  const size = new ResizeObserver(placement);
  size.observe(canvas.stage);
  size.observe(canvas.stage.querySelector('.float-observation'));
  canvas.signal.addEventListener('abort', () => { source?.stop(); size.disconnect(); letGo(); }, { once: true });

  function setOpen(next) {
    opened = next;
    if (opened) canvas.stage.append(panel);
    else { panel.remove(); managing = null; actions.replaceChildren(); editorRow = null; letGo(); }
    canvas.stage.querySelector('.pipeline-toggle')?.setAttribute('aria-expanded', String(opened));
    render();
  }
  function failure(why) {
    const node = el('div', 'pipeline-refusal');
    node.dataset.reason = codeText(why.code);
    node.setAttribute('role', 'status');
    node.append(el('span', '', reasonText(why.code)), el('code', '', codeText(why.code)));
    if (why.site) node.append(el('code', '', why.site));
    return node;
  }
  async function send(kind, name) {
    if (!source || pending) return;
    const request = { kind };
    const reject = (code, site) => { refusal = { code, site, kind }; };
    refusal = null;
    if (canvas.use('journal')?.historical) { reject('EDIT_UNAVAILABLE'); render(); return; }
    if (source.list.code != null) { reject(source.list.code); render(); return; }
    if (kind === 'rename' && name === active()?.name) {
      reject('RENAME_UNCHANGED');
      render();
      return;
    }
    if (kind === 'create' && !canvas.use('hands').prepareChoice()) return;
    if (kind !== 'create' && !source.session) { reject('SESSION_CLOSED'); render(); return; }
    pending = request;
    render();
    try {
      const result = kind === 'create' ? await createPipeline(source.daemon)
        : kind === 'rename' ? await renamePipeline(source.session, name) : await retirePipeline(source.session);
      if (pending !== request) return;
      if (result.status === 'unknown') reject(inSpace('LedgerTransition', result.code), result.site);
      else {
        const answer = transitionAnswer(result);
        if (answer !== true) reject(answer.refusal.code);
        else if (kind === 'create') {
          const createdId = hex(result[1].project);
          await choose(createdId);
          if (source?.project === createdId) managing = createdId;
        } else managing = null;
      }
    } catch (error) {
      if (pending === request) reject(readFailureCode(error));
    } finally {
      if (pending === request) { pending = null; render(); }
    }
  }
  async function choose(id) {
    if (!source || opening?.id === id || !id) return;
    const selected = source;
    if (selected.list.code != null) { refusal = { code: selected.list.code, kind: id }; render(); return; }
    const attempt = opening = { id };
    managing = refusal = null;
    render();
    try {
      const answer = await selected.open(id);
      if (opening === attempt && answer?.connection) refusal = { code: answer.connection, kind: id };
    } catch (error) {
      if (opening === attempt) refusal = { code: readFailureCode(error), kind: id };
    } finally {
      if (opening === attempt) { opening = null; render(); }
    }
  }
  function manage(row) {
    const id = row && rootSite(row);
    const can = Boolean(id && managing === id && id === source.project && source.session && !retired(row));
    if (can && editorRow === id) {
      actions.querySelectorAll('button').forEach(control => { control.disabled = Boolean(pending || opening); });
      return;
    }
    letGo();
    actions.replaceChildren();
    actions.hidden = !can;
    editorRow = can ? id : null;
    if (!can) return;
    const name = el('input'), label = el('label', '', 'Name'), rename = el('button', 'hp-op tap', 'Rename');
    name.value = row.name ?? '';
    label.append(name);
    rename.type = 'submit';
    actions.onsubmit = event => {
      event.preventDefault();
      if (!event.isComposing) void send('rename', name.value || null);
    };
    const retire = hand('Retire', () => { if (id === source?.project && managing === id) void send('retire'); });
    retire.addEventListener('click', event => {
      if (event.detail !== 0 || id !== source?.project || managing !== id) return;
      const confirm = button('Confirm retirement', () => void send('retire'), 'hp-op');
      retire.replaceWith(confirm);
      confirm.focus();
    });
    actions.append(label, rename, retire);
    if (!actions.ownerDocument.documentElement.classList.contains('hp-coarse')) name.focus();
  }
  function render() {
    if (!opened) return;
    const list = source?.list;
    const items = list?.items;
    heading.textContent = items ? 'Pipelines · ' + items.length : 'Pipelines';
    const content = [];
    if (list?.code != null) content.push(failure({ code: list.code }));
    else if (!items?.length) {
      const code = items ? 'PIPELINES_EMPTY' : 'PIPELINES_UNREAD';
      const note = el('p', 'r empty', reasonText(code));
      note.dataset.reason = code;
      content.push(note);
    }
    for (const row of items ?? []) {
      const id = rootSite(row), current = id === source.project;
      const step = pipelineStep(id, list);
      const line = el('div', 'pipeline-row');
      const item = button('', () => void choose(id));
      const name = el('span', 'pipeline-name', step.name);
      if (step.hex) name.append(' ', el('code', '', step.hex));
      const fact = list.code != null ? reasonText('unobserved') : stateWord(row);
      item.append(name, el('span', 'pipeline-state', fact));
      const details = [unstoodActorsText(row.unstood), row.failure_detail && detailText(row.failure_detail)].filter(Boolean);
      if (details.length) item.append(el('small', '', details.join(' · ')));
      item.dataset.project = id;
      item.title = id;
      item.disabled = !row.project || Boolean(pending) || opening?.id === id || (current && Boolean(source.session));
      if (current) item.setAttribute('aria-current', 'true');
      if (refusal?.kind === id) content.push(failure(refusal));
      line.append(item);
      if (current && source.session && !retired(row)) {
        const more = button('…', () => { managing = managing === id ? null : id; render(); }, 'pipeline-more');
        more.setAttribute('aria-label', 'Manage pipeline');
        more.setAttribute('aria-expanded', String(managing === id));
        more.disabled = Boolean(pending || opening);
        line.append(more);
      }
      content.push(line);
    }
    if (refusal && !items?.some(row => rootSite(row) === refusal.kind)) content.push(failure(refusal));
    const focused = doc.activeElement?.closest?.('.pipeline-row');
    const focusId = focused?.querySelector('[data-project]')?.dataset.project;
    const more = focused && doc.activeElement.classList.contains('pipeline-more');
    rows.replaceChildren(...content);
    if (focusId) {
      const same = rows.querySelector('[data-project="' + focusId + '"]');
      (more ? same?.parentElement.querySelector('.pipeline-more') : same)?.focus({ preventScroll: true });
    }
    manage(active());
    add.disabled = !source?.daemon || Boolean(pending || opening);
    placement();
  }
  doc.addEventListener('pointerdown', event => {
    if (!opened || panel.contains(event.target) || canvas.stage.querySelector('.pipeline-toggle')?.contains(event.target)) return;
    setOpen(false);
  }, { capture: true, signal: canvas.signal });
  function otherStates() {
    if (!source?.project || source.list.code != null) return;
    const matches = (source.list.items ?? []).filter(row => row.project && rootSite(row) !== source.project
      && !retired(row) && (row.execution === 'failed' || row.pause));
    if (!matches.length) return;
    const failed = matches.filter(row => row.execution === 'failed').length;
    const paused = matches.length - failed;
    return { matches, text: [failed && 'Failed ' + failed, paused && pauseLabel + ' ' + paused].filter(Boolean).join(' · ') };
  }
  const api = {
    isOpen: () => opened,
    close() { if (opened) setOpen(false); },
    get available() { return Boolean(source); },
    get retirement() {
      const row = active();
      return retired(row) ? { code: row.failure_detail?.code ?? 'pipeline.retired', word: stateWord(row) } : null;
    },
    get attentionText() { return otherStates()?.text; },
    attention() {
      const flagged = otherStates();
      if (!flagged) return null;
      const { text } = flagged;
      const lead = button(text, () => {
        const { matches } = otherStates() ?? {};
        if (!matches) return;
        if (matches.length === 1) void choose(rootSite(matches[0]));
        else {
          setOpen(true);
          rows.querySelector('[data-project="' + rootSite(matches[0]) + '"]')?.scrollIntoView({ block: 'nearest' });
        }
      }, 'pipeline-alert');
      lead.setAttribute('aria-label', 'Other pipelines · ' + text);
      return lead;
    },
    step: () => pipelineStep(source?.project, source?.list ?? {}),
    toggleButton() {
      const toggle = button('▾', () => setOpen(!opened), 'pipeline-toggle');
      toggle.setAttribute('aria-label', 'Pipelines');
      toggle.setAttribute('aria-controls', panel.id);
      toggle.setAttribute('aria-expanded', String(opened));
      return toggle;
    },
    bind(next) {
      source?.stop();
      source = next;
      pending = opening = managing = refusal = null;
      render();
    },
    current: held => source === held,
    refresh() { render(); canvas.ground(); },
    offer() { if (!opened) setOpen(true); },
  };
  canvas.provide('pipelines', api);
  return api;
}
