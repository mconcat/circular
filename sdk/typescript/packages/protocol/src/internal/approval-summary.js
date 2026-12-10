/** Named fields of the recorded approval target. No term bytes are opened here. */
import { unexpectedResult } from './read-failure.js';
import { isWireOrdinal } from '../declaration-values.js';
import { CircularUInt } from '../value.js';
import { ApprovalEffectKind, ApprovalSummaryUnavailable } from '../tables.generated.js';
const kinds = new Map(ApprovalEffectKind.map(row => [BigInt(row.tag), row.name]));
const text = v => typeof v === 'string';
const bytes = v => v instanceof Uint8Array;
const uint = v => v instanceof CircularUInt;
const unavailable = new Set(ApprovalSummaryUnavailable.map(row => BigInt(row.tag)));
const tuple = (v, ...checks) => Array.isArray(v) && v.length === checks.length && checks.every((check, i) => check(v[i]));
const tag = (...tags) => v => tags.includes(v);
const fields = (v, checks) => v !== null && typeof v === 'object' && !Array.isArray(v) && !bytes(v)
  && Object.keys(v).length === Object.keys(checks).length
  && Object.entries(checks).every(([name, check]) => Object.hasOwn(v, name) && check(v[name]));
const failure = v => tuple(v, text, () => true);
const result = v => fields(v, {failure}) || fields(v, {ok: v =>
  fields(v, {bytes}) || fields(v, {written_length: uint}) || fields(v, {
    exit_code: n => typeof n === 'bigint' && n >= -2147483648n && n <= 2147483647n, stdout: bytes, stderr: bytes,
    truncated: v => typeof v === 'boolean',
    egress_denied: v => Array.isArray(v) && v.every(d => fields(d, { at: text, count: uint })),
  })});
const request = v => fields(v, {user_turn: bytes}) || fields(v, {tool_result: v => fields(v, {call: bytes, effect: text, result})});
const names = v => Array.isArray(v) && v.every(text);
const endpoint = e => fields(e, { actor: text, port: text });
const wires = v => Array.isArray(v) && v.every(w => fields(w, { from: endpoint, to: endpoint, ordinal: isWireOrdinal }));
const placed = v => Array.isArray(v) && v.every(d => fields(d, {
  name: text, kind: text, template: t => t === null || text(t), config: () => true,
  config_refs: r => Array.isArray(r) && r.every(c => fields(c, { slot: names, from: endpoint })),
}));
const effects = {
  Edit: { scope: text, create: v => Array.isArray(v) && v.every(a => fields(a, { name: text, kind: text })), update: names, retire: names, connect: wires, disconnect: wires, declarations: placed },
  Http: { method: tag('get', 'post'), url: text, host: text,
    headers: v => Array.isArray(v) && v.every(h => fields(h, { name: text, value: text }) || fields(h, { name: text, secret: text })), body: bytes },
  FileRead: { path: bytes, range: v => v === null || tuple(v, uint, uint) },
  FileWrite: { path: bytes, body: bytes, mode: tag('create', 'replace') },
  Spawn: { program: text, arguments: v => Array.isArray(v) && v.every(text), stdin: bytes },
  Notify: { channel: text, title: text, body: text },
  AgentInvoke: { harness: text, session: v => v === null || tuple(v, text, bytes), request },
  HarnessSend: { request: text, action: tag('command', 'file_change', 'permissions', 'tool'), summary: text, detail: () => true },
};
export const isApprovalUnavailable = value => tuple(value, tag(2n), code => unavailable.has(code));
export function approvalSummaryFromValue(value) {
  if (isApprovalUnavailable(value)) return value;
  if (tuple(value, tag(3n), v => {
    const effect = effects[kinds.get(v?.kind)];
    return effect && fields(v, { kind: k => kinds.has(k), ...effect });
  })) return value;
  throw unexpectedResult('invalid observation value: summary');
}
