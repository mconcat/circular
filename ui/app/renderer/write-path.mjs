import { views } from './views.mjs';
import { createActor, connect, move, mountRequest, present, primaryPort } from './edit.mjs';
import { undoEntry, restore, boundaryPorts } from './undo.mjs';
import { verbOf } from './verbs.mjs';
import { requestMount, requestPort, submitCode } from './view-form.mjs';
import { actionWords } from './record-words.mjs';
import { inSpace, readFailureCode, reason } from './reasons.mjs';
import { scopeLabel, addressPath } from './scene.mjs';
import { meantConfig } from './config-fields.mjs';

export function viewMountCommands(node, descriptor, mounts) {
  if (!node || !descriptor.traits.injects || requestMount(node, mounts, descriptor.requestMount)) return [];
  const port = requestPort(node, descriptor.requestMount);
  return port === undefined ? [] : [mountRequest(node.address, port, mounts)];
}

export function selectView(node, kind, mounts) {
  return [present(node, { view: { kind, config: node.presentation?.view?.config ?? null } }),
    ...viewMountCommands(node, views.of(kind), mounts)];
}

function sendAtMount(session, { kind, mount, payload }) {
  if (kind === 'TypeKeys') return session.interactions.typeKeys({ mount, payload });
  return session.interactions.inject({ mount, payload, idempotency: crypto.getRandomValues(new Uint8Array(16)) });
}

export function injectionReading(code) {
  const word = reason(code), accepted = code === 'accepted';
  const text = accepted ? actionWords.inject.accepted : word.label;
  return { text, title: text, code: word.code, accepted };
}

export async function injectAtMount(session, request, refuse) {
  let answer;
  try { answer = await sendAtMount(session, request); }
  catch (error) {
    const code = readFailureCode(error);
    refuse?.({ ...error, code, message: error.message });
    return { accepted: false, code, cause: error };
  }
  const accepted = answer.status === 'accepted', diagnostic = answer.diagnostics?.[0];
  const code = accepted ? 'accepted' : inSpace('EventInjection', diagnostic?.code);
  if (!accepted) refuse?.({ ...diagnostic, code }, refusedDetail({ kind: request.kind ?? 'Inject', mount: request.mount }, diagnostic?.at));
  return { accepted, code, shown: injectionReading(code) };
}

export function submitView(session, view, node, entered, mounts, refuse) {
  const request = view?.submit?.(node, entered, { mounts });
  if (request && !request.code) return injectAtMount(session, request, refuse);
  const code = request?.code ?? submitCode;
  refuse?.({ code });
  return { accepted: false, code };
}

const unwrapped = value => value?.arm !== undefined ? value.value : value;
function commandTarget(command) {
  const at = verbOf(command.kind)?.at(command) ?? unwrapped(command.mount ?? command.actor ?? command.scope);
  if (typeof at === 'string') return at;
  if (at?.local !== undefined) return addressPath(at);
  if (at?.from) return `${addressPath(at.from.actor)}.${at.from.port} → ${addressPath(at.to.actor)}.${at.to.port}`;
  if (Array.isArray(at)) return '/' + scopeLabel(at).split(' / ').join('/');
}
export const refusalAt = value => typeof value === 'string' ? value : JSON.stringify(value, (_key, item) =>
  typeof item === 'bigint' ? (Number.isSafeInteger(Number(item)) ? Number(item) : String(item))
    : item instanceof Uint8Array ? [...item] : item);
const commandText = command => [command.kind, commandTarget(command)].filter(Boolean).join(' ');
export function refusedDetail(command, at) {
  const edit = command?.kind === 'Edit' ? command.commands : undefined;
  const named = !edit ? command : at?.command !== undefined ? edit[Number(at.command)]
    : edit.length === 1 ? edit[0] : undefined;
  const held = edit && named === undefined && edit.length ? `${edit.length} commands` : null;
  const place = edit ? at?.at : at;
  const parts = [named && commandText(named), held, place != null && `at ${refusalAt(place)}`].filter(Boolean);
  return parts.length ? parts.join(' · ') : undefined;
}

