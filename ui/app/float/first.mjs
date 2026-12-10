import { setupWalk } from './walk.mjs';
import { shellAnswerCode } from './harnesses.mjs';
import { openSettings } from './parts/settings-sheet.mjs';
import { reasonText, codeText, noDaemon } from '../renderer/reasons.mjs';
import { evidenceCause } from '../renderer/connection-evidence.mjs';
import { actorIdentityValue } from '@circular/protocol/establishment';
import { actorKey, domId, identity } from '../renderer/query.mjs';
import { pipelineChooser } from './parts/pipelines.mjs';

const element = (tag, text, className) => {
  const made = document.createElement(tag);
  if (text !== undefined) made.textContent = text;
  if (className) made.className = className;
  return made;
};

/**
 * The ground line on `note`. `connect` is the preload's ask of the shell, and `restart` the
 * document's own start again with the public daemon start.
 */
export function groundLine(note, { connect, restart, pipeline, canvas, started }) {
  const pipelines = pipelineChooser(canvas);
  const box = element('div');
  box.className = 'line';
  note.replaceChildren(box);
  canvas.part('ground-line', {
    init() {
      const observer = new ResizeObserver(canvas.redraw);
      observer.observe(box);
      canvas.signal.addEventListener('abort', () => observer.disconnect(), { once: true });
    },
    cellCut(ctx) {
      if (note.hidden) return;
      const rect = box.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
      ctx.rect(rect.left - stage.left, rect.top - stage.top, rect.width, rect.height);
    },
  });
  let screen = [], empty = null, refusal = null;
  let walk, projection, sheet, pathRead = {};
  canvas.provide('ground-line', { get pathRefusal() { return pathRead.pathRefusal; } });
  const show = () => { note.hidden = screen.length === 0 && !refusal; };
  function set(parts, said) {
    if (!projection) sheet?.close();
    screen = parts;
    box.replaceChildren(...(refusal ? [refusal] : []), ...parts);
    if (said === null) delete box.dataset.reason; else box.dataset.reason = said;
    show();
  }
  async function ask(request) {
    lift();
    let answer;
    try { answer = await connect(request); }
    catch (error) { answer = { code: error.code ?? 'BRIDGE_UNAVAILABLE', evidence: error.evidence }; }
    if (answer === null && request.choose === 'program') return;
    if (answer && answer.code === undefined) return answer;
    showRefusal(answer ?? { code: 'BRIDGE_UNAVAILABLE' });
  }
  function showRefusal(answer) {
    const refused = shellAnswerCode(answer);
    lift();
    refusal = element('div');
    refusal.dataset.reason = codeText(refused);
    refusal.append(element('p', reasonText(refused), 'said'));
    for (const line of evidenceCause(answer?.evidence).split('\n')) if (line.trim()) refusal.append(element('p', line, 'said'));
    box.prepend(refusal);
    show();
  }
  function lift() {
    if (!refusal) return;
    refusal.remove();
    refusal = null;
    show();
  }
  document.addEventListener('click', lift, true);
  const button = (label, press) => {
    const made = element('button', label);
    made.type = 'button';
    made.addEventListener('click', press);
    return made;
  };
  const readOnly = () => canvas.use('author')?.readOnly() ?? pipelines.retirement;
  const atRoot = () => !canvas.use('where').scope?.length;
  async function guide() {
    const refusal = readOnly() ?? (!atRoot() && { code: 'EDIT_UNAVAILABLE' });
    if (refusal) { showRefusal(refusal); return; }
    if (walk?.root.isConnected) { walk.root.focus(); return; }
    const answer = await ask({ reveal: 'guide', pipeline: pipeline() });
    const actor = answer?.actors?.[0];
    if (actor) canvas.use('hands').choose(actorKey(actorIdentityValue(actor)), { reveal: true });
  }
  const guideButton = () => button('Getting started guide', guide);
  const projected = actors => actors.every(actor => actor.scope.length > 0 || canvas.nodes.has(domId(identity(actor))));
  function next(said) {
    if (noDaemon.has(said)) return [button('Start daemon', restart)];
    if (said === 'PIPELINES_EMPTY' && atRoot() && !readOnly()) return [guideButton()];
    return [];
  }
  function drawScope() {
    const { none, revision, harnesses, code } = projection;
    const editable = !readOnly(), canGuide = editable && atRoot();
    if (walk && walk.pipeline !== pipeline()) walk = null;
    if (!code && canGuide && (revision.kind === 'Absent' || walk?.holding())) {
      canvas.holdHome(true);
      sheet?.close();
      walk ??= setupWalk({ connect, choose: async name => {
        try {
          const answer = await connect({ choose: 'program', name });
          if (answer === null) return;
          if (typeof answer === 'string' || answer?.code === 'BRIDGE_UNAVAILABLE') return answer;
          showRefusal(answer ?? { code: 'BRIDGE_UNAVAILABLE' });
        } catch (error) {
          const code = error?.code ?? 'BRIDGE_UNAVAILABLE';
          if (code === 'BRIDGE_UNAVAILABLE') return { code };
          showRefusal({ code, evidence: error?.evidence });
        }
      }, pipeline: pipeline(), projected, finished(pathFailure) {
        walk = null;
        pathRead.pathRefusal = pathFailure;
        drawScope();
        canvas.ground();
        started?.();
      } });
      if (screen[0] !== walk.root) { set([walk.root], null); walk.root.focus(); }
      empty = null;
      walk.project(revision, harnesses);
      return;
    }
    walk = null;
    canvas.holdHome(false);
    if (!editable) sheet?.close();
    else sheet?.project(harnesses);
    const state = code ?? (none && !canGuide ? 'empty without guide' : none);
    if (state === empty) return;
    empty = state;
    if (code) set([element('p', reasonText(code), 'said')], codeText(code));
    else if (none) set([element('p', reasonText('CANVAS_EMPTY'), 'said'), ...(canGuide ? [guideButton()] : [])], 'CANVAS_EMPTY');
    else set([], null);
  }
  function leaveSession() {
    pathRead = {};
    canvas.ground();
    projection = empty = null;
  }
  return {
    pipelines, guide,
    closeSettings: () => sheet?.close(),
    settings() {
      const refusal = readOnly();
      if (refusal) { showRefusal(refusal); return; }
      if (walk?.root.isConnected) { walk.root.focus(); return; }
      if (!projection || sheet) return;
      lift();
      sheet = openSettings(canvas, projection.harnesses, connect, () => { sheet = null; }, pathRead);
    },
    clear() { leaveSession(); set([], null); },
    refuse(refused, evidence) {
      leaveSession();
      const said = codeText(refused), parts = [element('p', reasonText(refused), 'said')];
      for (const line of evidenceCause(evidence).split('\n')) if (line.trim()) parts.push(element('p', line, 'said'));
      set([...parts, ...next(said)], said);
    },
    scope(none, revision, harnesses, code) {
      if (projection && projection.harnesses.sessions !== harnesses.sessions) leaveSession();
      projection = { none, revision, harnesses, code };
      drawScope();
    },
  };
}
