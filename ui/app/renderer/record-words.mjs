
export const recordKinds = Object.freeze({
  actor_arrival: 'Arrival',
  actor_emission: 'Emission',
  dead_letter: 'Rejected input',
  http_response: 'HTTP response', file_bytes: 'File read', written_length: 'File written',
  process_result: 'Program finished', notification_delivered: 'Notification delivered',
  agent_step_result: 'Agent step', approval: 'Approval decided', schedule_armed: 'Timer set',
  peer_binding: 'Agent endpoint bound', submission_receipt: 'Message submitted',
  unbind_receipt: 'Agent endpoint unbound', peer_envelope: 'Peer message', peer_acknowledged: 'Peer message acknowledged',
  harness_open: 'Harness session opened',
  harness_send: 'Harness command sent',
  edit_submitted: 'Edit program submitted',
  parameter_denied: 'Parameter denied', transport_terminal: 'Connection ended', approval_required: 'Approval required',
  diverged: 'Replay diverged', endpoint_gone: 'Endpoint gone', interpreter_fault: 'Interpreter failed',
  retry_exhausted: 'No retries left', transport_unreached: 'Not reached', remote_deferred: 'Deferred by the recipient',
  harness_refused: 'Harness refused the command', approval_denied: 'Approval denied',
  quota_exhausted: 'Harness usage limit reached', authentication_required: 'Harness not signed in',
  request_limited: 'Harness rate limited',
  edit_program: 'Edit evaluation failure',
  peer_adapter_unavailable: 'Harness endpoint unavailable', peer_wrong_adapter: 'Wrong peer adapter',
  peer_wrong_realm: 'Wrong peer realm', peer_not_found: 'Peer not found', peer_binding_not_found: 'Peer binding not found',
  peer_binding_stale: 'Peer binding out of date', peer_address_stale: 'Peer address out of date',
  peer_inbound_refused: 'Peer refused the message', peer_duplicate_message: 'Duplicate peer message',
  peer_inbox_full: 'Peer inbox full', peer_binding_has_pending_events: 'Messages pending on peer binding',
  peer_unsupported_capability: 'Peer lacks this capability', peer_submission_unknown: 'Peer submission unknown',
  peer_name_conflict: 'Peer name already taken', peer_no_pending_event: 'No peer message to acknowledge',
  peer_out_of_order: 'Peer acknowledgement out of order', peer_event_mismatch: 'Peer acknowledgement does not match',
});

export const declarationVerbs = Object.freeze({
  Edit: 'Edit committed',
  UpsertActor: 'Actor set', RetireActor: 'Actor removed', UpsertEdge: 'Wire set', RetireEdge: 'Wire removed',
  UpsertScope: 'Scope set', RetireScope: 'Scope removed', MoveToScope: 'Moved to another scope',
  UpsertExportMount: 'Output set', RetireExportMount: 'Output removed', UpsertAnnotation: 'Annotation set', RetireAnnotation: 'Annotation removed',
  SetPresentation: 'Presentation changed', SetFlags: 'Flags changed', UpsertTemplate: 'Template set', RetireTemplate: 'Template removed',
});
export const verbText = verb => own(declarationVerbs, verb) ?? String(verb ?? '');

export const ingressWords = Object.freeze({ reserved: 'Lifecycle notice' });
export const roleWords = Object.freeze({ request: 'Send values', progress: 'Progress', result: 'Result', error: 'Errors' });
export const baseWords = Object.freeze({ null: 'Empty value', bool: 'True / false', int: 'Integer',
  float: 'Decimal number', string: 'Text', bytes: 'Bytes', uint: 'Non-negative integer' });
export const baseText = base => own(baseWords, base) ?? base;
const settingWords = Object.freeze({ home: 'Home folder' });
export const settingText = name => own(settingWords, name) ?? name;
const capabilityWords = Object.freeze({
  PeerSend: 'Send messages to peers',
  PeerAdvertise: 'Advertise as a peer',
  PeerReceive: 'Receive messages from peers',
  NetworkListen: 'Listen on loopback',
});
export const capabilityText = name => own(capabilityWords, name) ?? name;
export const actionWords = Object.freeze({ edit: { pending: 'Applying changes…', accepted: 'Changes committed' },
  inject: { accepted: 'Value sent' } });
