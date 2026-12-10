import { envelopeResultReason } from '@circular/protocol';
import { actorEventParents } from '@circular/client';
import { actorKey } from './query.mjs';
import { isEmission } from './arrivals.mjs';
import { reasonReading, valueText } from './value-text.mjs';
import { escape as e } from './view-registry.mjs';
import { codeText, reasonText } from './reasons.mjs';

export function requestResults(bindings, items, diagnostic) {
  const request = bindings.find(binding => binding.role === 'request');
  if (!request) return null;
  const code = diagnostic ?? (items === undefined ? 'READ_UNAVAILABLE' : null);
  const arrivals = (items ?? []).filter(row => row.kind === 'actor_arrival');
  const atPort = binding => binding.rows ?? [];
  const cause = row => !isEmission(row) ? row : arrivals.find(candidate => actorKey(candidate.actor) === actorKey(row.actor) && candidate.index === row.index);
  const roots = new Map(), rows = [];
  for (const row of atPort(request)) {
    const root = cause(row);
    if (root && roots.has(root)) continue;
    const reading = {...(row.body_unreadable ? reasonReading({ detail: row.body_unreadable }) : valueText(row.body)), state:'waiting', responses:[], index:String(row.index),
      ...(!root ? {code:'not_in_rows'} : {})};
    rows.push(reading);
    if (root) roots.set(root, reading);
  }
  const unassigned = [];
  for (const binding of bindings.filter(b => ['result','error','progress'].includes(b.role))) {
    for (const row of atPort(binding)) {
      const root = cause(row), pending = root ? [root] : [], seen = new Set(), matched = new Set(), codes = new Set();
      if (!root) codes.add('not_in_rows');
      while (pending.length) {
        const current = pending.pop();
        if (seen.has(current)) continue;
        seen.add(current);
        if (roots.has(current)) { matched.add(roots.get(current)); continue; }
        const answer = actorEventParents(current, arrivals);
        if (answer.status === 'unknown') codes.add('CAUSAL_PARENTS_UNRECORDED');
        else for (const parent of answer.parents) {
          if (parent.status === 'found') pending.push(parent.row);
          else codes.add(parent.code);
        }
      }
      const failure = envelopeResultReason(row.result);
      const why = failure && reasonReading({ failure });
      const value = row.body_unreadable ? reasonReading({ detail: row.body_unreadable }) : why ?? valueText(row.body);
      if (!failure && value.code) codes.add(value.code);
      const response = {role:binding.role,text:value.text,whole:value.whole,failure:why?.code,codes:[...codes]};
      for (const question of matched) {
        question.responses.push(response);
        if (failure) question.state = 'failed';
        else if (binding.role !== 'progress' && question.state !== 'failed') question.state = 'completed';
      }
      if (!matched.size) unassigned.push({...response,codes:codes.size ? [...codes] : ['REQUEST_UNLINKED']});
    }
  }
  return {rows,unassigned,code};
}

export function renderRequestResults(reading) {
  if (!reading) return '';
  const code = value => `<span data-reason="${e(codeText(value))}">${e(reasonText(value))} · ${e(codeText(value))}</span>`;
  const response = row => {
    const heading = row.failure ? 'Error' : {result:'Result',error:'Error',progress:'Progress'}[row.role];
    const reason = row.failure ? ` data-reason="${e(row.failure)}"` : '';
    return `<li><strong>${e(heading)}</strong> <span${reason}>${e(row.whole ?? row.text)}</span>${row.codes.map(code).join('')}</li>`;
  };
  const status = row => {
    if (row.state === 'failed') return row.responses.find(answer => answer.failure).text;
    return row.state === 'completed' ? 'Completed' : 'Waiting for a linked result';
  };
  return `<section class="request-results"><h3>Questions & responses</h3><p>Within the records shown.</p>${reading.code != null ? code(reading.code) : ''}${reading.rows.map(row =>
    `<article data-request-state="${row.state}"><header><strong>${e(row.text)}</strong><span class="status-pill">${e(status(row))}</span></header>${row.code ? code(row.code) : ''}<ul>${row.responses.map(response).join('')}</ul></article>`).join('')}${
    reading.rows.length || reading.code != null ? '' : '<p>No questions in these records.</p>'}${reading.unassigned.length ? `<h4>Responses without a linked question</h4><ul>${reading.unassigned.map(response).join('')}</ul>` : ''}</section>`;
}
