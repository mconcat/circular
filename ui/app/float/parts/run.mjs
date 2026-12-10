import { joinCell } from '../../renderer/join-cell.mjs';
import { runWords } from '../../renderer/record-words.mjs';
import { pauseLabel, forcePauseLabel, reasonText, codeText } from '../../renderer/reasons.mjs';
import { rejoinWords } from '../../renderer/attachment.mjs';
import { markReason } from '../faces/_kit.mjs';
import { pathHead, depthWord } from './path.mjs';
import { holder } from '../hold.mjs';
import { shellAnswerCode } from '../harnesses.mjs';

const HANDS = {
  running: [['pause', false], ['forcePause', true]],
  paused: [['resume', false], ['forcePause', true]],
  forced: [['resume', false]],
  other: [],
};
const ACTS = { pause: author => author.pause(false), forcePause: author => author.pause(true), resume: author => author.resume() };

export default function install(canvas, recentCode) {
  const { signal } = canvas;
  const recent = recentCode && { code: recentCode, text: reasonText(recentCode) };
  const reasonOf = (element, code) => {
    if (code == null) delete element.dataset.reason;
    else element.dataset.reason = code;
  };
  const { hand: button, letGo } = holder(canvas);
  signal.addEventListener('abort', letGo, { once: true });
  const hand = (name, held) => button(runWords[name], async () => {
    const author = canvas.use('author');
    if (!author) return;
    canvas.use('hands')?.say(await ACTS[name](author), 'fixed');
  }, { held });
  const line = (className, ...children) => {
    const element = canvas.el('div', className);
    element.append(...children);
    return element;
  };
  let taken = null;
  const take = element => {
    if (taken === element) return;
    taken = element;
    for (const type of ['pointerdown', 'dblclick']) element.addEventListener(type, event => event.stopPropagation(), { signal });
  };
  const drawn = joinCell(null);
  function ground(element, said, value) {
    take(element);
    if (!value) {
      drawn.join(null);
      letGo();
      const pipelines = canvas.use('pipelines');
      if (pipelines?.available) {
        element.className = 'float-observation run';
        element.hidden = false;
        reasonOf(element, said?.code);
        const path = pathHead(canvas, [pipelines.step()]);
        element.replaceChildren(line('l', path, ...(said ? [canvas.el('span', '', said.whole ?? said.text)] : [])));
        return;
      }
      element.className = 'float-observation';
      element.hidden = !said;
      element.textContent = said?.whole ?? said?.text ?? '';
      reasonOf(element, said?.code);
      return;
    }
    const { interrupted, ended, refused, back, path } = value;
    const pipelines = canvas.use('pipelines'), retirement = !canvas.use('journal')?.historical && pipelines?.retirement;
    const state = retirement ? 'other' : value.state, word = retirement ? retirement.word : value.word;
    if (!drawn.join([state, word, interrupted, ended, refused, back, path, pipelines?.attentionText]) && !element.hidden) return;
    letGo();
    element.className = 'float-observation run';
    element.hidden = false;
    reasonOf(element, ended?.code);
    const lines = [];
    if (ended) {
      const head = canvas.el('b', '', ended.text);
      head.dataset.reason = ended.code;
      const facts = [pathHead(canvas, path.map(({ code, ...step }) => step)), head, canvas.el('span', '', ended.seen)];
      if (retirement) facts.push(canvas.el('span', 'st', retirement.word));
      else if (ended.pause) facts.push(canvas.el('span', 'st', ended.pause.force ? forcePauseLabel : pauseLabel));
      lines.push(line('l', ...facts));
    } else {
      for (const why of recent ? [...refused, recent] : refused) {
        const row = line('l x', `× ${why.text}`);
        markReason(row, why);
        lines.push(row);
      }
      const facts = [pathHead(canvas, path), ...depthWord(canvas, path), canvas.el('span', state === 'paused' || state === 'forced' ? 'st' : '', word)];
      if (state === 'forced' && interrupted) facts.push(canvas.el('span', '', runWords.interrupted(interrupted)));
      const hands = HANDS[state] ?? HANDS.other;
      if (hands.length) facts.push(line('hands', ...hands.map(([name, held]) => hand(name, held))));
      lines.push(line('l', ...facts));
      if (back) {
        const again = line('l r', canvas.el('b', '', back.restarted ? rejoinWords.restarted : rejoinWords.reattached), canvas.el('span', '', back.at));
        again.dataset.reason = back.code;
        again.title = back.title;
        lines.push(again);
      }
    }
    element.replaceChildren(...lines);
  }
  const withPath = value => {
    const refusal = value && !value.ended && canvas.use('ground-line')?.pathRefusal;
    if (!refusal) return value;
    const reason = shellAnswerCode(refusal), code = codeText(reason);
    return value.refused.some(row => row.code === code) ? value
      : { ...value, refused: [...value.refused, { code, text: reasonText(reason) }] };
  };
  canvas.part('run', { ground: (element, said, value) => ground(element, said, withPath(value)) });
}
