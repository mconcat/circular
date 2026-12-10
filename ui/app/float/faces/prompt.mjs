import { joinCell } from '../../renderer/join-cell.mjs';
import { reasonAttrs } from './_kit.mjs';
import { reasonText, codeText } from '../../renderer/reasons.mjs';
import { faceWords, baseText, moreText, passedWords } from '../../renderer/record-words.mjs';
import { stageBox } from '../core.mjs';

const FRESH_MS = 650;
const SHAKE_MS = 180;

const isForm = n => Array.isArray(n.data.field);
const why = n => n.data.code || (isForm(n) && !n.data.field.length ? 'FORM_FIELDS_UNDECLARED' : null);
const visibleBox = n => stageBox(n.w, n.h, n.g?.s ?? 1, n.cs ?? 1);
const lastRec = n => (n.data.rec && n.data.rec.length ? n.data.rec[n.data.rec.length - 1] : null);
const keysIn = n => { const doc = n.el.ownerDocument, a = doc.activeElement; return !!a && a !== doc.body && n.tx.hands.includes(a); };
function rel(el, root) { let x = 0, y = 0, e = el; while (e && e !== root) { x += e.offsetLeft; y += e.offsetTop; e = e.offsetParent; } return { x, y, w: el.offsetWidth, h: el.offsetHeight }; }
function setBox(el, r) { el.style.left = r.x + 'px'; el.style.top = r.y + 'px'; el.style.width = r.w + 'px'; el.style.height = r.h + 'px'; el.hidden = false; }