export const runWords = Object.freeze({
  innerFailed: n => `Failed inside ${n}`, innerApproval: n => `Waiting for approval inside ${n}`,
  boundary: side => `Boundary · ${side === 'source' ? 'In' : 'Out'}`,
  pipeline: 'Pipeline',
  canvasActions: 'Canvas actions',
  pause: 'Pause', resume: 'Resume', forcePause: 'Force pause',
  waitingApproval: 'Waiting for approval', waitingBinding: 'Waiting for binding',
  updateHarness: 'Update harness', waitingEndpoint: 'Endpoint unbound',
  approval: 'Approval', binding: 'Binding', endpoint: 'Endpoint',
  interrupted: n => `interrupted ${n}`, dropped: (n, word) => `Dropped ${n} · ${word}`,
  approve: 'Approve', deny: 'Deny', bind: 'Bind', unbind: 'Unbind',
  alwaysAllowEdits: 'Allow future edits within this actor’s rights',
  addedAccess: 'Added access', accessUnavailable: 'Could not read', rangeUnavailable: 'Range unavailable', rangeFromConfigReference: 'Range from config reference',
  approvalForAddedAccess: 'Approval for added access only', inTemplate: name => `template ${name}`,
  processRange: (programs, destinations) => `Programs (${programs}) · Network destinations (${destinations})`,
  reason: 'Reason', input: 'Input', content: 'Content', droppedInputs: 'Dropped inputs', none: 'None',
  program: 'Program', waiting: 'Waiting', harness: 'Harness', usedBy: 'Used by', install: 'Install',
  version: 'Version', updateCommand: 'Update command',
  versionUnsupported: (installed, minimum) => installed && minimum
    ? `v${installed} installed · requires v${minimum}+` : 'Unsupported version',
  versionUnknown: minimum => minimum ? `Installed version unknown · requires v${minimum}+` : 'Installed version unknown',
  installedVersion: v => `v${v}`,
  lastSeen: 'Last seen', refused: 'Refused', interruptedWork: 'Interrupted work',
  bindQuestion: name => `Bind the ${name} harness?`, programNotFound: name => `${name} program not found`,
  updateHarnessQuestion: name => `Update the ${name} harness?`,
  endpointQuestion: name => `Bind the ${name} endpoint again?`,
  installLine: name => `circular harness bind ${name} --program <absolute-path> --state <dir>`,
  deadLetter: word => `dead letter · ${word}`, interruptedCode: 'interpreter_fault · Interrupted',
});
export const setupWords = Object.freeze({
  settings: 'Project Settings', searchPath: 'Program search path', signInCommand: 'Sign-in command',
  version: runWords.version, updateCommand: runWords.updateCommand,
  harness: runWords.harness, signin: 'Sign-in', check: 'Sign-in check',
  checking: 'Checking sign-in…', next: 'Next', back: 'Back', start: 'Start', guide: 'Getting started guide', retryGuide: 'Retry guide', refresh: 'Refresh', choose: 'Choose…',
  none: 'No harness programs found',
  note: 'This sets the central agent’s default harness, and each agent you add to the canvas can use a different one',
});
const plural = (n, one, many = `${one}s`) => `${n} ${BigInt(n) === 1n ? one : many}`;
export const faceWords = Object.freeze({
  filtered: 'Filtered', notCalculated: 'Not read', emissionFailed: 'Actor reported a failed emission',
  olderRows: n => plural(n, 'older row'),
  turn: 'Turn', answer: 'Answer', took: 'Took', ownIndex: "This actor's arrival index",
  unsettled: 'No matching result', notOk: n => `${n} not OK`,
  sendsTo: 'Sends to', message: 'Message',
  hiddenFields: n => plural(n, 'hidden field'), hiddenItems: n => plural(n, 'hidden item'), changed: 'Changed',
  noPrevious: 'Previous state unknown', transition: n => `Transition #${n}`,
  entered: 'Entries into this state in this window', since: t => `since ${t}`,
  beforeFirst: t => `from before the window’s first record until ${t}`, transitions: n => `${plural(n, 'transition')} in the window`,
  failedOn: port => `Failed emission on ${port}`, rowsShown: (m, n) => `${m} of ${n} rows shown`,
  columnsShown: (m, n) => `${m} of ${n} columns shown`,
  previousRecord: 'Previous record', previousTable: 'Previous emission that reads as a table',
  notTable: 'This emission does not read as a table', unreported: 'Not reported', declared: 'Declared',
  value: 'value', newest: 'newest recorded', before: 'Before',
  noView: kind => `no view ${kind}`, ports: (i, o) => `${i} in · ${o} out`, lastFailure: n => `Last failure #${n}`,
  windows: n => (BigInt(n) === 1n ? 'window' : 'windows'), containers: n => plural(n, 'container'),
  boundaryIn: 'In', boundaryOut: 'Out', enter: '↗ Enter',
  cells: n => (BigInt(n) === 1n ? 'cell' : 'cells'), retiredCells: n => `${n} retired`, enterPrototype: '↗ Template',
  prototypeStep: 'template', cellArrow: '↗',
  unnamed: 'Unnamed',
});
export const moreText = n => `${n} more`;
export const sideWords = Object.freeze({ in: 'Receiving inlet', out: 'Outlet' });
export const deliveryWords = Object.freeze({ Lossless: 'Lossless', BestEffortDropNewest: 'Best effort, drop newest', BestEffortDropOldest: 'Best effort, drop oldest' });
export const wireWords = Object.freeze({
  delay: text => `delay ${text}`, capacity: n => `capacity ${n}`,
  addStep: 'Add step', removeStep: 'Remove step', apply: 'Apply', kinds: 'Search step kinds', ports: 'Search ports',
  outlets: 'Select outlet', inlets: 'Select inlet', bridge: 'Incompatible ports — add step to connect',
  quickSteps: 'Quick convert', transformSteps: 'Transform steps',
  extract: field => `Extract ${field} (event.${field})`,
  encodeJson: 'Encode as JSON', pulseBang: 'Trigger pulse (bang)',
  deliveryMenu: 'Backpressure & capacity', delayMenu: 'Wire delay',
  deliveryShort: Object.freeze({ Lossless: 'Lossless', BestEffortDropOldest: 'Latest', BestEffortDropNewest: 'Drop' }),
});
export const passedWords = Object.freeze({ TURN_EMPTY: 'No values', TURN_SUPPRESSED: faceWords.filtered, TURN_PREPROCESSED: faceWords.notCalculated });
export const initialWord = 'Initial';
export const arrivalCountText = count => `${count} data ${BigInt(count) === 1n ? 'arrival' : 'arrivals'} in this window`;

