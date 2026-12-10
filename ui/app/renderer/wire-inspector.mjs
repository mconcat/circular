import { actorKey, identity } from './query.mjs';
import { deadLetterReasonParts, reason, readFailureCode } from './reasons.mjs';
import { decodeDeadLetters, preprocessFailurePoint } from '@circular/protocol';
import { readDeadLetters } from './session.mjs';

const wireOf = edge => Array.isArray(edge) && edge[0] === 1n ? identity(edge) : null;

function problemRows(anchor, items, offset = 0n) {
  const { rows } = decodeDeadLetters(anchor, items);
  return rows.map(row => {
    const point = row.reason.code === 'processing' ? preprocessFailurePoint(row.reason.detail) : null;
    return { ...row, ordinal: offset + row.ordinal, point, wire: wireOf(point?.edge) ?? wireOf(row.target) };
  });
}

export async function readProblems(session, limit, lens) {
  let problems;
  try {
    const page = await readDeadLetters(session, limit, lens);
    problems = { rows: problemRows(page.anchor, page.items), diagnostic: null };
  } catch (error) {
    problems = { rows: [], diagnostic: readFailureCode(error) };
  }
  actorRows.set(problems, grouped(new Map(), problems.rows));
  return problems;
}

const firstPages = new WeakMap();
const actorRows = new WeakMap();
function grouped(groups, rows) {
  for (const row of rows) {
    const key = actorKey(row.actor);
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(row);
  }
  return groups;
}
export function appendProblems(problems, records) {
  const delivered = records.flatMap(({ dead_letter }) => dead_letter ? [dead_letter] : []);
  if (!delivered.length) return problems;
  const held = problems?.rows ?? [];
  const firstPage = (problems && firstPages.get(problems)) || new Set(held.map(row => identity(row.at)));
  const items = delivered.filter(letter => !firstPage.has(identity(letter.at)));
  const added = items.length ? problemRows(null, items, BigInt(held.length)) : [];
  const folded = added.length ? { rows: held.concat(added),
    diagnostic: problems ? problems.diagnostic : 'READ_UNAVAILABLE' } : problems;
  firstPages.set(folded, firstPage);
  if (added.length) {
    const before = problems && actorRows.get(problems);
    actorRows.set(folded, before ? grouped(before, added) : grouped(new Map(), folded.rows));
  }
  return folded;
}
export function problemsForActor(problems, actor) {
  const rows = (problems && actorRows.get(problems)?.get(actor)) ?? [], held = BigInt(problems?.rows.length ?? 0);
  let end = rows.length;
  while (end && rows[end - 1].ordinal >= held) end--;
  return end === rows.length ? rows : rows.slice(0, end);
}

export function wireProblems(problems) {
  const byWire = new Map();
  for (const row of problems?.rows ?? []) {
    if (!row.wire) continue;
    if (!byWire.has(row.wire)) byWire.set(row.wire, []);
    byWire.get(row.wire).push(row);
  }
  return byWire;
}

export const failureCode = row => deadLetterReasonParts(row.reason).code;
export function wireIssue(rows) {
  const row = rows?.at(-1);
  if (!row) return undefined;
  const step = row.point ? `at step ${String(row.point.index)} (${row.point.kind})` : null;
  return { code: row.reason.code, failure: failureCode(row), count: rows.length, step: row.point?.kind ?? null,
    ordinal: String(row.ordinal), message: [reason(row.reason.code).label, step].filter(Boolean).join(' ') };
}

export function issueUnobserved(problems) {
  const code = problems ? problems.diagnostic : 'READ_UNAVAILABLE';
  if (!code) return undefined;
  const value = reason(code);
  return { code: value.code, message: value.label };
}