const FACE = {
  css: new URL('./prompt.css', import.meta.url).href,
  size: d => ({ w: 288, h: Array.isArray(d.field) ? 43 + 20 * Math.max(1, d.field.length) : 92 }),
  crop: true,
  build(n, kit) {
    const z = kit.el('div', 'kz prm ins'), o = kit.el('div', 'ko prm');
    n.face.append(z, o);
    const l = lastRec(n);
    n.tx = { z, o, typed: isForm(n) ? {} : '', at: null, sent: null, dismissed: null, local: null, mounting: false, seen: l ? l.seq : null, fresh: null, ta: null, inputs: {}, sendBtn: null, mountBtn: null, fields: joinCell(), hands: [] };
    kit.mat(n, 'grow');
    z.addEventListener('pointerdown', ev => {
      if (ev.button) return;
      if (!isForm(n) || why(n)) return;
      const u = ev.target.closest('[data-f]'); if (!u) return;
      const f = n.data.field.find(x => x.name === u.dataset.f); if (!f) return;
      ev.preventDefault();
      if (f.base === 'bool') toggle(n, f.name, kit);
      pick(n, f.name, kit);
    });
    FACE.update(n, 'build', kit);
  },

  update(n, what, kit, box = visibleBox(n)) {
    if (!n.tx?.z.isConnected || !n.data) return;
    const d = n.data, tx = n.tx, E = kit.esc;
    const form = isForm(n), off = why(n), can = !off;
    hands(n, kit);
    const keys = keysIn(n);

    if (tx.sent && d.answer !== tx.sent.ans) {
      const a = d.answer;
      if (a && a.accepted) clear(n);
      else if (a && !a.accepted && a.code) tx.shakeAt = performance.now();
      tx.sent = null;
    }

    const last = lastRec(n), ls = last ? last.seq : null;
    if (ls !== tx.seen) {
      if (ls != null && what !== 'build' && !kit.reduce) {
        tx.fresh = { seq: ls, t0: performance.now(), c: 'var(--kt-hum)' };
        setTimeout(() => { if (n.tx === tx && tx.fresh && tx.fresh.seq === ls) { tx.fresh = null; FACE.update(n, 'settle', kit); } }, FRESH_MS);
      }
      tx.seen = ls;
    }

    const pr = w => `<em class="e">${E(w)}</em>`;
    const val = m => (!m ? '' : m.t === 'empty' || m.t === 'null' || m.t === 'none' ? pr(m.s)
      : m.t === 'num' || m.t === 'bool' ? `<span class="n">${E(m.s)}</span>` : E(m.s));
    const fieldOf = (v, name) => (v && v.t === 'rec' ? v.fields.find(x => x.name === name)?.m : undefined);
    const recHTML = v => (form && v?.t === 'rec' ? d.field.map(f => `<b class="p"><u>${E(f.name)}</u>${val(fieldOf(v, f.name))}</b>`).join('') : val(v));
    const recText = v => (form && v?.t === 'rec' ? d.field.map(f => { const x = fieldOf(v, f.name); return `${f.name} ${x === undefined ? '' : x.s}`; }).join(' · ') : v?.s ?? '');

    const rows = (d.rec || []).slice(form ? -1 : -3);
    const now = performance.now();
    const hist = rows.map((r, i) => {
      const isLast = i === rows.length - 1, fr = isLast && tx.fresh && tx.fresh.seq === r.seq && now - tx.fresh.t0 < FRESH_MS ? tx.fresh : null;
      const st = fr ? ` style="--fr:${fr.c};--fd:${-Math.round(now - fr.t0)}ms"` : '';
      const reading = r.reason ? `<span class="kv" ${reasonAttrs(r.reason)}>${E(passedWords[r.reason.code] ?? r.reason.text)}</span>`
        : `<span class="kv" title="${E(recText(r.value))}">${recHTML(r.value)}</span>`;
      return `<div class="kr${isLast ? ' last' : ''}${fr ? ' fresh' : ''}"${st}><i>›</i>${reading}</div>`;
    }).join('');

    const a = tx.local || (d.answer && !d.answer.accepted && d.answer.code && d.answer !== tx.dismissed ? d.answer : null);
    const fb = a && form && a.field ? d.field.find(f => f.name === a.field) : null;
    const sx = a && (a.text || (a.code === 'CONFIG_VALUE_INVALID' && fb?.base ? baseText(fb.base) : reasonText(a.code)));
    const sk = !kit.reduce && tx.shakeAt != null && now - tx.shakeAt < SHAKE_MS ? ` shake" style="--sd:${-Math.round(now - tx.shakeAt)}ms` : '';
    const xrow = a ? `<div class="kx${sk}" ${reasonAttrs({ code: codeText(a.code), text: (fb ? fb.name + ' ' : '') + sx })}><i>×</i><span class="kw">${fb ? `<u>${E(fb.name)}</u>` : ''}${E(sx)}</span></div>` : '';

    const to = d.mount ? ` title="${E(`${faceWords.sendsTo} ${d.mount}`)}"` : '';
    const head = d.heading ? `<b class="kd" title="${E(d.heading)}">${E(d.heading)}</b>` : '';
    let input;
    if (!can) {
      const w = reasonText(off);
      const canMount = off === 'INLET_INJECTION_UNAVAILABLE' && typeof n.onMount === 'function';
      const act = canMount ? `<span class="kmount">${E(tx.mounting ? 'Enabling…' : 'Enable sending')}</span>` : head;
      input = `<div class="ki off" ${reasonAttrs({ code: codeText(off), text: w })}><i class="pm">›</i><span class="w">${E(w)}</span>${act}</div>`;
    } else if (!form) {
      const t = String(tx.typed || ''), k = keys && tx.ta ? Math.min(t.length, tx.ta.selectionEnd ?? t.length) : t.length;
      const mir = keys ? E(t.slice(0, k)) + '<i class="car"></i>' + E(t.slice(k)) : E(t);
      const ready = Boolean(t.trim());
      input = `<div class="ki live"><i class="pm"${to}>›</i><div class="kt"><span>${mir}</span></div><div class="ke">${head}<span class="ksend${ready ? '' : ' dim'}" aria-hidden="true">↵</span></div></div>`;
    } else {
      const at = keys ? (tx.at || (a && a.field) || d.field[0].name) : null;
      const slot = (f, i) => {
        const t = tx.typed[f.name], isB = f.base === 'bool', num = !isB && f.base !== 'string';
        const c = 'ks' + (isB ? ' b' : num ? ' num' : '') + (fb && fb.name === f.name ? ' bad' : '') + (at === f.name ? ' at' : '');
        let inner;
        if (isB) { const on = t === true || t === 'true'; inner = t === undefined ? '<s></s>' : `<s class="${on ? 'on' : 'off'}"></s><span>${on ? 'true' : 'false'}</span>`; }
        else inner = `<span class="t">${t === undefined ? '' : E(t)}${at === f.name ? '<i class="car"></i>' : ''}</span>`;
        return `<u data-f="${E(f.name)}" title="${E(f.name)}">${E(f.name)}</u><span class="kv" data-f="${E(f.name)}"><span class="${c}">${inner}</span>${i === 0 ? head : ''}</span>`;
      };
      const kn = Math.max(...d.field.map(f => f.name.length));
      input = `<div class="ki fm live"><i class="pm"${to}>›</i><div class="kg" style="--kn:${kn}ch">${d.field.map(slot).join('')}</div><span class="ksend" aria-hidden="true">↵</span></div>`;
    }

    const above = (hist ? `<div class="kh">${hist}</div>` : '') + xrow;
    const paper = can || !!hist;
    const z = tx.z;
    z.style.width = tx.o.style.width = box.w + 'px';
    z.style.height = tx.o.style.height = box.h + 'px';
    z.innerHTML = paper ? `<div class="kp">${above}${above && can ? '<div class="kl"></div>' : ''}${input}</div>` : input;

    const kt = z.querySelector('.ki.live .kt');
    if (kt) { const lines = Math.round(kt.firstElementChild.offsetHeight / 16); if (lines > 3) z.querySelector('.ki .ke').insertAdjacentHTML('beforeend', `<b class="km more">${E(moreText(lines - 3))}</b>`); }
    z.querySelectorAll('.ks.at:not(.b)').forEach(s => { const t = s.firstElementChild; if (t.scrollWidth > t.clientWidth + .5) s.classList.add('tail'); });
    const kp = z.querySelector('.kp'), kh = z.querySelector('.kh');
    if (kp && kh) {
      let other = 0;
      for (const c of kp.children) if (c !== kh) other += c.offsetHeight + (c.classList.contains('kl') || c.classList.contains('off') ? 5 : 0);
      const fit = Math.max(0, Math.floor((box.h - other - 7) / 16)), rs = [...kh.children];
      rs.slice(0, Math.max(0, rs.length - fit)).forEach(r => r.remove());
      if (!kh.children.length) { kh.remove(); if (!z.querySelector('.kx')) { const kl = z.querySelector('.kl'); if (kl) kl.remove(); } }
    }
    if (form) { const r = z.querySelector('.kr'); if (r) fitPairs(r); }
    const occ = kp || z.querySelector('.ki.off');
    n.el.style.setProperty('--occ-h', (occ ? Math.min(occ.offsetHeight, box.h) : 0) + 'px');
    n.el.classList.toggle('void', !kp);
    place(n, can);
  },
  draw(n, t, kit) {
    const box = visibleBox(n), style = n.tx.z.style;
    if (style.width !== box.w + 'px' || style.height !== box.h + 'px') FACE.update(n, 'resize', kit, box);
  },
};

