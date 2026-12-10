import { configPath, configFieldList, readConfigForm, rawForm, changeStructure, structureOp, anyKinds, belowPath, leafName, noEditor, followStarts, touchedStarts, givenAt, retainedConfigRefs } from '../renderer/config-fields.mjs';
import { DURATION_UNITS, durationShown, durationMs, durationUnitName } from '../renderer/view-registry.mjs';
import { insertControl, removeControl, kindControl, typeFieldNames, policyName, kindWords } from '../renderer/config-form.mjs';
import { addressPath } from '../renderer/scene.mjs';
import { baseText } from '../renderer/record-words.mjs';
import { refusalAt } from '../renderer/write-path.mjs';
import { reasonText, refusalCode, codeText } from '../renderer/reasons.mjs';

const WORDS = Object.freeze({
  optional: n => `${n} optional`,
  more: n => `${n} more`,
});
let forms = 0;
const made = new WeakMap();
export const formOf = el => made.get(el);
const UNITS = DURATION_UNITS.map(([unit]) => unit);
const durationParts = text => {
  const typed = String(text).trim(), unit = [...UNITS].sort((a, b) => b.length - a.length).find(u => typed.endsWith(u));
  return unit ? { text: typed.slice(0, -unit.length).trim(), unit } : { text: typed, unit: 'ms' };
};
const durationPrint = text => {
  const { text: number, unit } = durationParts(text), ms = number === '' ? null : durationMs(number, unit);
  return ms === null || !/^\d+$/.test(ms) ? UNITS.join(' · ') : `= ${Number(ms).toLocaleString('en-US')} ms`;
};
const esc = text => String(text ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const shownValue = value => typeof value === 'bigint' ? String(value) : value?.value !== undefined && typeof value.value === 'bigint' ? String(value.value)
  : value === undefined || value === null ? '' : typeof value === 'object' ? (Array.isArray(value) ? '[ ]' : '{ }') : String(value);
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const scalarChoice = kind => kind !== 'object' && kind !== 'list';
const without = (value, key) => { const next = { ...value }; delete next[key]; return next; };

export function form(doc, { entry, start, name, kind, action, relayout, editing = false, references = [] }) {
  const win = doc.defaultView;
  const el = doc.createElement('div');
  el.className = 'float-form ins';
  el.tabIndex = -1;
  const coarse = () => doc.documentElement.classList.contains('hp-coarse');
  let typing = false;
  const single = doc.createElement('input'), multiline = doc.createElement('textarea');
  let input = single;
  for (const control of [single, multiline]) {
    control.spellcheck = false;
    control.autocomplete = 'off';
    control.addEventListener('blur', () => { if (coarse()) typing = false; });
  }
  const priorRefs = references;
  let config = start ?? {}, fields = [], rows = [];
  let typed = {};
  const by = {}, kinds = {}, added = new Set(), rank = new Map(), listeners = { change: [], submit: [], cancel: [] };
  let focus = null, sel = 0, refusal = null, waiting = false, away = false, gone = false, asked = null;
  const uid = `fm${++forms}`, wide = new Set();
  let missing = [], revision = 0;
  let followsNot = [];
  const hand = row => { by[row.id] = row.field; followsNot = touchedStarts(entry, { name: row.id }, followsNot); };
  const emit = (event, ...args) => { for (const fn of listeners[event]) fn(...args); };
  const samePlace = (place, path) => place.length === path.length && place.every(([, key], i) => String(key) === String(path[i]));
  const slotAt = path => entry?.slots?.find(slot => samePlace(slot.path, path));
  const order = path => {
    for (let n = path?.length ?? 0; n > 0; n--) {
      const i = entry?.slots?.findIndex(slot => samePlace(slot.path, path.slice(0, n))) ?? -1;
      if (i >= 0) return i;
    }
    return Infinity;
  };
  const open = row => row.path && missing.some(place => samePlace(place, row.path));
  const grantRaw = () => Object.fromEntries(fields.filter(f => f.kind === 'grants').flatMap(f => f.policies.filter(p => p.granted).map(p => [p.grant, 'granted'])));

  function leafLine(path, row, base) {
    const id = row.name ?? leafName(path), slot = slotAt(path);
    const options = row.options ?? (row.kind === 'boolean' ? ['true', 'false'] : undefined);
    return { id, label: slot?.label ?? row.label ?? path.join('.'), description: slot?.description ?? row.description, path, required: !!row.required, top: path.length === 1 ? path[0] : undefined, ...base,
      ...(options ? { kind: 'pick', options, boolean: row.kind === 'boolean' } : { kind: 'text', duration: !!row.duration, reads: slot?.snippet?.inlets }) };
  }
  function build() {
    fields = configFieldList(config, true, entry, undefined, references).fields;
    const out = [], fold = [];
    for (const f of fields) {
      const value = config[f.key], top = { id: f.key, label: f.label ?? f.key, description: f.description, path: [f.key], required: f.required, top: f.key };
      const push = row => out.push({ ...row, field: f.key });
      if (f.kind === 'grants') {
        for (const policy of f.policies) {
          if (!policy.granted) { fold.push({ id: policy.grant, label: policy.name, grant: policy }); continue; }
          if (editing) push({ id: `remove:${policy.grant}`, label: policyName(policy), path: [f.key, policy.name],
            kind: 'pick', options: [`Remove ${policyName(policy)}`], revoke: policy.grant });
          for (const i of policy.inputs) {
            const line = { id: i.name, label: policyName(policy, i), description: i.description, path: [f.key, policy.name, i.key], required: !!i.required, grant: policy.grant, value: i.value };
            if (i.options) push({ ...line, kind: 'pick', options: i.options, value: i.value === '' ? null : i.value });
            else if (!i.kind) push({ ...line, kind: 'unfit' });
            else push({ ...line, kind: 'text', lines: i.kind === 'lines', duration: !!i.duration, value: i.value });
          }
        }
        continue;
      }
      const hasReference = references.some(ref => ref.slot[0] === f.key);
      const shown = missing.some(place => place[0][1] === f.key) || (editing && (value !== undefined || hasReference)) || f.required || added.has(f.key) || (Object.hasOwn(by, f.key) && value !== undefined) || (f.presence && f.enabled);
      if (!shown) { fold.push({ id: f.key, label: f.label ?? f.key, description: f.description, field: f }); continue; }
      const actionLine = (base, control, id) => push({ ...base, id, kind: 'pick', options: [control.label], control });
      const kindLine = (base, member) => {
        const control = kindControl({ ...member, label: base.label });
        const hasValue = member.held !== undefined;
        push({ ...base, id: hasValue ? `kind:${member.retype}` : base.id, label: hasValue ? control.label : base.label,
          kind: 'pick', options: anyKinds, any: true, control, value: member.held });
      };
      if (editing && !f.required && (f.kind === 'structured' && value !== undefined || hasReference))
        push({ ...top, id: `remove:${leafName([f.key])}`, kind: 'pick', options: [`Remove ${top.label}`], removeField: true });
      if (f.kind === 'structured') {
        if (f.retype) kindLine(top, f);
        if (f.presence) push({ ...top, id: f.presence, kind: 'shown', text: '{ }' });
        if (f.presence && !f.enabled) continue;
        const parents = [[f.key]];
        for (const row of f.rows) {
          const parent = parents[row.depth];
          const at = row.name ?? row.remove ?? row.retype;
          const path = at ? JSON.parse(at) : row.target && row.key === undefined ? parent : [...parent, row.key ?? row.label];
          const id = leafName(path), label = slotAt(path)?.label ?? path.join('.');
          const child = { id, label, description: row.description, path, required: !!row.required, top: path.length === 1 ? f.key : undefined };
          if (row.row === 'insert') {
            const control = insertControl(row);
            if (row.kind || row.options) push(leafLine(path, { ...row, name: id }, { value: null, insert: control }));
            else if (row.retype) kindLine({ ...child, insert: control }, row);
            else {
              if (row.keyName) push({ id: row.keyName, label: control.keyLabel, path, kind: 'text', keyInput: true });
              actionLine(child, control, `insert:${id}`);
            }
            continue;
          }
          if (row.row === 'group') parents[row.depth + 1] = path;
          if (row.retype) kindLine(child, row);
          if (row.row === 'leaf') push(leafLine(path, row, { value: row.value, member: true }));
          if (row.row === 'fixed') push({ ...child, kind: 'unfit' });
          if (row.remove) actionLine(child, removeControl(row), `remove:${row.remove}`);
        }
        continue;
      }
      if (f.kind === 'type-fields') {
        for (const [i, row] of f.rows.entries()) {
          const names = typeFieldNames(i);
          push({ id: row.nameInput, path: JSON.parse(row.nameInput), label: names.name, kind: 'text', value: row.name, draftOnly: true });
          push({ id: row.typeInput, path: JSON.parse(row.typeInput), label: names.type, kind: 'pick', options: f.options, optionText: baseText, value: row.base, draftOnly: true });
          actionLine({ label: top.label, path: JSON.parse(row.remove) }, removeControl({ ...row, label: names.label }), `remove:${row.remove}`);
        }
        actionLine(top, insertControl({ target: f.insert, label: 'field' }), `insert:${f.insert}`);
        continue;
      }
      if (f.retype && !kinds[f.key]) kindLine(top, f);
      if (f.kind === 'fixed' && !kinds[f.key]) {
        if (!f.retype) push({ ...top, kind: 'unfit' });
        continue;
      }
      const anyKind = kinds[f.key] ?? f.held;
      const baseStream = f.kind === 'base-stream';
      const held = f.options || f.kind === 'boolean' ? (value === undefined ? null : String(value)) : shownValue(value);
      push(leafLine([f.key], { ...f, kind: anyKind ?? f.kind, name: f.key }, { value: baseStream ? f.base : held,
        optionText: baseStream ? baseText : String, anyKind, member: f.held !== undefined }));
    }
    for (const { slot, from } of retainedConfigRefs(priorRefs, start, config, references)) {
      const id = leafName(slot);
      out.push({ id: `ref:${id}`, path: slot, label: `${slot.join('.')} reference`, kind: 'shown',
        text: `${addressPath(from.actor)}.${from.port}` });
    }
    const fresh = out.filter(line => !rank.has(line.id))
      .sort((a, b) => (open(a) ? 0 : 1) - (open(b) ? 0 : 1) || order(a.path) - order(b.path));
    for (const line of fresh) rank.set(line.id, rank.size);
    out.sort((a, b) => rank.get(a.id) - rank.get(b.id));
    if (fold.length) out.push({ id: '', kind: 'fold', options: fold });
    rows = out;
    if (!rows.some(line => line.id === focus)) focus = (rows.find(line => open(line)) ?? rows[0])?.id ?? null;
  }
  const line = id => rows.find(row => row.id === id);
  const current = () => line(focus) ?? rows[0];
  function controls(row, text) {
    const raw = row.grant ? { [row.grant]: 'granted' } : {};
    if (row.duration) { const parts = durationParts(text); raw[row.id] = parts.text; raw[durationUnitName(row.id)] = parts.unit; }
    else raw[row.id] = text;
    return raw;
  }
  function rawOf() {
    const raw = {};
    for (const [id, text] of Object.entries(typed)) { const row = line(id); if (row) Object.assign(raw, controls(row, text)); }
    return { ...grantRaw(), ...raw };
  }
  const draft = () => ({ config, raw: typed });
  function edit(draft, op) {
    const shaped = draft.config === config ? fields : configFieldList(draft.config, true, entry, undefined, references).fields;
    return changeStructure(draft.config, draft.raw, shaped, op);
  }
  function operation(control, value) {
    return structureOp({ dataset: control.dataset, value }, rawForm(typed));
  }
  function apply(next) {
    config = next.config;
    typed = next.raw;
  }
  function read(row, text) {
    let next = draft();
    if (row.insert) next = edit(next, operation(row.insert));
    if (kinds[row.id]) next = edit(next, { retype: leafName(row.path), kind: kinds[row.id] });
    const shaped = next.config === config ? fields : configFieldList(next.config, true, entry, undefined, references).fields;
    return { ...next, config: readConfigForm(next.config, rawForm(controls(row, text)), shaped.filter(f => f.key === row.field)) };
  }
  function reading(make, row) {
    try { return make(); }
    catch (error) {
      if (error?.code === undefined) throw error;
      const name = row?.id ?? (Object.hasOwn(error, 'name') ? error.name : undefined);
      return { refusal: { code: error.code, message: error.message, at: error.at, name, local: true } };
    }
  }
  function commitText(review = true) {
    const row = current();
    if (!row || row.kind !== 'text' || typed[row.id] === undefined) return true;
    if (row.keyInput) return true;
    if (row.draftOnly) { hand(row); changed(review); return true; }
    const text = typed[row.id], empty = String(text) === '';
    const out = empty && row.top !== undefined && !(row.required && givenAt(entry, config, row.path) !== undefined);
    const next = out ? { ...draft(), config: without(config, row.top) }
      : empty && (row.insert !== undefined || row.required && !row.grant) ? draft() : reading(() => read(row, text), row);
    if (next.refusal) { refusal = next.refusal; return false; }
    if (out) discardRows(row.path);
    apply(next);
    delete kinds[row.id];
    delete typed[row.id];
    if (out || (empty && row.grant)) delete by[row.id];
    if (!empty) {
      hand(row);
      if (refusal?.name === row.id) refusal = null;
    }
    changed(review);
    return true;
  }
  function choose(row, value, review = true) {
    if (row.removeField) return remove(row);
    if (row.revoke) {
      config = readConfigForm(config, rawForm({ [row.revoke]: '' }), fields.filter(f => f.key === row.field));
      discardRows(row.path);
    } else if (row.control) {
      if (row.any && row.top !== undefined && row.value === undefined && config[row.top] == null && scalarChoice(value)) {
        kinds[row.id] = value;
      } else {
        const next = reading(() => {
          const base = row.insert ? edit(draft(), operation(row.insert)) : draft();
          return edit(base, operation(row.control, value));
        }, row);
        if (next.refusal) { refusal = next.refusal; return false; }
        if (row.control.dataset.configRemove !== undefined) discardRows(row.path);
        apply(next);
        delete kinds[row.field];
      }
      if (row.any && value !== 'object') references = references.filter(ref => !belowPath(ref.slot, row.path));
    } else if (row.draftOnly) {
      typed[row.id] = value;
    } else {
      const next = reading(() => read(row, String(value)), row);
      if (next.refusal) { refusal = next.refusal; return false; }
      apply(next);
      delete typed[row.id];
      delete kinds[row.id];
    }
    hand(row);
    if (refusal?.name === row.id || row.control) refusal = null;
    changed(review);
    return true;
  }
  function add(option) {
    if (option.grant) {
      config = readConfigForm(config, rawForm({ ...grantRaw(), [option.grant.grant]: 'granted' }), fields.filter(f => f.kind === 'grants'));
    } else {
      const f = option.field;
      added.add(f.key);
      const own = f.presence ?? f.key;
      if (!rank.has(own)) rank.set(own, rank.size);
      if (f.presence) apply(edit(draft(), { insert: f.presence }));
    }
    changed();
    for (const id of Object.keys(typed)) if (!line(id)) delete typed[id];
    const key = option.grant ? undefined : option.field.key;
    return option.grant ? rows.find(row => row.grant === option.grant.grant)
      : rows.find(row => row.field === key && open(row)) ?? rows.find(row => row.field === key);
  }
  function discardRows(path) {
    const under = target => target && path.every((key, i) => target[i] === key);
    references = references.filter(ref => !under(ref.slot));
    for (const row of rows.filter(row => under(row.path))) {
      delete kinds[row.id];
      delete by[row.id];
      delete typed[row.id];
      if (refusal?.name === row.id) refusal = null;
    }
  }
  function remove(row) {
    const f = fields.find(field => field.key === row.top);
    if (!f || f.required || (!editing && !added.has(f.key))) return false;
    discardRows([f.key]);
    added.delete(f.key);
    if (f.presence) apply(edit(draft(), { remove: f.presence }));
    else { const next = { ...config }; delete next[f.key]; config = next; }
    changed();
    return true;
  }
  function changed(review = true) {
    revision++;
    if (!editing) config = followStarts(entry, config, followsNot);
    build();
    emit('change', review);
  }

  const ready = () => !refusal && !waiting && missing.length === 0;
  const touched = () => Object.keys(by).length > 0 || Object.values(typed).some(text => String(text) !== '') || added.size > 0
    || Object.keys(kinds).length > 0;

  const tone = row => Object.hasOwn(by, row.id) ? 'hn' : 'st';
  const listOf = row => row.any ? row.options.map(k => kindWords[k] ?? k) : row.kind === 'pick' ? row.options.map(row.optionText ?? String)
    : row.kind === 'fold' ? row.options.map(option => option.label) : null;
  const opId = (row, i) => `${uid}-${rows.indexOf(row)}-${i}`;
  const op = (row, i, pointed, data, chosen, text) =>
    `<span class="fm-op${chosen ? ` on ${tone(row)}` : ''}${pointed ? ' at' : ''}" id="${opId(row, i)}" role="option" aria-selected="${chosen}" ${data}>${esc(text)}</span>`;
  function valueHTML(row, cu) {
    const more = `<span class="fm-more" role="button" aria-expanded="false" hidden></span>`;
    if (row.kind === 'fold') {
      if (!cu) return `<span class="fm-pr fm-ph">${esc(WORDS.optional(row.options.length))}</span>`;
      return row.options.map((option, i) => op(row, i, sel === i,
        `data-o="${i}"${option.description ? ` title="${esc(option.description)}"` : ''}`, false, option.label)).join('') + more;
    }
    if (row.kind === 'unfit') return `<span class="fm-pr fm-ph" data-reason="${noEditor}">${esc(reasonText(noEditor))}</span>`;
    if (row.kind === 'shown') return `<span class="fm-tx ${tone(row)}"><span>${esc(row.text)}</span></span>`;
    if (row.any) {
      if (!cu) return esc(kindWords[row.value] ?? '');
      return row.options.map((k, i) => op(row, i, sel === i, `data-k="${esc(k)}"`, row.value === k, kindWords[k] ?? k)).join('') + more;
    }
    if (row.kind === 'pick') {
      const chosen = typed[row.id] ?? row.value;
      return row.options.map((c, i) => op(row, i, cu && sel === i,
        `data-v="${esc(c)}"`, String(chosen) === String(c), row.optionText ? row.optionText(c) : c)).join('') + more;
    }
    const kindWord = row.anyKind ? `<span class="fm-ak">${esc(kindWords[row.anyKind] ?? row.anyKind)}</span>` : '';
    return cu ? kindWord : `${kindWord}<span class="fm-tx ${textTone(row)}"><span>${esc(textOf(row))}</span></span>`;
  }
  const textTone = row => typed[row.id] !== undefined ? 'hn' : tone(row);
  const textOf = row => typed[row.id] ?? (row.duration ? durationText(row.value) : row.value ?? '');
  const durationText = value => { if (value === '' || value == null) return ''; const shown = durationShown(value); return `${shown.text}${shown.unit}`; };
  const goHTML = () => `<span class="fm-go" role="button" aria-label="${esc(action)}"><kbd aria-hidden="true">⏎</kbd>${esc(action)}</span>`;
  el.innerHTML = '<svg class="fm-tab" aria-hidden="true"><line x1=".5" y1="0" x2=".5" y2="100%"/></svg><div class="fm-pl"></div>';
  const plate = el.lastElementChild;

  function render() {
    if (gone) return;
    build();
    const row0 = current(), local = refusal?.name !== undefined ? line(refusal.name) : undefined;
    const note = kind && kind !== name ? `<i>${esc(kind)}</i>` : '';
    plate.innerHTML = `<b>${esc(name)}</b>${note}${ready() ? goHTML() : ''}`;

    const previous = el.querySelector('.fm-row.cu');
    const kept = previous && previous.dataset.id === row0?.id ? previous : null;
    for (let child = plate.nextElementSibling; child;) {
      const next = child.nextElementSibling;
      if (child !== kept) child.remove();
      child = next;
    }
    let after = plate, end = false;
    if (refusal && !local) { plate.insertAdjacentHTML('afterend', refusalHTML(refusal.at)); after = plate.nextElementSibling; }
    for (const [i, row] of rows.entries()) {
      const cu = row === row0, fold = row.kind === 'fold', rf = !fold && row === local, miss = open(row);
      const element = cu && kept ? kept : doc.createElement('div');
      if (element !== kept) {
        element.innerHTML = '<span class="fm-dt"></span><span class="fm-lb"></span><span class="fm-vl"></span>';
        after.after(element);
      }
      after = element;
      element.className = `fm-row${fold ? ' fold' : ''}${cu ? ' cu' : ''}${rf ? ' rf' : ''}${fold || row.required ? '' : ' opt'}`;
      element.dataset.id = row.id;
      element.toggleAttribute('data-missing', !!miss);
      const [dot, label, cell] = element.children;
      dot.innerHTML = miss ? '<u></u>' : '';
      label.id = `${uid}-l-${i}`;
      if (row.description) label.title = row.description; else label.removeAttribute('title');
      if (fold) label.innerHTML = cu ? `<span class="fm-pr fm-ph">${esc(WORDS.optional(row.options.length))}</span>` : '';
      else label.textContent = row.label;
      const values = valueHTML(row, cu), choices = fold ? cu : !!listOf(row);
      cell.className = `fm-vl${choices ? ' ch' : ''}${wide.has(row.id) ? ' wide' : ''}`;
      for (const attr of ['role', 'id', 'aria-label', 'aria-labelledby']) cell.removeAttribute(attr);
      if (choices && values) {
        cell.setAttribute('role', 'listbox');
        cell.id = `${uid}-v-${i}`;
        if (fold) cell.setAttribute('aria-label', WORDS.optional(row.options.length));
        else cell.setAttribute('aria-labelledby', label.id);
      }
      const text = row.kind === 'text';
      const hint = text && (row.reads?.length ? row.reads.join(', ') : row.duration && cu ? durationPrint(textOf(row)) : '');
      const tail = hint ? `<span class="fm-pr">${esc(hint)}</span>` : '';
      if (cu) {
        const control = row.lines ? multiline : single;
        if (input !== control) { input.remove(); input = control; input.readOnly = waiting === true; }
        if (row.lines) {
          multiline.rows = Math.max(2, String(textOf(row)).split('\n').length);
          multiline.title = 'One value per line. Shift+Enter adds a line.';
        }
        const sameCell = input.parentNode === cell;
        for (const child of [...cell.children]) if (child !== input) child.remove();
        if (!sameCell) cell.append(input);
        input.insertAdjacentHTML('beforebegin', values);
        input.insertAdjacentHTML('afterend', tail);
        if (text) {
          end = !sameCell || input.classList.contains('key');
          single.inputMode = '';
          input.className = `fm-in ${textTone(row)}`;
          const value = textOf(row);
          if (input.value !== value) input.value = value;
        } else {
          single.inputMode = 'none';
          if (!sameCell || !input.classList.contains('key')) input.value = '';
          input.className = 'fm-in key';
        }
      } else cell.innerHTML = values + tail;
      if (rf) { element.insertAdjacentHTML('afterend', refusalHTML()); after = element.nextElementSibling; }
    }
    el.style.width = '';
    el.classList.toggle('away', away);
    el.style.setProperty('--fm-lbw', `${Math.max(10, ...rows.filter(row => row.kind !== 'fold').map(row => row.label.length))}ch`);
    if (refusal) el.dataset.reason = codeText(refusal.code);
    else delete el.dataset.reason;
    const cell = input.parentElement;
    if (row0 && cell) {
      const at = rows.indexOf(row0), list = cell.getAttribute('role') === 'listbox';
      input.setAttribute('aria-labelledby', `${uid}-l-${at}`);
      if (list) {
        input.setAttribute('role', 'combobox');
        input.setAttribute('aria-controls', `${uid}-v-${at}`);
        input.setAttribute('aria-expanded', 'true');
        const pointed = cell.querySelector('.fm-op.at');
        if (pointed) input.setAttribute('aria-activedescendant', pointed.id); else input.removeAttribute('aria-activedescendant');
      } else for (const name of ['role', 'aria-controls', 'aria-expanded', 'aria-activedescendant']) input.removeAttribute(name);
      const target = coarse() && (!typing || row0.kind !== 'text') ? el : input;
      if (doc.activeElement !== target && !away) {
        if (el.isConnected) target.focus({ preventScroll: true });
        else win.setTimeout(() => { if (!gone && !away) target.focus({ preventScroll: true }); }, 0);
      }
    }
    if (el.isConnected) fit(end);
    else win.setTimeout(() => { if (!gone) fit(end); }, 0);
  }
  function refusalHTML(unmatchedAt) {
    const why = refusal.message || reasonText(refusalCode(refusal));
    const message = editing ? `${why} · ${codeText(refusal.code)}` : why;
    let attributes = '';
    if (unmatchedAt != null) {
      const place = esc(refusalAt(unmatchedAt));
      attributes = ` title="${place}" data-at="${place}"`;
    }
    return `<div class="fm-rj" data-reason="${esc(codeText(refusal.code))}"${attributes}><span class="fm-x">×</span><span>${esc(message)}</span></div>`;
  }
  function fit(end) {
    let fixed = false;
    for (const vl of el.querySelectorAll('.fm-vl.ch')) {
      const ops = [...vl.querySelectorAll('.fm-op')], more = vl.querySelector('.fm-more');
      if (!more || ops.length < 2 || vl.classList.contains('wide') || vl.scrollWidth <= vl.clientWidth + .5) continue;
      if (!fixed) { el.style.width = `${el.offsetWidth}px`; fixed = true; }
      const room = vl.clientWidth, gap = parseFloat(win.getComputedStyle(vl).columnGap) || 9;
      more.hidden = false;
      more.textContent = `+${ops.length}`;
      const mw = more.offsetWidth, ws = ops.map(op => op.offsetWidth), keep = new Set();
      ops.forEach((op, i) => { if (op.classList.contains('on') || op.classList.contains('at')) keep.add(i); });
      let used = [...keep].reduce((a, i) => a + ws[i], 0) + gap * Math.max(0, keep.size - 1);
      for (let i = 0; i < ops.length; i++) {
        if (keep.has(i)) continue;
        const grow = (keep.size ? gap : 0) + ws[i];
        if (used + grow + gap + mw > room) break;
        keep.add(i);
        used += grow;
      }
      ops.forEach((op, i) => op.classList.toggle('hid', !keep.has(i)));
      const hid = ops.length - keep.size;
      if (hid) { more.textContent = `+${hid}`; more.setAttribute('aria-label', WORDS.more(hid)); } else more.hidden = true;
    }
    lead(end);
    relayout();
  }
  function lead(end) {
    const vl = el.querySelector('.fm-row.cu .fm-vl');
    if (!vl) return;
    let over = false;
    if (vl.contains(input) && !input.classList.contains('key')) {
      if (end) {
        input.setSelectionRange(input.value.length, input.value.length);
        input.scrollLeft = input.scrollWidth;
      }
      over = input.scrollWidth > input.clientWidth + 1;
    }
    vl.classList.toggle('lead', over);
  }
  function syncWord() {
    const word = plate.querySelector('.fm-go'), on = ready();
    if (on && !word) plate.insertAdjacentHTML('beforeend', goHTML());
    else if (!on && word) word.remove();
    else return;
    relayout();
  }
  function nudge(row) {
    if (row) go(row);
    const target = el.querySelector('.fm-row.cu') ?? el;
    target.classList.remove('fm-nudge');
    void target.offsetWidth;
    target.classList.add('fm-nudge');
  }

  function go(row) {
    focus = row.id;
    sel = row.kind === 'pick' ? Math.max(0, row.options.map(String).indexOf(String(typed[row.id] ?? row.value ?? ''))) : 0;
    render();
  }
  const adjacent = d => rows[clamp(rows.indexOf(current()) + d, 0, rows.length - 1)];
  function step(d) { go(adjacent(d)); }
  function send(hand) {
    const held = refusal?.local ? line(refusal.name) : undefined;
    if (held) { nudge(held); return; }
    if (waiting) return;
    asked = hand;
    emit('submit');
  }
  function enter() {
    const row = current();
    if (row.kind === 'fold') { const option = row.options[sel]; if (option) { const to = add(option); sel = 0; if (to) go(to); else render(); } return; }
    const value = row.options?.[sel];
    if ((row.control && !row.any) || row.removeField || row.revoke) { pick(row, value); return; }
    if (row.any && scalarChoice(value)) { pickKind(row, value); return; }
    if (waiting) return;
    if (row.kind === 'pick') {
      if (choose(row, value, false) === false) { render(); nudge(); return; }
      if (row.any) sel = 0;
    } else if (commitText(false) === false) { render(); nudge(); return; }
    render();
    send('enter');
  }
  function pick(row, value) {
    const wasMissing = (!row.control || row.any) && open(row);
    focus = row.id;
    if (choose(row, value, !wasMissing) === false) { render(); nudge(); return; }
    render();
    if (wasMissing) send('pick');
  }
  function pickKind(row, k) {
    sel = 0;
    if (!scalarChoice(k)) { pick(row, k); return; }
    focus = row.id;
    if (!choose(row, k)) { render(); nudge(); return; }
    go(line(row.path.length === 1 ? row.path[0] : leafName(row.path)) ?? current());
  }
  function press() {
    if (waiting) return;
    if (commitText(false) === false) { render(); nudge(); return; }
    render();
    send('press');
  }
  function back() {
    if (!away) return;
    away = false;
    el.classList.remove('away');
    (coarse() && (!typing || current()?.kind !== 'text') ? el : input).focus({ preventScroll: true });
  }
  el.addEventListener('pointerdown', event => {
    event.stopPropagation();
    if (waiting === true) { event.preventDefault(); return; }
    if (away) back();
    if (event.button) return;
    if (event.target.closest('.fm-go')) { event.preventDefault(); press(); return; }
    const element = event.target.closest('.fm-row');
    if (!element) { event.preventDefault(); (coarse() ? el : input).focus({ preventScroll: true }); return; }
    if (event.target === input) { typing = true; return; }
    event.preventDefault();
    const row = line(element.dataset.id) ?? (element.classList.contains('fold') ? rows.at(-1) : undefined);
    if (!row) return;
    if (event.target.closest('.fm-more')) {
      if (current() !== row && commitText() === false) { render(); nudge(); return; }
      wide.add(row.id);
      if (current() === row) render(); else go(row);
      return;
    }
    const op = event.target.closest('.fm-op');
    const removesCurrent = (row.removeField || row.revoke) && row.path.every((key, i) => current()?.path?.[i] === key);
    const keepRaw = removesCurrent || row.control && current()?.member;
    if (!keepRaw && commitText(!op) === false && current() !== row) { render(); nudge(); return; }
    typing = !coarse() && row.kind === 'text' && !op;
    if (row.kind === 'fold') { if (op?.dataset.o !== undefined) { const to = add(row.options[Number(op.dataset.o)]); sel = 0; if (to) go(to); else render(); } else go(row); return; }
    if (op?.dataset.v !== undefined) { sel = row.options.map(String).indexOf(op.dataset.v); pick(row, op.dataset.v); return; }
    if (op?.dataset.k !== undefined) { pickKind(row, op.dataset.k); return; }
    go(row);
  });
  el.addEventListener('click', event => {
    if (!coarse() || waiting === true || !event.target.closest('.fm-row') || event.target.closest('.fm-op,.fm-more,.fm-go')) return;
    if (current()?.kind !== 'text') return;
    typing = true;
    if (doc.activeElement !== input) input.focus({ preventScroll: true });
  });
  el.addEventListener('dblclick', event => event.stopPropagation());
  el.addEventListener('focusin', event => {
    if (event.target !== input) return;
    if (!away || gone) return;
    away = false;
    render();
  });
  const entered = event => {
    const row = current();
    if (!row) return;
    if (input.classList.contains('key')) {
      const prefix = (event.data ?? input.value).toLowerCase();
      const list = listOf(row) ?? [], j = list.findIndex(value => value.toLowerCase().startsWith(prefix));
      if (j >= 0) sel = j;
      render();
      return;
    }
    revision++;
    typed[row.id] = input.value;
    if (refusal && refusal.name === row.id) { refusal = null; render(); emit('change', false); return; }
    const print = el.querySelector('.fm-row.cu .fm-pr');
    if (print && row.duration && !row.reads?.length) print.textContent = durationPrint(input.value);
    syncWord();
    lead();
  };
  el.addEventListener('input', entered);
  el.addEventListener('keydown', event => {
    if (event.target !== input && event.target !== el) return;
    if (event.target === el && event.key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey && current()?.kind === 'text') {
      typing = true;
      input.focus({ preventScroll: true });
      return;
    }
    event.stopPropagation();
    if (event.key === 'Escape') { emit('cancel'); return; }
    if (waiting === true) { event.preventDefault(); return; }
    const row = current();
    if (!row) return;
    if (input.classList.contains('key')) input.value = '';
    const leave = d => { event.preventDefault(); if ((row.member && adjacent(d).control) || commitText() !== false) step(d); else { render(); nudge(); } };
    if (event.key === 'ArrowDown' || (event.key === 'Tab' && !event.shiftKey)) { leave(1); return; }
    if (event.key === 'ArrowUp' || (event.key === 'Tab' && event.shiftKey)) { leave(-1); return; }
    if (event.key === 'Backspace' && !input.value) {
      if (row.top !== undefined && added.has(row.top) && (!(row.value ?? '').length || row.kind === 'shown')) { event.preventDefault(); remove(row); step(-1); return; }
      if (!input.classList.contains('key')) { leave(-1); return; }
    }
    const list = listOf(row);
    if (list && (event.key === 'ArrowRight' || event.key === 'ArrowLeft')) {
      event.preventDefault();
      sel = (sel + (event.key === 'ArrowRight' ? 1 : -1) + list.length) % list.length;
      render();
      return;
    }
    if (list && event.key === ' ') {
      event.preventDefault();
      if (row.kind === 'fold') enter();
      else if (row.any) pickKind(row, row.options[sel]);
      else { const value = row.options[sel]; if (value !== undefined) pick(row, value); }
      return;
    }
    if (event.key === 'Enter' && !(row.lines && event.shiftKey)) { event.preventDefault(); enter(); }
  });

  let above = false;
  function place(layout, anchor, left, gap, inset) {
    const box = el.getBoundingClientRect();
    const w = box.width, h = box.height, x = left(w);
    const below = { x, y: anchor.y + anchor.h + gap, above: false };
    const over = { x, y: anchor.y - h - gap, above: true };
    let controls;
    if (!away) {
      const bounds = [input, plate.querySelector('.fm-go')].filter(control => control?.getClientRects().length)
        .map(control => control.getBoundingClientRect());
      if (bounds.length) {
        const l = Math.min(...bounds.map(r => r.left)), t = Math.min(...bounds.map(r => r.top));
        controls = { x: l - box.left, y: t - box.top, w: Math.max(...bounds.map(r => r.right)) - l,
          h: Math.max(...bounds.map(r => r.bottom)) - t };
      }
    }
    const rect = layout.choose(away && above ? [over, below] : [below, over], w, h, { inset: away ? undefined : inset, controls });
    above = rect.above;
    el.style.transform = `translate(${rect.x}px,${rect.y}px)`;
    layout.reserve(rect);
  }
  render();
  const hands = {
    el, place,
    config() {
      return reading(() => {
        const value = readConfigForm(config, rawForm(rawOf()), fields);
        return { config: value, ...(editing ? { references } : {}) };
      });
    },
    touched, ready,
    get revision() { return revision; },
    missing(paths, opening) {
      missing = paths;
      refusal = null;
      const hand = opening ?? asked;
      asked = null;
      if (hand === 'open') rank.clear();
      build();
      const named = rows.find(open);
      if (!named || hand === 'pick' || hand === 'edit') { render(); return; }
      const was = focus;
      go(named);
      if (hand !== 'open' && (hand !== 'enter' || named.id === was)) nudge();
    },
    refuse(answer, admission = false) {
      if (admission) missing = [];
      asked = null;
      const path = configPath(answer.at), inside = row => row.path && row.path.length >= path.length && path.every((segment, i) => String(row.path[i]) === String(segment));
      const named = answer.name !== undefined ? line(answer.name)
        : path && (rows.find(row => inside(row) && row.path.length === path.length) ?? rows.find(inside));
      refusal = { code: answer.code, at: answer.at, message: answer.message, ...(named ? { name: named.id } : {}), local: answer.local };
      const row = refusal.name !== undefined ? line(refusal.name) : undefined;
      if (row?.kind === 'text' && typed[row.id] === undefined) typed[row.id] = row.duration ? durationText(row.value) : row.value ?? '';
      if (row) focus = row.id;
      render();
      nudge();
    },
    focus() { back(); },
    back() { back(); render(); nudge(); },
    away() { if (away) return; away = true; el.classList.add('away'); if (doc.activeElement === input) input.blur(); render(); },
    get isAway() { return away; },
    press() { back(); press(); },
    get waiting() { return waiting; },
    wait(on) { waiting = on; input.readOnly = on === true; syncWord(); },
    on(event, fn) { listeners[event].push(fn); },
    destroy() { gone = true; el.remove(); },
  };
  made.set(el, hands);
  return hands;
}
