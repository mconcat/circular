import { CircularUInt } from '@circular/protocol';
import { reason } from './reasons.mjs';
import { primaryPort } from './edit.mjs';
import { identity } from './query.mjs';
import { addressPath } from './scene.mjs';
import { escape, kicker, empty, objectMembers, atDetail, formatReading, ONE_LINE, ROW } from './view-registry.mjs';
import { DETAIL, NAMES } from './tier.mjs';
import { viewer } from './viewer.mjs';
import { latestReceived, resultValue } from './arrivals.mjs';
import { reasonReading, receivedText } from './value-text.mjs';
import { faceRecordValue } from './view-value.mjs';
import promptFace from '../float/faces/prompt.mjs';

export const submitCode = 'INLET_INJECTION_UNAVAILABLE';
const inputs = { bool: 'checkbox', int: 'integer', uint: 'integer', float: 'float', string: 'text' };

export function formFields(node) {
  const seen = new Set();
  return (node.out ?? []).flatMap(([, flow]) => objectMembers(flow)).filter(({ name }) => !seen.has(name) && seen.add(name))
    .map(({ name, shape }) => {
      const base = shape.kind === 'Base' ? shape.base : null;
      return { name, input: inputs[base] ?? 'text', base };
    });
}

export function requestMount(node, mounts = [], { side = 'out', port } = {}) {
  const ports = new Set((node[side] ?? []).map(([id]) => id).filter(id => port === undefined || id === port));
  return mounts.find(m => m.declaration.roles.request
    && identity(m.declaration.roles.request.actor) === node.id && ports.has(m.declaration.roles.request.port))?.address;
}

export function requestPort(node, { side = 'out', port } = {}) {
  const ports = node[side] ?? [];
  return (port === undefined ? primaryPort(ports, side, row => row[5]).port : ports.find(([id]) => id === port))?.[0];
}

export function formInput(node, { mounts }) {
  if (mounts === undefined) return { formFields: formFields(node) };
  const mount = requestMount(node, mounts);
  return { formFields: formFields(node), ...(mount === undefined ? { formSubmitCode: submitCode } : { formMount: mount }) };
}

export function formPayload(fields, entered) {
  return Object.fromEntries(fields.filter(f => Object.hasOwn(entered, f.name)).map(({ name, base }) => {
    const value = entered[name];
    if (base === 'int') return [name, BigInt(value)];
    if (base === 'uint') return [name, new CircularUInt(BigInt(value))];
    if (base === 'float') return [name, Number(value)];
    return [name, value];
  }));
}

export function formSubmission(node, entered, { mounts }) {
  const mount = requestMount(node, mounts);
  if (mount === undefined) return { code: submitCode };
  try { return { mount, payload: formPayload(formFields(node), entered) }; }
  catch { return { code: 'CONFIG_VALUE_INVALID' }; }
}

export function formFieldCode(field, text) {
  try { formPayload([field], { [field.name]: text }); return null; }
  catch { return 'CONFIG_VALUE_INVALID'; }
}

export function answered(id, answer) {
  viewer.answer(id, 'form', answer);
}

export function promptRecord(node, row, value, answer) {
  const seq = formatReading(row?.index)?.text ?? null;
  if (answer?.code) return { seq, reason: reasonReading(answer) };
  if (value.failure) return { seq, reason: receivedText(node, row, value) };
  return { seq, value: faceRecordValue(node, { ...row, body: value.body }, 'arrivals') };
}
export function formFaceData(node) {
  const fields = node.formFields ?? [], { row, none } = latestReceived(node);
  return { field: fields.map(({ name, input, base }) => ({ name, base: input === 'text' ? 'string' : base })),
    heading: node.viewConfig?.heading ?? null,
    mount: node.formMount ? addressPath(node.formMount) : node.formSubmitCode ? null : undefined,
    code: node.formSubmitCode ?? null, answer: viewer.card(node.id).answers?.form ?? null,
    check: (name, text) => { const field = fields.find(f => f.name === name); return field ? formFieldCode(field, text) : null; },
    rec: [promptRecord(node, row, row && resultValue(row.body, row.result), { code: none })] };
}

export function updateFormView(card, node) {
  if (!node) return;
  const body = card?.querySelector('.node-viewer[data-viewer="form"]');
  if (!body) return;
  const output = body.querySelector('.typed-form output');
  if (node.formSubmitCode === undefined) {
    const answer = viewer.card(node.id).answers?.form;
    if (output && answer && output.textContent !== answer.text) output.textContent = answer.text;
    if (output && answer && output.title !== answer.title) output.title = answer.title;
    if (answer?.code) output?.setAttribute?.('data-reason', answer.code); else output?.removeAttribute?.('data-reason');
    return;
  }
  const code = reason(node.formSubmitCode), title = code.label;
  output?.setAttribute?.('data-reason', code.code);
  if (output && output.textContent !== code.label) output.textContent = code.label;
  if (output && output.title !== title) output.title = title;
}

export default {
  kind: 'form',
  latestReceived: true,
  render: (n, own, tier, accepts = true) => {
    const fields = n.formFields || [], detail = tier === DETAIL, names = tier === NAMES;
    if (!fields.length) return atDetail(tier, kicker(n.viewConfig?.heading)) + empty('FORM_FIELDS_UNDECLARED', '', tier);
    const field = f => `<label${detail ? '' : ' style="flex:none;height:var(--resize-handle);margin:0"'}><span${detail ? '' : ` style="flex:0 1 auto;${ONE_LINE}"`}>${escape(f.name)}</span><input name="${escape(f.name)}" ${f.input === 'checkbox' ? 'type="checkbox"' : `type="${f.input === 'text' ? 'text' : 'number'}" required`} ${f.input === 'float' ? 'step="any"' : f.input === 'integer' ? 'step="1"' : ''}${detail || f.input === 'checkbox' ? '' : ' style="flex:1 1 50%;width:auto;min-width:0;height:100%;padding:0 4px"'}></label>`;
    const code = n.formSubmitCode && reason(n.formSubmitCode);
    const send = face => `<button class="viewer-action" type="submit"${code ? ` disabled data-reason="${escape(code.code)}" title="${escape(code.label)}"` : ` title="${escape(n.formMount ? addressPath(n.formMount) : '')}"`}${face}</button>`;
    const output = `<output${code ? ` data-reason="${escape(code.code)}" title="${escape(code.label)}"` : ''}>${escape(code ? code.label : '')}</output>`;
    return `<form class="typed-form" data-typed-form="${n.id}"${detail ? '' : ` style="display:flex;flex-direction:column;flex:1 1 auto${names ? ';min-height:0' : ''}"`}><div${detail ? '' : ' hidden'}>${kicker(n.viewConfig?.heading)}</div><p class="form-reading"${accepts ? ' hidden' : ''} style="${ROW};${ONE_LINE}" title="${escape(fields.map(f => f.name).join(' · '))}">${escape(fields.map(f => f.name).join(' · '))}</p><div${detail ? '' : ' class="viewer-places" style="flex:1 1 auto"'}${accepts ? '' : ' hidden'}><div style="display:flex;flex-direction:column${names ? ';overflow-y:auto' : ''}">${fields.map(field).join('')}</div>${send(detail ? '>Send value ↑' : ' aria-label="Send value">↑')}</div>${output}</form>`;
  },
  defaultFor: ['form'],
  traits: { interactive: true, inlineSettings: false, injects: true },
  size: { height: 248, min: 174 },
  input: formInput,
  update: updateFormView,
  submit: formSubmission,
  answered,
  floating: { keys: true, input: formInput, face: promptFace, data: formFaceData },
};
