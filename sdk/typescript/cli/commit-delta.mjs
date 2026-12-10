import { authoredPortName } from '../packages/protocol/src/internal/authored-port-name.js';
import { declarationRow } from '@circular/core/internal';
import { sameValue } from '@circular/protocol';
import { authoringCommitArgumentsValue, authoringCommitFrameFromValue } from '@circular/protocol/authoring-query';
import { authoringCommits } from '@circular/client';
import { openSubscription } from '@circular/client/subscription';
import { lineJson as plain, scopePath as path } from './common.mjs';

const rowKey = row => declarationRow(row.kind)
  ?? (() => { throw new TypeError(`no keyed declaration row for ${row.kind}`); })();

const unarmed = address => address && typeof address === 'object' && 'arm' in address && 'value' in address ? address.value : address;
const addressOf = row => unarmed(row[rowKey(row).field]);
const keyOf = row => `${rowKey(row).table}\0${JSON.stringify(addressOf(row), plain)}`;
const valueOf = row => ({ ...row, [rowKey(row).field]: addressOf(row) });

const endpoint = (end, ports, portFacts) => {
  const port = portFacts?.(end.actor)?.[ports].find(fact => fact.id === end.port);
  return `${path(end.actor.scope)}${end.actor.local}.${port ? authoredPortName(port) : end.port}`;
};
const word = table => ({ ExportMount: 'mount', Annotation: 'note' })[table] ?? table.toLowerCase();

/** One readable name for the declaration a row touches, its ports named by `portFacts` when given. */
export function rowLabel(row, portFacts = null) {
  const { table } = rowKey(row);
  const address = addressOf(row);
  switch (table) {
    case 'Actor': return `actor ${path(address.scope)}${address.local}${row.declaration ? ` (${row.declaration.actorType})` : ''}`;
    case 'Edge': return `wire ${endpoint(address.from, 'out_ports', portFacts)} -> ${endpoint(address.to, 'in_ports', portFacts)}${address.ordinal ? ` #${address.ordinal}` : ''}`;
    case 'Scope': return `scope ${(Array.isArray(address) ? address : []).map(segment => segment.name ?? JSON.stringify(segment, plain)).join('/')}`;
    case 'Template': return `template ${address}`;
    default: return `${word(table)} ${address && typeof address === 'object' && 'local' in address ? `${path(address.scope)}${address.local}` : JSON.stringify(address, plain)}`;
  }
}

/**
 * The cut to read after, from an accepted root authoring snapshot, including the empty first cut.
 * A refusal or partial answer cannot classify a delta; the reason says why.
 */
export function cutOf(snapshot) {
  if (snapshot?.status === 'accepted') return { cut: snapshot.value };
  return { reason: unaccepted('before', snapshot) };
}

/** Why a snapshot answer is no cut: its status, and for a refusal the protocol's reason arm and first code. */
function unaccepted(at, snapshot) {
  const code = snapshot?.diagnostics?.[0]?.code ?? snapshot?.diagnostic?.code;
  return { at, code: snapshot?.status === 'rejected' ? snapshot.reason ?? 'rejected' : snapshot?.status ?? 'absent',
    ...(code !== undefined ? { diagnostic: Number(code) } : {}) };
}

/** A read that threw: the client error's own code. */
const thrown = (at, error) => ({ at, code: error?.code ?? error?.name ?? 'Error' });

/**
 * Opens the feed of the commits after one cut. It is called before the program that commits runs, on
 * the cut just read, so the feed opens at the tail. A failed open is kept as the reason, at `open`, for
 * a read that needs the feed: the client error's code, or a refusal's arm and diagnostic code. The
 * opening grants the first frame.
 */
export async function openCommits(session, { cut, reason }) {
  if (!cut) return { reason };
  let feed;
  try {
    feed = await openSubscription(session, { target: authoringCommits.name,
      args: authoringCommitArgumentsValue([], cut.anchor), initialCredit: 1n });
  } catch (error) { return { cut, feed: null, reason: thrown('open', error) }; }
  if (feed.ack === 1n) return { cut, feed };
  feed.release();
  return { cut, feed: null, reason: refused('open', feed.ack) };
}

/** A refusal the daemon answered with: its arm and, when it carries one, its diagnostic code. */
const refused = (at, answer) => {
  const code = Array.isArray(answer) ? answer[1]?.code : undefined;
  return { at, code: 'rejected', ...(code !== undefined ? { diagnostic: Number(code) } : {}) };
};

const changedNothing = (sent, after) => sent?.cursor === after + 1n
  && [...sent.revisions?.keys() ?? []].some(scope => scope.length === 0)
  && [...sent.revisions.values()].every(transition => sameValue(transition.authoringBefore, transition.authoringAfter));

/**
 * The commits after one cut, each as the rows that added, changed and retired something, read off the
 * feed `openCommits` opened before the commit. The feed is read up to the cursor the daemon answers
 * now, so a commit another author made in between is reported too, as its own commit. `sent` is the
 * metadata of the commit this caller sent, if it sent one: when that commit is the only one after the cut
 * and changed nothing, no frame is waited for. `complete` is false, with a reason, when that cursor was
 * not reached. The feed is released here.
 */
