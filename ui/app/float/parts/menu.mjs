import { choiceList } from './list.mjs';
import { configDeclared } from '../../renderer/catalog.mjs';
import { setupWords, wireWords } from '../../renderer/record-words.mjs';
import { HAND } from '../core.mjs';

const TEXT_CONTROLS = 'input, textarea, select, iframe, [contenteditable]:not([contenteditable="false"])';

export default function install(canvas) {
  let open = null;
  const close = (restore = true) => { const closed = open?.list.close(restore) ?? false; open = null; return closed; };
  function windowRows(n) {
    const author = canvas.use('author'), hands = canvas.use('hands'), win = canvas.use('window');
    const selected = hands.selectedWindows?.() ?? [];
    if (selected.length >= 2 && selected.includes(n)) {
      const readOnly = !!author?.readOnly();
      return [
        { label: `Group ${selected.length} into Pipeline`, enabled: !readOnly, run: where => hands.groupSelection('pipeline', where) },
        { label: `Group ${selected.length} into Replicator…`, enabled: !readOnly, run: where => hands.groupSelection('replicator', where) },
        { label: `Delete ${selected.length} actors`, enabled: !readOnly, run: where => hands.deleteSelection(where) },
      ];
    }
    const sheet = canvas.use('sheet'), enabled = sheet.canOpen(n.id), editable = sheet.canEdit?.(n.id);
    const hasConfig = n.node?.registration === undefined
      || configDeclared(n.node.registration.config_schema)
      || Boolean(n.node?.declaration?.configRefs?.length);
    const trig = author && !author.readOnly(false) ? author.triggerInfo?.(n.node?.id) : null;
    const canInlineText = win?.canEditText?.(n.id);
    const webhookUrl = n.state?.webhook ?? null;
    const canDuplicate = !!(editable && n.node?.declaration && n.node?.type !== 'pipeline_actor' && n.node?.type !== 'replicator');
    const quick = [
      ...(trig ? [{ label: trig.label, enabled: true, run: where => hands.triggerWindow(n, where) }] : []),
      ...(canInlineText ? [{ label: 'Edit text…', enabled: true, run: () => win.editText(n.id) }] : []),
      ...(webhookUrl ? [{ label: 'Copy URL', enabled: true, run: where => hands.copyWebhookUrl(webhookUrl, where) }] : []),
    ];
    const tools = editable ? [
      ...(hasConfig ? [{ label: 'Configure…', enabled: true, run: () => sheet.openTool(n.id, 'Configure') }] : []),
      { label: 'View…', enabled: true, run: () => sheet.openTool(n.id, 'View') },
      { label: 'Flags…', enabled: true, run: () => sheet.openTool(n.id, 'Flags') },
      ...(canDuplicate ? [{ label: 'Duplicate', enabled: true, run: where => hands.duplicateWindow(n, where) }] : []),
    ] : [];
    return [
      { label: 'Open', enabled, code: enabled ? null : 'SHEET_EMPTY', run: () => sheet.toggle(n.id) },
      ...quick,
      ...tools,
      { label: 'Delete', enabled: !author?.readOnly(), run: where => hands.removeWindow(n, where) },
    ];
  }
  canvas.provide('menu', {
    close,
    open(target, at) {
      if (!canvas.use('author')) return false;
      const hands = canvas.use('hands');
      let n = null, e = null, rows;
      const inWindow = target.closest?.('.node, .plate, .rim')
        && !target.closest?.(TEXT_CONTROLS)
        && !target.closest?.(HAND);
      if (inWindow) {
        const nodeEl = target.closest?.('.node');
        n = (nodeEl && canvas.nodes.get(nodeEl.dataset.id)) || hands.windowAt(at.x, at.y);
        if (!n) return false;
        rows = windowRows(n);
      } else {
        const chip = target.closest?.('.wstep[data-wire]');
        if (!chip && !canvas.bare(target)) return false;
        e = chip ? canvas.edges.get(chip.dataset.wire) : hands.wireAt(at.x, at.y);
        const selected = !e ? (hands.selectedWindows?.() ?? []) : [];
        const readOnly = !!canvas.use('author')?.readOnly();
        rows = e ? [{ label: 'Disconnect', enabled: true, run: where => hands.removed(e, where) }]
          : [
            ...(selected.length >= 2 ? [
              { label: `Group ${selected.length} into Pipeline`, enabled: !readOnly, run: where => hands.groupSelection('pipeline', where) },
              { label: `Group ${selected.length} into Replicator…`, enabled: !readOnly, run: where => hands.groupSelection('replicator', where) },
              { label: `Delete ${selected.length} actors`, enabled: !readOnly, run: where => hands.deleteSelection(where) },
            ] : []),
            { label: 'New actor…', enabled: !readOnly, run: where => canvas.use('list').open(where) },
            { label: 'Journal & Replay', enabled: true, run: where => canvas.use('journal').toggle(canvas.unproj(where.x, where.y)) },
            { label: 'Secrets', enabled: true, run: where => canvas.use('secrets')?.toggle(canvas.unproj(where.x, where.y)) },
            { label: setupWords.settings, enabled: !readOnly, run: () => canvas.stage.ownerDocument.defaultView?.Product?.actions?.settings?.() },
          ];
        if (e && chip?.matches('.wstep[data-step]')) {
          const hold = canvas.use('author').stepHold(e.id, Number(chip.dataset.step));
          rows.unshift({ label: wireWords.removeStep, enabled: true, run: where => hands.removeStep(e, hold, where) });
        }
      }
      close();
      hands.closeRing();
      canvas.use('list').close();
      canvas.use('sheet').pressed(canvas.stage);
      const selectedCount = n && (hands.selectedWindows?.() ?? []).includes(n) ? hands.selectedWindows().length : 0;
      const list = choiceList(canvas, { at, rows,
        label: selectedCount >= 2 ? `${selectedCount} selected` : (n?.name || 'Actions'),
        pick: (row, where) => row.run(where) });
      list.el.classList.add('float-menu');
      list.place();
      open = { n, e, list, enabled: n && rows[0].enabled };
      return true;
    },
  });
  canvas.part('menu', {
    onFrame() { open?.list.place(); },
    onFocus() { close(); },
    onRemove(n) { if (open?.n === n) close(); },
    onUnwire(e) { if (open?.e === e) close(); },
    onState(n) {
      if (open?.n !== n) return;
      const rows = windowRows(n), enabled = rows[0].enabled;
      if (enabled !== open.enabled) { open.enabled = enabled; open.list.update(rows); }
    },
  });
}