function hands(n, kit) {
  const tx = n.tx, d = n.data, form = isForm(n), fields = form ? d.field.map(f => [f.name, f.base]) : null;
  if (!tx.fields.join(fields)) return;
  const keep = keysIn(n), doc = n.el.ownerDocument;
  tx.o.textContent = ''; tx.ta = null; tx.inputs = {}; tx.sendBtn = null; tx.mountBtn = null; tx.hands = [];
  const label = `${n.name || n.id} ${faceWords.message}`;
  const keydown = ev => {
    ev.stopPropagation();
    if (ev.key === 'Escape') { ev.preventDefault(); kit.setFocus(n, { keys: false }); return; }
    if (ev.key === 'Enter' && !ev.shiftKey) {
      ev.preventDefault(); send(n, kit); return;
    }
    if (form && ev.key === 'Tab') {
      ev.preventDefault(); const F = n.data.field, i = F.findIndex(x => x.name === (tx.at || F[0].name)), j = (i + (ev.shiftKey ? -1 : 1) + F.length) % F.length;
      pick(n, F[j].name, kit); return;
    }
    if (ev.key === 'Tab') { ev.preventDefault(); return; }
    if (!form && ev.key === 'ArrowUp' && !tx.ta.value) {
      const l = lastRec(n); if (!l || l.value?.t !== 'text') return;
      ev.preventDefault(); tx.ta.value = tx.typed = l.value.s; tx.ta.setSelectionRange(l.value.s.length, l.value.s.length); dismiss(n); FACE.update(n, 'typed', kit);
    }
  };
  const hook = (el, f) => {
    el.setAttribute('data-hand', '');
    el.addEventListener('pointerdown', () => { if (!why(n)) { if (f) tx.at = f.name; n.t = { input: el }; } });
    el.addEventListener('keydown', keydown);
    el.addEventListener('focus', () => { if (f) tx.at = f.name; n.t = { input: el }; FACE.update(n, 'focus', kit); });
    el.addEventListener('blur', () => FACE.update(n, 'blur', kit));
    tx.hands.push(el); tx.o.append(el);
  };
  if (!form) {
    const ta = tx.ta = doc.createElement('textarea');
    ta.spellcheck = false; ta.autocomplete = 'off'; ta.rows = 1; ta.setAttribute('aria-label', label); ta.value = String(tx.typed || '');
    ta.addEventListener('input', () => { tx.typed = ta.value; dismiss(n); FACE.update(n, 'typed', kit); });
    for (const k of ['keyup', 'pointerup', 'select']) ta.addEventListener(k, () => { if (keysIn(n)) FACE.update(n, 'typed', kit); });
    hook(ta);
  } else {
    if (!tx.typed || typeof tx.typed !== 'object') tx.typed = {};
    for (const f of d.field) {
      let el;
      if (f.base === 'bool') {
        el = doc.createElement('button'); el.type = 'button'; el.setAttribute('role', 'checkbox');
        el.addEventListener('click', ev => { ev.stopPropagation(); toggle(n, f.name, kit); });
      } else {
        el = doc.createElement('input'); el.spellcheck = false; el.autocomplete = 'off';
        el.inputMode = f.base === 'string' ? 'text' : 'decimal'; el.value = tx.typed[f.name] ?? '';
        el.addEventListener('input', () => { tx.typed[f.name] = el.value; dismiss(n); FACE.update(n, 'typed', kit); });
      }
      el.setAttribute('aria-label', f.name);
      tx.inputs[f.name] = el; hook(el, f);
    }
  }
  const sendBtn = tx.sendBtn = doc.createElement('button');
  sendBtn.type = 'button';
  sendBtn.setAttribute('data-hand', '');
  sendBtn.setAttribute('aria-label', 'Send');
  sendBtn.addEventListener('click', ev => { ev.stopPropagation(); send(n, kit); });
  tx.o.append(sendBtn);
  const mountBtn = tx.mountBtn = doc.createElement('button');
  mountBtn.type = 'button';
  mountBtn.setAttribute('data-hand', '');
  mountBtn.setAttribute('aria-label', 'Enable sending');
  mountBtn.addEventListener('click', ev => { ev.stopPropagation(); void enableSending(n, kit); });
  tx.o.append(mountBtn);
  if (keep) { const el = form ? tx.inputs[tx.at] || tx.hands[0] : tx.ta; if (el) el.focus({ preventScroll: true }); }
}

