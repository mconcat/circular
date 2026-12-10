/**
 * The content commands of one edit as the wire carries them: `[verb tag, body bytes]` pairs, each body
 * that verb's canonical payload bytes. The `Edit` body and the `authoring.edit-admission` arguments
 * carry the same pairs (`decode_edit_command` in `crates/protocol/src/declaration_payload/edit.rs`
 * reads both), so this module is the one place that writes and reads them.
 */
import { ContentKind, DeclarationCommand, resourceCeilings } from './closed-tables.js';
import { decodeValueBeta, encodeValueBeta } from '../value.js';
import { PARTITION_TAGS, namesFor, tagsFor } from '../wire.js';

const WIRE_CEILINGS = resourceCeilings('Wire');

/** The verbs an edit carries: the declaration verbs that are content kinds. */
export const EDIT_CONTENT = Object.freeze(DeclarationCommand.filter(kind => ContentKind.includes(kind)));

function fail(code, message) {
  const error = new TypeError(`${code}: ${message}`);
  error.code = code;
  throw error;
}

/** The pairs for `commands`, each body `payloadValue(command)` canonically encoded. */
export function editCommandsValue(commands, payloadValue) {
  if (!Array.isArray(commands)) fail('EDIT_COMMANDS', 'an edit carries an Array of content commands');
  return commands.map(command => {
    if (!EDIT_CONTENT.includes(command?.kind)) fail('EDIT_COMMAND', `${String(command?.kind)} is not a content command`);
    return [BigInt(tagsFor('Declaration', command.kind).verbTag), encodeValueBeta(payloadValue(command), WIRE_CEILINGS)];
  });
}

/** Reads the pairs back: each verb named by its tag, each body decoded and read by `readPayload(verb, value)`. */
export function editCommandsFromValue(pairs, readPayload) {
  if (!Array.isArray(pairs)) fail('EDIT_COMMANDS', 'an edit carries an Array of content commands');
  return pairs.map(pair => {
    if (!Array.isArray(pair) || pair.length !== 2 || typeof pair[0] !== 'bigint' || !(pair[1] instanceof Uint8Array)) {
      fail('EDIT_COMMAND', 'a content command is a [verb tag, body bytes] pair');
    }
    const { verb } = namesFor(PARTITION_TAGS.Declaration, Number(pair[0]));
    if (!EDIT_CONTENT.includes(verb)) fail('EDIT_COMMAND', `${verb} is not a content command`);
    return readPayload(verb, decodeValueBeta(pair[1], WIRE_CEILINGS));
  });
}
