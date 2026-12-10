import { form } from '../form.mjs';
import { configDeclared } from '../../renderer/catalog.mjs';
import { configFieldList } from '../../renderer/config-fields.mjs';
import { reasonText, codeText, readFailureCode } from '../../renderer/reasons.mjs';
import { views } from '../../renderer/views.mjs';

export function windowEditor(canvas, n, relayout) {
  const el = canvas.el('section', 'window-editor'), tools = canvas.el('div', 'edit-tools');
  const body = canvas.el('div', 'edit-body'), error = canvas.el('p', 'edit-error');
  error.setAttribute('role', 'status');
  el.append(tools, body, error);
  const buttons = new Map();
  let active = null, draft = null, pending = false, select = null, flags = [], disposed = false;
  const author = () => canvas.use('author');
  const configEntry = () => n.actor.viewContext?.configEntry?.(n.node);
  function report(refusal) {
    error.textContent = '';
    delete error.dataset.reason;
    if (refusal) {
      const code = codeText(refusal.code);
      error.dataset.reason = code;
      error.textContent = [refusal.message || reasonText(refusal.code), code].join(' · ');
    }
    relayout();
  }
  async function send(action) {
    if (pending) return;
    pending = true;
    draft?.wait(true);
    refresh();
    const hand = author();
    let answer;
    try { answer = hand ? await action(hand) : { refusal: { code: 'EDIT_UNAVAILABLE' } }; }
    catch (cause) { answer = { refusal: { code: readFailureCode(cause), message: cause.message } }; }
    if (canvas.signal.aborted || author() !== hand) return;
    if (disposed) {
      if (answer?.refusal || answer?.said) canvas.use('hands')?.say(answer, 'fixed');
      return;
    }
    pending = false;
    draft?.wait(false);
    if (answer?.refusal) {
      if (draft) draft.refuse(answer.refusal);
      else report(answer.refusal);
    } else if (draft) open(null);
    if (answer?.said) canvas.use('hands')?.say(answer, 'fixed');
    refresh();
  }

  function configure() {
    const { declaration, type, registration } = n.node, entry = configEntry();
    const fields = configFieldList(declaration.config, configDeclared(registration?.config_schema), entry,
      n.actor.viewContext?.configCode, declaration.configRefs);
    if (fields.code || !fields.fields.length) {
      report({ code: fields.code ?? 'CONFIG_SLOTS_UNDECLARED' });
      return;
    }
    draft = form(el.ownerDocument, { entry, start: declaration.config, references: declaration.configRefs, name: n.name, kind: type,
      action: 'Apply', editing: true, relayout });
    body.append(draft.el);
    draft.on('cancel', () => { if (!pending) { open(null); buttons.get('Configure').focus(); } });
    draft.on('submit', () => {
      const value = draft.config();
      if (value.refusal) draft.refuse(value.refusal);
      else void send(hand => hand.configure(n.node.id, declaration, value.config, value.references));
    });
  }

  function open(tool) {
    draft?.destroy();
    draft = select = null;
    flags = [];
    active = tool;
    body.replaceChildren();
    report(null);
    for (const [name, button] of buttons) button.setAttribute('aria-expanded', String(name === active));
    if (tool === 'Configure') configure();
    if (tool === 'View') {
      select = canvas.el('select');
      select.setAttribute('aria-label', 'Actor content view');
      select.addEventListener('change', () => { const kind = select.value; void send(hand => hand.setView(n.node.id, kind)); });
      body.append(select);
    }
    if (tool === 'Flags') {
      for (const [flag, label] of [['pause', 'Pause actor'], ['mute', 'Mute'], ['bypass', 'Bypass']]) {
        const button = canvas.el('button', '', label);
        button.type = 'button';
        button.dataset.flag = flag;
        button.addEventListener('click', () => void send(hand => hand.toggleFlag(n.node.id, flag)));
        flags.push(button);
        body.append(button);
      }
    }
    refresh();
    relayout();
  }

  const canConfigure = () => n.node.registration === undefined
    || configDeclared(n.node.registration.config_schema)
    || Boolean(n.node.declaration?.configRefs?.length);
  function refresh() {
    const configureBtn = buttons.get('Configure');
    if (configureBtn) configureBtn.hidden = !canConfigure();
    for (const button of buttons.values()) button.disabled = pending;
    if (select) {
      const node = n.node, kind = node.viewKind.kind;
      const choices = views.choices(node.type, configEntry()?.slots?.map(slot => slot.key), kind, node)
        .filter(choice => choice === kind || Boolean(views.of(choice)?.floating));
      if (select.options.length !== choices.length || choices.some((choice, i) => select.options[i].value !== choice))
        select.replaceChildren(...choices.map(choice => { const option = canvas.el('option', '', choice); option.value = choice; return option; }));
      select.value = kind;
      select.disabled = pending;
    }
    for (const button of flags) {
      button.disabled = pending;
      button.setAttribute('aria-pressed', String(!!n.node.declaration.flags?.[button.dataset.flag]));
    }
  }
  for (const name of ['Configure', 'View', 'Flags']) {
    const button = canvas.el('button', '', name);
    button.type = 'button';
    button.setAttribute('aria-expanded', 'false');
    button.addEventListener('click', () => open(active === name ? null : name));
    tools.append(button);
    buttons.set(name, button);
  }
  refresh();
  return { el, refresh, openTool: open, canConfigure, isOpen: () => active !== null, destroy() { disposed = true; draft?.destroy(); el.remove(); } };
}
