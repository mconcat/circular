import { sameValue } from '@circular/protocol';
import { authoringPortsResultFromValue, authoringActorPortsArgumentsValue } from '@circular/protocol/actor-query';
import { declarationAddressFromValue } from '@circular/protocol/declaration';
import { currentAuthoringRevisionValue } from '../../protocol/src/declaration-values.js';
import { unexpectedResult } from '../../protocol/src/internal/read-failure.js';
import { scopedNameKey } from './declaration-names.js';

/** Port facts name actors from the root. Snapshot commands name them from their scope. */
export function scopeAdmissions(items, scope, key = scopedNameKey) {
  return new Map(items.map(row => {
    const actor = declarationAddressFromValue(row.actor, 'actor', 'acceptedHistory').value;
    return [key({ ...actor, scope: actor.scope.slice(scope.length) }), row];
  }));
}

/** A caller can reject the snapshot (e.g. a different spec set) before requesting its port facts. */
export async function snapshotPorts(session, scope, pageLimit, suppliedSnapshot) {
  const result = suppliedSnapshot ? { status: 'accepted', value: suppliedSnapshot } : await session.authoringSnapshot(scope, pageLimit);
  if (result?.status !== 'accepted') return result;
  return { ...result, async readPorts(key) {
    const { anchor } = result.value;
    const base = anchor.scope ?? scope;
    const revision = anchor.authoringRevision;
    if (revision.kind === 'Absent' && result.value.commands.length === 0) return { status: 'accepted', admissions: new Map(), templates: new Map() };
    const args = authoringActorPortsArgumentsValue(base, anchor.cursor);
    const answer = await session.exchange('Query', 'Query', { name: 'authoring.actor-ports', args });
    if (answer?.kind?.verb !== 'QueryResult') throw unexpectedResult('authoring.query.unexpected-result');
    const ports = authoringPortsResultFromValue(answer.payload);
    if (ports.status === 'rejected') return ports;
    const expected = currentAuthoringRevisionValue(revision.kind === 'Absent' ? null : revision.revision);
    if (!sameValue(ports.value.anchor, expected)) return { status: 'anchor-mismatch' };
    return { status: 'accepted', admissions: scopeAdmissions(ports.value.items, base, key), templates: ports.value.templates };
  } };
}