function place(n, can) {
  const tx = n.tx, z = tx.z;
  if (!can) {
    for (const el of tx.hands) el.hidden = true;
    if (tx.sendBtn) tx.sendBtn.hidden = true;
    const kmount = z.querySelector('.ki.off .kmount');
    if (tx.mountBtn) {
      if (kmount && !tx.mounting) setBox(tx.mountBtn, rel(kmount, z));
      else tx.mountBtn.hidden = true;
    }
    n.t = null;
    return;
  }
  if (tx.mountBtn) tx.mountBtn.hidden = true;
  const ksend = z.querySelector('.ki.live .ksend');
  if (tx.sendBtn) {
    if (ksend) setBox(tx.sendBtn, rel(ksend, z));
    else tx.sendBtn.hidden = true;
  }
  if (!isForm(n)) {
    const kt = z.querySelector('.ki.live .kt');
    if (kt && tx.ta) setBox(tx.ta, rel(kt, z));
    n.t = { input: tx.ta };
  } else {
    const slots = z.querySelectorAll('.kg>.kv>.ks');
    n.data.field.forEach((f, i) => { const el = tx.inputs[f.name], s = slots[i]; if (!el) return; if (s) setBox(el, rel(s, z)); else el.hidden = true; });
    for (const f of n.data.field) {
      const el = tx.inputs[f.name], t = tx.typed[f.name];
      if (!el) continue;
      if (f.base === 'bool') el.setAttribute('aria-checked', String(t === true || t === 'true'));
      else if (el.value !== String(t ?? '')) el.value = String(t ?? '');
    }
    n.t = { input: tx.inputs[tx.at] || tx.inputs[n.data.field[0].name] };
  }
  if (tx.ta && tx.ta.value !== String(tx.typed || '') && !isForm(n)) tx.ta.value = String(tx.typed || '');
}

