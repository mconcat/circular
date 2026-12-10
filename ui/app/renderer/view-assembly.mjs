import { reason, reasonText } from './reasons.mjs';
import { escape, kicker, resultRows, reasonCell, formatDuration } from './view-registry.mjs';
import tableFace from '../float/faces/table.mjs';

export const assemblyCode = 'ASSEMBLY_STATE_UNREPORTED';
const windowKey = 'inactivity_timeout';
const declared = (config, key) => config && typeof config === 'object' && config[key] != null
  && ['bigint', 'number'].includes(typeof config[key]) ? String(config[key]) : null;

export function assemblyInput(node) {
  const config = node.declaration?.config;
  return { assembly: { capacity: declared(config, 'capacity'), window: declared(config, windowKey), code: assemblyCode } };
}

const titled = (element, text) => { if (element && element.title !== text) element.title = text; };
export const inactivity = declaredMs => {
  const duration = formatDuration(declaredMs);
  return duration ? `<span title="${escape(duration.title)}">${escape(duration.text)} inactivity window</span>`
    : `<span data-reason="UNDECLARED">${escape(`Inactivity window ${reasonText('UNDECLARED').toLowerCase()}`)}</span>`;
};

export const capacity = declared => declared == null
  ? `<span data-reason="UNDECLARED">${escape(`Slot capacity ${reasonText('UNDECLARED').toLowerCase()}`)}</span>`
  : `<span>${escape(`Slots used: — / ${declared}`)}</span>`;

export function updateAssemblyView(card, node) {
  if (!node?.assembly) return;
  const viewer = card?.querySelector('.node-viewer[data-viewer="assembly"]');
  if (!viewer) return;
  const label = reason(node.assembly.code).label;
  viewer.setAttribute('data-reason', node.assembly.code);
  for (const slot of viewer.querySelectorAll('[data-assembly-unread]')) {
    titled(slot, label);
    slot.setAttribute?.('data-reason', node.assembly.code);
  }
}

const heads = ['Key', 'Parts'];
export function assemblyFaceData(node) {
  const assembly = node.assembly;
  return { sub: node.viewConfig?.heading ?? null, seq: null, port: null, total: null, prev: null,
    m: { state: 'assembly', rows: [], cols: [{ label: heads[0], path: null, t: 'key', group: '', leaf: heads[0] }, { label: heads[1], path: null, t: 'slots', group: '', leaf: heads[1] }],
      asm: { capacity: assembly.capacity, code: assembly.code, reason: reasonText(assembly.code),
        slots: capacity(assembly.capacity), window: inactivity(assembly.window), key: windowKey,
        declared: formatDuration(assembly.window)?.title ?? null } } };
}

export default {
  kind: 'assembly',
  render: n => kicker(n.viewConfig?.heading) +
    resultRows(heads, [['—', n.assembly?.code ? reasonCell(n.assembly.code) : '—']]) +
    `<div class="viewer-message facts" data-assembly-unread>${n.assembly ? `${capacity(n.assembly.capacity)}${inactivity(n.assembly.window)}` : ''}</div>`,
  glance: {
    cells: n => {
      const declared = n.assembly?.capacity ?? null;
      return { open: { reason: n.assembly?.code ?? assemblyCode },
        capacity: declared === null ? { reason: 'UNDECLARED', title: `Slot capacity ${reasonText('UNDECLARED').toLowerCase()}` }
          : { count: declared, noun: declared === '1' ? 'slot' : 'slots' } };
    },
    reduced: ['capacity', 'open'],
    names: ['capacity'],
  },
  defaultFor: [],
  reads: ['capacity', windowKey],
  size: { height: 248, min: 174 },
  input: assemblyInput,
  update: updateAssemblyView,
  floating: { face: tableFace, data: assemblyFaceData },
};
