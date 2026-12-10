import { ApprovalEffectKind, ApprovalSummaryUnavailable } from '@circular/protocol/tables';
import { decodePortFlow, sameValue } from '@circular/protocol';
import { valueText, valueFields } from './value-text.mjs';
import { formatReading } from './view-registry.mjs';
import { portShape } from './scene.mjs';
import { constraintOf, givenAt, slotAt, streamBase } from './config-fields.mjs';
import { policyName } from './config-form.mjs';
import { capabilityText, runWords } from './record-words.mjs';
const file = name => `./approval-effects/${name.replace(/([a-z0-9])([A-Z])/g, '$1-$2').toLowerCase()}.mjs`;
const declarations = new Map(await Promise.all(ApprovalEffectKind.map(async ({tag, name}) =>
  [BigInt(tag), (await import(file(name))).default])));
const unavailable = new Map(ApprovalSummaryUnavailable.map(row => [BigInt(row.tag), row.name]));
function capabilityName(capability, inputs) {
  for (const entry of inputs?.values() ?? []) {
    for (const slot of entry.slots) {
      const policy = slot.policies?.find(policy => policy.name === capability);
      if (policy) return policyName(policy);
    }
  }
  return capabilityText(capability);
}

const listText = names => names.length ? names.join(', ') : runWords.none;
export function approvalWideningLines(widenings, inputs) {
  if (widenings === null) return [];
  const label = runWords.addedAccess;
  if (widenings[0] === 2n) return [{ label, text: runWords.accessUnavailable, code: unavailable.get(widenings[1]) }];
  return widenings[1].map(({ actor, template, capability, range }) => {
    const parts = [actor];
    if (template !== null) parts.push(runWords.inTemplate(template));
    parts.push(capabilityName(capability, inputs));
    if (capability === 'Edit') parts.push(runWords.approvalForAddedAccess);
    if (Array.isArray(range) && range[0] === 2n) {
      const code = unavailable.get(range[1]);
      parts.push(code === 'RangeFromConfigReference' ? runWords.rangeFromConfigReference : runWords.rangeUnavailable);
      return { label, text: parts.join(' · '), code };
    }
    if (typeof range === 'string') parts.push(range);
    else if (Array.isArray(range)) parts.push(listText(range));
    else if (range !== null) parts.push(runWords.processRange(listText(range.targets), listText(range.egress)));
    return { label, text: parts.join(' · ') };
  });
}

const at = (value, path) => path.reduce((v, key) => v?.[key], value);
const named = path => path.join('.');
function line(label, value, format, words) {
  const reading = valueText(value);
  const text = words && Object.hasOwn(words, value) ? words[value]
    : format === 'uppercase' ? value.toUpperCase() : reading.text;
  return { label, text, ...(reading.code ? {code:reading.code} : {}) };
}
function leaves(value, path, leafLine) {
  const fields = formatReading(value) === null ? valueFields(value) : null;
  return fields ? fields.flatMap(field => leaves(field.value, [...path, field.name], leafLine))
    : path.length ? [leafLine(path, value)] : [];
}
const itemsOf = (effect, { path, head, kind, leaves: chosen, links }, inputs) => (at(effect, path) ?? []).map(entry => {
  const config = at(entry, chosen.path), suggests = inputs?.get(at(entry, kind));
  const leafLine = (keys, value) => {
    const slot = slotAt(suggests, keys), constraint = constraintOf(slot);
    const suggested = suggests && !slot?.required ? givenAt(suggests, config, keys) : undefined;
    const label = named(keys);
    let row;
    if (constraint === 'CanonicalTypeExpr') {
      try {
        row = { label, text: portShape({ kind: 'Known', flow: decodePortFlow(value) }) };
      } catch (error) {
        if (error?.code === undefined) throw error;
        row = { ...line(label, value), code: error.code };
      }
    } else {
      row = line(label, constraint === 'CanonicalBaseStream' ? streamBase(value) ?? value : value);
    }
    return suggested !== undefined && sameValue(suggested, value) ? { ...row, given: true } : row;
  };
  return { head: head(entry), fields: [...leaves(config, [], leafLine),
    ...(at(entry, links.path) ?? []).map(link => ({ label: named(at(link, links.name)), text: links.text(link) }))] };
});
export function approvalSummary(summary, inputs) {
  if (summary[0] === 2n) return { title: 'Approve this request?', fields: [], code: unavailable.get(summary[1]) };
  const effect = summary[1], declaration = declarations.get(effect.kind);
  return { title: declaration.title, fields: declaration.fields
    .flatMap(field => {
      const value = at(effect, field.path);
      if (field.each) return value.map(entry => ({ label: field.label, text: field.each(entry),
        ...(field.singleLine ? { singleLine: true } : {}) }));
      return field.optional && value === undefined ? [] : [line(field.label, value, field.format, field.words)];
    }),
    ...(declaration.items ? { items: itemsOf(effect, declaration.items, inputs) } : {}) };
}