export async function commitsAfter(session, { cut, feed, reason }, { sent = null, waitMs = Infinity } = {}) {
  if (!cut) return { commits: [], complete: false, reason };
  if (feed === undefined) throw new TypeError('commitsAfter reads the feed openCommits opened before the commit');
  try {
    let now;
    try { now = await session.authoringSnapshot([], 256); }
    catch (error) { return { commits: [], complete: false, reason: thrown('after', error) }; }
    if (now.status !== 'accepted') return { commits: [], complete: false, reason: unaccepted('after', now) };
    const until = now.value.anchor.cursor, after = cut.anchor.cursor;
    if (until <= after) return { commits: [], complete: true };
    if (until === sent?.cursor && changedNothing(sent, after)) {
      return { commits: [{ cursor: sent.cursor, added: [], changed: [], retired: [] }], complete: true };
    }
    if (feed === null) return { commits: [], complete: false, reason: { ...reason, ...reach(after, until) } };
    const values = new Map();
    for (const row of cut.commands) values.set(keyOf(row), { ...values.get(keyOf(row)), [row.kind]: valueOf(row) });
    const commits = [];
    let reached = after, ended = null;
    try {
      const granted = until - after > 1n ? await feed.credit(until - after - 1n) : null;
      if (granted !== null && !(Array.isArray(granted) && granted[0] === 1n)) ended = refused('feed', granted);
      while (ended === null && reached < until) {
        const received = await feed.receive(waitMs);
        if (received === null) {
          ended = feed.ended === null ? { code: 'FRAME_TIMED_OUT' }
            : { code: feed.ended.reason, diagnostic: Number(feed.ended.code) };
          break;
        }
        const frame = authoringCommitFrameFromValue(received.payload);
        const commit = { cursor: frame.metadata.cursor, added: [], changed: [], retired: [] };
        const touched = new Map();
        for (const row of frame.delta) {
          const key = keyOf(row);
          if (!touched.has(key)) touched.set(key, { before: values.get(key), row });
          if (row.kind.startsWith('Retire')) values.delete(key);
          else if (row.kind === 'SetFlags' && !Object.values(row.flags).some(Boolean)) {
            const held = { ...values.get(key) };
            delete held.SetFlags;
            values.set(key, held);
          } else values.set(key, { ...values.get(key), [row.kind]: valueOf(row) });
        }
        for (const [key, { before, row }] of touched) {
          const after = values.get(key);
          if (before === undefined && after !== undefined) commit.added.push(row);
          else if (before !== undefined && after === undefined) commit.retired.push(row);
          else if (!sameValue(before, after)) commit.changed.push(row);
        }
        commits.push(commit);
        reached = commit.cursor;
      }
    } catch (error) { ended = thrown('feed', error); }
    return reached >= until ? { commits, complete: true }
      : { commits, complete: false, reason: { at: 'feed', ...ended, ...reach(reached, until) } };
  } finally { feed?.release(); }
}

const reach = (cursor, until) => ({ cursor: String(cursor), until: String(until) });

/** The reason as one line: its code, where the read stopped, and how far it got. */
const reasonLine = reason => `${reason.code}${reason.diagnostic !== undefined ? ` (code ${reason.diagnostic})` : ''} at ${reason.at}`
  + (reason.until !== undefined ? `, cursor ${reason.cursor} of ${reason.until}` : '');

/**
 * The rows as labels; presentation rows are counted, not listed. `before` and `after` answer the port
 * facts of the cut before the commits and of the cut after them: a retired row is named as it stood
 * before, an added or changed one as it stands after.
 */
export function deltaSummary({ commits, complete, reason }, { before = null, after = null } = {}) {
  const summary = { added: [], changed: [], retired: [], presentation: 0, commits: commits.length, complete };
  if (!complete) summary.reason = reason;
  for (const commit of commits) {
    for (const side of ['added', 'changed', 'retired']) {
      for (const row of commit[side]) {
        if (row.kind === 'SetPresentation') summary.presentation += 1;
        else summary[side].push(rowLabel(row, side === 'retired' ? before : after));
      }
    }
  }
  return summary;
}

/** A summary's counts as a person reads them. */
const countWords = summary => `${summary.added.length} added, ${summary.changed.length} changed, ${summary.retired.length} retired`
  + (summary.presentation ? ` (presentation rows: ${summary.presentation})` : '');

/** The words for a read that did not reach the commit's end, with its reason. */
const unknownWords = reason => `could not read all changes in the commit: ${reasonLine(reason)}`;

/** One line for a person from a deltaSummary: its counts, and the reason when the read did not reach its end. */
export const deltaLine = summary => countWords(summary) + (summary.complete ? '' : `; ${unknownWords(summary.reason)}`);

/** Lines for a person: per commit a count, then one line per declaration, `+` added, `~` changed, `-` retired. */
export function deltaLines(result, portFacts = {}) {
  const lines = [];
  for (const commit of result.commits) {
    const summary = deltaSummary({ commits: [commit], complete: true }, portFacts);
    lines.push(`${result.commits.length > 1 ? `commit ${commit.cursor}: ` : ''}${countWords(summary)}`,
    ...summary.added.map(label => `  + ${label}`),
    ...summary.changed.map(label => `  ~ ${label} (an existing declaration was replaced)`),
    ...summary.retired.map(label => `  - ${label}`));
  }
  if (!result.complete) lines.push(unknownWords(result.reason));
  return lines;
}
