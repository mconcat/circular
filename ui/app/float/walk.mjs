import { esc } from '../renderer/authoring-forms.mjs';
import { readSavedHarnesses } from '../renderer/edit.mjs';
import { candidate, fact, failure, harnessList, signInCommand, signInFacts, versionFacts } from './harnesses.mjs';
import { actionWords, runWords, setupWords as words } from '../renderer/record-words.mjs';

const button = (action, label, { enter = false, quiet = false, disabled = false } = {}) =>
  `<button type="button" data-action="${action}"${enter ? ' data-enter' : ''}${quiet ? ' class="quiet"' : ''}${disabled ? ' disabled' : ''}>`
  + (enter ? `<kbd aria-hidden="true">⏎</kbd><b>${esc(label)}</b>` : esc(label)) + '</button>';

export function setupWalk({ connect, choose, pipeline, projected, finished }) {
  const root = document.createElement('section');
  root.className = 'setup-walk';
  root.tabIndex = -1;
  const draft = { step: 'harness', name: null, manual: null, programs: new Map() };
  let state = { kind: 'choosing' };
  let revision, autoRefreshedSessions;
  const list = harnessList(() => { if (root.isConnected) draw(); });
  const editable = () => state.kind === 'choosing';
  const rows = () => list.rows(draft.programs);
  function selection(items) {
    const picked = editable()
      ? items.find(row => row.name === draft.name)
        ?? items.find(row => row.program && !row.unsupported)
        ?? items.find(row => row.program)
      : state.selection;
    return { row: picked?.program ? picked : undefined, chooseTarget: picked ?? items[0] };
  }

  function draw() {
    const starting = state.kind === 'starting';
    if (starting && state.reply && revision.kind === 'At' && root.isConnected && projected(state.reply.actors)) {
      finished(state.sessions === list.facts.sessions ? state.reply.pathFailure : undefined);
      return;
    }
    if (starting && root.getAttribute('aria-busy') === 'true') return;
    const prior = root.contains(document.activeElement) ? document.activeElement : null;
    const items = rows(), { row, chooseTarget } = selection(items);
    const errors = list.errors.held;
    const blocked = starting || errors.length > 0, locked = blocked || !editable();
    if (editable() && !row && !errors.length) draft.step = 'harness';
    const signin = draft.step === 'signin';
    const title = state.guideOnly ? words.guide : words[draft.step];
    const count = state.guideOnly ? '' : signin ? '<span>2 / 2</span>' : row?.unsigned && !row?.unsupported ? '<span>1 / 2</span>' : '';
    let body = `<h2>${count}${esc(title)}</h2>`;
    if (starting) body += `<p class="said" role="status">${esc(actionWords.edit.pending)}</p>`;
    if (state.error) {
      body += failure(state.error);
      if (state.error.evidence?.pathFailure) body += failure(state.error.evidence.pathFailure);
    }
    if (!state.guideOnly) body += list.readFailures();
    const left = [], right = [];
    if (state.guideOnly) {
      right.push(button('start', words.retryGuide, { enter: true, disabled: starting }));
    } else if (!signin) {
      if (!items.some(item => item.program) && !errors.length) body += `<p class="said">${esc(words.none)}</p>`;
      if (list.facts.boundError == null) body += items.map(item => candidate(item, { selected: item.name === chooseTarget?.name, pending: locked })).join('');
      if (draft.manual && chooseTarget?.name === draft.manual.name) {
        body += `<form class="manual-path" data-name="${esc(draft.manual.name)}"><input type="text" value="${esc(draft.manual.value)}" placeholder="/path/to/${esc(draft.manual.name)}" aria-label="${esc(draft.manual.name)} program path" spellcheck="false" autocomplete="off"${locked ? ' disabled' : ''} /><button type="submit"${locked ? ' disabled' : ''}>${esc(runWords.bind)}</button><button type="button" data-action="cancel-manual"${locked ? ' disabled' : ''}>×</button></form>`;
      }
      if (row?.unsupported || row?.version?.status === 'unknown') body += versionFacts(row);
      else if (row && !row.unsigned) body += row.measured.map(signInCommand).find(Boolean) ?? '';
      body += `<p class="default-note">${esc(words.note)}</p>`;
      if (!errors.length && chooseTarget) {
        left.push(button('choose', words.choose, { enter: !row, disabled: locked }));
      }
    } else if (row) {
      body += fact(runWords.harness, row.name) + fact(runWords.program, row.program, 'path') + versionFacts(row) + signInFacts(row);
    }
    if (!state.guideOnly) left.push(button('refresh', words.refresh, { enter: errors.length > 0 || Boolean(row?.unsupported), quiet: true, disabled: starting }));
    if (!state.guideOnly && signin) right.push(button('back', words.back, { disabled: locked }));
    if (!state.guideOnly && row) {
      if (!signin && row.unsigned && !row.unsupported) right.push(button('next', words.next, { enter: !errors.length, disabled: locked }));
      else right.push(button('start', words.start, { enter: !errors.length && !row.unsupported, disabled: blocked || row.checking || Boolean(row.unsupported) }));
    }
    root.setAttribute('aria-label', title);
    root.setAttribute('aria-busy', String(starting));
    root.innerHTML = body + `<div class="actions">${left.join('')}<span></span>${right.join('')}</div>`;
    if (prior && prior !== root) {
      const matching = [...root.querySelectorAll('button:not(:disabled)')].find(b =>
        b.dataset.name === prior.dataset.name && b.dataset.action === prior.dataset.action);
      (matching ?? root).focus();
    }
  }
  async function start(row) {
    const { guideOnly, pathFailure } = state;
    const request = guideOnly ? { reveal: 'guide', pipeline } : {
      setup: { pipeline, harness: row.name, programs: Object.fromEntries(draft.programs) },
    };
    state = { kind: 'starting', guideOnly, selection: row, sessions: list.facts.sessions };
    draw();
    let reply;
    try { reply = await connect(request); }
    catch (error) { reply = error; }
    if (root.isConnected) list.forget();
    if (guideOnly && Array.isArray(reply?.actors)) state.reply = { actors: reply.actors, pathFailure };
    else if (reply?.setup === true) state.reply = reply;
    else {
      const error = { code: reply?.code ?? 'BRIDGE_UNAVAILABLE', evidence: reply?.evidence };
      if (error.evidence?.step === 'harness-bind') draft.programs.delete(error.evidence.harness);
      state = guideOnly || error.evidence?.step === 'deploy-guide'
        ? { kind: 'failed', guideOnly: true, pathFailure: pathFailure ?? error.evidence?.pathFailure, error }
        : { kind: 'choosing', error };
    }
    draw();
  }
  root.addEventListener('click', async event => {
    const target = event.target.closest('button');
    if (!target || target.disabled || state.kind === 'starting') return;
    const { row, chooseTarget } = selection(rows()), action = target.dataset.action;
    if (action === 'start') return start(row);
    if (action === 'refresh') return list.refresh();
    if (!editable()) return;
    if (target.hasAttribute('data-name')) { draft.name = target.dataset.name; draft.manual = null; }
    if (action === 'cancel-manual') draft.manual = null;
    if (action === 'choose') {
      const { name, program } = chooseTarget;
      const path = await choose(name);
      if (!root.isConnected || !editable() || selection(rows()).chooseTarget?.name !== name) return;
      if (typeof path === 'string') { draft.name = name; draft.manual = null; draft.programs.set(name, path); }
      else if (path?.code === 'BRIDGE_UNAVAILABLE') {
        draft.name = name;
        draft.manual = { name, value: program ?? '' };
        draw();
        root.querySelector('form.manual-path input')?.focus();
        return;
      }
    }
    if (action === 'next') draft.step = 'signin';
    if (action === 'back') draft.step = 'harness';
    if (root.isConnected) draw();
  });
  root.addEventListener('submit', event => {
    const formEl = event.target.closest('form.manual-path[data-name]');
    if (!formEl) return;
    event.preventDefault();
    const typed = formEl.querySelector('input')?.value?.trim() ?? '';
    if (!typed || !editable()) return;
    const name = formEl.dataset.name;
    draft.name = name;
    draft.manual = null;
    draft.programs.set(name, typed);
    draw();
  });
  root.addEventListener('keydown', event => {
    if (event.target?.matches?.('input')) {
      if (event.key === 'Escape' && draft.manual) { event.preventDefault(); draft.manual = null; draw(); }
      return;
    }
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (event.key !== 'Enter' && event.key !== 'Escape') return;
    event.preventDefault();
    if (event.key === 'Enter' && !event.repeat) root.querySelector('[data-enter]:not(:disabled)')?.click();
  });
  return {
    pipeline, root, holding: () => state.kind !== 'choosing',
    project(nextRevision, next) {
      const changed = list.project(next) || revision?.kind !== nextRevision.kind;
      revision = nextRevision;
      if (nextRevision.kind === 'Absent' && next.sessions?.daemon && autoRefreshedSessions !== next.sessions) {
        const sessions = next.sessions;
        autoRefreshedSessions = sessions;
        readSavedHarnesses(sessions.daemon).then(({ anchor }) => {
          if (anchor?.harness_path === null && root.isConnected && list.facts?.sessions === sessions && editable()) {
            void list.refresh();
          }
        }, () => {});
      }
      if (changed || state.reply) draw();
    },
  };
}
