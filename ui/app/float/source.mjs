import { sameReading } from '../renderer/join-cell.mjs';
import { sameValue } from '@circular/protocol';
import { actorIdentityValue } from '@circular/protocol/establishment';
import { openSession, readApprovalQueue } from '../renderer/session.mjs';
import { readScene, readRuntime, instanceCells, prototypeScene, scopeSteps, readHealth, applyHealth, readPorts, applyPorts, viewContext, runPause, joined, observeActors, observedNodes, ORIGIN } from '../renderer/scene.mjs';
import { approvalRows } from '../renderer/approval-call.mjs';
import { readProblems, appendProblems, problemsForActor, wireProblems, wireIssue, failureCode, issueUnobserved } from '../renderer/wire-inspector.mjs';
import { isReservedIngress, isOwnOutcome } from '../renderer/arrivals.mjs';
import { wallClockOf } from '../renderer/wall-clock.mjs';
import { awaitsDaemon, resetsLiveReader, rejoinedAt, rejoinedFact } from '../renderer/attachment.mjs';
import { recordedTime } from './time.mjs';
import { placed, footprint } from '../renderer/layout.mjs';
import { clear } from '../renderer/placement.mjs';
import { readCreateInputs } from '../renderer/config-fields.mjs';
import { followCommits, applyCommit } from '../renderer/commits.mjs';
import { followRecords, followRoots, rootSite } from '../renderer/records.mjs';
import { latestObservation, recordedLatest } from '../renderer/latest.mjs';
import { arrivalWindow } from '../renderer/journal.mjs';
import { actorColumns, distribute, readInlets } from '../renderer/arrivals.mjs';
import { wirePairs, declaredEdge } from '../renderer/activity.mjs';
import { views } from '../renderer/views.mjs';
import { flagWords, nodeState } from '../renderer/node-state.mjs';
import { containerInside, structural, healthSet, healthReading } from '../renderer/health-count.mjs';
import { submitView, injectionReading } from '../renderer/write-path.mjs';
import { editor, carries } from '../renderer/edit.mjs';
import { viewer } from '../renderer/viewer.mjs';
import { author } from './author.mjs';
import { pipelineStep } from './parts/pipelines.mjs';
import { identity, actorKey, domId, hex, journalRows } from '../renderer/query.mjs';
import { reasonText, codeText, healthReasonCode, healthText, deadLetterReasonParts, unchosen, pauseLabel, forcePauseLabel, runningLabel, lifecycleLabel, lifeLabel, NOT_STANDING, PROTOTYPE, readFailureCode } from '../renderer/reasons.mjs';
import { interruptedOutcome, forcePauseBody } from '../renderer/record-words.mjs';
import { display } from '../renderer/record-text.mjs';
import { UNMEASURED } from '../renderer/card-size.mjs';
import { readHarnesses, readAccess, readCandidates, harnessNeeds } from '../renderer/harness-binding.mjs';
import { applicationOf } from '../renderer/authoring-forms.mjs';
import { approvalSummary, approvalWideningLines } from '../renderer/approval-summary.mjs';
import { projectDeadLetters } from '../renderer/journal.mjs';
import { reasonReading, valueText } from '../renderer/value-text.mjs';
import { hostRule } from '../renderer/view-terminal.mjs';
import { stepText, inletSettings } from '../renderer/combinators.mjs';
import { inletValues, preprocessStep } from '../renderer/arrivals.mjs';

function wireReading(node, edge, seen) {
  const key = declaredEdge(edge), steps = edge.attributes.preprocess ?? [];
  const latest = node.latest, arrivals = latest?.edgeArrivals, index = arrivals?.get(key);
  let held = seen.last.get(key);
  if (!held || held.steps !== steps && !sameValue(held.steps, steps)) held = { steps };
  else held.steps = steps;
  if (arrivals && held.since === undefined) held.since = index ?? -1n;
  seen.next.set(key, held);
  if (index === undefined) {
    const code = latest?.receivedCode ?? (arrivals ? 'ARRIVAL_UNOBSERVED' : 'VALUE_READING');
    return { last: { code }, judged: null };
  }
  const answer = node.preprocessed?.get(index);
  if (!answer) return { last: { code: 'VALUE_READING' }, judged: null };
  const read = inletValues(answer), value = read.values.at(-1);
  const failure = read.code ? read.failure : value?.failure ?? null;
  const last = { body: value?.body, failure, code: read.code ?? (failure && deadLetterReasonParts(failure).code) };
  return { last, judged: steps.length && answer.status === 'accepted' && read.code && index > held.since ? { code: read.code, ...preprocessStep(answer) } : null };
}

const unhex = text => new Uint8Array(text.match(/../g).map(pair => parseInt(pair, 16)));
const said = code => reasonReading({ code });

const token = (doc, name) => doc.defaultView.getComputedStyle(doc.documentElement).getPropertyValue(name).trim();
const look = Object.freeze({
  sheets: Object.freeze(['float/tokens.css', 'node_modules/@xterm/xterm/css/xterm.css']),
  css: 'html,body{margin:0;height:100%;overflow:hidden;touch-action:none;-webkit-text-size-adjust:100%;background:var(--term);font-variant-ligatures:none}'
    + `${hostRule}.xterm .xterm-viewport{background-color:var(--term)}`,
  theme: doc => ({ background: token(doc, '--term'), foreground: token(doc, '--term-fg'), cursor: token(doc, '--term-head'),
    cursorAccent: token(doc, '--term'), selectionBackground: token(doc, '--term-dim'), red: token(doc, '--tk-block') }),
});

