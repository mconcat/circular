import { reason } from './reasons.mjs';
import { escape, words, kicker, empty, formatTime, PROSE } from './view-registry.mjs';
import { viewRecords, isReceived, latestRow, latestReceived, resultValue } from './arrivals.mjs';
import { rowText, receivedText } from './value-text.mjs';
import { valueFaceReading } from './view-value.mjs';
import valueFace from '../float/faces/value.mjs';

export const valueMarkup = ({ text, whole = text, code }) => `<p class="record-value" style="${PROSE}"${code ? ` data-reason="${escape(code)}"` : ''}>${words(whole)}</p>`;

export function contentRoles(node, row, side, value = resultValue(row.body, row.result)) {
  if (row.body_unreadable || value.failure) return {};
  const fields = node.viewConfig?.fields;
  return Object.fromEntries(['title', 'status'].filter(role => fields?.[role] !== undefined)
    .map(role => [role, receivedText(node, row, value, side, { value: fields[role] })]));
}

export function contentFacts({ code, content, roles, outlet, ms }) {
  if (code) return { lead: { reason: code }, value: null };
  const time = formatTime(ms), title = [outlet, time?.text].filter(Boolean).join(' · ');
  const role = roles?.status ?? roles?.title;
  const value = { words: content.text, whole: content.whole, code: content.code, title };
  return role ? { lead: { reading: role.text, code: role.code, title }, value } : { lead: value, value: null };
}

export const recordedRoles = roles => Object.entries(roles ?? {}).map(([role, reading]) =>
  `<div data-content-role="${role}"${role === 'title' ? ' style="font-weight:600"' : ''}>${valueMarkup(reading)}</div>`).join('');

export const outputRows = node => viewRecords(node);
export const outputRow = rows => latestRow(rows.filter(isReceived));
export function outputInput(node) {
  const latest = outputRow(outputRows(node));
  if (!latest) return {outputContent: undefined, outputRoles: undefined, outputReason: 'ARRIVAL_UNOBSERVED'};
  return {outputContent: rowText(node, latest, 'arrivals'), outputRoles: contentRoles(node, latest, 'arrivals'),
    outputReason: null};
}
export function outputFaceData(node) {
  const reading = latestReceived(node);
  return valueFaceReading(node, { ...reading, side: 'in', roles: ['title', 'status'],
    heads: reading.row ? contentRoles(node, reading.row, 'arrivals') : {} });
}

export function updateOutputView(card, node) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="output"]');
  if (!viewer) return;
  viewer.setAttribute('aria-disabled', String(Boolean(node.outputReason)));
  if (!node.outputReason) viewer.removeAttribute?.('data-reason');
  if (node.outputReason) {
    const diagnostic = reason(node.outputReason);
    viewer.setAttribute('aria-disabled', 'true');
    viewer.setAttribute('data-reason', diagnostic.code);
    viewer.title = diagnostic.label;
    const line = viewer.querySelector('.empty-state');
    if (line) {
      line.setAttribute('data-reason', diagnostic.code);
      const sentence = line.firstElementChild ?? line.querySelector?.('span');
      if (sentence) sentence.textContent = diagnostic.label;
    }
    return;
  }
  viewer.title = '';
}

export default {
  kind: 'output',
  latestReceived: true,
  render: n => kicker(n.viewConfig?.heading ?? n.config?.label) +
    (n.outputContent
      ? `<div class="response-content">${recordedRoles(n.outputRoles)}${valueMarkup(n.outputContent)}</div>`
      : empty(n.outputReason ?? 'ARRIVAL_UNOBSERVED')),
  glance: {
    cells: n => contentFacts(n.outputContent ? { content: n.outputContent, roles: n.outputRoles } : { code: n.outputReason ?? 'ARRIVAL_UNOBSERVED' }),
    reduced: ['lead', 'value'],
    names: ['lead'],
  },
  defaultFor: ['output'],
  size: { height: 248, min: 174 },
  input: outputInput,
  update: updateOutputView,
  painter: false,
  floating: { input: null, face: valueFace, data: outputFaceData },
};
