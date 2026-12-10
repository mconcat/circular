import { valueKey as key } from '@circular/protocol';
import { CreateInputState, GraphPresentationRole } from '@circular/protocol/tables';
import { reason } from './reasons.mjs';

const roleLooks = new Map([
  [[3n, 'source'], ['ArrowDownLeft', 'Sources']],
  [[1n], ['Box', 'Processing']], [[2n], ['SlidersHorizontal', 'Inline operations']],
  [[3n, 'sink'], ['ArrowUpRight', 'Destinations']],
  [[4n, 'one'], ['Layers', 'Containers']], [[4n, 'keyed_many'], ['Layers', 'Containers']],
].map(([role, look]) => [key(role), look]));
const groupRanks = [...new Set([...roleLooks.values()].map(([, group]) => group))];
export const catalogIcon = role => role === undefined ? undefined : roleLooks.get(key(role))?.[0];
const unworded = { group: 'Actors', rank: groupRanks.length };
export const catalogGroup = role => {
  const group = role === undefined ? undefined : roleLooks.get(key(role))?.[1];
  return group ? { group, rank: groupRanks.indexOf(group) } : unworded;
};

const authoringTag = BigInt(CreateInputState.find(row => row.name === 'Authoring').tag);
export const configDeclared = schema => Array.isArray(schema) && schema[0] === authoringTag;

export function catalogItems(rows, iconFor, viewFor, groupFor = () => undefined) {
  return rows.map(row => {
    const icon = iconFor(row.presentation_role), grouped = groupFor(row.presentation_role) ?? catalogGroup();
    return {...row, type:row.actor_type, title:row.label, icon:icon ?? 'Box',
      iconDiagnostic:icon ? null : reason('ACTOR_ICON_UNAVAILABLE'),
      configDeclared:configDeclared(row.config_schema), containerCardinality:containerCardinality(row),
      group:grouped.group, groupRank:grouped.rank, view:viewFor(row.actor_type)};
  });
}

export const unjudged = 'UNJUDGED';
const roleArgument = (row, roleName) => {
  const role = row?.presentation_role;
  return Array.isArray(role) && role.length === 2
    ? GraphPresentationRole.find(({ name, tag, argument }) => name === roleName
      && (role[0] === tag || role[0] === BigInt(tag)) && role[1] === argument)?.argument
    : undefined;
};
export const containerCardinality = row => roleArgument(row, 'Container');
export const systemBoundary = row => roleArgument(row, 'SystemBoundary');
export function paletteAvailability(row, entry, unread) {
  if (containerCardinality(row)) return { enabled: false, code: 'CREATE_BY_GROUPING', detail: row.unavailable_reason };
  if (configDeclared(row.config_schema)) {
    return entry ? { enabled: true, settings: true } : { enabled: false, code: unread ?? 'CREATE_INPUTS_UNAVAILABLE' };
  }
  if (row.creatable && row.unavailable_reason == null) return { enabled: true };
  const code = entry === undefined ? unread ?? 'CREATE_INPUTS_UNAVAILABLE'
    : 'ADMISSION_UNAVAILABLE';
  return { enabled: false, code, detail: row.unavailable_reason };
}