function runState(graph, code) {
  const page = graph.healthPage, reading = healthReading(healthSet(graph, []), page, code);
  if (code != null || !reading.held) return { state: 'other', word: reasonText('unobserved') };
  const lifecycle = page.anchor?.lifecycle;
  if (lifecycle && lifecycle !== 'standing') return { state: 'other', word: lifecycleLabel(lifecycle) };
  if (reading.state === NOT_STANDING) return { state: 'other', word: lifeLabel(NOT_STANDING) };
  if (reading.pause) return reading.pause.force ? { state: 'forced', word: forcePauseLabel } : { state: 'paused', word: pauseLabel };
  return { state: 'running', word: runningLabel };
}
function refusals(graph) {
  const letters = issueUnobserved(graph.problems);
  const rows = [graph.healthDiagnostic != null && said(graph.healthDiagnostic),
    letters && { code: letters.code, text: letters.message },
    ...[graph.approvalsDiagnostic, graph.bindingsDiagnostic, graph.accessDiagnostic, graph.foundDiagnostic].map(code => code != null && said(code))]
    .filter(Boolean);
  return rows.filter((row, at) => rows.findIndex(other => other.code === row.code) === at);
}
function interruptions(page, nodes, restartMs) {
  const counts = new Map(nodes.filter(node => !structural(node)).map(node => [node.id, null]));
  for (const row of page?.items ?? []) {
    const id = actorKey(row.actor);
    if (!counts.has(id)) continue;
    if (isReservedIngress(row)) counts.set(id, forcePauseBody(row.body) && !(restartMs >= Number(row.observed_at_ms)) ? 0 : null);
    else if (counts.get(id) !== null && isOwnOutcome(row) && interruptedOutcome(row.body)) counts.set(id, counts.get(id) + 1);
  }
  return counts;
}

export async function start(canvas, { connect, frames, pipeline, ground, chose, first, again = false, clocks, windows, observing, ended, rejoin }) {
  let reconnecting = again;
  const refuse = (code, evidence, hadScreen = false) => {
    if (reconnecting && !hadScreen && awaitsDaemon(code)) return { connection: codeText(code) };
    ground.refuse(code, evidence); canvas.link({ observation: null, arrivals: null }); canvas.pipeline(null); return { connection: codeText(code) };
  };
  const opening = () => { if (reconnecting) return; ground.clear(); canvas.pipeline(null); canvas.link({ observation: said('ATTACHING'), arrivals: null }); };
  const named = typeof pipeline === 'string' && /^[0-9a-f]{64}$/.test(pipeline) ? pipeline : undefined;
  if (named) chose(named);
  opening();
  let daemon;
  try {
    if (!connect) return refuse('BRIDGE_UNAVAILABLE');
    const result = await connect(first);
    if (result.connection !== 'connected') return refuse(result.connection, result.evidence);
    daemon = await openSession(frames, result.attachment, { target: { kind: 'Daemon' } });
  } catch (error) { return refuse(readFailureCode(error), error.evidence); }
  const list = { items: null, code: null, wake: () => {} };
  const chooser = ground.pipelines;
  const ready = Promise.withResolvers();
  let stopRoots, stopScreen, chosenTurn = 0, attaching = Promise.resolve();
  const source = { daemon, list, project: named, session: null, open, stop() { stopRoots?.(); } };
  chooser.bind(source);
  async function open(project) {
    if (!chooser.current(source)) return false;
    const turn = ++chosenTurn;
    const current = () => turn === chosenTurn && chooser.current(source);
    const changing = source.project !== project;
    const from = changing && source.project ? pipelineStep(source.project, list) : null;
    if (changing) { reconnecting = false; canvas.call('settle'); }
    if (changing || stopScreen) canvas.use('hands')?.closeOverlays();
    stopScreen?.();
    stopScreen = null;
    list.wake = () => {};
    source.session = null;
    source.project = project;
    const local = chose(project) ?? {};
    canvas.provide('author', null);
    if (changing) {
      canvas.actors([]);
      canvas.wires([]);
      viewer.clear();
    }
    canvas.use('where').select(project, canvas.cam);
    opening();
    chooser.refresh();
    try {
      const attach = async () => {
        if (!current()) return;
        const result = await connect({ pipeline: true });
        if (!current()) return;
        if (result.connection !== 'connected') throw { code: result.connection, evidence: result.evidence };
        return openSession(frames, result.attachment, { target: { kind: 'Pipeline', project: unhex(project) } });
      };
      const answerSession = attaching.then(attach);
      attaching = answerSession.catch(() => {});
      const session = await answerSession;
      if (!current()) return false;
      source.session = session;
      function sessionEnded() {
        if (!current() || source.session !== session) return;
        source.session = null;
        canvas.provide('author', null);
        chooser.refresh();
      }
      const answer = await observe(canvas, session, { daemon, connect, refuse, ground, pipeline: project, list,
        clocks: local.clocks ?? clocks, windows: local.windows ?? windows, sessionEnded, ended, rejoin,
        observing(next) {
          let left = false;
          stopScreen = () => {
            if (left) return;
            left = true;
            next();
          };
          observing?.(stopScreen);
        } });
      if (current() && answer === true) reconnecting = false;
      if (current() && answer === true && from) canvas.use('fly')?.switched(from);
      return answer;
    } catch (error) {
      if (current()) source.session = null;
      return current() ? refuse(readFailureCode(error), error.evidence) : false;
    } finally {
      if (current()) chooser.refresh();
    }
  }
  const followed = followRoots(daemon, roots => {
    if (!chooser.current(source)) return;
    list.code = roots.code ?? null;
    if (roots.items) list.items = roots.items;
    chooser.refresh();
    list.wake();
    if (source.project) return;
    if (list.code != null) { chooser.offer(); ready.resolve(refuse(list.code)); return; }
    if (list.items.length === 1 && list.items[0].project) {
      ready.resolve(open(rootSite(list.items[0])));
      return;
    }
    ground.clear();
    canvas.link({ observation: null, arrivals: null });
    canvas.pipeline(null);
    chooser.offer();
    ready.resolve({ connection: list.items.length ? unchosen : 'PIPELINES_EMPTY' });
  });
  stopRoots = followed.leave;
  if (named) return open(named);
  return ready.promise;
}

