import { canonicalValueSequence } from '@circular/protocol/establishment';
import { declarationPayloadValue } from '@circular/protocol/declaration';
import { OWNER_LOCAL_RESOURCE_CEILINGS } from '@circular/client';
import { identity as key } from './query.mjs';
import { verbOf, keysOf, LENS } from './verbs.mjs';

const fault = code => Object.assign(new Error(code), { code });

export const emptyScene = (root = []) => ({ root, actors: new Map(),
  edges: new Map(), scopes: new Map([[key(root), { address: root }]]), annotations: new Map(), mounts: new Map(), templates: new Map() });

function row(command) {
  const read = verbOf(command.kind);
  if (!read?.fold) throw fault('DECLARATION_ARM');
  return read;
}
/** Folds one declaration row (a snapshot item or a `delta` row) into the scene and returns the next scene. */
export const foldCommand = (scene, command) => row(command).fold(scene, command);

export const sceneFromSnapshot = ({ anchor, commands }, ports) =>
  commands.reduce((scene, command) => row(command).fold(scene, command, anchor.scope, ports), emptyScene(anchor.scope));
export const foldEdit = (scene, commit) => commit.delta.reduce(foldCommand, scene);

export function foldChangeCursors(cursors = new Map(), commit) {
  if (!commit.delta.length) return cursors;
  const next = new Map(cursors);
  for (const [kind, at] of commit.delta.flatMap(keysOf)) next.set(key([kind, at]), commit.metadata.cursor);
  return next;
}

export function sceneCommands(scene) {
  const groups = [['templates', 'template'], ['scopes', 'scope'], ['actors', 'actor'], ['actors', 'flags'], ['edges', 'edge'],
    ['mounts', 'mount'], ['annotations', 'annotation'], ['actors', 'presentation', 'actor'],
    ['annotations', 'presentation', 'annotation']];
  return groups.flatMap(([collection, kind, owner]) => {
    const rows = new Map();
    for (const { address, declaration } of scene[collection].values()) {
      if (declaration === undefined) continue;
      const at = owner ? { [owner]: address } : address;
      const value = LENS[kind].view(scene, at);
      if (kind === 'presentation' && !value || kind === 'flags' && !Object.values(value).some(Boolean)) continue;
      for (const command of LENS[kind].verbs(at, value)) {
        rows.set(declarationPayloadValue(command, { includeKind: true }), command);
      }
    }
    return canonicalValueSequence([...rows.keys()], OWNER_LOCAL_RESOURCE_CEILINGS).map(value => rows.get(value));
  });
}