export const toolEffects = Object.freeze({
  spawn: 'Runs a program', file_read: 'Reads a file', file_write: 'Writes a file',
});
export const harnessActionWords = Object.freeze({
  command: 'Run a command', file_change: 'Change a file', permissions: 'Request access', tool: 'Use a tool',
});

const own = (table, key) => typeof key === 'string' && Object.hasOwn(table, key) ? table[key] : undefined;
export const kindText = kind => own(recordKinds, kind) ?? String(kind ?? '');
export const effectText = effect => own(toolEffects, effect) ?? (effect == null ? null : String(effect));

const integer = value => typeof value?.value === 'bigint' ? value.value
  : typeof value === 'bigint' || Number.isInteger(value) ? BigInt(value) : null;
export const interruptedOutcome = body => body?.ok === false && body.kind === 'interpreter_fault'
  && body.value?.detail === 'interrupted';
export const outcomeState = ({ ok, exit, interrupted = false }) => interrupted ? 'Interrupted' : !ok ? 'Failed'
  : exit !== null && exit !== undefined && integer(exit) !== null && integer(exit) !== 0n ? `Exit code ${integer(exit)}` : 'OK';
const blocked = denial => typeof denial?.at !== 'string' || integer(denial.count) === null ? null
  : `blocked ${integer(denial.count)} ${integer(denial.count) === 1n ? 'connection' : 'connections'} to ${denial.at}`;
export function outcomeFacts(body) {
  const exit = body?.ok && body.kind === 'process_result' ? integer(body.value.exit) : null;
  const attempts = body?.ok === false && body.kind === 'retry_exhausted' ? integer(body.value.detail) : null;
  const denied = body?.ok && Array.isArray(body.value?.egress_denied) ? body.value.egress_denied.map(blocked) : [];
  return [outcomeState({ ok: body?.ok === true, exit, interrupted: interruptedOutcome(body) }),
    body?.ok && body.kind === 'notification_delivered' ? `on ${body.value.channel}` : null,
    ...denied,
    attempts === null ? null : `after ${attempts} ${attempts === 1n ? 'attempt' : 'attempts'}`].filter(Boolean);
}
export const causedBy = index => `caused by arrival #${index}`;

const lifecycleWords = Object.freeze({
  0: { action: 'Activated', fields: [] },
  1: { action: 'Behavior changed', fields: [] },
  2: { action: 'Stopped', fields: ['consumed'] },
  3: { action: 'Paused', fields: ['force', 'consumed'] },
  4: { action: 'Resumed', fields: [] },
  5: { action: 'Closed', fields: [] },
  6: { action: 'Endpoint reopened', fields: [] },
});
const lifecycleFields = {
  consumed: value => integer(value) === null ? null : `consumed arrival #${integer(value)}`,
  force: value => typeof value === 'boolean' ? `force: ${value ? 'yes' : 'no'}` : null,
};
export function lifecycleDetail(body) {
  if (!Array.isArray(body)) return null;
  const word = lifecycleWords[integer(body[0])];
  if (!word || body.length !== word.fields.length + 1) return null;
  const fields = word.fields.map((field, i) => lifecycleFields[field](body[i + 1]));
  return fields.includes(null) ? null : [word.action, ...fields].join(' · ');
}
export const forcePauseBody = body => Array.isArray(body) && body.length === 3 && integer(body[0]) === 3n && body[1] === true;
