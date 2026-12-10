import { faceWords, runWords } from '../../renderer/record-words.mjs';

export function pathHead(canvas, steps) {
  const head = canvas.el('span', 'path');
  const alert = canvas.use('pipelines')?.attention();
  if (alert) head.append(alert);
  steps.forEach((step, at) => {
    if (at) head.append(canvas.el('i', 'psep', '›'));
    const here = at === steps.length - 1;
    const element = canvas.el(here ? 'b' : 'button', `pseg${at === 0 ? ' pipe' : ''}${here ? ' here' : ''}${step.unnamed ? ' unnamed' : ''}`);
    if (step.name) element.append(step.name);
    for (const mono of [step.hex, step.code, step.key]) if (mono != null && mono !== '') element.append(element.childNodes.length ? ' ' : '', canvas.el('code', '', mono));
    if (step.code) element.dataset.reason = step.code;
    if (step.prototype) element.append(' ', canvas.el('i', 'psub', faceWords.prototypeStep));
    if (!here) {
      element.type = 'button';
      element.addEventListener('pointerdown', event => event.stopPropagation());
      element.addEventListener('dblclick', event => event.stopPropagation());
      element.addEventListener('click', event => {
        event.stopPropagation();
        canvas.use('fly')?.exit(step.address);
      });
    }
    head.append(element);
    if (at === 0) {
      const chooser = canvas.use('pipelines');
      if (chooser) head.append(chooser.toggleButton());
    }
  });
  return head;
}

export const depthWord = (canvas, steps) => steps.length > 1 ? [canvas.el('i', 'psep', '·'), canvas.el('span', 'ppre', runWords.pipeline)] : [];
