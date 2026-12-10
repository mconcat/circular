import { openSubscription } from '@circular/client/subscription';
import { sameValue } from '@circular/protocol';
import { actorIdentityValue } from '@circular/protocol/establishment';
import { requestMount, submitCode } from './view-form.mjs';
import { readActorEventState } from './session.mjs';
import { observeActors } from './scene.mjs';
import { actorKey, identity } from './query.mjs';
import { accepted, credited } from './records.mjs';
import { codeText, detailText, healthIssueCode, healthLabel, healthReasonCode, inSpace, lifecycleLabel, reasonText, readFailureCode } from './reasons.mjs';
import { runWords } from './record-words.mjs';
import { viewer } from './viewer.mjs';

const binding = Object.freeze({ side: 'in', port: 'keys' });
const applies = { actorType: 'agent', config: [{ path: ['transport'], equals: 'pty' }] };
const newer = (previous, row) => !previous || row.index > previous.index
  || (row.index === previous.index && (row.at?.[3]?.value ?? 0n) >= (previous.at?.[3]?.value ?? 0n));
export function terminalFacts(previous = {}, rows = []) {
  const facts = { ...previous };
  for (const row of rows) {
    const kind = row.body?.kind;
    const field = row.kind === 'actor_emission' && row.port === 'record' && (row.body_unreadable || kind === 'input_line') ? 'input'
      : row.kind === 'actor_arrival' && row.port === 'session' && (row.body_unreadable || ['session_opened', 'session_ended'].includes(kind)) ? 'session' : null;
    if (field && newer(facts[field], row)) facts[field] = row;
  }
  return facts;
}
const INPUT_INITIAL = Object.freeze({ index: -1n, body: Object.freeze({ kind: 'input_line', dirty: false }) });
export async function readTerminalFacts(session, graph, page, mine, lens) {
  const facts = new Map();
  await Promise.all(graph.nodes.filter(mine).map(async node => {
    try {
      facts.set(node.id, { terminalFacts: await readActorEventState(session, node.id, page?.cut, terminalFacts, { input: INPUT_INITIAL }, lens) });
    } catch (error) { facts.set(node.id, { terminalFacts: { code: readFailureCode(error) } }); }
  }));
  return observeActors(graph, node => facts.get(node.id));
}
export function terminalInput(node, { mounts, graph } = {}) {
  const anchor = graph?.healthDiagnostic == null ? graph?.healthPage?.anchor : null;
  const facts = { terminalAddress: node.address, terminalFacts: node.terminalFacts ?? {},
    terminalPlanRevision: anchor?.plan_revision?.value, terminalLifecycle: anchor?.lifecycle };
  if (node.health?.state === 'failed') {
    const { detail } = node.health, code = healthIssueCode({ detail, code: healthReasonCode(node) });
    facts.terminalFailure = { words: detailText(detail) || (code == null ? healthLabel('failed') : reasonText(code)), code };
  }
  if (mounts === undefined) return { ...facts, terminalBinding: [null, null] };
  const mount = requestMount(node, mounts, binding);
  return { ...facts,
    terminalBinding: [mount ?? null, mount ? graph?.changeCursors?.get(identity(['mount', mount])) ?? null : null],
    ...(mount ? { terminalMount: mount } : { terminalSubmitCode: submitCode }) };
}
export function terminalSubmission(node, bytes, { mounts }) {
  const mount = requestMount(node, mounts, binding);
  return mount === undefined ? { code: submitCode } : { kind: 'TypeKeys', mount, payload: bytes };
}
function readings(node) {
  const facts = node.terminalFacts ?? {}, { session, input } = facts;
  const unopened = Boolean(node.terminalFacts) && !facts.code && !session;
  const waiting = unopened && node.health?.state === 'waiting' ? healthReasonCode(node) : null;
  return { session, dirty: input?.body?.dirty, inputDetail: input?.body_unreadable, code: facts.code, unopened, waiting, failure: node.terminalFailure };
}
const screens = new WeakMap();
export const terminalScreen = frame => screens.get(frame);
function line(body, name, text, code) {
  const slot = body?.querySelector(`[data-terminal="${name}"]`);
  if (!slot) return;
  if (slot.textContent !== text) slot.textContent = text;
  slot.hidden = !text;
  if (code) slot.setAttribute('data-reason', codeText(code)); else slot.removeAttribute('data-reason');
}
const SESSION_WORDS = { session_opened: 'Session open', session_ended: 'Session ended' };
function sessionLine(facts) {
  if (facts.code) return { words: `Session unknown · ${reasonText(facts.code)}`, code: facts.code };
  if (facts.session?.body_unreadable) return { words: detailText(facts.session.body_unreadable), code: facts.session.body_unreadable.code };
  if (!facts.session) return facts.waiting == null ? { words: 'Session unknown' } : { words: reasonText(facts.waiting), code: facts.waiting };
  return { words: SESSION_WORDS[facts.session.body.kind], code: facts.session.body.reason };
}
function inputLine({ dirty, code, inputDetail }, dirtyWords, clearWords = '', showReason = false) {
  if (code) return { words: 'Input line unknown' + (showReason ? ` · ${reasonText(code)}` : ''), code };
  if (inputDetail) return { words: detailText(inputDetail), code: inputDetail.code };
  if (dirty === undefined) return;
  return { words: dirty ? dirtyWords : clearWords, code };
}
function writeFacts(body, node, source, context) {
  const facts = readings(node), historical = context?.historical, session = facts.failure ?? sessionLine(facts);
  const open = !facts.failure && !facts.code && facts.session?.body?.kind === 'session_opened';
  line(body, 'session', open ? '' : session.words, session.code);
  const depth = facts.dirty ? source?.mailbox?.(node) : null;
  const turns = depth?.rows?.filter(row => row.in === 'turn');
  const held = turns && turns.every(row => row.depth !== undefined)
    ? turns.reduce((sum, row) => sum + BigInt(row.depth), 0n) : undefined;
  const input = inputLine(facts, held > 0n ? `Queued wire prompts · ${held}` : '', '', Boolean(facts.failure));
  line(body, 'input', input?.words ?? '', input?.code);
  line(body, 'approvals', !historical && context?.approvalCode ? reasonText(context.approvalCode)
    : !historical && context?.approvals ? `Pending approvals: ${context.approvals}` : '', !historical && context?.approvalCode);
}
const sessionKey = row => row ? String(row.index) : null;
const sessionOpened = node => node.terminalFacts?.session?.body?.kind === 'session_opened'
  ? sessionKey(node.terminalFacts.session) : null;
