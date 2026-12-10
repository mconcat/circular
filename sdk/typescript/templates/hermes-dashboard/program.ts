import { file, match, route, tap, debounce } from '@circular/core';

export const hermes_logs = file({
  mode: 'tail',
  path: $GLOB,
  poll: $POLL,
  capabilities: { FsRead: { approval: 'none', roots: [$ROOT] } },
});
export const line_match = match();
export const by_agent = route({ at: ['agent'], cases: $CASES });
export const fleet_activity = tap().label('fleet_activity').view('table').collapsed(false);
export const stalls = tap().label('stalls').view('feed').collapsed(false);
export const conflicts = tap().label('conflicts').view('table').collapsed(false);
export const unparsed_lines = tap().label('unparsed_lines').view('feed').collapsed(false);
export const unknown_agents = tap().label('unknown_agents').view('feed').collapsed(false);

hermes_logs.out.line
  .parse({ decoder: 'regex', field: 'path', arguments: { pattern: $PATH_PATTERN } })
  .parse({ decoder: 'regex', field: 'body', arguments: { pattern: $LINE_PATTERN } })
  .map($NORMALIZE).into(line_match);
line_match.out.ok.into(by_agent);
line_match.out.err.map("{'classification': 'unclassified', 'code': event.code, 'detail': event.detail}").into(unparsed_lines);
line_match.out.ok.filter($CONTENTION).map($CONFLICT_ROW).into(conflicts);
by_agent.out.unmatched.into(unknown_agents);

$AGENTS

fleet_activity.in.event.mount('hermes-fleet-activity', 'result');
stalls.in.event.mount('hermes-stalls', 'result');
conflicts.in.event.mount('hermes-conflicts', 'result');
unparsed_lines.in.event.mount('hermes-unparsed-lines', 'result');
unknown_agents.in.event.mount('hermes-unknown-agents', 'result');
