import { inSpace, readFailureCode } from '../renderer/reasons.mjs';
import { viewer } from '../renderer/viewer.mjs';
import { readPreprocess, changeStep, changeCombinator, deliveryName } from '../renderer/combinators.mjs';
import { sameValue } from '@circular/protocol';
import { configure, dragMove, dragResize, rename, toggleFlag, landed, connect, retarget, retargetEndpoints, setWireAttrs, msToDelay, disconnect, primaryPort, removeActors, freshLocal, newPlace, mountRequest, foldIntoNewScope, foldIntoNewReplicator } from '../renderer/edit.mjs';
import { writeEdit, undoEdit, admitActor, placedActor, selectView, viewMountCommands, injectAtMount } from '../renderer/write-path.mjs';
import { paletteAvailability, unjudged } from '../renderer/catalog.mjs';
import { firstConfig, createStart, unwritten, valueOnPath, withValueOnPath, GRANT_APPROVAL } from '../renderer/config-fields.mjs';
import { key } from '../renderer/scene.mjs';
import { structural } from '../renderer/health-count.mjs';
import { latestEmission } from '../renderer/arrivals.mjs';
import { valueText } from '../renderer/value-text.mjs';
import { undoHistory, touchedKeys } from '../renderer/undo.mjs';
import { requestMount, submitCode } from '../renderer/view-form.mjs';
import { views } from '../renderer/views.mjs';
import { domId, hex } from '../renderer/query.mjs';
import { decideApproval, waitForAdoption } from '@circular/client';
import { exchangeLifecycle, transitionAnswer } from '../renderer/session.mjs';
import { bindHarness, refreshHarnessPath } from '../renderer/edit.mjs';
import { forgetReading } from '../renderer/harness-binding.mjs';

