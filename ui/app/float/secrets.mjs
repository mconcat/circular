import { codeText, reasonText, readFailureCode } from '../renderer/reasons.mjs';

export default function install(canvas, { connect } = {}) {
  const box = canvas.el('section', 'float-secrets');
  box.setAttribute('aria-label', 'Secrets Vault');
  box.hidden = true;
  const body = canvas.el('div', 'window-body');
  body.innerHTML = `<header class="sc-title"><strong>Secrets Vault</strong><button type="button" aria-label="Close Secrets">×</button></header>
    <form class="sc-form" data-hand autocomplete="off">
      <input name="name" type="text" placeholder="SECRET_NAME" aria-label="Secret name" spellcheck="false" autocomplete="off" />
      <input name="value" type="password" placeholder="Secret value (write-only, 0600)" aria-label="Secret value" autocomplete="new-password" />
      <button type="submit" class="primary">Save</button>
    </form>
    <p role="status" hidden></p>
    <div class="sc-head"><span>Name</span><span>In config</span><span></span></div>
    <div class="sc-rows"></div>
    <div class="sc-grip" aria-hidden="true"></div>`;
  box.append(body);
  canvas.stage.append(box);

  const find = sel => body.querySelector(sel);
  const title = find('header'), close = find('header button'), formEl = find('form');
  const nameInput = formEl.elements.name, valueInput = formEl.elements.value, saveBtn = formEl.querySelector('button');
  const status = find('[role="status"]'), rows = find('.sc-rows');
  const askBridge = request => (connect ?? box.ownerDocument.defaultView?.circularConnection)?.(request);

  let point = null, scale = 1, gesture = null, busy = false, names = [], noticeCode = null;
  const scaleNow = () => canvas.cam.z / scale;
  function place() {
    if (box.hidden || !point) return;
    const at = canvas.proj(point.x, point.y);
    box.style.transform = `translate(${at.x}px, ${at.y}px) scale(${scaleNow()})`;
  }

  function setStatus(code) {
    noticeCode = code;
    if (code != null) {
      status.dataset.reason = codeText(code);
      status.textContent = reasonText(code);
      status.dataset.tone = code === 'SECRET_SAVED' || code === 'SECRET_DELETED' ? 'ok' : 'err';
      status.hidden = false;
    } else {
      delete status.dataset.reason;
      delete status.dataset.tone;
      status.textContent = '';
      status.hidden = true;
    }
  }

  function renderRows() {
    const frag = box.ownerDocument.createDocumentFragment();
    if (!names.length) {
      const empty = canvas.el('div', 'sc-empty', reasonText('SECRETS_EMPTY'));
      empty.dataset.reason = 'SECRETS_EMPTY';
      frag.append(empty);
      rows.replaceChildren(frag);
      return;
    }
    for (const secretName of names) {
      const row = canvas.el('div', 'sc-row');
      const keyCell = canvas.el('code', 'sc-name', secretName);
      keyCell.title = secretName;
      const refCell = canvas.el('code', 'sc-ref', JSON.stringify(secretName));
      refCell.title = `Use ${JSON.stringify(secretName)} in actor secret fields · stored at <state>/secrets/${secretName} (mode 0600)`;
      const acts = canvas.el('div', 'sc-acts');
      const replaceBtn = canvas.el('button', '', 'Update');
      replaceBtn.type = 'button';
      replaceBtn.disabled = busy;
      replaceBtn.addEventListener('click', () => {
        nameInput.value = secretName;
        valueInput.value = '';
        valueInput.focus({ preventScroll: true });
      });
      const delBtn = canvas.el('button', 'danger', 'Delete');
      delBtn.type = 'button';
      delBtn.disabled = busy;
      delBtn.addEventListener('click', () => { void removeSecret(secretName); });
      acts.append(replaceBtn, delBtn);
      row.append(keyCell, refCell, acts);
      frag.append(row);
    }
    rows.replaceChildren(frag);
  }

  function setBusy(next) {
    busy = next;
    nameInput.disabled = valueInput.disabled = saveBtn.disabled = busy;
    renderRows();
  }

  async function refresh(keepNotice = false) {
    const ask = askBridge;
    if (!ask) { setStatus('BRIDGE_UNAVAILABLE'); return; }
    setBusy(true);
    if (!keepNotice) setStatus(null);
    try {
      const answer = await ask({ secrets: { op: 'list' } });
      if (answer?.code) {
        setStatus(answer.code);
      } else if (Array.isArray(answer?.names)) {
        names = answer.names;
      }
    } catch (error) {
      setStatus(readFailureCode(error));
    } finally {
      setBusy(false);
    }
  }

  async function saveSecret(event) {
    event.preventDefault();
    if (busy) return;
    const name = nameInput.value.trim(), value = valueInput.value;
    if (!name || !value.length) { setStatus('SECRET_INPUT_INVALID'); return; }
    const ask = askBridge;
    if (!ask) { setStatus('BRIDGE_UNAVAILABLE'); return; }
    setBusy(true);
    setStatus(null);
    try {
      const answer = await ask({ secrets: { op: 'set', name, value } });
      valueInput.value = '';
      if (answer?.code) {
        setStatus(answer.code);
      } else {
        nameInput.value = '';
        setStatus('SECRET_SAVED');
        await refresh(true);
        return;
      }
    } catch (error) {
      valueInput.value = '';
      setStatus(readFailureCode(error));
    }
    setBusy(false);
  }

  async function removeSecret(name) {
    if (busy) return;
    const ask = askBridge;
    if (!ask) { setStatus('BRIDGE_UNAVAILABLE'); return; }
    setBusy(true);
    setStatus(null);
    try {
      const answer = await ask({ secrets: { op: 'delete', name } });
      if (answer?.code) setStatus(answer.code);
      else {
        setStatus('SECRET_DELETED');
        await refresh(true);
        return;
      }
    } catch (error) {
      setStatus(readFailureCode(error));
    }
    setBusy(false);
  }

  function toggle(at) {
    if (!box.hidden) {
      if (busy) return false;
      box.hidden = true;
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
      const width = Math.min(point ? box.offsetWidth : 460, canvas.W - 24);
      const height = Math.min(point ? box.offsetHeight : 290, canvas.H - 52);
      box.style.width = `${width}px`;
      box.style.height = `${height}px`;
      const x = canvas.clamp(target?.x ?? (canvas.W - width) / 2, 12, Math.max(12, canvas.W - width - 12));
      const y = canvas.clamp(target?.y ?? (canvas.H - height) / 3, 16, Math.max(16, canvas.H - height - 24));
      point = canvas.unproj(x, y);
      place();
    }
    void refresh(false);
    return true;
  }

  function grab(event, resize) {
    if (event.button !== 0 || event.target.closest('button')) return;
    event.preventDefault();
    const handle = event.currentTarget;
    gesture = { handle, id: event.pointerId, x: event.clientX, y: event.clientY, point, resize,
      w: box.offsetWidth, h: box.offsetHeight };
    handle.setPointerCapture(event.pointerId);
    box.classList.add('sc-held');
  }

  title.addEventListener('pointerdown', event => grab(event, false));
  find('.sc-grip').addEventListener('pointerdown', event => grab(event, true));
  box.addEventListener('pointermove', event => {
    if (gesture?.id !== event.pointerId) return;
    const dx = event.clientX - gesture.x, dy = event.clientY - gesture.y;
    if (gesture.resize) {
      box.style.width = `${Math.max(300, gesture.w + dx / scaleNow())}px`;
      box.style.height = `${Math.max(200, gesture.h + dy / scaleNow())}px`;
    } else point = { x: gesture.point.x + dx / canvas.cam.z, y: gesture.point.y + dy / canvas.cam.z };
    place();
  });
  box.addEventListener('lostpointercapture', event => {
    if (gesture?.id !== event.pointerId) return;
    gesture = null;
    box.classList.remove('sc-held');
  });
  box.addEventListener('wheel', event => event.stopPropagation(), { passive: true });
  box.addEventListener('pointerdown', event => event.stopPropagation());
  box.addEventListener('dblclick', event => event.stopPropagation());
  formEl.addEventListener('submit', saveSecret);
  close.addEventListener('click', () => toggle());

  canvas.part('secrets', { onFrame: place });
  canvas.provide('secrets', {
    toggle,
    close: () => !box.hidden && toggle(),
    refresh: () => refresh(false),
    get open() { return !box.hidden; },
  });
}
