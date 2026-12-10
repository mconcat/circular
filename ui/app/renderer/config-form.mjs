export const fieldName = ({ label, key }) => label ?? key;

export const kindWords = { string: 'text', integer: 'integer', number: 'number', boolean: 'true / false', object: 'object', list: 'list' };
export const kindControl = r => ({ dataset: { configKind: r.retype }, label: `${fieldName(r)} kind` });
export const removeControl = r => ({ dataset: { configRemove: r.remove }, label: `Remove ${r.label}` });
const addText = label => `+ Add ${label}`;
export const insertControl = r => ({ dataset: { configInsert: r.target, configKey: r.key, configKeyName: r.keyName },
  label: addText(r.label), keyLabel: r.keyName && `New ${r.label} key` });
const policyGroup = p => p.inputs.find(i => i.group)?.group;
export function policyName(policy, input) {
  const heading = policyGroup(policy) ?? policy.name;
  return input ? `${heading} ${fieldName(input)}` : heading;
}

export const typeFieldNames = i => ({ name: `Field ${i + 1} name`, type: `Field ${i + 1} type`, label: `field ${i + 1}` });
