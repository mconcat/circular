import { actorIdentityFromValue } from '@circular/protocol/establishment';
import { binsRequest } from '../renderer/history.mjs';
import { deadLetterRows, projectJournal } from '../renderer/journal.mjs';
import { readTimelineBins } from '../renderer/session.mjs';
import { lensTransport } from '../renderer/replay.mjs';
import { identity, domId, journalRows } from '../renderer/query.mjs';
import { recordText, recordValue } from '../renderer/record-text.mjs';
import { codeText, reasonText, readFailureCode } from '../renderer/reasons.mjs';
import { recordedTime } from './time.mjs';

export default function install(canvas) {
  const box = canvas.el('section', 'float-journal');
  box.setAttribute('aria-label', 'Journal & Replay');
  box.hidden = true;
  const body = canvas.el('div', 'window-body');
  body.innerHTML = `<header class="jr-title"><strong>Journal &amp; Replay</strong><button type="button" aria-label="Close Journal">×</button></header>
    <div class="jr-transport"><b></b><output></output><button type="button">Return to live</button></div>
    <div class="jr-track"><div aria-hidden="true"></div><input aria-label="Recorded time" type="range" min="0" step="1"></div>
    <nav aria-label="Journal filter"><button type="button" aria-pressed="true">Scope events</button><button type="button" aria-pressed="false">Rejected</button></nav>
    <p role="status" hidden></p>
    <div class="jr-head"><span>Record</span><span>Actor / port</span><span>Time</span><span>Value / reason</span></div>
    <div class="jr-rows"></div><div class="jr-grip" aria-hidden="true"></div>`;
  box.append(body);
  canvas.stage.append(box);
  const find = selector => body.querySelector(selector);
  const title = find('header'), close = find('header button'), transport = find('.jr-transport');
  const mode = transport.querySelector('b'), instant = transport.querySelector('output'), live = transport.querySelector('button');
  const bins = find('.jr-track div'), slider = find('input'), rows = find('.jr-rows'), status = find('[role=status]');
  const filters = [...body.querySelectorAll('nav button')];
  let attachment, point, scale = 1, gesture, rejected = false, openedRow = null, drawn, renderState, submitting = false;
  let rangeKey, pendingBins, densityCode, actionCode, scrubPointer = null;
  const span = () => attachment?.source.head() ?? null;
  const scaleNow = () => canvas.cam.z / scale;
  function place() {
    if (box.hidden || !point) return;
    const at = canvas.proj(point.x, point.y);
    box.style.transform = `translate(${at.x}px, ${at.y}px) scale(${scaleNow()})`;
  }

  function toggle(at) {
    if (!box.hidden) {
      if (submitting) return false;
      if (attachment?.lens.lens) {
        void perform(() => attachment.lens.live(attachment.machine), () => {
          if (!attachment?.lens.lens) box.hidden = true;
        });
      } else box.hidden = true;
      return true;
    }
    box.hidden = false;
    const target = at && Number.isFinite(at.x) && Number.isFinite(at.y) ? canvas.proj(at.x, at.y) : null;
    const zoom = scaleNow();
    if (target || !(zoom >= 0.75 && zoom <= 1.35)) scale = canvas.cam.z;
    place();
    const rect = box.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
    if (target || !point || rect.left < stage.left || rect.top < stage.top || rect.right > stage.right || rect.bottom > stage.bottom) {
      scale = canvas.cam.z;
      const width = Math.min(point ? box.offsetWidth : 560, canvas.W - 24);
      const height = Math.min(point ? box.offsetHeight : 340, canvas.H - 52);
      box.style.width = width + 'px';
      box.style.height = height + 'px';
      const x = canvas.clamp(target?.x ?? (canvas.W - width) / 2, 12, Math.max(12, canvas.W - width - 12));
      const y = canvas.clamp(target?.y ?? (canvas.H - height) / 3, 16, Math.max(16, canvas.H - height - 24));
      point = canvas.unproj(x, y);
      place();
    }
    drawn = null;
    rangeKey = null;
    update();
    return true;
  }

  function grab(event, resize) {
    if (event.button !== 0 || event.target.closest('button')) return;
    event.preventDefault();
    const handle = event.currentTarget;
    gesture = { handle, id: event.pointerId, x: event.clientX, y: event.clientY, point, resize,
      w: box.offsetWidth, h: box.offsetHeight };
    handle.setPointerCapture(event.pointerId);
    box.classList.add('jr-held');
  }
  title.addEventListener('pointerdown', event => grab(event, false));
  find('.jr-grip').addEventListener('pointerdown', event => grab(event, true));
  box.addEventListener('pointermove', event => {
    if (gesture?.id !== event.pointerId) return;
    const dx = event.clientX - gesture.x, dy = event.clientY - gesture.y;
    if (gesture.resize) {
      box.style.width = Math.max(240, gesture.w + dx / scaleNow()) + 'px';
      box.style.height = Math.max(190, gesture.h + dy / scaleNow()) + 'px';
    } else point = { x: gesture.point.x + dx / canvas.cam.z, y: gesture.point.y + dy / canvas.cam.z };
    place();
  });
  box.addEventListener('lostpointercapture', event => {
    if (gesture?.id !== event.pointerId) return;
    gesture = null;
    box.classList.remove('jr-held');
    update();
  });
  box.addEventListener('wheel', event => event.stopPropagation(), { passive: true });
  box.addEventListener('pointerdown', event => event.stopPropagation());
  close.addEventListener('click', () => toggle());
  canvas.part('journal', { onFrame: place });

  function renderRows(reading) {
    const { page, nodes, problems, scope } = reading;
    const here = identity(scope), source = rejected ? problems?.rows : page?.items;
    if (drawn?.source === source && drawn?.nodes === nodes && drawn?.scope === here && drawn?.rejected === rejected) return;
    drawn = { source, nodes, scope: here, rejected };
    const items = (source ?? []).filter(row => row.actor && identity(actorIdentityFromValue(row.actor).scope) === here);
    const projected = rejected ? deadLetterRows(items.slice(-journalRows), nodes, domId, recordValue)
      : projectJournal({ items }, nodes, domId, recordValue, problems);
    const active = box.ownerDocument.activeElement;
    const focusKey = rows.contains(active) ? active.dataset.recordKey : undefined;
    let focusRow;
    const fragment = box.ownerDocument.createDocumentFragment();
    for (const row of projected.reverse()) {
      const key = identity([row.actor, row.index]);
      const entry = canvas.el('details', 'jr-entry'), line = canvas.el('summary', '');
      line.dataset.recordKey = key;
      if (key === focusKey) focusRow = line;
      const record = row.recordLabel ?? '#' + row.index;
      const time = row.timeReason || row.at === undefined ? '—' : recordedTime(attachment.source.clocks, row.at, true);
      const shownValue = row.port === '_lifecycle' && row.detail ? row.detail : recordText(row.value);
      for (const [index, text] of [record, [row.actorName, row.portLabel ?? row.port].filter(Boolean).join(' / '),
        time, [row.code != null && codeText(row.detailCode ?? row.code), shownValue].filter(Boolean).join(' · ')].entries()) {
        const cell = canvas.el('span', '');
        cell.textContent = text;
        cell.title = text;
        if (index === 2 && row.timeReason) cell.dataset.reason = row.timeReason;
        line.append(cell);
      }
      const detail = canvas.el('pre', '');
      entry.open = openedRow === key;
      const describe = () => { detail.textContent = [row.detail, JSON.stringify(row.record, null, 2)].filter(Boolean).join('\n'); };
      if (entry.open) describe();
      line.addEventListener('click', event => {
        event.preventDefault();
        rows.querySelector('details[open]')?.removeAttribute('open');
        entry.open = openedRow !== key;
        openedRow = entry.open ? key : null;
        if (entry.open) describe();
      });
      entry.append(line, detail);
      fragment.append(entry);
    }
    if (!projected.length) {
      const empty = canvas.el('div', 'jr-empty');
      empty.textContent = rejected ? 'No rejected inputs' : 'No scope events';
      if (!(rejected ? problems?.diagnostic : reading.diagnostic)) fragment.append(empty);
    }
    rows.replaceChildren(fragment);
    focusRow?.focus({ preventScroll: true });
  }

  function drawBins(answer) {
    const values = answer?.bins ?? [], max = Math.max(1, ...values.map(bin => Number(bin.count) + Number(bin.incidents)));
    bins.replaceChildren(...values.map(bin => {
      const bar = canvas.el('i', '');
      bar.style.height = Math.max(1, 100 * (Number(bin.count) + Number(bin.incidents)) / max) + '%';
      if (Number(bin.incidents)) bar.className = 'incident';
      return bar;
    }));
  }

  async function readBins(owned, request) {
    const token = pendingBins = {};
    rangeKey = request.key;
    densityCode = null;
    try {
      const answer = await readTimelineBins(owned.source.session, request.args);
      if (attachment === owned && pendingBins === token) drawBins(answer);
    } catch (error) {
      if (attachment === owned && pendingBins === token) { drawBins(null); densityCode = readFailureCode(error); }
    } finally {
      if (attachment === owned && pendingBins === token) {
        pendingBins = null;
        update();
      }
    }
  }
  function update() {
    if (box.hidden) return;
    const owned = attachment, held = owned?.lens.lens, end = held ? owned.machine.head : span();
    mode.textContent = held ? 'REPLAY' : 'LIVE';
    box.dataset.mode = held ? 'replay' : 'live';
    live.textContent = held ? 'Return to live' : 'Replay';
    slider.disabled = !owned || end == null || submitting;
    live.disabled = submitting || (!held && slider.disabled);
    close.disabled = submitting;
    const pos = owned && (held ? owned.lens.position(owned.machine) : end);
    instant.textContent = pos == null ? '—' : recordedTime(owned.source.clocks, pos, true);
    if (scrubPointer === null) {
      slider.max = String(Math.round((end ?? 0) * 1000));
      slider.value = String(Math.round((pos ?? 0) * 1000));
      slider.setAttribute('aria-valuetext', instant.textContent);
    }
    if (owned && end != null && !pendingBins) {
      const request = binsRequest([0, Math.max(end, .001)], Math.max(1, bins.clientWidth / 5));
      if (request && request.key !== rangeKey && !gesture) void readBins(owned, request);
    }
    const reading = owned?.source.reading();
    const code = actionCode ?? densityCode ?? (rejected ? reading?.problems?.diagnostic : reading?.diagnostic)
      ?? (!owned ? 'PIPELINE_UNCHOSEN' : end == null ? 'TIME_UNRECORDED' : null);
    if (code != null) {
      status.dataset.reason = codeText(code);
      status.textContent = [reasonText(code), codeText(code)].join(' · ');
    } else { delete status.dataset.reason; status.textContent = ''; }
    status.hidden = code == null;
    if (reading) renderRows(reading);
    else { rows.replaceChildren(); drawn = null; }
  }
  async function perform(action, after) {
    const owned = attachment;
    if (!owned || submitting) return;
    submitting = true;
    actionCode = null;
    update();
    try {
      await action();
      await renderState;
      if (attachment === owned) after?.();
    } catch (error) {
      if (attachment === owned) actionCode = readFailureCode(error);
    } finally {
      if (attachment === owned) { submitting = false; update(); }
    }
  }
  const win = box.ownerDocument.defaultView;
  slider.addEventListener('pointerdown', event => {
    if (event.button === 0 && scrubPointer === null) scrubPointer = event.pointerId;
  });
  function releaseSlider(event) {
    if (scrubPointer !== event.pointerId) return;
    scrubPointer = null;
    win.setTimeout(update, 0);
  }
  for (const type of ['pointerup', 'pointercancel'])
    win.addEventListener(type, releaseSlider, { capture: true, signal: canvas.signal });
  slider.addEventListener('change', () => {
    const time = Number(slider.value) / 1000;
    scrubPointer = null;
    void perform(() => attachment.lens.seek(attachment.machine, time));
  });
  live.addEventListener('click', () => void perform(() => attachment.historical
    ? attachment.lens.live(attachment.machine) : attachment.lens.seek(attachment.machine, Number(slider.value) / 1000)));
  filters.forEach((button, index) => button.addEventListener('click', () => {
    rejected = index === 1;
    filters.forEach((item, at) => item.setAttribute('aria-pressed', String(at === index)));
    openedRow = null;
    update();
  }));

  function attach(source) {
    attachment?.leave();
    renderState = undefined;
    let horizon;
    const machine = {
      get head() { return horizon ?? source.head() ?? 0; },
      show(view) {
        if (view.mode === 'live') horizon = undefined;
        else if (view.horizon !== undefined) horizon = view.horizon;
        renderState = source.changeLens(lens.lens).catch(error => {
          if (attachment === owned) actionCode = readFailureCode(error);
        });
        update();
      },
      refresh: update, endDrag() {},
    };
    const lens = lensTransport(() => source.session, {
      get observedHead() { return source.head() ?? 0; },
      hasRecorded: () => source.head() != null,
      recordedPosition: () => source.reading()?.page?.items?.reduce((at, row) =>
        Math.max(at, Number(row.observed_at_ms ?? 0) / 1000), 0) ?? 0,
      refuse(refusal) { actionCode = refusal.code; update(); },
    });
    const owned = attachment = { source, machine, lens,
      get historical() { return lens.lens !== null; },
      leave() {
        if (attachment !== owned) return;
        attachment = null;
        lens.leave();
        drawn = rangeKey = pendingBins = actionCode = densityCode = openedRow = null;
        submitting = false;
        scrubPointer = null;
        drawBins(null);
        update();
      },
    };
    update();
    return owned;
  }
  canvas.provide('journal', {
    attach, update, toggle,
    close: () => !box.hidden && toggle(),
    get open() { return !box.hidden; },
    get historical() { return Boolean(attachment?.historical); },
  });
}