function injectionFailure(node) {
  const answer = viewer.card(node.id).answers?.terminal;
  if (!answer || answer.code === 'accepted') return null;
  if ((node.terminalMount && !sameValue(node.terminalBinding, answer.binding))
    || (sessionOpened(node) && sessionOpened(node) !== answer.session)) {
    viewer.answer(node.id, 'terminal', undefined); return null;
  }
  return answer;
}
function writeStatus(screen) {
  const { node, context, body } = screen;
  const revision = node.terminalBinding?.[1];
  const applied = revision != null && node.terminalPlanRevision != null && node.terminalPlanRevision >= revision;
  const waiting = context.live && !context.historical && node.terminalMount && !applied;
  const enable = body.querySelector('[data-terminal="enable"]');
  enable.hidden = Boolean(node.terminalFailure || node.terminalMount) || !context.live || screen.context.historical;
  enable.disabled = Boolean(screen.enabling);
  const ended = !screen.mountFailure && screen.ended;
  const unavailable = screen.mountFailure || (!node.terminalMount && !node.terminalFailure);
  const answer = injectionFailure(node);
  const sourceless = !screen.mountFailure && sourceGone(screen, node);
  let text = '', code, cause;
  if (waiting) {
    const lifecycle = node.terminalLifecycle;
    if (lifecycle && lifecycle !== 'standing') {
      text = lifecycleLabel(lifecycle);
      code = lifecycle;
    } else text = runWords.waiting;
  } else if (!sourceless) {
    code = ended?.code ?? (unavailable ? submitCode : answer?.code);
    cause = ended?.reason ?? screen.mountFailure;
    if (ended) text = reasonText(ended.reason ?? ended.code);
    else if (unavailable) text = !screen.mountFailure && !enable.hidden ? '' : reasonText(screen.mountFailure ?? submitCode);
    else if (answer) text = answer.text ?? reasonText(answer.code);
  }
  line(body, 'status', text, code);
  const status = body.querySelector('[data-terminal="status"]');
  if (cause) status?.setAttribute('data-cause', codeText(cause));
  else status?.removeAttribute('data-cause');
  const enabled = Boolean(context.live && !context.historical && applied && !screen.mountFailure
    && !node.terminalFailure && !answer && !ended && screen.received
    && readings(node).session?.body?.kind !== 'session_ended');
  if (screen.term) screen.term.options.disableStdin = !enabled;
  if (screen.term?.textarea) screen.term.textarea.readOnly = !enabled;
  screen.enabled = enabled;
}
const healthRecord = node => node.health?.record?.value ?? null;
const sourceGone = (screen, node) => screen.ended?.reason === 'TargetGone' && readings(node).unopened;
const stale = screen => Boolean(screen.ready && sourceGone(screen, screen.node) && healthRecord(screen.node) !== screen.healthRecord);

