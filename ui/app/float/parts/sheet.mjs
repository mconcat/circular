import { flyToWindow } from './attention.mjs';
import { sameReading } from '../../renderer/join-cell.mjs';
import { identity } from '../../renderer/query.mjs';
import { windowEditor } from './window-editor.mjs';
import { holder } from '../hold.mjs';
import { runWords, setupWords, moreText } from '../../renderer/record-words.mjs';
import { reasonReading } from '../../renderer/value-text.mjs';
import { reasonText, systemOutcomeReason, deadLetterReasonParts, detailText, healthIssueCode } from '../../renderer/reasons.mjs';
import { markReason } from '../faces/_kit.mjs';
import { applicationCodes } from '../../renderer/authoring-forms.mjs';

const BELOW = 4;

export default function install(canvas) {
  const { signal } = canvas;
  const layer = canvas.el('div', 'float-sheets');
  const { hand, letGo } = holder(canvas);
  signal.addEventListener('abort', letGo, { once: true });
  const refusals = new WeakMap();
  let open = null, asked = null;
  const full = new Set();
  const alwaysAllow = new Set();
  const plate = n => canvas.use('window')?.plate(n);

  const answered = (id, answer, author) => {
    if (!answer?.refusal) return;
    const code = answer.refusal.code;
    let rows = refusals.get(author);
    if (!rows) refusals.set(author, rows = new Map());
    rows.set(id, reasonReading({ code }));
    told(id);
  };
  const refusal = id => refusals.get(canvas.use('author'))?.get(id);
  const act = (n, send) => async () => {
    const author = canvas.use('author');
    if (!author) return;
    const answer = await send(author);
    if (!signal.aborted && canvas.use('author') === author && canvas.nodes.get(n.id) === n)
      answered(n.id, answer, author);
  };

  function rowsOf(state, shown) {
    const rows = [];
    const fact = (k, v, more = {}) => rows.push({ k, v, ...more });
    const hands = list => rows.push({ hands: list });
    const applied = ({ application }, what, one) => {
      const code = application && applicationCodes[application.state];
      if (code) {
        const cause = application.reason && systemOutcomeReason(application.reason);
        fact(what, [reasonText(code), cause?.label, application.detail && reasonText(application.detail)].filter(Boolean).join(' · '),
          { code: application.detail ?? cause?.code ?? code, x: application.state !== 'pending' });
      }
      if (application?.state !== 'pending') hands([one]);
    };
    const { approvals = [], harness, failure, issue } = state;
    const reasonFact = () => {
      if (issue) fact(runWords.reason, detailText(issue.detail) || reasonText(issue.code), { code: healthIssueCode(issue) });
    };
    if (shown?.kind === 'failed' || state.state === 'dead') {
      reasonFact();
      if (failure) {
        fact(runWords.input, [failure.record, failure.port].filter(Boolean).join(' · '));
        fact(runWords.content, failure.value, { mono: true });
        const why = deadLetterReasonParts(failure.reason);
        fact(runWords.droppedInputs, `${failure.count} · ${runWords.deadLetter(why.sentence ?? why.reason)}`, { code: why.code, title: why.whole });
      } else fact(runWords.input, runWords.none);
    }
    for (const failed of state.inner?.failures ?? []) {
      rows.push({ jump: failed.jump });
      fact(failed.word, detailText(failed.detail) || (failed.code == null ? '' : reasonText(failed.code)), { x: true, code: failed.code });
    }
    const line = field => ({ k: field.label, v: field.text, mono: true, singleLine: field.singleLine,
      title: field.singleLine ? field.text : undefined, code: field.code ?? null });
    const item = (key, whole) => one => [{ t: one.head },
      ...(whole ? one.fields : one.fields.filter(field => !field.given)).map(field => ({ ...line(field), cut: whole ? null : key }))];
    for (const row of approvals) {
      const key = row.id ?? identity(row.item), whole = full.has(key), items = row.items ?? [];
      const given = items.reduce((n, one) => n + one.fields.filter(field => field.given).length, 0);
      const ask = { item: row.item, project: row.project, nodeId: row.nodeId, approvalPath: row.approvalPath };
      if (row.jump) rows.push({ jump: row.jump });
      rows.push({ ask, rows: [{ t: row.title, code: row.code ?? null },
        ...row.widenings.map(line), ...row.fields.map(line), ...items.flatMap(item(key, whole)),
        ...(items.length && !whole ? [{ more: { key, n: given } }] : []),
        ...(ask.approvalPath ? [{ check: key }] : []),
        { hands: [{ label: runWords.approve, hum: true, send: author => author.decide(ask, 'Approve', alwaysAllow.has(key)) },
          { label: runWords.deny, hum: true, send: author => author.decide(ask, 'Deny') }] }] });
    }
    if (shown?.kind === 'binding') {
      const path = harness?.found?.path;
      const version = harness?.found?.version ?? harness?.version;
      const unsupported = version?.status === 'unsupported';
      const asked = harness?.found && path === null ? runWords.programNotFound(harness.name)
        : unsupported ? runWords.updateHarnessQuestion(harness.name)
        : path ? runWords.bindQuestion(harness.name) : null;
      if (asked) rows.push({ t: asked });
      reasonFact();
      if (harness?.found && path === null) fact(runWords.install, runWords.installLine(harness.name), { mono: true });
      else if (path) {
        fact(runWords.program, path, { mono: true });
        if (unsupported) {
          fact(runWords.version, runWords.versionUnsupported(version.installed, version.minimum), { x: true });
          if (version.update) fact(runWords.updateCommand, version.update, { mono: true });
          fact(runWords.waiting, harness.users.join(', '));
          hands([
            { label: setupWords.refresh, hum: true, send: author => author.refreshPath() },
            { label: setupWords.choose, hum: false, send: async author => {
              const chosen = await author.chooseProgram(harness.name);
              if (chosen == null) return;
              if (typeof chosen !== 'string') return { refusal: chosen };
              return author.bind(harness.name, chosen);
            } },
          ]);
        } else {
          if (version?.installed) fact(runWords.version, runWords.installedVersion(version.installed));
          fact(runWords.waiting, harness.users.join(', '));
          applied(harness, runWords.bind, { label: runWords.bind, hum: true, send: author => author.bind(harness.name, path) });
        }
      }
    }
    if (shown?.kind === 'updateHarness') {
      if (harness?.name) rows.push({ t: runWords.updateHarnessQuestion(harness.name) });
      reasonFact();
      const path = harness?.program ?? harness?.found?.path;
      const version = harness?.version ?? harness?.found?.version;
      if (path) fact(runWords.program, path, { mono: true });
      if (version?.status === 'unsupported') {
        fact(runWords.version, runWords.versionUnsupported(version.installed, version.minimum), { x: true });
        if (version.update) fact(runWords.updateCommand, version.update, { mono: true });
      } else if (version?.installed) {
        fact(runWords.version, runWords.installedVersion(version.installed));
      }
      if (harness?.users?.length) fact(runWords.waiting, harness.users.join(', '));
      if (harness?.name) {
        hands([
          { label: setupWords.refresh, hum: true, send: author => author.refreshHarness(harness.name) },
          { label: setupWords.choose, hum: false, send: async author => {
            const chosen = await author.chooseProgram(harness.name);
            if (chosen == null) return;
            if (typeof chosen !== 'string') return { refusal: chosen };
            return author.bind(harness.name, chosen);
          } },
        ]);
      }
    }
    if (state.interrupted) fact(runWords.interruptedWork, String(state.interrupted), { title: runWords.interruptedCode });
    if (harness?.program && !['binding', 'updateHarness'].includes(shown?.kind)) {
      fact(runWords.harness, harness.name);
      if (harness.version?.installed) fact(runWords.version, runWords.installedVersion(harness.version.installed));
      fact(runWords.usedBy, harness.users.join(', '));
      applied(harness, runWords.unbind, { label: runWords.unbind, hum: false, send: author => author.bind(harness.name, null) });
    }
    if (state.webhook) {
      fact('URL', state.webhook, { mono: true, singleLine: true, title: state.webhook });
      hands([{ label: 'Copy URL', hum: false, send: async () => {
        const clip = layer.ownerDocument.defaultView?.navigator?.clipboard;
        if (!clip?.writeText) return { refusal: { code: 'CLIPBOARD_UNAVAILABLE' } };
        try {
          await clip.writeText(state.webhook);
          canvas.use('hands')?.say({ said: [{ code: 'URL_COPIED' }] }, 'fixed');
          return true;
        } catch { return { refusal: { code: 'CLIPBOARD_UNAVAILABLE' } }; }
      } }]);
    }
    return rows;
  }
  function sheetOf(n) {
    const state = n.state;
    if (!state) return null;
    if (state.last) {
      const was = { ...state, ...state.last, last: null }, shown = plate({ state: was });
      const rows = shown?.word && rowsOf(was, shown).length
        ? [{ k: runWords.lastSeen, v: shown.kind === 'failed' && shown.sub ? `${shown.word} · ${shown.sub}` : shown.word, code: shown.kind === 'failed' && was.issue ? healthIssueCode(was.issue) : null, title: [was.text, was.issue?.detail && detailText(was.issue.detail)].filter(Boolean).join(' · ') }] : [];
      return { hum: false, word: plate(n)?.word ?? '', rows, edit: false };
    }
    const shown = plate(n), rows = rowsOf(state, shown), author = canvas.use('author');
    const trig = author && !author.readOnly(false) ? author.triggerInfo?.(n.node?.id) : null;
    if (trig) rows.push({ hands: [{ label: trig.label, hum: false, send: a => a.trigger(n.node.id) }] });
    if (n.data?.sheetRows) rows.push(...n.data.sheetRows);
    return { hum: shown?.tone === 'hum', word: shown?.word ?? '', heading: n.data?.sheetHeading,
      rows, edit: !!(n.node?.declaration && author && !author.readOnly()) };
  }
  const opens = said => !!(said?.rows.length || said?.edit);

  function factEl(row) {
    const line = canvas.el('div', `r${row.x ? ' x' : ''}${row.cut ? ' c' : ''}${row.singleLine ? ' single-line' : ''}`);
    if (row.code) markReason(line, { code: row.code, text: row.title ?? row.v });
    else if (row.title) line.title = row.title;
    if (row.cut) line.dataset.more = row.cut;
    if (row.tone) line.dataset.tone = row.tone;
    line.append(canvas.el('span', 'k', row.k), canvas.el('span', `v${row.mono ? ' m' : ''}`, row.v));
    return line;
  }
  function rowEl(n, row) {
    if (row.jump) {
      const button = canvas.el('button', 'child-jump');
      if (row.jump.note !== undefined) {
        const note = canvas.el('span', 'jump-note', row.jump.note);
        note.dataset.tone = row.jump.tone ?? '';
        button.append(canvas.el('span', 'jump-name', row.jump.name), note, canvas.el('span', '', '↗'));
      } else button.textContent = row.jump.name + ' ↗';
      button.type = 'button';
      button.title = row.jump.title ?? row.jump.name;
      button.addEventListener('click', () => canvas.use('fly').enter(n, row.jump.address, () => {
        if (!row.jump.id) return;
        const child = canvas.nodes.get(row.jump.id);
        if (child) { flyToWindow(canvas, child); canvas.use('sheet').toggle(child.id); }
      }), { signal });
      return button;
    }
    if (row.ask) {
      const [question, ...rest] = row.rows;
      const block = canvas.el('div', 'ask'), body = canvas.el('div', 'aw');
      body.append(...rest.map(one => rowEl(n, one)));
      block.append(rowEl(n, question), body);
      return block;
    }
    if (row.more) {
      const fold = canvas.el('button', 'more', row.more.n ? moreText(row.more.n) : '');
      fold.type = 'button';
      fold.hidden = !row.more.n;
      Object.assign(fold.dataset, { more: row.more.key, n: row.more.n });
      fold.addEventListener('click', () => { full.add(row.more.key); show(n, open?.el.scrollTop ?? 0); }, { signal });
      return fold;
    }
    if (row.t !== undefined) {
      const question = canvas.el('p', 't', row.t);
      if (row.code) {
        const why = reasonText(row.code);
        question.append(` · ${why}`);
        markReason(question, { code: row.code, text: why });
      }
      return question;
    }
    if (row.hands) {
      const line = canvas.el('div', 'bt');
      line.append(...row.hands.map(one => hand(one.label, act(n, one.send), { cls: one.hum ? 'hum' : '' })));
      return line;
    }
    if (row.check) {
      const name = runWords.alwaysAllowEdits;
      const check = canvas.el('button', 'allow-edits', name);
      check.type = 'button';
      check.dataset.hand = '';
      const toggle = () => {
        const checked = !alwaysAllow.has(row.check);
        if (checked) alwaysAllow.add(row.check);
        else alwaysAllow.delete(row.check);
        canvas.pressable(check, { state: { checked } });
      };
      return canvas.pressable(check, { role: 'checkbox', name, state: { checked: alwaysAllow.has(row.check) }, act: toggle });
    }
    return factEl(row);
  }
  function draw(n) {
    const el = canvas.el('div', 'float-sheet');
    el.dataset.window = n.id;
    el.append(canvas.el('div', 'sheet-facts'));
    el.addEventListener('pointerdown', event => event.stopPropagation(), { signal });
    el.addEventListener('dblclick', event => event.stopPropagation(), { signal });
    el.addEventListener('wheel', event => {
      if (!event.ctrlKey && !event.metaKey && el.scrollHeight > el.clientHeight) event.stopPropagation();
    }, { signal });
    return el;
  }
  function show(n, rolled = 0) {
    const author = canvas.use('author');
    const said = sheetOf(n);
    if (open && open.author !== author) {
      close();
      if (!opens(said)) return;
    }
    if (open?.n === n && sameReading(open.said, said, true)) return;
    const emptyAfterApproval = open?.n === n && !said.rows.length && !open.editor?.isOpen()
      && (open.emptyAfterApproval || !!open.el.querySelector('.ask'));
    if (open?.n !== n) {
      close();
      const el = draw(n);
      layer.append(el);
      open = { id: n.id, n, el, author, refused: null };
    }
    letGo();
    const { el } = open;
    el.classList.toggle('hum', said.hum);
    el.classList.toggle('asks', said.rows.filter(row => row.ask).length > 1);
    const head = canvas.el('div', 'hd');
    head.append(canvas.el('b', '', n.name || n.id), canvas.el('span', '', said.word));
    if (said.heading) {
      const summary = canvas.el('span', 'sheet-summary', said.heading.text);
      if (said.heading.code) markReason(summary, { code: said.heading.code, text: reasonText(said.heading.code) });
      head.append(summary);
    }
    el.firstElementChild.replaceChildren(head, ...said.rows.map(row => rowEl(n, row)));
    if (said.edit && !open.editor) {
      open.editor = windowEditor(canvas, n, () => {
        if (open?.n === n) { open.natural = null; canvas.relayout(); }
      });
      el.append(open.editor.el);
    } else if (!said.edit && open.editor) {
      open.editor.destroy();
      open.editor = null;
    }
    Object.assign(open, { said, emptyAfterApproval, natural: null });
    mark();
    place();
    if (rolled && open) el.scrollTop = rolled;
  }
  function close() {
    if (!open) return;
    letGo();
    full.clear();
    alwaysAllow.clear();
    open.editor?.destroy();
    open.el.remove();
    open = null;
  }
  function mark() {
    if (!open) return;
    const refused = !open.n.state?.last && refusal(open.id);
    if (open.emptyAfterApproval && !refused) { close(); return; }
    open.refused?.remove();
    open.natural = null;
    open.refused = refused ? factEl({ k: runWords.refused, v: refused.whole, code: refused.code, x: true }) : null;
    if (!open.refused) return;
    open.refused.classList.add('refused');
    open.el.append(open.refused);
  }
  function told(id) {
    const n = canvas.nodes.get(id);
    if (!n) return;
    canvas.call('plate', n);
    if (open?.n === n) mark();
  }
  function measure() {
    const el = open.el;
    el.style.maxHeight = '';
    el.style.overflowY = '';
    for (const fold of el.querySelectorAll('.more')) {
      const cut = [...el.querySelectorAll('.r.c')].filter(line => line.dataset.more === fold.dataset.more)
        .filter(line => { const value = line.querySelector('.v'); return value.scrollHeight > value.clientHeight + 1; }).length;
      const count = Number(fold.dataset.n) + cut;
      fold.hidden = !count;
      fold.textContent = count ? moreText(count) : '';
    }
    open.natural = el.offsetHeight;
    open.frame = open.natural - parseFloat(getComputedStyle(el).height);
    open.width = el.offsetWidth;
  }
  const onPixels = v => {
    const dpr = canvas.stage.ownerDocument.defaultView.devicePixelRatio || 1;
    return Math.round(v * dpr) / dpr;
  };
  function place() {
    if (!open) return;
    const n = open.n;
    if (canvas.nodes.get(open.id) !== n || canvas.use('author') !== open.author) { close(); return; }
    if (open.actor !== n.actor) {
      open.actor = n.actor;
      if (n.data?.sheetRows || open.said?.heading) show(n, open.el.scrollTop);
      if (!open) return;
      open.editor?.refresh();
      const title = open.el.querySelector('.hd b');
      if (title && title.textContent !== n.name) { title.textContent = n.name; open.natural = null; }
    }
    const box = n.plate.getBoundingClientRect(), stage = canvas.stage.getBoundingClientRect();
    const hidden = n.plate.style.display === 'none' || !box.width;
    open.el.hidden = hidden;
    if (hidden) return;
    if (open.natural === null) measure();
    const below = stage.bottom - box.bottom - BELOW, above = box.top - stage.top - BELOW;
    const over = below < open.natural && above > below, room = Math.max(0, over ? above : below);
    const cap = room < open.natural ? `${Math.max(0, Math.floor(room - open.frame))}px` : '';
    if (open.el.style.maxHeight !== cap) {
      open.el.style.maxHeight = cap;
      open.el.style.overflowY = cap ? 'auto' : '';
      open.width = open.el.offsetWidth;
    }
    const top = over ? box.top - stage.top - BELOW - Math.min(open.natural, room) : box.bottom - stage.top + BELOW;
    const left = Math.max(0, Math.min(box.left - stage.left, stage.width - open.width));
    const transform = `translate(${onPixels(left)}px, ${onPixels(top)}px)`;
    if (open.el.style.transform !== transform) open.el.style.transform = transform;
  }

  canvas.provide('sheet', {
    close() {
      if (!open && asked === null) return false;
      asked = null;
      close();
      return true;
    },
    canOpen(id) { const n = canvas.nodes.get(id); return !!n && opens(sheetOf(n)); },
    canEdit(id) {
      const n = canvas.nodes.get(id);
      return !!n && !!sheetOf(n)?.edit;
    },
    openTool(id, tool) {
      const n = canvas.nodes.get(id);
      if (!n || !opens(sheetOf(n))) return false;
      if (open?.n !== n) show(n);
      open?.editor?.openTool(tool);
      return true;
    },
    toggle(id) {
      const n = canvas.nodes.get(id);
      if (!n) return;
      if (open?.n === n) { close(); return; }
      const opening = opens(sheetOf(n));
      if (opening) show(n);
      const author = canvas.use('author');
      const read = author?.reread();
      if (!read) return;
      if (!opening) asked = id;
      const heard = () => {
        if (signal.aborted || asked !== id || canvas.use('author') !== author || canvas.nodes.get(id) !== n) return;
        asked = null;
        const now = canvas.nodes.get(id);
        if (now && opens(sheetOf(now))) show(now);
      };
      read.then(heard, heard);
    },
    refusal,
    pressed(target) {
      asked = null;
      const author = canvas.use('author'), rows = refusals.get(author);
      if (rows) {
        refusals.delete(author);
        for (const id of rows.keys()) told(id);
      }
      if (open && !target.closest?.('.float-sheet') && target.closest?.('.plate') !== open.n.plate) close();
    },
  });
  canvas.part('sheet', {
    init() { canvas.stage.append(layer); },
    onRemove(n) {
      refusals.get(canvas.use('author'))?.delete(n.id);
      if (asked === n.id) asked = null;
      if (open?.n === n) close();
    },
    onState(n) { if (open?.n === n) show(n); },
    onFrame: place,
  });
}
