export default { title: 'Approve this agent request?', fields: [
  { label: 'Harness', path: ['harness'] }, { label: 'Session', path: ['session'] },
  { label: 'User turn', path: ['request', 'user_turn'], optional: true },
  { label: 'Tool call', path: ['request', 'tool_result', 'call'], optional: true },
  { label: 'Effect', path: ['request', 'tool_result', 'effect'], optional: true },
  { label: 'Tool result', path: ['request', 'tool_result', 'result'], optional: true },
] };