const SIZE = 11, MONO = '"Circular Geist Mono", "Circular Pretendard", monospace';
export const HOST_INSET = Object.freeze({ x: 6, y: 4 });
export const hostRule = `.terminal-host{position:absolute;inset:${HOST_INSET.y}px ${HOST_INSET.x}px;touch-action:none}`;
const TAP_SLOP = 6;
const SIGNAL_CREDIT = 8n;
const HANGUL_CHAR = /[\u1100-\u11FF\u3130-\u318F\uA960-\uA97F\uAC00-\uD7AF\uD7B0-\uD7FF]/;
const MODIFIER_KEYS = new Set(['Shift', 'Control', 'Alt', 'Meta', 'CapsLock']);
const GRID = Object.freeze({ cols: 80, rows: 24 }), UNFOCUSED_CURSOR = 'outline';
function metricsAt(doc, size) {
  const context = doc.createElement('canvas').getContext('2d');
  context.font = `${size}px ${MONO}`;
  return context.measureText('W');
}
const advanceOf = metrics => metrics.width / SIZE;
function deviceCellHeight(metrics, dpr) {
  return Math.ceil((metrics.fontBoundingBoxAscent + metrics.fontBoundingBoxDescent) * dpr);
}
function gridFor(width, height, metrics, dpr) {
  const cols = Math.floor((width - 0.5) / metrics.width);
  const rows = Math.floor(Math.floor(height * dpr) / deviceCellHeight(metrics, dpr));
  if (Number.isFinite(cols) && cols >= 1 && Number.isFinite(rows) && rows >= 1) return { cols, rows };
}
function fitCell(width, height, cols, rows, advance, measure, dpr) {
  const rowHeight = Math.floor(height * dpr / rows);
  const size = (width - 0.5) / (cols * advance);
  if (rowHeight < 1 || size <= 0) return;
  const measureCell = fontSize => {
    const metrics = measure(fontSize);
    const deviceHeight = deviceCellHeight(metrics, dpr);
    return { fontSize, width: metrics.width, deviceHeight };
  };
  let hi = size;
  let cell = measureCell(size);
  while (cell.deviceHeight > rowHeight) {
    hi = cell.fontSize;
    cell = measureCell(hi * rowHeight / cell.deviceHeight);
  }
  if (cell.deviceHeight === 0) return;
  while (hi - cell.fontSize > 0.001) {
    const mid = measureCell((cell.fontSize + hi) / 2);
    if (mid.deviceHeight === 0) return;
    if (mid.deviceHeight <= rowHeight) cell = mid;
    else hi = mid.fontSize;
  }
  return { fontSize: cell.fontSize, width: cell.width, height: cell.deviceHeight / dpr };
}
function fit(screen) {
  const { term, host, cell } = screen;
  if (!term || !host || !cell) return;
  const dpr = screen.document.defaultView.devicePixelRatio || 1;
  const fitted = fitCell(host.clientWidth, host.clientHeight, term.cols, term.rows, cell,
    size => metricsAt(screen.document, size), dpr);
  if (fitted && term.options.fontSize !== fitted.fontSize) term.options.fontSize = fitted.fontSize;
}
function caret(body) {
  const doc = body.ownerDocument, slot = body.querySelector('.terminal-slot'), frame = slot.querySelector('iframe');
  const mark = doc.createElement('i');
  mark.hidden = true;
  mark.setAttribute('aria-hidden', 'true');
  mark.style.cssText = 'position:absolute;box-sizing:border-box;pointer-events:none;outline:1px solid var(--term-head);outline-offset:-1px';
  slot.append(mark);
  let metrics = null, closed = false;
  const put = () => {
    if (closed || !metrics) return;
    const dpr = doc.defaultView.devicePixelRatio || 1;
    const width = frame.clientWidth - 2 * HOST_INSET.x, height = frame.clientHeight - 2 * HOST_INSET.y;
    const grid = gridFor(width, height, metrics, dpr);
    const fitted = grid && fitCell(width, height, grid.cols, grid.rows, advanceOf(metrics), size => metricsAt(doc, size), dpr);
    mark.hidden = !fitted;
    if (mark.hidden) return;
    mark.style.left = `${slot.offsetLeft + slot.clientLeft + HOST_INSET.x}px`;
    mark.style.top = `${slot.offsetTop + slot.clientTop + HOST_INSET.y}px`;
    mark.style.width = `${fitted.width}px`;
    mark.style.height = `${fitted.height}px`;
  };
  const resized = new doc.defaultView.ResizeObserver(put);
  resized.observe(frame);
  void doc.fonts.load(`${SIZE}px ${MONO}`, 'W').then(() => { if (!closed) { metrics = metricsAt(doc, SIZE); put(); } });
  return () => { closed = true; resized.disconnect(); mark.remove(); };
}
function parentPoint(frame, event) {
  const box = frame.getBoundingClientRect(), scale = box.width / frame.offsetWidth || 1;
  return { clientX: box.left + event.clientX * scale, clientY: box.top + event.clientY * scale };
}