const edgeKeys = new WeakMap();
function edgesByKey(edges) {
  let keyed = edgeKeys.get(edges);
  if (!keyed) {
    keyed = new Map();
    for (const edge of edges) {
      if (!keyed.has(edge.to)) keyed.set(edge.to, new Map());
      const into = keyed.get(edge.to), key = declaredEdge(edge);
      if (!into.has(key)) into.set(key, edge);
    }
    edgeKeys.set(edges, keyed);
  }
  return keyed;
}

const laid = node => {
  const preview = viewer.card(node.id).preview;
  return { x: preview?.moves?.x ?? node.x, y: preview?.moves?.y ?? node.y,
    w: preview?.sizes?.width ?? node.width, h: preview?.sizes?.height ?? node.height };
};

function observe(canvas, session, options) {
  const { daemon, connect, observing, refuse } = options;
  const writer = editor(session);
  let current, shown, past;
  const journal = canvas.use('journal');
  const channel = journal?.attach({
    session, clocks: options.clocks, head: () => {
      const arrival = current?.head(), restart = options.clocks.at()?.atMs;
      return restart == null ? arrival ?? null : Math.max(arrival ?? 0, restart / 1000);
    },
    reading: () => (past ?? shown)?.journal(), changeLens,
  });
  async function changeLens(lens) {
    canvas.use('hands')?.closeOverlays();
    past?.leave();
    past = null;
    if (!current) return;
    if (!lens) {
      current.activate();
      return;
    }
    const next = past = liveScreen(canvas, session, { ...options, windows: new Map(), writer, edits, present,
      lens: lens.handle, visible: () => past === next, historical: () => true });
    shown = undefined;
    options.ground.clear();
    canvas.actors([]);
    canvas.wires([]);
    canvas.pipeline(null);
    canvas.link({ observation: said('TIMELINE_UNREAD'), arrivals: null });
    try {
      await next.readPast(lens.at.cut, current.inputs());
      if (past === next) next.activate();
    } catch (error) {
      if (past !== next) return;
      const code = readFailureCode(error);
      canvas.link({ observation: said(code), arrivals: null });
      throw error;
    }
  }
  const displayed = () => shown ?? current;
  const edits = author({ session, daemon, connect, writer, graph: () => displayed().projection(),
    ended: scoped => channel?.historical ? { code: 'EDIT_UNAVAILABLE' }
      : displayed() ? displayed().handEnd(scoped) : { code: 'SUBSCRIPTION_ENDED' }, laid,
    place: (id, box) => canvas.place(id, box), draw: () => displayed()?.draw(), inputs: () => displayed()?.inputs(),
    drawn: () => displayed().address(), measure: () => displayed().measure(), rebound: () => displayed().rebound(), reread: () => displayed().reread() });

  function present(screen) {
    shown = screen;
    canvas.provide('author', edits);
  }
  return new Promise(resolve => {
    async function open() {
      current?.leave();
      const screen = current = liveScreen(canvas, session, { ...options, writer, edits, reopen: open, present, visible: () => !past, historical: () => Boolean(channel?.historical) });
      try {
        if (await screen.read() && screen === current) resolve(true);
      } catch (error) {
        if (screen !== current) return;
        screen.leave();
        options.sessionEnded();
        const code = readFailureCode(error);
        if (shown) options.ended?.(code, shown.head());
        resolve(refuse(code, error?.evidence, Boolean(shown)));
      }
    }
    observing?.(() => {
      past?.leave(); current?.leave();
      past = current = shown = null;
      channel?.leave();
      options.sessionEnded();
      resolve(false);
    });
    void open();
  });
}

