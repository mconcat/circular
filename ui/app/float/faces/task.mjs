import { markReason, reasonAttrs } from './_kit.mjs';
import { faceWords, moreText, passedWords, kindText } from '../../renderer/record-words.mjs';
import { reasonReading } from '../../renderer/value-text.mjs';
import { reasonText } from '../../renderer/reasons.mjs';

const SIZE = [310, 162];
const withheldText = tu => (tu.code === 'TURN_SUPPRESSED' ? `${passedWords.TURN_SUPPRESSED} ${tu.suppressed}` : passedWords[tu.code] ?? (tu.text || reasonText(tu.code)));

function failHTML(r, s, esc) {
  const code = (r && r.err) || (s && s.kind) || '';
  const text = r ? r.text : kindText(code);
  return (code ? `<span class="why" ${reasonAttrs({ code, text })}>${esc(text)}</span>` : '') + (s && s.after ? `<div class="sub">${esc(s.after)}</div>` : '');
}
const ink0 = (w, esc) => `<span class="e0"></span><span class="ev">${esc(w)}</span>`;
function cellHTML(c, esc) {
  if (c.empty) return ink0(c.text, esc);
  if (c.code) return `<span class="ev" ${reasonAttrs({ code: c.code, text: reasonText(c.code) })}>${esc(c.text)}</span>`;
  return c.num ? `<span class="num">${esc(c.text)}</span>` : esc(c.text);
}
function answerHTML(r, s, esc) {
  if (r.err) return failHTML(r, s, esc);
  if (r.fields) return '<div class="kv">' + r.fields.map(f => `<span class="k" data-tip="${esc(f.name)}">${esc(f.name)}</span><span>${cellHTML(f, esc)}</span>`).join('') + '</div>';
  return cellHTML(r, esc);
}
function more(box, H, el) {
  if (box.scrollHeight <= H + 1) return;
  box.style.height = H + 'px';
  const sp = el('span', 'fsp'), m = el('span', 'more'); sp.style.height = Math.max(0, H - 16) + 'px'; box.prepend(sp, m);
  m.textContent = moreText(Math.ceil((box.scrollHeight - H) / 16));
}