export async function writeEdit(writer, graph, history, commands, kept = slot => history.edited(slot)) {
  if (!commands.length) return;
  let slot;
  try {
    slot = history.watch(undoEntry(graph, commands));
    const moving = commands.some(command => command.kind === 'MoveToScope');
    const committed = await writer.submit(graph.anchor, commands, moving ? undefined : commit =>
      history.widen(slot, commit ? undoEntry(graph, commands, commit.delta) : { ...slot.entry, unread: true }));
    if (committed.status === 'unknown') return { refusal: { code: 'EDIT_LOST_UNKNOWN', message: committed.diagnostics[0].message } };
    if (committed.status !== 'accepted') {
      const answered = committed.diagnostics?.[0];
      return { refusal: { ...answered, at: answered?.at?.at ?? null, code: inSpace('Declaration', answered?.code) ?? 'EDIT_UNAVAILABLE' },
        detail: refusedDetail(committed.command, answered?.at) };
    }
    if (moving) history.widen(slot, slot.entry);
    kept(slot);
    return { folded: await committed.folded, commit: committed.value?.metadata };
  } catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
  finally { if (slot) history.unwatch(slot); }
}

export async function undoEdit(session, graph, history, from) {
  const slot = history.top(from);
  if (!slot) return { said: [{ code: from === 'undo' ? 'UNDO_EMPTY' : 'REDO_EMPTY' }] };
  await slot.widened;
  const ports = await boundaryPorts(session, graph, slot.entry);
  const { commands, report } = restore(graph, slot.entry, slot, ports);
  const said = [...new Set(report.map(r => r.code))].map(code =>
    ({ code, detail: [...new Set(report.filter(r => r.code === code).map(r => r.intent))].join(', ') }));
  if (!commands.length) {
    history.spent(from);
    return { said: said.length ? said : [{ code: 'UNDO_ALREADY_RESTORED' }] };
  }
  return { commands, kept: next => history.moved(from, next), said };
}

export async function admitActor(session, graph, scope, local, registration, config) {
  const result = await createActor(session, graph, scope, local, registration, config);
  if (result.missing) return result;
  if (result.status !== 'accepted') {
    const answered = result.diagnostics?.[0];
    return { refusal: { ...answered, code: inSpace('Query', answered?.code) ?? 'ADMISSION_UNAVAILABLE' },
      detail: refusedDetail({ kind: 'actor.create-admission', actor: { scope, local } }, answered?.at) };
  }
  return result;
}

export async function placedActor(session, graph, { scope, local, registration, config, wire, preprocess, place }) {
  const result = await admitActor(session, graph, scope, local, registration, config);
  if (result.refusal || result.missing) return result;
  const made = { address: result.value.actor.value };
  let edge = [];
  if (wire) {
    const side = wire.side === 'out' ? 'in' : 'out';
    const endpoint = primaryPort(result.ports[side], side);
    if (endpoint.refusal) return endpoint;
    const { port } = endpoint;
    edge = [wire.side === 'out' ? connect(graph, wire.node, wire.name, made, port.id, preprocess)
      : connect(graph, made, port.id, wire.node, wire.name, preprocess)];
  }
  const meant = meantConfig(graph.createInputs?.entries.get(registration.actor_type), config);
  const view = views.of(views.viewOf(undefined, registration.actor_type, meant).kind);
  const side = view.requestMount?.side ?? 'out', ports = result.ports[side];
  const port = view.requestMount?.port === undefined ? primaryPort(ports, side).port
    : ports.find(p => p.id === view.requestMount.port);
  const mount = view.traits.injects && port ? [mountRequest(made.address, port.id, graph.exportMounts)] : [];
  const put = place?.(result);
  return { commands: [result.value, ...(put ? [move(made, put.x, put.y)] : []), ...edge, ...mount] };
}