function bindScreenTouch(screen, signal) {
  const { frame, document: doc } = screen, parent = frame.ownerDocument.defaultView;
  const touches = new Map();
  let tap = null, tapped = false, sawTouch = false, ended = false;
  function enterTap() {
    if (!tapped || (sawTouch && !ended) || screen.closed) return;
    tapped = sawTouch = ended = false;
    screen.entered();
    if (screen.enabled && !screen.context.historical) screen.term?.focus();
  }
  function forward(type, event) {
    const target = frame.isConnected ? frame : parent;
    return target.dispatchEvent(new parent.PointerEvent(type, { bubbles: true, cancelable: true,
      pointerType: 'touch', pointerId: event.pointerId + 100000, isPrimary: false,
      button: 0, buttons: event.buttons, ...parentPoint(frame, event) }));
  }
  function pointer(event) {
    const isTouch = event.pointerType === 'touch';
    if (!isTouch && event.pointerType !== 'pen') return;
    const down = event.type === 'pointerdown';
    if (!down && !touches.has(event.pointerId)) return;
    touches.set(event.pointerId, event);
    if (down) {
      tapped = ended = false;
      tap = touches.size === 1 ? { x: event.clientX, y: event.clientY } : null;
    }
    const forwarded = isTouch ? forward(event.type, event) : true;
    if (!forwarded || (tap && Math.hypot(event.clientX - tap.x, event.clientY - tap.y) > TAP_SLOP)) tap = null;
    if (event.type === 'pointerup' || event.type === 'pointercancel') {
      tapped = event.type === 'pointerup' && !!tap;
      touches.delete(event.pointerId);
      tap = null;
      enterTap();
    }
  }
  const capture = { capture: true, passive: false, signal };
  for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel']) doc.addEventListener(type, pointer, capture);
  doc.addEventListener('touchstart', event => { sawTouch = true; event.preventDefault(); }, capture);
  doc.addEventListener('touchend', event => {
    event.preventDefault();
    ended = !event.touches.length;
    enterTap();
  }, capture);
  doc.addEventListener('touchcancel', event => { sawTouch = ended = false; if (!event.touches.length) tap = null; }, capture);
  signal.addEventListener('abort', () => {
    for (const event of touches.values()) if (event.pointerType === 'touch') forward('pointercancel', event);
    touches.clear();
  }, { once: true });
}
function bindTerminalIme(screen, signal) {
  const { host, term } = screen, textarea = term.textarea;
  const compView = host.querySelector('.composition-view');
  if (!textarea) return;
  const encoder = new TextEncoder(), capture = { capture: true, signal };
  let composing = false, sentLen = 0, imeKeyActive = false;

  const placeComp = () => {
    if (!compView) return;
    compView.style.left = textarea.style.left;
    compView.style.top = textarea.style.top;
    compView.style.height = textarea.style.height;
    compView.style.lineHeight = textarea.style.lineHeight;
    compView.style.fontFamily = term.options.fontFamily;
    compView.style.fontSize = `${term.options.fontSize}px`;
  };
  const paintPending = text => {
    if (!compView) return;
    if (!text) {
      compView.textContent = '';
      compView.classList.remove('active');
      return;
    }
    compView.textContent = text;
    placeComp();
    compView.classList.add('active');
  };
  const emitText = raw => {
    if (!raw) return;
    send(screen, encoder.encode(raw.normalize('NFC').replace(/\r?\n/g, '\r')));
  };
  const pendingTail = () => {
    if (textarea.value.length < sentLen) sentLen = textarea.value.length;
    return textarea.value.slice(sentLen);
  };
  const flushAll = (clear = false) => {
    const tail = pendingTail();
    if (tail) {
      emitText(tail);
      sentLen = textarea.value.length;
    }
    composing = false;
    paintPending('');
    if (clear) {
      textarea.value = '';
      sentLen = 0;
    }
  };
  const syncFromTextarea = () => {
    const tail = pendingTail();
    if (composing) {
      paintPending(tail);
      return;
    }
    if (!tail) {
      paintPending('');
      return;
    }
    const chars = Array.from(tail), last = chars[chars.length - 1];
    if (HANGUL_CHAR.test(last)) {
      if (chars.length > 1) {
        emitText(chars.slice(0, -1).join(''));
        sentLen = textarea.value.length - last.length;
      }
      paintPending(last);
      return;
    }
    emitText(tail);
    textarea.value = '';
    sentLen = 0;
    paintPending('');
  };

  const renderSub = term.onRender(() => { if (compView?.classList.contains('active')) placeComp(); });
  signal.addEventListener('abort', () => renderSub.dispose(), { once: true });

  host.addEventListener('keydown', event => {
    if (!screen.enabled || screen.context.historical) { imeKeyActive = false; return; }
    if (event.key === 'Escape' && (event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey
      && !event.isComposing && event.keyCode !== 229 && screen.context.exit) {
      if (composing || pendingTail().length > 0 || sentLen > 0) flushAll(true);
      return;
    }
    if (MODIFIER_KEYS.has(event.key)) return;
    const hasModifier = event.ctrlKey || event.altKey || event.metaKey;
    const tail = pendingTail(), hasPending = composing || tail.length > 0;
    const isHangulKey = !hasModifier && typeof event.key === 'string' && event.key.length === 1 && HANGUL_CHAR.test(event.key);
    const isEnter = (event.key === 'Enter' || event.code === 'Enter' || event.code === 'NumpadEnter') && !hasModifier;
    if (isEnter) {
      if ((event.isComposing || event.keyCode === 229) && hasPending) {
        imeKeyActive = true;
        event.stopPropagation();
        return;
      }
      if (hasPending || sentLen > 0) flushAll(true);
      return;
    }
    if (event.isComposing || event.keyCode === 229 || isHangulKey
      || (event.keyCode === 0 && event.key === 'Unidentified' && !hasModifier)) {
      imeKeyActive = true;
      event.stopPropagation();
      return;
    }
    if (hasPending && !hasModifier && (event.key === 'Backspace' || (typeof event.key === 'string' && event.key.length === 1))) {
      imeKeyActive = true;
      event.stopPropagation();
      return;
    }
    if (hasPending || sentLen > 0) flushAll(true);
  }, capture);

  host.addEventListener('keypress', event => {
    if (!screen.enabled || screen.context.historical) return;
    const hasModifier = event.ctrlKey || event.altKey || event.metaKey;
    if (imeKeyActive || composing || event.isComposing || event.keyCode === 229
      || (!hasModifier && typeof event.key === 'string' && HANGUL_CHAR.test(event.key))) {
      event.stopPropagation();
    }
  }, capture);

  host.addEventListener('keyup', event => {
    if (!screen.enabled || screen.context.historical) { imeKeyActive = false; return; }
    const wasIme = imeKeyActive;
    if (!MODIFIER_KEYS.has(event.key)) imeKeyActive = false;
    if (wasIme || composing || event.isComposing || event.keyCode === 229
      || (typeof event.key === 'string' && HANGUL_CHAR.test(event.key))) {
      event.stopPropagation();
    }
  }, capture);

  host.addEventListener('compositionstart', event => {
    if (!screen.enabled || screen.context.historical) return;
    event.stopPropagation();
    composing = true;
    if (textarea.value.length < sentLen) sentLen = textarea.value.length;
  }, capture);

  host.addEventListener('compositionupdate', event => {
    if (!screen.enabled || screen.context.historical) return;
    event.stopPropagation();
    paintPending(pendingTail() || event.data || '');
  }, capture);

  host.addEventListener('compositionend', event => {
    if (!screen.enabled || screen.context.historical) return;
    event.stopPropagation();
    composing = false;
    const tail = pendingTail();
    if (tail) {
      emitText(tail);
      sentLen = textarea.value.length;
    }
    paintPending('');
    queueMicrotask(() => {
      if (!composing && pendingTail().length === 0 && sentLen > 0) {
        textarea.value = '';
        sentLen = 0;
      }
    });
  }, capture);

  host.addEventListener('input', event => {
    if (!screen.enabled || screen.context.historical) return;
    if (!imeKeyActive && !composing && sentLen === 0 && !HANGUL_CHAR.test(textarea.value)
      && event.inputType !== 'insertReplacementText') return;
    event.stopPropagation();
    syncFromTextarea();
  }, capture);

  host.addEventListener('paste', () => {
    if (composing || pendingTail().length > 0 || sentLen > 0) flushAll(true);
  }, capture);

  textarea.addEventListener('blur', () => {
    imeKeyActive = false;
    if (composing || pendingTail().length > 0 || sentLen > 0) flushAll(true);
  }, { signal });
}
async function openScreen(screen, opening) {
  const { frame } = screen, doc = screen.document = frame.contentDocument, parent = frame.ownerDocument;
  screen.window = doc.defaultView;
  const { signal } = screen.listeners = new AbortController();
  screen.window.addEventListener('focus', screen.entered, { signal });
  bindScreenTouch(screen, signal);
  doc.head.replaceChildren();
  doc.documentElement.dataset.theme = parent.documentElement.dataset.theme ?? '';
  const look = screen.context.look;
  const sheets = look.sheets.map(href => new Promise((resolve, reject) => {
    const link = doc.createElement('link'); link.rel = 'stylesheet'; link.href = new URL(href, parent.baseURI).href;
    link.onload = resolve; link.onerror = () => reject(Object.assign(new Error('READ_UNAVAILABLE'), { code: 'READ_UNAVAILABLE' }));
    doc.head.append(link);
  }));
  const style = doc.createElement('style');
  style.textContent = look.css;
  doc.head.append(style);
  const [{ Terminal }] = await Promise.all([import('@xterm/xterm'), ...sheets]);
  await doc.fonts.load(`${SIZE}px ${MONO}`, 'W한');
  if (screen.closed || screen.opening !== opening || frame.contentDocument !== doc) return;
  const host = screen.host = doc.createElement('div'); host.className = 'terminal-host'; doc.body.append(host);
  screen.cell = advanceOf(metricsAt(doc, SIZE));
  screen.term = new Terminal({ fontFamily: MONO, fontSize: SIZE, lineHeight: 1, cursorBlink: false,
    cols: GRID.cols, rows: GRID.rows, cursorInactiveStyle: UNFOCUSED_CURSOR,
    scrollback: 0, disableStdin: true, theme: look.theme(parent) });
  screen.term.open(host);
  const textarea = screen.term.textarea;
  if (textarea) {
    textarea.readOnly = !screen.enabled;
    textarea.enterKeyHint = 'enter';
    textarea.setAttribute('autocapitalize', 'off');
    textarea.setAttribute('autocorrect', 'off');
    textarea.spellcheck = false;
    bindTerminalIme(screen, signal);
  }
  screen.context.stood?.();
  screen.term.attachCustomKeyEventHandler(event => {
    if (event.key !== 'Escape' || !(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey
      || event.isComposing || event.keyCode === 229 || !screen.context.exit) return true;
    event.preventDefault(); event.stopPropagation();
    if (event.type === 'keydown' && !event.repeat) screen.context.exit();
    return false;
  });
  screen.term.onData(data => send(screen, new TextEncoder().encode(data)));
  screen.term.onBinary(data => send(screen, Uint8Array.from(data, c => c.charCodeAt(0))));
  const wheel = event => {
    const canvasWheel = screen.context.enter && frame.closest('.node:not([data-key-owner])');
    if (!event.ctrlKey && !event.metaKey && !canvasWheel) {
      if (screen.term.modes.mouseTrackingMode === 'none') {
        event.preventDefault(); event.stopImmediatePropagation();
      }
      return;
    }
    event.preventDefault(); event.stopImmediatePropagation();
    frame.dispatchEvent(new parent.defaultView.WheelEvent('wheel', { bubbles: true, cancelable: true,
      deltaX: event.deltaX, deltaY: event.deltaY, deltaMode: event.deltaMode, ctrlKey: event.ctrlKey, metaKey: event.metaKey,
      ...parentPoint(frame, event) }));
  };
  doc.addEventListener('wheel', wheel, { passive: false, capture: true, signal });
  screen.resized = new doc.defaultView.ResizeObserver(() => { fit(screen); void reportSize(screen); });
  screen.resized.observe(host);
  fit(screen); writeStatus(screen);
  return true;
}
function send(screen, bytes) {
  if (!screen.enabled || screen.closed || screen.context.historical || injectionFailure(screen.node)) return;
  const { node } = screen, binding = node.terminalBinding, session = sessionOpened(node);
  void Promise.resolve(screen.context.inject(bytes)).catch(error => ({ accepted: false, code: readFailureCode(error) }))
    .then(result => {
      if (!result.accepted) viewer.answer(node.id, 'terminal', { code: result.code, text: result.shown?.text, binding, session });
      if (!screen.closed) writeStatus(screen);
    });
}
async function reportSize(screen) {
  const { signal, node, host } = screen;
  if (!signal?.subscription || screen.closed || !screen.context.live || screen.context.historical
    || readings(node).session?.body?.kind === 'session_ended') return;
  const grid = gridFor(host.clientWidth, host.clientHeight, metricsAt(screen.document, SIZE), screen.window.devicePixelRatio || 1);
  if (!grid || (signal.reported?.cols === grid.cols && signal.reported.rows === grid.rows)) return;
  signal.reported = grid;
  const { cols, rows } = grid, binding = node.terminalBinding, session = sessionOpened(node);
  let code;
  try {
    const answer = await screen.context.session.interactions.resizeTerminal({ actor: node.terminalAddress, cols, rows });
    if (answer.status === 'accepted') return;
    code = inSpace('EventInjection', answer.diagnostics[0].code);
  } catch (error) { code = readFailureCode(error); }
  viewer.answer(node.id, 'terminal', { code, text: reasonText(code), binding, session });
  if (!screen.closed) writeStatus(screen);
}
function stopSignal(screen) {
  const signal = screen.signal;
  screen.signal = null;
  signal?.cancel(); signal?.subscription?.release();
}
async function follow(screen) {
  const previous = screen.signal;
  stopSignal(screen);
  const signal = { subscription: null }, gone = new Promise(resolve => { signal.cancel = () => resolve(null); });
  screen.signal = signal; screen.ended = null; screen.received = false; screen.healthRecord = healthRecord(screen.node);
  writeStatus(screen);
  try {
    signal.opening = (async () => {
      await previous?.opening?.catch(() => {});
      if (screen.closed || screen.signal !== signal) return null;
      return openSubscription(screen.context.session, {
        target: 'agent.signal', args: actorIdentityValue(screen.node.terminalAddress), initialCredit: SIGNAL_CREDIT });
    })();
    const subscription = signal.subscription = await signal.opening;
    if (screen.closed || screen.signal !== signal) return;
    accepted(subscription.ack);
    void reportSize(screen);
    screen.term.reset();
    const queue = [];
    let wakeWriter = null, failStream = null, doneReceiving = false;
    const failed = new Promise(resolve => { failStream = resolve; });
    let creditChain = Promise.resolve();

    const writer = (async () => {
      while (!screen.closed && screen.signal === signal) {
        if (!queue.length) {
          if (doneReceiving) break;
          await Promise.race([new Promise(resolve => { wakeWriter = resolve; }), gone]);
          wakeWriter = null;
          continue;
        }
        const first = queue.shift();
        const cols = Number(first.cols), rows = Number(first.rows);
        const parts = [first.bytes];
        let count = 1n, total = first.bytes.byteLength;
        while (queue.length && Number(queue[0].cols) === cols && Number(queue[0].rows) === rows) {
          const next = queue.shift();
          parts.push(next.bytes);
          total += next.bytes.byteLength;
          count += 1n;
        }
        let merged = parts[0];
        if (parts.length > 1) {
          merged = new Uint8Array(total);
          let offset = 0;
          for (const part of parts) { merged.set(part, offset); offset += part.byteLength; }
        }
        if (screen.term.cols !== cols || screen.term.rows !== rows) {
          screen.term.resize(cols, rows); fit(screen);
        }
        await Promise.race([new Promise(resolve => screen.term.write(merged, resolve)), gone]);
        if (screen.closed || screen.signal !== signal) break;
        if (!screen.received) { screen.received = true; writeStatus(screen); }
        creditChain = creditChain.then(() => {
          if (screen.closed || screen.signal !== signal) return null;
          return credited(subscription, count);
        }).catch(error => { failStream(error); });
      }
    })();

    try {
      while (!screen.closed && screen.signal === signal) {
        const item = await Promise.race([
          subscription.receive(Infinity).then(frame => ({ frame })),
          gone.then(() => ({ gone: true })),
          failed.then(error => { throw error; }),
        ]);
        if (item?.gone || screen.closed || screen.signal !== signal) break;
        if (subscription.ended) {
          screen.ended = { code: inSpace('Subscription', subscription.ended.code), reason: subscription.ended.reason };
          break;
        }
        const { frame } = item;
        if (!frame) continue;
        if (frame.arm !== 'Signal') throw Object.assign(new Error('SUBSCRIPTION_ANSWER_UNEXPECTED'), { code: 'SUBSCRIPTION_ANSWER_UNEXPECTED' });
        queue.push(frame.payload);
        while (!screen.closed && screen.signal === signal) {
          const next = await subscription.receive(0);
          if (!next) break;
          if (next.arm !== 'Signal') throw Object.assign(new Error('SUBSCRIPTION_ANSWER_UNEXPECTED'), { code: 'SUBSCRIPTION_ANSWER_UNEXPECTED' });
          queue.push(next.payload);
        }
        wakeWriter?.();
        if (subscription.ended) {
          screen.ended = { code: inSpace('Subscription', subscription.ended.code), reason: subscription.ended.reason };
          break;
        }
      }
    } finally {
      doneReceiving = true;
      wakeWriter?.();
      await writer;
      await creditChain;
    }
  } catch (error) {
    if (!screen.closed && screen.signal === signal) screen.ended = { code: readFailureCode(error) };
  } finally {
    signal.subscription?.release();
    signal.subscription = null;
    if (!screen.closed && screen.signal === signal) { if (stale(screen)) void follow(screen); else writeStatus(screen); }
  }
}
export function streamTerminal(card, node, context) {
  const frame = card.querySelector('iframe.terminal-screen'), body = frame.closest('.node-viewer');
  const screen = { frame, body, node, context, term: null, closed: false, received: false, enabled: false };
  screens.set(frame, screen);
  screen.entered = () => screen.context.enter?.();
  const start = async () => {
    const opening = screen.opening = {};
    screen.ready = false;
    try {
      const opened = await openScreen(screen, opening);
      if (opened && !screen.closed && screen.opening === opening) {
        screen.ready = true; screen.sessionRecord = sessionKey(screen.node.terminalFacts?.session); void follow(screen);
      }
    } catch (error) {
      if (!screen.closed && screen.opening === opening) { screen.ended = { code: readFailureCode(error) }; writeStatus(screen); }
    }
  };
  const loaded = () => {
    if (screen.closed || frame.contentDocument === screen.document) return;
    screen.listeners?.abort();
    stopSignal(screen); screen.resized?.disconnect(); screen.term?.dispose(); screen.term = null;
    void start();
  };
  frame.addEventListener('load', loaded);
  void start();
  const enable = body.querySelector('[data-terminal="enable"]');
  const focus = () => {
    if (!screen.term) return screen.document?.hasFocus() ?? false;
    if (!screen.enabled && frame.ownerDocument.documentElement.classList.contains('hp-coarse')) return false;
    screen.term.focus();
    return true;
  };
  const enableTyping = async () => {
    screen.context.enter();
    screen.enabling = true; writeStatus(screen);
    try {
      const result = await screen.context.ensureMount();
      if (result !== true && !screen.node.terminalMount) screen.mountFailure = result?.code ?? submitCode;
    } catch (error) { if (!screen.node.terminalMount) screen.mountFailure = error.code ?? 'EDIT_UNAVAILABLE'; }
    finally {
      screen.enabling = false;
      if (!screen.closed) writeStatus(screen);
    }
  };
  enable.addEventListener('click', enableTyping);
  return {
    focus,
    update(node, context) {
      screen.node = node; screen.context = context;
      if (node.terminalMount) screen.mountFailure = null;
      const row = node.terminalFacts?.session, key = sessionKey(row);
      if (screen.ready && row?.body?.kind === 'session_opened' && key !== screen.sessionRecord) {
        screen.sessionRecord = key; void follow(screen);
      } else if (stale(screen)) void follow(screen);
      if (screen.document) {
        const theme = frame.ownerDocument.documentElement.dataset.theme ?? '';
        if (theme !== screen.document.documentElement.dataset.theme) {
          screen.document.documentElement.dataset.theme = theme;
          if (screen.term) screen.term.options.theme = context.look.theme(frame.ownerDocument);
        }
      }
      writeFacts(body, node, context.source, context); writeStatus(screen);
    },
    close() {
      screen.closed = true; screen.enabled = false; stopSignal(screen);
      frame.removeEventListener('load', loaded);
      enable.removeEventListener('click', enableTyping);
      screen.listeners?.abort();
      screen.resized?.disconnect(); screen.term?.dispose(); screens.delete(frame);
      screen.document?.body.replaceChildren();
    },
  };
}
export function updateTerminal(card, node, _t, source) {
  const body = card.querySelector('.node-viewer[data-viewer="terminal"]');
  if (!body) return;
  const context = source?.viewStream?.(node), historical = context?.historical;
  line(body, 'history', historical ? 'Screen not recorded — the terminal plane is live only' : '');
  const enable = body.querySelector('[data-terminal="enable"]');
  if (enable) enable.hidden = historical || !context?.live || Boolean(node.terminalFailure || node.terminalMount);
  const frame = body.querySelector('iframe');
  if (frame) frame.hidden = historical;
  writeFacts(body, node, source, context);
  const standing = Boolean(enable && !enable.hidden);
  if (historical) line(body, 'status', '');
  else if (!context?.live || !screens.has(frame)) line(body, 'status', context?.code ? reasonText(context.code)
    : node.terminalSubmitCode && !standing && !node.terminalFailure ? reasonText(submitCode) : '', context?.code ?? node.terminalSubmitCode);
}

export default {
  kind: 'terminal', defaultFor: [applies], when: [applies], requestMount: binding,
  traits: { interactive: true, inlineSettings: false, injects: true },
  size: { width: 640, height: 384, min: 244 }, painter: false,
  floating: { keys: true, material: 'screen', crop: true, caret },
  render: () => '<button type="button" data-terminal="enable" hidden>Enable typing</button>'
    + '<div class="terminal-slot"><iframe class="terminal-screen" title="PTY screen"></iframe>'
    + '<p class="terminal-status" data-terminal="history" hidden></p></div>'
    + '<div class="terminal-foot">'
    + ['session', 'approvals', 'status'].map(name => `<p class="terminal-status" data-terminal="${name}" hidden></p>`).join('')
    + '<div class="terminal-input"><p class="terminal-status" data-terminal="input" hidden></p></div></div>',
  glance: {
    cells: node => {
      const facts = readings(node);
      return { session: sessionLine(facts),
        input: inputLine(facts, 'Unsubmitted input', 'Input line clear') };
    }, reduced: ['session', 'input'], names: ['session'],
  },
  input: terminalInput,
  surfaceInput: ({ node }, ctx) => terminalInput(node, ctx),
  page: (node, page) => ({ terminalFacts: terminalFacts(node.terminalFacts,
    page.items.filter(row => row.actor && actorKey(row.actor) === node.id)) }),
  read: readTerminalFacts, update: updateTerminal, stream: streamTerminal,
  submit: terminalSubmission,
};