function update(n, what, kit) {
  const { el, esc } = kit, v = n.tsk; if (!v) return;
  const p = v.p, X = (n.data && n.data.exchanges) || [], last = X.length - 1, L = X[last];
  const now = { n: X.length, r: Boolean(L?.answers.length), s: !!(L && L.step) }, sig = now.n + (now.r ? 'r' : '') + (now.s ? 's' : '');
  let fill = false, seal = false;
  if (what === 'data') {
    const was = v.last;
    if (v.sig != null && sig !== v.sig) n.tskPick = null;
    if (was && L && !kit.reduce) {
      const same = was.n === now.n;
      fill = (now.r || now.s) && (!same || (!was.r && !was.s));
      seal = now.s && (!same || !was.s);
    }
    v.sig = sig; v.last = now;
  }
  p.textContent = ''; p.style.width = n.w + 'px'; p.style.height = n.h + 'px';
  p.classList.toggle('roomy', n.h > SIZE[1]);
  const ghost = !X.length; kit.mat(n, 'paper'); p.classList.toggle('ghost', ghost);
  const k = (n.tskPick != null && n.tskPick < X.length) ? n.tskPick : last, x = X[k], tu = x && x.turn, P = (n.data && n.data.primary) || {};

  p.append(el('div', 'rh', `<span class="pr">${esc(faceWords.turn)}</span>` + (tu
    ? `<span class="no" data-tip="${esc(`${tu.port} · ${faceWords.ownIndex}`)}">#${esc(tu.seq ?? '—')}</span>`
      + (tu.port !== P.in ? `<span class="pt">${esc(tu.port)}</span>` : '') + `<span class="t">${esc(tu.at)}</span>`
    : `<span class="who" ${reasonAttrs(reasonReading({ code: 'TURN_UNOBSERVED' }))}>${esc(reasonText('TURN_UNOBSERVED'))}</span>`)));
  const qEl = el('div', 'q'); p.append(qEl);
  if (tu) {
    if (tu.withheld) qEl.innerHTML = `<span class="w0" ${reasonAttrs({ code: tu.code, text: tu.text || reasonText(tu.code) })}>${esc(withheldText(tu))}</span>`;
    else { qEl.innerHTML = esc(tu.text); if (tu.code) markReason(qEl, tu); }
  }
  p.append(el('div', 'rule'));

  const answers = x?.answers ?? [], r = answers.at(-1), s = x?.step;
  let ah = `<span class="pr">${esc(faceWords.answer)}</span>`;
  if (s) ah += s.ok ? `<span class="seal">${esc(s.seal)}</span>` : s.interrupted ? `<span class="seal cut">${esc(s.seal)}</span>` : `<span class="seal err">${esc(s.seal)}</span>`;
  if (r && r.port !== P.out) ah += `<span class="pt">${esc(r.port)}</span>`;
  ah += r ? `<span class="t" data-tip="${esc(`${r.port} · ${r.at}`)}">${esc(r.at)}</span>` : `<span class="t">${s ? esc(s.at) : ''}</span>`;
  if (x && x.took != null) ah += `<span class="pr">${esc(faceWords.took)}</span><span class="d">${esc(x.took)}</span>`;
  const ahEl = el('div', 'rh ah', ah); p.append(ahEl);

  const ans = el('div', 'ans'), ls = el('div', 'ls'), tx = el('div', 'tx'); ans.append(ls, tx); p.append(ans);
  if (r) {
    for (const answer of answers) {
      const line = el('div', '', answerHTML(answer, s, esc));
      line.dataset.tip = `${answer.port} · ${answer.at}`;
      tx.append(line);
    }
  } else if (tu?.withheld) tx.innerHTML = '<span class="dash">—</span>';
  else if (s && !s.ok && !s.interrupted) tx.innerHTML = failHTML(null, s, esc);
  else if (tu && !s) {
    const why = reasonReading({ code: 'RESULT_UNOBSERVED' });
    markReason(tx, why); tx.textContent = why.text;
  }
  const sr = el('div', 'sr'); p.append(sr);
  const lines = Math.max(3, Math.floor(ans.clientHeight / 16));
  ls.innerHTML = '<i></i>'.repeat(lines); tx.style.height = lines * 16 + 'px';
  more(qEl, qEl.clientHeight, el);
  if (answers.length > 1) {
    tx.style.overflowY = 'auto';
    tx.addEventListener('wheel', event => event.stopPropagation());
  } else more(tx, lines * 16, el);

  if (!X.length) { sr.innerHTML = `<span class="pr">${esc(faceWords.turn)}</span><div class="strip"><b class="cur slot" style="width:8px"></b></div>`; return; }
  sr.innerHTML = `<span class="pr">${esc(faceWords.turn)}</span><span class="pr pn" hidden></span>`;
  const pn = sr.lastChild, st = el('div', 'strip'); sr.append(st);
  const W = X.map(y => (y.turn?.withheld ? 1 : y.dur != null ? Math.max(3, Math.min(26, Math.round(y.dur / 2.5))) : 8));
  const need = f => W.slice(f).reduce((a, b) => a + b, 0) + 2 * (X.length - f - 1);
  let from = 0;
  if (need(0) > st.clientWidth) { pn.hidden = false; do { from++; pn.textContent = '+' + from; } while (from < last && need(from) > st.clientWidth); }
  for (let i = from; i < X.length; i++) {
    const y = X[i], b = el('b');
    b.style.width = W[i] + 'px'; b.dataset.i = i; b.dataset.hand = '';
    b.className = y.turn?.withheld ? 'f0' : y.open ? 'cur' : y.step && !y.step.ok ? (y.step.interrupted ? 'cut' : 'red') : '';
    if (i === k) b.classList.add('on');
    if (i === k && n.tskPick != null) b.classList.add('sel');
    if (y.turn) {
      const how = y.turn.withheld ? withheldText(y.turn) : y.open ? reasonText('RESULT_UNOBSERVED') : y.step ? y.step.seal : '';
      b.dataset.tip = `#${y.turn.seq ?? '—'} · ${y.turn.at}${y.took != null ? ' · ' + y.took : ''} · ${how}`;
    } else {
      b.dataset.tip = `${reasonText('TURN_UNOBSERVED')}${y.answers.length ? ' · ' + y.answers.at(-1).at : ''}`;
    }
    kit.pressable(b, { name: b.dataset.tip, state: { pressed: i === k && n.tskPick != null },
      act: () => { n.tskPick = n.tskPick === i ? null : i; update(n, 'hand', kit); } });
    st.append(b);
  }
  if (k === last) {
    if (fill) st.lastChild.classList.add('fill');
    const sp = ahEl.querySelector('.seal'); if (seal && sp) sp.classList.add('in');
  }
}

export default {
  css: new URL('./task.css', import.meta.url).href,
  size: () => ({ w: SIZE[0], h: SIZE[1] }),
  crop: true,
  build(n, kit) {
    const p = kit.el('div', 'pane ins tsk'); n.face.append(p); n.tsk = { p, sig: null, last: null }; n.tskPick = null;
    p.addEventListener('mouseover', e => {
      const t = e.target.closest && e.target.closest('[data-tip]');
      if (!t || !p.contains(t)) { kit.tipOff(); return; }
      const b = t.getBoundingClientRect(); kit.tip(n, kit.esc(t.dataset.tip), b.left + b.width / 2, b.top);
    });
    p.addEventListener('mouseleave', () => kit.tipOff());
    update(n, 'data', kit);
  },
  update,
};