function liveScreen(canvas, session, { daemon, pipeline: projectId, list, ground, clocks, windows, sessionEnded, ended: told, rejoin, writer, edits, reopen, present, lens, visible, historical }) {
  let graph, ended = null, arrivalsEnded = null, left = false, feed, standing = false, came = null;
  const sessions = { pipeline: session, daemon };
  const arrivals = arrivalWindow(session, journalRows, views.rows(), lens);
  const latest = latestObservation(session, async (ids, readWires) => {
    if (left) return;
    graph = latest.project(graph, ids);
    if (standing) draw(ids);
    if (readWires) await inViewOrder(async () => {
      if (left) return;
      const nodes = observedNodes(graph, ids);
      const columns = new Map(nodes.map(node => [node.id, node.arrivals]));
      const answers = await readInlets(session, nodes, undefined, columns, wireRows);
      if (left) return;
      graph = observeActors(graph, node =>
        nodes.some(read => read.address === node.address) ? answers.get(node.id) : undefined, ids);
      if (standing) draw(ids);
    });
  });
  let viewRead = Promise.resolve();
  const inViewOrder = read => (viewRead = viewRead.then(read, read));
  function syncLatest() {
    const drawn = drawing();
    const receiving = drawn.prototype ? [] : shown(undefined, drawn)
      .filter(node => views.of(node.viewKind.kind).latestReceived || incoming(node.id)?.size);
    return latest.sync(graph.nodes, new Set(receiving.map(node => node.id)));
  }
  async function readViews(first) {
    const emissions = syncLatest();
    if (!first) {
      const ports = await readPorts(session, []);
      if (left) return;
      graph = applyPorts(graph, ports);
    }
    await Promise.all([emissions, inViewOrder(async () => {
      const before = graph, page = first ?? graph.journalPage ?? { items: [] };
      const read = await views.read(session, before, page, undefined, wireRows);
      if (left) return;
      graph = observeActors(graph, node => {
        const was = before.observed.actors.get(node.id), now = read.observed.actors.get(node.id);
        if (now === was) return;
        return Object.fromEntries(Object.entries(now).filter(([key, value]) => value !== was?.[key]));
      });
      graph = views.page(graph, page);
    })]);
  }
  let stood;
  const firstScreen = new Promise(resolve => { stood = resolve; });
  const link = () => { if (!left && visible()) canvas.link({ observation: ended && said(ended.code), arrivals: arrivalsEnded && said(arrivalsEnded.code) }); };
  const measured = (node, ctx, state, prior) => canvas.call('size', node, ctx, state, prior);
  const stoppedRead = () => Object.assign(new Error('the drawing stopped while a window was measured'), { code: 'DISPLAY_FAILED' });
  const unrecorded = card => ({ ...card, latest: { emission: null, received: null } });
  const measure = () => {
    const ctx = { ...viewContext(graph), mounts: undefined };
    return {
      size: card => {
        const answer = measured(unrecorded(card), ctx, undefined, null);
        if (canvas.stopped) throw stoppedRead();
        return stand(card, answer);
      },
      print: (card, size, into, g, t) => canvas.call('print', unrecorded(card), ctx, size, into, g, t),
    };
  };
  const retirement = () => lens ? null : canvas.use('pipelines')?.retirement;
  const handEnd = (scoped = true) => {
    const retired = retirement();
    if (retired) return retired;
    if (canvas.signal.aborted || ended || left) return canvas.signal.reason ?? ended ?? { code: 'SUBSCRIPTION_ENDED' };
    const code = scoped && graph && drawing().code;
    return code ? { code } : null;
  };
  const stopHands = () => edits.stopWaiting(handEnd() ?? { code: 'SUBSCRIPTION_ENDED' });
  canvas.signal.addEventListener('abort', stopHands, { once: true });
  const where = canvas.use('where');
  function drawing(target = where.scope, shorten = true) {
    const root = graph.declared.root;
    const wanted = target ?? root;
    for (let address = wanted; ; address = address.slice(0, -1)) {
      const id = identity(address), scope = graph.scopes.find(held => held.id === id);
      if (scope || address.length <= root.length) {
        const code = address.some(segment => segment.of !== undefined) ? 'CELL_NOT_EDITABLE'
          : scope?.template ? 'PROTOTYPE_NOT_EDITABLE' : undefined;
        return { address, id, model: graph, code };
      }
      for (let n = address.length; n > root.length; n--) {
        const at = address.slice(0, n), proto = prototypeScene(graph, at);
        if (!proto || (n !== address.length && !proto.scopes?.some(scope => scope.id === id))) continue;
        return { address, id, model: proto.code ? { nodes: [], edges: [], scopes: [] } : proto,
          prototype: true, prototypeAddress: at, unread: proto.code, code: 'PROTOTYPE_NOT_EDITABLE' };
      }
      if (shorten && visible()) where.keep(address.slice(0, -1));
    }
  }
  const shown = (only, drawn = drawing()) => observedNodes(drawn.model, only).filter(node => node.scope === drawn.id);
  const contextOf = drawn => viewContext(drawn.prototype ? { ...drawn.model, createInputs: graph.createInputs } : graph);
  const incoming = (id, model = graph) => edgesByKey(model.edges).get(id);
  const steps = address => {
    const drawn = drawing(address, false);
    const scopes = drawn.prototype ? [...graph.scopes, ...drawn.model.scopes] : graph.scopes;
    return [{ address: graph.declared.root, ...pipelineStep(projectId, list) },
      ...scopeSteps({ declared: graph.declared, scopes }, drawn.address).map(step => ({
        address: step.address, name: step.segments.map(segment => segment.name ?? segment.of).join(' / '),
        key: step.segments.at(-1).of !== undefined ? String(step.segments.at(-1).key) : null,
        prototype: drawn.prototype && identity(step.address) === identity(drawn.prototypeAddress),
      }))];
  };
  function followPlace() {
    where.follow(() => {
      if (left || !visible()) return;
      project();
      showRecords();
      if (!lens) syncLatest();
    }, steps);
    list.wake = () => draw();
  }
  function wireRows(node) {
    const rows = [];
    const edges = incoming(node.id);
    for (const [key, index] of node.latest?.edgeArrivals ?? [])
      if (edges?.has(key)) rows.push({ actor: actorIdentityValue(node.address), index });
    return rows;
  }
  const head = () => {
    const at = arrivals.page?.items.reduce((latest, row) =>
      typeof row.observed_at_ms === 'bigint' && (latest === null || row.observed_at_ms > latest) ? row.observed_at_ms : latest, null);
    return at == null ? null : Number(at) / 1000;
  };
  const lastAt = () => { const at = head(); return at === null ? 'unrecorded' : recordedTime(clocks, at); };
  const back = ({ away, head: first }) => {
    const { at, restart } = rejoinedAt(away.held, first, wallClockOf(graph.healthPage?.anchor));
    const fact = rejoinedFact({ code: away.code, atText: '' });
    return { restarted: restart !== undefined, at: recordedTime(clocks, restart ?? at), code: fact.code, title: fact.title };
  };
  const pairs = page => { for (const pair of wallClockOf(page?.anchor)) clocks.observe(pair); };
  async function readQueue(held) {
    try { return { approvals: approvalRows(await readApprovalQueue(session), held ?? []), approvalsDiagnostic: null }; }
    catch (error) { if (error?.code === undefined) throw error; return { approvals: held, approvalsDiagnostic: error.code }; }
  }
  async function keep(name, read) {
    let value, code = null;
    try { value = await read(); } catch (error) { if (error?.code === undefined) throw error; code = error.code; }
    if (left) return;
    graph = code === null ? { ...graph, [name]: value, [`${name}Diagnostic`]: null } : { ...graph, [`${name}Diagnostic`]: code };
  }
  let reads = Promise.resolve();
  const inLine = read => (reads = reads.catch(() => {}).then(read));
  const readBindings = () => inLine(() => keep('bindings', () => readHarnesses(session)));
  const readNeeds = () => inLine(() => keep('access', () => readAccess(session)));
  const readFound = () => inLine(() => keep('found', () => readCandidates(daemon)));
  const readQueued = () => inLine(async () => {
    const queue = await readQueue(graph.approvals);
    if (!left) graph = { ...graph, ...queue };
  });
  async function rebound() {
    await Promise.all([readFound(), readBindings()]);
    draw();
  }
  async function reread() {
    await Promise.all([readBindings(), readFound()]);
    if (!left) project();
  }
  let arriving, following, finishOpening;
  const leave = () => {
    left = true;
    if (!lens) stopHands();
    canvas.signal.removeEventListener('abort', stopHands);
    stood(false);
    finishOpening?.();
    latest.leave();
    arriving?.stop();
    following?.stop();
    feed?.stop();
    if (!lens) writer.release();
  };
  function faceOf(node, drawn, inside) {
    const health = drawn.prototype ? PROTOTYPE : (structural(node) && inside ? inside.state : undefined) ?? node.health?.state ?? 'unobserved';
    const code = healthReasonCode(node);
    const issue = code == null ? null : { code: codeText(code), detail: node.health.detail };
    return { health, issue, flags: display(node.declaration.flags), activity: healthText({ health, issue }), recordedArrivals: node.recordedArrivals };
  }
  const stated = windows;
  for (const entry of stated.values()) entry.state = undefined;
  let wiresSeen = { last: new Map(), next: new Map() };
  const larger = (was, part) => part?.w === undefined ? (was?.w === undefined ? {} : { w: was.w, h: was.h })
    : { w: Math.max(was?.w ?? 0, part.w), h: Math.max(was?.h ?? 0, part.h) };
  function ensure(nodes, ctx, partial, drawn = drawing()) {
    const grown = [], again = ctx !== undefined;
    for (const node of nodes) {
      let entry = stated.get(node.id);
      if (!entry) stated.set(node.id, entry = {});
      if (entry.kind !== node.viewKind.kind) { entry.kind = node.viewKind.kind; entry.measured = entry.size = entry.plate = undefined; }
      if (entry.measured !== undefined && !again) continue;
      const answer = measured(node, ctx ??= contextOf(drawn), entry.state, entry.measured);
      if (canvas.stopped) return false;
      if (answer === entry.measured) continue;
      entry.measured = answer;
      const size = larger(entry.size, answer.face), plate = larger(entry.plate, answer.plate);
      if (sameReading(size, entry.size) && sameReading(plate, entry.plate)) continue;
      entry.size = size;
      entry.plate = plate;
      grown.push(node);
    }
    const standing = node => node.presentation?.fixed || stated.get(node.id).place;
    if (partial && nodes.every(standing) && grown.every(node => node.presentation?.fixed)) return true;
    if (partial) nodes = shown();
    for (const node of grown) {
      if (node.presentation?.fixed || !stated.get(node.id).place) continue;
      const mine = footprint(boxOf(node));
      if (nodes.some(other => other !== node && standing(other) && !clear(mine, footprint(boxOf(other)), 0))) stated.get(node.id).place = undefined;
    }
    if (nodes.every(standing)) return true;
    const held = new Map(nodes.filter(node => !node.presentation?.fixed && stated.get(node.id).place)
      .map(node => [node.id, stated.get(node.id).place]));
    for (const at of placed(nodes.map(boxOf), drawn.model.edges, ORIGIN, graph.metrics ?? UNMEASURED, held)) {
      const entry = stated.get(at.id);
      if (!at.presentation?.fixed && !entry.place) entry.place = { x: at.x, y: at.y };
    }
    return true;
  }
  function stand(node, measured, size = larger(undefined, measured?.face), plate = measured?.plate) {
    if (!measured) return node;
    const faced = size.w !== undefined && !node.presentation?.size;
    const box = { ...node, ...(measured.face ? { min: measured.min } : {}), ...(faced ? { width: size.w, height: size.h } : {}) };
    const room = canvas.use('window').room(Number(box.width), plate, measured);
    return { ...box, left: Math.max(node.left ?? 0, room.left), right: Math.max(node.right ?? 0, room.right), below: room.below };
  }
  function boxOf(node) {
    const { measured, size, plate, place } = stated.get(node.id) ?? {};
    return { ...stand(node, measured, size, plate), ...(place && !node.presentation?.fixed ? place : {}) };
  }
  function projection() {
    const drawn = drawing(), nodes = shown(undefined, drawn), ids = new Set(nodes.map(node => node.id));
    if (!ensure(nodes, undefined, false, drawn)) throw stoppedRead();
    return { ...drawn.model, nodes: drawn.model.nodes.map(node => ids.has(node.id) ? boxOf(node) : node) };
  }
  let scheduled = false, whole = false, some = new Set();
  const draw = touched => {
    if (left) return;
    if (touched) for (const id of touched) some.add(id);
    else whole = true;
    if (scheduled) return;
    scheduled = true;
    setTimeout(() => {
      const only = whole ? undefined : some;
      scheduled = whole = false;
      some = new Set();
      if (!left) project(only);
    }, 0);
  };
  let drawnId;
  function project(only) {
    if (!visible()) return;
    const stopped = ended ?? (graph.healthDiagnostic ? { code: graph.healthDiagnostic } : null);
    const retired = retirement();
    const seen = stopped ? lastAt() : undefined, pause = runPause(graph.healthPage);
    const drawn = drawing();
    canvas.use('journal')?.update();
    const went = drawnId !== undefined && drawn.id !== drawnId;
    if (went) canvas.use('hands')?.closeOverlays();
    if (drawn.id !== drawnId) only = undefined;
    const touched = only && !stopped && !pause?.force ? only : undefined;
    const nodes = shown(touched, drawn), context = contextOf(drawn);
    const ids = !only && new Set(nodes.map(node => node.id));
    if (ids) {
      const standing = new Set([...graph.nodes.map(node => node.id), ...ids]);
      for (const [id, entry] of stated) {
        if (!standing.has(id)) stated.delete(id);
        else if (!ids.has(id)) entry.state = undefined;
      }
      viewer.keep(id => standing.has(id));
    }
    const options = { ended: stopped && { code: stopped.code, at: seen }, pause };
    const run = stopped || !pause ? null : { force: pause.force };
    const cut = pause?.force ? interruptions(graph.journalPage, graph.nodes, wallClockOf(graph.healthPage?.anchor).at(-1)?.atMs) : null;
    let wired, dropped, chipped, asked, harnessUsers;
    if (ids) {
      wired = drawn.model.edges.filter(edge => ids.has(edge.from) && ids.has(edge.to));
      dropped = wireProblems(graph.problems);
      const drawnWires = new Set(wired.map(declaredEdge));
      chipped = new Set([...dropped].filter(([wire]) => drawnWires.has(wire)).flatMap(([, rows]) => rows));
      asked = (graph.approvals ?? []).filter(row => row.state === 'requested');
      harnessUsers = usersByHarness();
    }
    const states = [];
    for (const node of nodes) {
      let entry = stated.get(node.id);
      if (!entry) stated.set(node.id, entry = {});
      const inside = only || drawn.prototype ? undefined : containerInside(graph, node);
      const { asks, approvals, harness, failure, dropped, inner, webhook } = only ? entry.state : sheetFacts(node, asked, chipped, harnessUsers, inside);
      const interrupted = cut?.get(node.id) ?? null;
      const face = faceOf(node, drawn, inner);
      const state = { ...nodeState(face, false, options), flags: flagWords(face.flags), issue: face.issue, boundary: node.boundary, inner, retirement: retired,
        run: drawn.prototype ? null : run, interrupted: run ? interrupted : null, asks, approvals, harness, failure, dropped, webhook,
        last: stopped ? { ...nodeState(face, false, { pause }), issue: face.issue, run: pause ? { force: pause.force } : null, asks, interrupted } : null };
      if (!sameReading(state, entry.state)) { entry.state = state; states.push([domId(node.id), state]); }
    }
    const updating = only && !touched ? shown(only) : nodes;
    if (!ensure(updating, context, only)) return;
    const actors = updating.map(node => {
      const view = views.of(node.viewKind.kind), stood = boxOf(node), box = laid(stood);
      return { id: domId(node.id), name: node.title, ...box,
        inlets: node.ports.in.map(([port, , , label]) => label ?? port),
        incoming: incoming(node.id, drawn.model), state: stated.get(node.id).state,
        node: stood, viewContext: context, view,
        context: views.streamContext({ session, historical: historical(), live: !ended && !retired && !historical() && !drawn.prototype, code: retired?.code ?? ended?.code ?? (drawn.prototype ? drawn.code : undefined) ?? (historical() ? 'EDIT_UNAVAILABLE' : undefined), inject: entered => inject(node.id, entered),
          ensureMount: () => edits.mount(node.id), approvalCount: node.approvalCount, approvalCode: graph.approvalsDiagnostic, look }) };
    });
    if (only) {
      const kept = { last: wiresSeen.last, next: wiresSeen.last };
      const readings = [];
      for (const node of updating) {
        for (const edge of incoming(node.id)?.values() ?? []) if (stated.has(edge.from))
          readings.push({ id: domId(edge.id), ...wireReading(node, edge, kept) });
      }
      canvas.update(actors, readings);
      if (!touched) pipeline(cut, pause, seen);
      for (const [id, state] of states) canvas.state(id, state);
      return;
    }
    canvas.actors(actors, { went });
    drawnId = drawn.id;
    canvas.wires(wired.map(edge => {
      const node = nodes.find(node => node.id === edge.to);
      const flow = node?.ports.in.find(([port]) => port === edge.in)?.[1];
      const rows = dropped.get(declaredEdge(edge)), issue = wireIssue(rows);
      return { id: domId(edge.id), from: domId(edge.from), to: domId(edge.to), out: edge.out, in: edge.in,
        plane: flow?.flow?.kind === 'Signal' ? 'signal' : 'event', key: declaredEdge(edge),
        dropped: issue ? { count: issue.count, code: issue.failure, reason: rows.at(-1).reason } : null,
        steps: (edge.attributes.preprocess ?? []).map(step => ({ kind: step.kind, text: stepText(step) })),
        settings: inletSettings(edge.attributes), ...wireReading(node, edge, wiresSeen) };
    }));
    wiresSeen = { last: wiresSeen.next, next: new Map() };
    pipeline(cut, pause, seen);
    for (const [id, state] of states) canvas.state(id, state);
    if (ids) ground.scope(nodes.length === 0, graph.anchor.authoringRevision, { sessions, reread, found: graph.found, bound: graph.bindings,
      foundError: graph.foundDiagnostic, boundError: graph.bindingsDiagnostic }, drawn.unread);
  }
  function pipeline(cut, pause, seen) {
    const path = steps(where.scope);
    if (ended) canvas.pipeline({ state: 'other', word: '', interrupted: null, back: null, refused: [], path,
      ended: { code: codeText(ended.code), text: reasonText(ended.code), seen, pause } });
    else {
      const line = runState(graph, graph.healthDiagnostic), counts = cut && [...cut.values()];
      canvas.pipeline({ ...line, ended: null, refused: refusals(graph), back: came && rejoin.shown(pause) ? back(came) : null, path,
        interrupted: line.state === 'forced' && counts.every(count => count !== null) ? counts.reduce((sum, count) => sum + count, 0) : null });
    }
  }
  function sheetFacts(node, asked, chipped, harnessUsers, inside) {
    const id = domId(node.id);
    const jump = (address, name) => {
      const [first, ...rest] = address.scope.slice(node.address.scope.length);
      const names = rest.map(part => part.name ?? `${part.of} ${part.key}`);
      if (first?.of !== undefined) names.unshift(`${node.title} ${first.key}`);
      return { address: address.scope, id: domId(identity(address)), name: [...names, name].join(' / ') };
    };
    const summarize = (row, child) => ({ id: row.id, item: row.item, project: row.project,
      nodeId: child ? identity(row.emitter) : node.id,
      approvalPath: graph.declared.actors.has(child ? identity(row.emitter) : node.id) ? row.approvalPath : null,
      jump: child ? jump(row.emitter, graph.nodes.find(child => child.id === identity(row.emitter))?.title ?? row.emitter.local) : null,
      widenings: approvalWideningLines(row.widenings, graph.createInputs?.entries),
      ...approvalSummary(row.summary, graph.createInputs?.entries) });
    const own = asked.filter(row => row.actor === id);
    const approvals = [...own.map(row => summarize(row, false)), ...(inside?.requests ?? []).map(row => summarize(row, true))];
    const inner = inside && { state: inside.state, failed: inside.failures.length, approval: inside.requests.length,
      failures: inside.failures.map(child => ({ jump: jump(child.address, child.title), code: healthReasonCode(child),
        detail: child.health.detail, word: healthText({ health: child.health.state }) })) };
    const letters = problemsForActor(graph.problems, node.id), newest = letters.at(-1);
    const unwired = letters.filter(row => !chipped.has(row));
    const webhook = node.type === 'webhook' && typeof node.declaration?.config?.listen === 'string'
      ? `http://${node.declaration.config.listen}${node.declaration.config.path ?? '/'}` : null;
    return { asks: own.length, approvals, inner, harness: harnessOf(node, harnessUsers),
      failure: newest ? failureOf(node, newest, letters.length) : null,
      dropped: unwired.length ? droppedFact(unwired.at(-1), unwired.length) : null,
      webhook };
  }
  function nodeHarnessNames(node) {
    const names = graph.access ? harnessNeeds(graph.access, node).map(need => need.name) : [];
    if (names.length) return names;
    const declared = node.declaration?.actorType === 'agent' ? node.declaration?.config?.harness : undefined;
    return typeof declared === 'string' && declared ? [declared] : [];
  }
  function usersByHarness() {
    const users = new Map();
    for (const node of graph.nodes) {
      if (structural(node)) continue;
      for (const name of new Set(nodeHarnessNames(node))) {
        if (!users.has(name)) users.set(name, []);
        users.get(name).push(node.title);
      }
    }
    return users;
  }
  function harnessOf(node, harnessUsers) {
    const name = nodeHarnessNames(node)[0];
    if (!name) return null;
    const binding = graph.bindings?.find(row => row.name === name), candidate = graph.found?.find(row => row.name === name);
    const told = binding && applicationOf(binding);
    const application = !binding ? null
      : told === undefined ? { state: 'pending', reason: null, detail: null }
        : told && { state: told.state,
          reason: told.reason == null ? null : String(told.reason.value ?? told.reason), detail: told.detail?.code ?? null };
    return { name, program: binding?.program ?? null,
      found: candidate ? { path: candidate.found ?? null, version: candidate.version ?? null } : null,
      version: binding?.version ?? candidate?.version ?? null,
      application,
      users: harnessUsers.get(name) ?? [] };
  }
  function droppedFact(row, count) {
    return { count, code: failureCode(row), reason: row.reason };
  }
  function failureOf(node, newest, count) {
    const [row] = projectDeadLetters({ rows: [newest] }, [node], domId);
    return { record: row.recordLabel, port: row.portLabel ?? null, value: valueText(newest.subject).text, ...droppedFact(newest, count) };
  }
  function showRecords(only) {
    if (!visible()) return;
    for (const node of shown(only)) canvas.records(domId(node.id), node.arrivals.filter(row => typeof row.index === 'bigint'));
  }
  function end(code, reopening = false) {
    if (ended || left) return;
    ended = { code };
    if (!reopening) sessionEnded();
    stopHands();
    link();
    if (standing || reopening) told?.(code, head(), reopening);
    if (reopening) {
      if (standing) project();
      void reopen();
    } else if (graph) draw();
  }

  async function inject(id, entered) {
    const node = graph.nodes.find(held => held.id === id), view = node && views.of(node.viewKind.kind);
    const ending = historical() ? { code: 'EDIT_UNAVAILABLE' } : handEnd();
    const result = ending ? { accepted: false, code: ending.code }
      : await submitView(session, view, node, entered, graph.exportMounts);
    if (!left && view?.answered) {
      view.answered(id, result.shown ?? injectionReading(result.code));
      draw();
    }
    return result;
  }

  function activate() {
    if (left || !graph || !visible()) return;
    for (const entry of stated.values()) entry.state = undefined;
    present(screen);
    followPlace();
    if (standing && !lens) syncLatest();
    link();
    project();
    showRecords();
  }
  let journalOnly;
  async function readPast(cut, createInputs) {
    let page, diagnostic;
    try { page = await arrivals.read(); }
    catch (error) { page = error.page; diagnostic = readFailureCode(error); }
    if (left) return;
    page ??= { items: [] };
    let scene;
    try {
      scene = await readScene(session, [], undefined, () => page, undefined, lens, page.cut ?? cut,
        UNMEASURED, undefined, createInputs);
    } catch (error) {
      if (!left) journalOnly = { page, scope: where.scope ?? [], nodes: [],
        problems: await readProblems(session, journalRows, lens), diagnostic };
      throw error;
    }
    if (left) return;
    graph = await recordedLatest(session, scene, lens);
    graph = views.page(await views.read(session, graph, page, lens, wireRows), page);
    if (diagnostic != null) graph = { ...graph, journalDiagnostic: diagnostic };
    pairs(graph.healthPage);
  }
  const journal = () => journalOnly ?? (graph && ({ nodes: graph.nodes, scope: canvas.use('where')?.scope ?? graph.declared.root,
    page: graph.journalPage, problems: graph.problems, diagnostic: graph.journalDiagnostic ?? arrivalsEnded?.code ?? ended?.code }));
  const screen = { followPlace, address: () => drawing().address, read, readPast, activate, journal, leave, projection, head, handEnd, draw, inputs: () => graph?.createInputs, measure, rebound, reread };
  return screen;

  async function read() {
    let subscribed;
    const opened = new Promise(resolve => { subscribed = resolve; });
    finishOpening = subscribed;
    arriving = followRecords(session, null, async delivered => {
      if (!await firstScreen || left) return;
      const { page, fresh } = arrivals.append(delivered);
      if (!fresh.length) return;
      const touched = new Set(fresh.map(row => actorKey(row.actor)));
      const passages = [], participants = new Set(touched);
      for (const row of fresh) {
        if (row.kind !== 'actor_arrival' || !row.edge || !row.origin) continue;
        const key = identity(row.edge), edge = edgesByKey(graph.edges).get(actorKey(row.actor))?.get(key);
        if (!edge) continue;
        participants.add(edge.from);
        passages.push({ row, edge, key });
      }
      const columns = actorColumns(page, participants);
      if (passages.length) {
        const passagePage = { items: [...columns.values()].flat() };
        for (const { row, edge, key } of passages) {
          const delay = edge.attributes.delay, origin = identity(row.origin);
          const pair = wirePairs({ wire: domId(key), from: domId(edge.from), out: edge.out, declaredDelay: Number(delay.num * 1000n) / Number(delay.den) }, passagePage)
            .find(held => held.stamp === origin);
          if (visible() && pair && pair.arrived !== null) canvas.transit(domId(edge.id), { ...pair, row });
        }
      }
      const received = latest.batch(fresh);
      const answers = await inViewOrder(() => views.inlets(session, graph, page, { touched, columns }, wireRows));
      if (left) return;
      graph = latest.project(graph, touched, answers);
      graph = { ...views.page(distribute(graph, page, touched, columns), page, touched), journalPage: page };
      latest.received(received);
      showRecords(touched);
      draw(touched);
    }, (code, kind, reason) => {
      subscribed();
      if (resetsLiveReader(reason, !left)) return end(code, true);
      arrivalsEnded = { code };
      link();
    }, () => subscribed(), { target: 'actor.events', credit: BigInt(journalRows) });

    const followHealth = anchor => new Promise(resolve => {
      if (left) return resolve();
      finishOpening = resolve;
      following = followRecords(session, anchor.scope, async records => {
        if (!await firstScreen || left) return;
        edits.records(records);
        const health = await readHealth(session);
        await Promise.all([readQueued(), readBindings()]);
        if (left) return;
        let revision = graph.anchor.cursor;
        const runtime = await readRuntime(session, undefined, appendProblems(graph.problems, records), revision);
        while (!left && revision !== graph.anchor.cursor) {
          revision = graph.anchor.cursor;
          runtime.instances.cells = await instanceCells(session, runtime.instances, revision);
        }
        if (left) return;
        const changed = runtime.instances.cells !== graph.instances?.cells;
        graph = applyHealth(changed ? joined({ ...graph, ...runtime }) : { ...graph, ...runtime }, health);
        if (changed) await readViews();
        if (left) return;
        pairs(graph.healthPage);
        draw();
      }, (code, kind, reason) => {
        resolve();
        if (resetsLiveReader(reason, !left)) return end(code, true);
        end(code);
      }, () => resolve(), { live: true });
    });

    await opened;
    if (left) return false;
    let observed;
    const scene = await readScene(session, [], undefined, async () => (observed = await arrivals.read()), followHealth, undefined, undefined, UNMEASURED);
    const first = observed ?? scene.journalPage ?? { items: [] };
    const createInputs = await readCreateInputs(session);
    if (left) return false;
    graph = joined({ ...scene, createInputs });
    const [queue] = await Promise.all([readQueue(undefined), readBindings(), readNeeds(), readFound(), readViews(first)]);
    if (left) return false;
    graph = joined({ ...graph, ...queue });
    pairs(graph.healthPage);
    const fonts = canvas.stage.ownerDocument.fonts;
    await Promise.all([canvas.use('window').ready, fonts.load('400 12px "Circular Pretendard"'), fonts.load('400 12px "Circular Geist Mono"')]);
    if (left) return false;
    link();
    came = rejoin?.away() ? { away: rejoin.away(), head: head() } : null;
    if (came) rejoin.back(runPause(graph.healthPage));
    activate();
    standing = true;
    stood(true);
    latest.stood();

    const after = graph.anchor.cursor;
    feed = followCommits(session, graph.anchor, 0n, async commit => {
      if (left) return;
      if (commit.metadata.cursor <= after) { graph = applyCommit(graph, commit, { declarations: false }).graph; draw(); return; }
      const own = writer.authored(commit);
      const previous = graph.declared;
      const answer = applyCommit(graph, commit, { own });
      graph = answer.graph;
      for (const [id, preview] of viewer.previews())
        for (const [kind, at] of Object.entries(preview)) {
          const node = graph.nodes.find(held => held.id === id);
          if (carries(node && boxOf(node), at)) viewer.release(id, kind);
        }
      if (!own) edits.observed(commit);
      writer.observed(commit.metadata.cursor);
      const readsChanged = answer.changed && commit.delta.some(row => {
        if (row.kind !== 'SetPresentation') return true;
        if (!row.owner.actor) return false;
        const id = identity(row.owner.actor.value);
        return !sameValue(previous.actors.get(id)?.presentation?.view ?? null, graph.declared.actors.get(id)?.presentation?.view ?? null);
      });
      if (graph.instances?.cells.size) {
        const instances = graph.instances, cursor = graph.anchor.cursor;
        const cells = await instanceCells(session, instances, cursor);
        if (left) return;
        if (graph.anchor.cursor === cursor && graph.instances === instances)
          graph = joined({ ...graph, instances: { ...instances, cells } });
      }
      draw();
      if (readsChanged) {
        await Promise.all([readViews(), readNeeds(), readFound()]);
        draw();
      }
    }, code => { writer.release(); end(code); }, () => writer.following(after), floor => {
      graph = { ...graph, changeCursors: new Map() };
      return floor <= after + 1n;
    }, { catchUpTo: after });
    return true;
  }
}