export function author({ session, daemon, connect: shellConnect, writer, graph, ended, laid, place, draw, inputs, measure, rebound, reread, drawn = () => graph().declared.root }) {
  const history = undoHistory();
  const node = id => graph().nodes.find(held => held.id === id);
  const wire = id => graph().edges.find(held => domId(held.id) === id);
  const wireable = (actor, side) => (actor?.[side] ?? []).filter(row => !(actor.type === 'agent' && row[0] === 'keys'));
  const primary = (actor, side) => primaryPort(wireable(actor, side), side, row => row[5]);
  const refused = (ending = ended()) => ({ refusal: { code: ending.code } });
  function sendEdit(commands, { kept, still } = {}) {
    if (ended()) return refused();
    if (still && !still()) return;
    return writeEdit(writer, graph(), history, commands, kept);
  }
  async function write(commands, still) {
    const answer = await sendEdit(commands, { still });
    if (answer === undefined || answer.refusal) return answer;
    return answer.folded ? true : { said: [{ code: 'accepted' }] };
  }
  function hold(id, kind, at) {
    const held = node(id);
    if (!held) return;
    viewer.hold(id, kind, at);
    place(domId(id), laid(held));
  }
  function release(id, kind) {
    viewer.release(id, kind);
    draw();
  }
  async function lower(id, kind, at, spell, minY) {
    if (ended()) { release(id, kind); return refused(); }
    const held = node(id);
    const put = held && kind === 'moves' ? landed(graph(), [{ node: held, at, minY }])[0].at : at;
    const commands = held ? spell(held, put) : [];
    if (!commands.length) { release(id, kind); return; }
    hold(id, kind, put);
    try { return await write(commands); }
    finally { viewer.release(id, kind, put); draw(); }
  }
  const lowered = async spell => {
    if (ended()) return refused();
    const commands = spell();
    if (commands?.refusal) return commands;
    if (commands?.length) return write(commands);
  };
  const availability = row => {
    const read = inputs();
    return paletteAvailability(row, read?.entries.get(row.actor_type), read ? read.diagnostic ?? undefined : 'CREATE_INPUTS_UNREAD');
  };
  function draft(type, from) {
    const g = graph(), out = from === undefined ? undefined : primary(node(from), 'out');
    if (out?.refusal) return out;
    const entry = inputs()?.entries.get(type);
    return { entry, config: createStart(entry, out?.port[1]), local: freshLocal(g, drawn(), type) };
  }
  const unfilled = (type, from) => {
    const { entry, config } = draft(type, from);
    return unwritten(entry?.missing, config).length > 0;
  };
  function box(type, at, config) {
    const g = graph(), scope = drawn(), local = freshLocal(g, scope, type), { size, print } = measure();
    const placed = newPlace(g, g.metrics, type, local, scope, at, undefined, { middle: true, config, size });
    const { card } = placed, width = placed.w, height = placed.h;
    return { x: placed.x, y: placed.y, width, height, id: card.id, card, print: (into, g, t) => print(card, { width, height }, into, g, t) };
  }
  async function admit(type, start) {
    if (ended()) return refused();
    const g = graph();
    try { return await admitActor(session, g, drawn(), start.local, { actor_type: type }, start.config); }
    catch (error) { return { refusal: { code: readFailureCode(error) } }; }
  }
  async function create(type, at, from, config, still) {
    if (ended()) return refused();
    const g = graph(), registration = g.catalog?.find(row => row.actor_type === type);
    if (!registration) return { refusal: { code: 'ADMISSION_UNAVAILABLE' } };
    const judged = availability(registration);
    if (!judged.enabled) return { refusal: { code: judged.code } };
    const origin = from === undefined ? undefined : node(from);
    const out = from === undefined ? undefined : primary(origin, 'out');
    if (out?.refusal) return out;
    const scope = drawn(), local = freshLocal(g, scope, type), { size } = measure();
    let placed;
    try {
      placed = await placedActor(session, g, { scope, local, registration,
        config: config ?? firstConfig(registration, inputs()?.entries.get(type), judged, out?.port[1]),
        wire: origin && { node: origin, side: 'out', name: out.port[0] },
        place: admitted => newPlace(g, g.metrics, type, local, scope, at, admitted, { middle: true, size }) });
    } catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
    if (placed.missing || placed.refusal) return placed;
    const written = await write(placed.commands, still);
    return written === true ? { placed: key(placed.commands[0].actor.value) } : written;
  }
  async function undone(from) {
    if (ended()) return refused();
    try {
      const answer = await undoEdit(session, graph(), history, from);
      if (!answer.commands) return { said: answer.said };
      const written = await sendEdit(answer.commands, { kept: answer.kept });
      if (written.refusal) return written;
      if (!written.folded) return { said: [{ code: 'accepted' }, ...answer.said] };
      return answer.said.length ? { said: answer.said } : true;
    } catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
  }
  const restepped = (id, change) => lowered(() => {
    const held = wire(id);
    if (!held) return { refusal: { code: 'INLET_UNWIRED' } };
    try {
      const command = change(held);
      return command?.refusal ? command : command ? [command] : undefined;
    } catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
  });
  const steps = edge => edge.attributes.preprocess ?? [];
  const holds = (edge, hold) => hold?.steps != null && sameValue(steps(edge), hold.steps);
  const unheld = () => ({ refusal: { code: 'EDIT_UNAVAILABLE' } });
  let kindsRead;
  const kinds = () => kindsRead ??= readPreprocess(session).then(entries => ({ entries }), error => ({ code: readFailureCode(error) }));
  async function stepDraft(id, hold, kind) {
    const read = await kinds();
    if (ended()) return refused();
    if (read.code) return { refusal: { code: read.code } };
    const entry = read.entries.find(row => row.kind === kind);
    if (!entry) return { refusal: { code: 'EDGE_PREPROCESS_STEP' } };
    if (id === null) return { entry, config: entry.draft, step: null };
    const held = wire(id);
    if (!held) return { refusal: { code: 'INLET_UNWIRED' } };
    if (hold === null) return { entry, config: entry.draft, step: null };
    const declared = steps(held)[hold.index];
    if (!holds(held, hold) || declared?.kind !== kind) return unheld();
    return { entry, config: declared.config, step: hold };
  }
  async function step(id, hold, kind, config) {
    const read = await kinds();
    return restepped(id, held => hold !== null && !holds(held, hold) ? unheld()
      : changeStep(held, hold === null ? null : hold.index, kind, config, (read.entries ?? []).map(row => row.kind)));
  }
  async function interrupt(verb, request) {
    const ending = ended(false);
    if (ending) return refused(ending);
    try {
      const answer = await exchangeLifecycle(session, verb, request);
      return answer.refusal ? { refusal: answer.refusal } : true;
    } catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
  }
  async function transition(send, scoped = true) {
    const ending = ended(scoped);
    if (ending) return refused(ending);
    let answer;
    try { answer = transitionAnswer(await send()); }
    catch (error) { answer = { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
    if (answer !== true) draw();
    return answer;
  }
  const waiting = new Map();
  function allowEdits({ nodeId, approvalPath }) {
    return lowered(() => {
      const held = node(nodeId);
      if (!held) return unheld();
      const config = held.declaration.config;
      if (!approvalPath?.length || valueOnPath(config, approvalPath) !== GRANT_APPROVAL.all) return [];
      return [configure(held, withValueOnPath(config, approvalPath, GRANT_APPROVAL.none))];
    });
  }
  function decide(row, decision, alwaysAllow) {
    const send = () => transition(() => decideApproval(session, { item: row.item, project: row.project, decision }), false);
    if (!alwaysAllow || decision !== 'Approve' || ended()) return send();
    const id = key(row.item);
    if (waiting.has(id)) return waiting.get(id).answer;
    const disposition = Promise.withResolvers(), stop = Promise.withResolvers();
    const wait = { nodeId: row.nodeId, observed: disposition.resolve, stop: stop.resolve };
    waiting.set(id, wait);
    const decided = send().then(answer => answer === true ? disposition.promise : answer);
    wait.answer = Promise.race([decided, stop.promise])
      .then(answer => answer === true ? allowEdits(row) : answer)
      .catch(error => ({ refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }))
      .finally(() => waiting.delete(id));
    return wait.answer;
  }
  async function bind(name, program, settings) {
    const answer = await transition(() => bindHarness(daemon, name, program, settings));
    if (answer === true) { forgetReading(); await rebound(); }
    return answer;
  }
  async function refreshPath() {
    const answer = await transition(() => refreshHarnessPath(daemon));
    if (answer === true) { forgetReading(); await rebound(); }
    return answer;
  }
  async function refreshHarness(name) {
    const answer = await refreshPath();
    if (answer !== true) return answer;
    const current = graph();
    const binding = current.bindings?.find(row => row.name === name);
    const candidate = current.found?.find(row => row.name === name);
    const target = binding?.program && binding.version?.status !== 'unsupported' ? binding.program
      : candidate?.found && candidate.version?.status !== 'unsupported' ? candidate.found
      : null;
    return target ? bind(name, target) : true;
  }
  const chooseProgram = name => ended() ? Promise.resolve(refused())
    : shellConnect ? shellConnect({ choose: 'program', name }) : Promise.resolve({ code: 'BRIDGE_UNAVAILABLE' });
  const opening = new Map();
  function triggerInfo(id) {
    const held = node(id);
    if (!held || held.type === 'form') return null;
    for (const [portId, , , , , , injectable] of held.in ?? []) {
      if (!injectable || (held.type === 'agent' && portId === 'keys')) continue;
      if (portId === 'bang') return { port: 'bang', label: 'Trigger', payload: null };
      if (portId === 'read') return { port: 'read', label: 'Read file', payload: null };
      if (portId === 'control' && held.type === 'file')
        return { port: 'control', label: 'Replay from start', payload: { op: 'replay_from_start' } };
    }
    return null;
  }
  async function trigger(id) {
    const ending = ended(false);
    if (ending) return refused(ending);
    const held = node(id), info = triggerInfo(id);
    if (!held || !info) return { refusal: { code: 'INLET_INJECTION_UNAVAILABLE' } };
    let mount = requestMount(held, graph().exportMounts, { side: 'in', port: info.port });
    if (!mount) {
      if (ended()) return refused();
      const cmd = mountRequest(held.address, info.port, graph().exportMounts);
      const answer = await sendEdit([cmd]);
      if (answer === undefined || answer.refusal) return answer;
      if (answer.commit?.recordsCursor) {
        const adoption = await waitForAdoption(session, answer.commit);
        if (adoption.status !== 'adopted') {
          return { refusal: { code: inSpace('Declaration', adoption.code) ?? 'EDIT_UNAVAILABLE' } };
        }
      }
      mount = requestMount(node(id) ?? held, graph().exportMounts, { side: 'in', port: info.port }) ?? cmd.mount.value;
    }
    if (!mount) return { refusal: { code: 'INLET_INJECTION_UNAVAILABLE' } };
    const result = await injectAtMount(session, { mount, payload: info.payload });
    return result.accepted ? true : { refusal: { code: result.code } };
  }
  async function duplicate(id) {
    if (ended()) return refused();
    const g = graph(), held = node(id);
    if (!held?.declaration) return;
    if (structural(held)) return { refusal: { code: 'CREATE_BY_GROUPING' } };
    const registration = g.catalog?.find(row => row.actor_type === held.type);
    if (!registration) return { refusal: { code: 'ADMISSION_UNAVAILABLE' } };
    const box = laid(held), at = { x: box.x + box.w / 2 + 40, y: box.y + box.h / 2 + 28 };
    const scope = drawn(), local = freshLocal(g, scope, held.type), { size } = measure();
    let placed;
    try {
      placed = await placedActor(session, g, { scope, local, registration,
        config: structuredClone(held.declaration.config),
        place: admitted => newPlace(g, g.metrics, held.type, local, scope, at, admitted, { middle: true, size }) });
    } catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE' } }; }
    if (placed.missing || placed.refusal) return placed;
    const actorAddr = placed.commands[0].actor.value;
    const cloneTarget = { id: key(actorAddr), address: actorAddr, presentation: {}, in: held.in, out: held.out };
    const extra = [];
    if (held.presentation?.size) extra.push(...dragResize(cloneTarget, Number(held.presentation.size.w), Number(held.presentation.size.h)));
    if (held.presentation?.view?.kind) extra.push(...selectView(cloneTarget, held.presentation.view.kind, g.exportMounts));
    const written = await write([...placed.commands, ...extra]);
    return written === true ? { placed: cloneTarget.id } : written;
  }
  function upstreamSample(edgeId, bridgeFromId, bridgeOut) {
    const edge = edgeId ? wire(edgeId) : null;
    const fromNode = edge ? node(edge.from) : bridgeFromId ? node(bridgeFromId) : null;
    const outPort = edge ? edge.out : bridgeOut;
    if (!fromNode) return null;
    const outFlow = (fromNode.out ?? []).find(r => r[0] === outPort)?.[1] ?? null;
    const declaredFields = outFlow?.kind === 'Known' && outFlow.flow?.item?.kind === 'Object'
      ? (outFlow.flow.item.fields ?? []).map(f => f.name) : [];
    const { row } = latestEmission(fromNode);
    let body = row && !row.result?.[0] ? row.body : undefined;
    if (body === undefined && fromNode.type === 'text' && fromNode.declaration?.config) {
      const cfg = fromNode.declaration.config;
      if (cfg.format === 'json' && typeof cfg.text === 'string') {
        try { body = JSON.parse(cfg.text); } catch { body = cfg.text; }
      } else if (typeof cfg.text === 'string') body = cfg.text;
    }
    const runtimeFields = body && typeof body === 'object' && !Array.isArray(body) && !(body instanceof Uint8Array)
      ? Object.keys(body) : [];
    const fields = [...new Set([...declaredFields, ...runtimeFields])].slice(0, 12);
    const preview = body !== undefined ? valueText(body).text.slice(0, 180) : null;
    if (!preview && !fields.length) return null;
    return { actorTitle: fromNode.title || fromNode.address?.local || '', port: outPort ?? '', preview, fields };
  }
  return {
    readOnly: ended,
    triggerInfo,
    trigger,
    duplicate,
    upstreamSample,
    removeMany: ids => lowered(() => {
      const nodes = ids.map(node).filter(Boolean);
      return nodes.length ? removeActors(graph(), nodes) : [];
    }),
    groupIntoPipeline: ids => lowered(() => {
      const g = graph(), nodes = ids.map(node).filter(Boolean);
      if (nodes.length < 2) return { refusal: { code: 'GROUP_REQUIRES_TWO_WINDOWS' } };
      const registration = g.catalog?.find(row => row.actor_type === 'pipeline_actor');
      if (!registration) return { refusal: { code: 'ADMISSION_UNAVAILABLE' } };
      const parent = drawn(), local = freshLocal(g, parent, 'pipeline_actor');
      return foldIntoNewScope(g, nodes, parent, local, registration);
    }),
    replicatorDraft: () => {
      if (ended()) return refused();
      const entry = inputs()?.entries.get('replicator');
      if (!entry) return { refusal: { code: 'CREATE_INPUTS_UNREAD' } };
      return { entry, config: structuredClone(entry.draft ?? { at: [], capacity: 16n, ttl: 60000n }) };
    },
    groupIntoReplicator: (ids, policy) => lowered(() => {
      const g = graph(), nodes = ids.map(node).filter(Boolean);
      if (nodes.length < 2) return { refusal: { code: 'GROUP_REQUIRES_TWO_WINDOWS' } };
      const registration = g.catalog?.find(row => row.actor_type === 'replicator');
      if (!registration) return { refusal: { code: 'ADMISSION_UNAVAILABLE' } };
      const parent = drawn(), local = freshLocal(g, parent, 'replicator');
      try { return foldIntoNewReplicator(g, nodes, parent, local, registration, policy); }
      catch (error) { return { refusal: { code: error.code ?? 'EDIT_UNAVAILABLE', message: error.message } }; }
    }),
    pause: force => interrupt('Pause', { mode: force ? 'ForcePause' : 'Pause' }),
    resume: () => interrupt('Resume', {}),
    decide,
    bind,
    refreshPath,
    refreshHarness,
    chooseProgram,
    reread: () => ended(false) ? undefined : reread(),
    hold, release,
    move: (id, at, minY) => lower(id, 'moves', at, (held, to) => dragMove(held, to.x, to.y), minY),
    resize: (id, at) => lower(id, 'sizes', at, (held, to) => dragResize(held, to.width, to.height)),
    rename: (id, typed) => lowered(() => { const held = node(id); return held && rename(held, typed); }),
    configure: (id, before, config, references) => lowered(() => {
      const held = node(id);
      if (!held || held.type !== before.actorType || !sameValue(held.declaration.config, before.config)
        || !sameValue(held.declaration.configRefs, before.configRefs)) return unheld();
      return [configure(held, config, references)];
    }),
    setView: (id, kind) => lowered(() => {
      const held = node(id);
      return held ? selectView(held, kind, graph().exportMounts) : unheld();
    }),
    toggleFlag: (id, flag) => lowered(() => {
      const held = node(id);
      return held ? [toggleFlag(held, flag)] : unheld();
    }),
    endpoints(from, to, out, inlet) {
      const a = node(from), b = node(to);
      if (!a || !b) return { refusal: { code: 'CONNECT_PORT_REQUIRED' } };
      let outPort = out, inPort = inlet, outFlow = null, inFlow = null;
      if (outPort === undefined || inPort === undefined) {
        const source = primary(a, 'out'), target = primary(b, 'in');
        if (target.refusal?.code === 'CONNECT_PORT_REQUIRED') return target;
        if (source.refusal) return source;
        if (target.refusal) return target;
        outPort = source.port[0]; outFlow = source.port[1];
        inPort = target.port[0]; inFlow = target.port[1];
      } else {
        outFlow = (a.out ?? []).find(r => r[0] === outPort)?.[1] ?? null;
        inFlow = (b.in ?? []).find(r => r[0] === inPort)?.[1] ?? null;
      }
      return { out: outPort, inlet: inPort, outFlow, inFlow };
    },
    ports(id, side) {
      const actor = node(id);
      if (!actor) return [];
      const rows = wireable(actor, side), { port } = primary(actor, side);
      const ordered = port ? [port, ...rows.filter(r => r !== port)] : rows;
      return ordered.map(([pid, flow, , label, , isPrimary]) => ({ id: pid, flow, label: label || pid, primary: !!isPrimary }));
    },
    connect: (from, to, out, inlet, preprocess = []) => lowered(() => {
      const a = node(from), b = node(to);
      if (!a || !b) return { refusal: { code: 'CONNECT_PORT_REQUIRED' } };
      if (out !== undefined && inlet !== undefined) return [connect(graph(), a, out, b, inlet, preprocess)];
      const source = primary(a, 'out'), target = primary(b, 'in');
      if (target.refusal?.code === 'CONNECT_PORT_REQUIRED') return target;
      if (source.refusal) return source;
      if (target.refusal) return target;
      return [connect(graph(), a, source.port[0], b, target.port[0], preprocess)];
    }),
    pairs(from, to) {
      const a = node(from), b = node(to);
      if (!a || !b) return [];
      const ordered = (actor, side) => {
        const rows = wireable(actor, side), { port } = primary(actor, side);
        return (port ? [port, ...rows.filter(row => row !== port)] : rows).map(([id]) => id);
      };
      const outs = ordered(a, 'out'), ins = ordered(b, 'in');
      return outs.flatMap(out => ins.map(inlet => ({ out, inlet })));
    },
    retarget: (id, inlet) => lowered(() => { const held = wire(id); return held && retarget(graph(), held, inlet); }),
    retargetWire: (id, out, inlet) => lowered(() => { const held = wire(id); return held && retargetEndpoints(graph(), held, out, inlet); }),
    wireSettings(id) {
      const held = wire(id);
      if (!held) return null;
      const { delay, policy } = held.attributes;
      const delayMs = Math.round(Number(delay.num) * 1000 / Number(delay.den));
      const delivery = deliveryName(policy.delivery);
      const capacity = policy.capacity !== undefined ? Number(policy.capacity) : 64;
      const fromNode = node(held.from);
      const outFlow = (fromNode?.out ?? []).find(r => r[0] === held.out)?.[1] ?? null;
      return { delayMs, delivery, capacity, outFlow };
    },
    setWireSettings: (id, patch) => lowered(() => {
      const held = wire(id);
      if (!held) return { refusal: { code: 'INLET_UNWIRED' } };
      const delay = patch.delayMs !== undefined ? msToDelay(patch.delayMs) : held.attributes.delay;
      let policy = held.attributes.policy;
      if (patch.delivery !== undefined || patch.capacity !== undefined) {
        const mode = patch.delivery ?? deliveryName(policy.delivery);
        const delivery = mode === 'BestEffortDropOldest' ? { mode: 'BestEffort', onFull: 'DropOldest' }
          : mode === 'BestEffortDropNewest' ? { mode: 'BestEffort', onFull: 'DropNewest' }
          : 'Lossless';
        const capacity = BigInt(patch.capacity ?? (policy.capacity !== undefined ? Number(policy.capacity) : 64));
        policy = { delivery, capacity };
      }
      return setWireAttrs(held, { delay, policy });
    }),
    disconnect: id => lowered(() => { const held = wire(id); return held && [disconnect(held)]; }),
    kinds, stepDraft, step,
    stepHold: (id, index) => { const edge = wire(id); return { index, steps: edge ? steps(edge) : null }; },
    restep: (id, hold, direction) => restepped(id, held => holds(held, hold) ? changeCombinator(held, hold.index, direction) : unheld()),
    rows: from => (graph().catalog ?? []).map(row => {
      const judged = availability(row);
      return { type: row.actor_type, label: row.label ?? row.actor_type, presentation_role: row.presentation_role, enabled: judged.enabled,
        code: !judged.enabled ? judged.code : from !== undefined ? unjudged : undefined,
        fill: !!(judged.enabled && judged.settings) && unfilled(row.actor_type, from) };
    }),
    draft: (type, from) => ended() ? refused() : draft(type, from),
    box, admit, create,
    remove: id => lowered(() => { const held = node(id); return held && removeActors(graph(), [held]); }),
    undo: () => undone('undo'),
    redo: () => undone('redo'),
    mount(id) {
      if (opening.has(id)) return opening.get(id);
      if (ended()) return Promise.resolve({ code: ended().code });
      const held = node(id), descriptor = held && views.of(held.viewKind.kind);
      if (!descriptor?.traits?.injects) return Promise.resolve({ code: submitCode });
      if (requestMount(held, graph().exportMounts, descriptor.requestMount)) return Promise.resolve(true);
      const commands = viewMountCommands(held, descriptor, graph().exportMounts);
      if (!commands.length) return Promise.resolve({ code: submitCode });
      const pending = write(commands).then(answer => {
        if (!answer?.refusal) return true;
        console.info(answer.refusal.code, ...[answer.refusal.message, answer.detail].filter(Boolean));
        return { code: answer.refusal.code };
      }).finally(() => opening.delete(id));
      opening.set(id, pending);
      return pending;
    },
    observed(commit) {
      history.observed(touchedKeys([...commit.edit.commands, ...(commit.delta ?? [])]));
      if (waiting.size) waiting.get(hex(commit.edit.commitId))?.observed(true);
    },
    records(records) {
      if (!waiting.size) return;
      for (const { system } of records) {
        if (system?.kind !== 'Answer' || typeof system.producer !== 'object' || system.result.status !== 'rejected') continue;
        const wait = waiting.get(hex(system.question));
        if (wait && wait.nodeId === key(system.producer)) {
          const [diagnostic] = system.result.diagnostics;
          wait.observed({ refusal: { ...diagnostic, code: inSpace('Declaration', diagnostic.code) } });
        }
      }
    },
    stopWaiting(ending) {
      for (const wait of waiting.values()) wait.stop(refused(ending));
    },
  };
}
