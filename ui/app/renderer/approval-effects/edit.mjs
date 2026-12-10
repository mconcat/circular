const end = ({ actor, port }) => `${actor}.${port}`;
const wire = ({ from, to, ordinal }) => `#${ordinal} · ${end(from)} → ${end(to)}`;
export default { title: 'Approve this edit?', fields: [
  { label: 'Scope', path: ['scope'] },
  { label: 'Create actor', path: ['create'], each: actor => actor.name },
  { label: 'Update actor', path: ['update'], each: name => name },
  { label: 'Delete actor', path: ['retire'], each: name => name },
  { label: 'Connect wire', path: ['connect'], each: wire, singleLine: true },
  { label: 'Disconnect wire', path: ['disconnect'], each: wire, singleLine: true },
],
items: { path: ['declarations'], kind: ['kind'],
  head: one => [one.name, one.kind, ...(one.template === null ? [] : [`template ${one.template}`])].join(' · '),
  leaves: { path: ['config'] },
  links: { path: ['config_refs'], name: ['slot'], text: ref => `← ${ref.from.actor} · ${ref.from.port}` } },
};
