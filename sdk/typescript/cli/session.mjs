import fs from 'node:fs';
export { plain } from './common.mjs';
import { CEILINGS, SOCKET_NAME, refusalLine, socketPath } from './common.mjs';

export function socketPresent(state) {
  try { fs.lstatSync(socketPath(state)); return true; }
  catch (error) { if (error.code === 'ENOENT') return false; throw error; }
}

export async function connect(state) {
  const { connectOwnerLocal } = await import('@circular/client/owner-local');
  return connectOwnerLocal({ root: state, socketName: SOCKET_NAME });
}

export async function withSession(state, work, { requestTimeoutMs = 5000, roles = [1n], transport, target } = {}) {
  const { establish } = await import('@circular/client');
  transport ??= await connect(state);
  let session;
  try {
    session = await establish(transport, { hello: { target, requestedRoles: roles }, resourceCeilings: CEILINGS, requestTimeoutMs });
    return await work(session);
  } finally {
    if (session) await session.close().catch(() => {});
    else await transport.close();
  }
}

export async function query(session, name, args = null) {
  const answer = await session.exchange('Query', 'Query', { name, args });
  if (answer.kind?.verb !== 'QueryResult') throw new Error(`${name} returned ${answer.kind?.verb ?? 'no result'}`);
  const body = answer.payload;
  if (body?.[0] === 2n) {
    throw refusalLine(name, body[1], 'Query');
  }
  if (body?.[0] !== 1n) throw new Error(`${name} returned an unknown query result tag`);
  return body[1];
}

export async function queryAll(session, name, decode, { args = null, limit = 256, since } = {}) {
  const items = [];
  let first, cursor;
  for (;;) {
    const request = {
      name,
      args,
      ...(since === undefined ? {} : { since }),
      page: { limit: BigInt(limit), ...(cursor === undefined ? {} : { cursor }) },
    };
    const answer = await session.exchange('Query', 'Query', request);
    if (answer.kind?.verb !== 'QueryResult') throw new Error(`${name} returned ${answer.kind?.verb ?? 'no result'}`);
    const body = answer.payload;
    if (body?.[0] === 2n) throw refusalLine(name, body[1], 'Query');
    if (body?.[0] !== 1n) throw new Error(`${name} returned an unknown query result tag`);
    const rawPage = body[1];
    const decoded = decode(rawPage);
    first ??= decoded;
    items.push(...(decoded.items ?? []));
    if (rawPage.terminal === 2n) return { ...first, items, terminal: rawPage.terminal };
    if (Array.isArray(rawPage.terminal) && rawPage.terminal[0] === 3n) {
      return { ...first, items, terminal: rawPage.terminal, partialCode: Number(rawPage.terminal[1]) };
    }
    if (!Array.isArray(rawPage.terminal) || rawPage.terminal[0] !== 1n || rawPage.terminal[1] == null) {
      throw new Error(`${name} returned an unrecognised page terminal`);
    }
    cursor = rawPage.terminal[1];
  }
}

export async function standingRow(session, pick, waiting = () => {}) {
  const [{ openSubscription }, { pipelineRootsSubscription }] = await Promise.all([
    import('@circular/client/subscription'), import('@circular/client')]);
  const subscription = await openSubscription(session, { target: pipelineRootsSubscription.name, args: null, initialCredit: 1n });
  try {
    if (subscription.ack !== 1n) throw refused(subscription.ack);
    const rows = [];
    for (let frame = await nextFrame(subscription); frame.arm !== 'RetentionComplete'; frame = await nextFrame(subscription)) {
      rows.push(frame.payload);
      await creditOne(subscription);
    }
    const row = pick(rows);
    if (row === null || row.execution !== 'opening') return row;
    waiting(row);
    for (;;) {
      await creditOne(subscription);
      const frame = await nextFrame(subscription);
      if (frame.arm !== 'RetentionComplete' && siteOf(frame.payload) === siteOf(row)
        && frame.payload.execution !== 'opening') return frame.payload;
    }
  } finally {
    if (!subscription.ended) subscription.release();
  }
}

export const siteOf = row => (row.project === null ? row.site : Buffer.from(row.project).toString('hex'));

function refused(answer) {
  return answer?.[0] === 2n ? refusalLine('pipeline.roots', answer[1], 'Subscription')
    : new Error('pipeline.roots returned an unrecognised answer');
}

async function nextFrame(subscription) {
  const frame = await subscription.receive(Infinity);
  if (frame !== null) return frame;
  const ending = subscription.ended;
  throw Object.assign(new Error(`pipeline.roots ended (${ending?.reason ?? 'unknown'})`), { code: ending?.code });
}

async function creditOne(subscription) {
  const answer = await subscription.credit(1n);
  if (answer !== null && !(Array.isArray(answer) && answer[0] === 1n)) throw refused(answer);
}