function pick(n, name, kit) {
  const tx = n.tx, el = tx.inputs[name]; tx.at = name;
  if (!el) return;
  n.t = { input: el };
  kit.setFocus(n);
  FACE.update(n, 'focus', kit);
}
function toggle(n, name, kit) {
  const tx = n.tx, v = tx.typed[name]; tx.typed[name] = !(v === true || v === 'true'); dismiss(n); FACE.update(n, 'typed', kit);
}
function dismiss(n) { const tx = n.tx, a = n.data.answer; tx.local = null; if (a && !a.accepted && a.code) tx.dismissed = a; }
function clear(n) {
  const tx = n.tx;
  if (isForm(n)) { tx.typed = {}; for (const el of Object.values(tx.inputs)) if (el.tagName === 'INPUT') el.value = ''; }
  else { tx.typed = ''; if (tx.ta) tx.ta.value = ''; }
  tx.local = null;
}

async function enableSending(n, kit) {
  const tx = n.tx;
  if (tx.mounting || typeof n.onMount !== 'function') return;
  tx.mounting = true;
  dismiss(n);
  FACE.update(n, 'state', kit);
  try {
    const result = await n.onMount();
    if (result !== true) { tx.local = { code: result?.code ?? 'EDIT_UNAVAILABLE' }; tx.shakeAt = performance.now(); }
  } catch (error) {
    tx.local = { code: error?.code ?? 'EDIT_UNAVAILABLE' }; tx.shakeAt = performance.now();
  } finally {
    tx.mounting = false;
    if (n.tx === tx && tx.z.isConnected) FACE.update(n, 'state', kit);
  }
}

function send(n, kit) {
  const d = n.data, tx = n.tx;
  if (why(n) || typeof n.onType !== 'function') return;
  let value;
  if (isForm(n)) {
    value = {};
    for (const f of d.field) {
      const v = tx.typed[f.name];
      if (f.base === 'bool') { value[f.name] = v === true || v === 'true'; continue; }
      if (v === undefined || (v === '' && f.base !== 'string')) { pick(n, f.name, kit); return; }
      const code = d.check?.(f.name, String(v));
      if (code) {
        tx.local = { code, field: f.name }; tx.shakeAt = performance.now();
        pick(n, f.name, kit); return;
      }
      value[f.name] = String(v);
    }
  } else {
    if (!String(tx.typed || '').trim()) return;
    value = { text: String(tx.typed) };
  }
  tx.sent = { ans: d.answer, value };
  n.onType(value);
}

function fitPairs(r) {
  const kv = r.querySelector('.kv'), ps = [...kv.querySelectorAll('.p')];
  const room = r.clientWidth - 12 - 12 - 7 - 7;
  const right = p => p.offsetLeft + p.offsetWidth;
  if (ps.length < 2 || right(ps[ps.length - 1]) <= room) return;
  const count = r.ownerDocument.createElement('b'); count.className = 'more'; r.append(count);
  let k = ps.length - 1;
  for (; k > 1; k--) { count.textContent = moreText(ps.length - k); if (right(ps[k - 1]) <= room - 7 - count.offsetWidth) break; }
  count.textContent = moreText(ps.length - k);
  ps.slice(k).forEach(p => p.remove());
}

export default FACE;
