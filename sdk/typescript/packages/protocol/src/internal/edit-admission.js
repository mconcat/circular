/** `authoring.edit-admission` values, read only by the client's `authoringEditAdmission`. */
import { declarationPayloadValue } from '../declaration.js';
import { scopeIdentityValue } from '../establishment.js';
import { editCommandsValue } from './edit-commands.js';

/**
 * `authoring.edit-admission` arguments `{commands, scope}`: the same `[verb tag, body bytes]` pairs an
 * `Edit` carries for these commands, the pairs a commit's request digest measures.
 */
export function authoringEditAdmissionArgumentsValue(scope, commands) {
  if (!Array.isArray(commands)) throw new TypeError('authoring.query.invalid-shape: commands');
  return {
    commands: editCommandsValue(commands, command => declarationPayloadValue(command, { context: 'mutation' })),
    scope: scopeIdentityValue(scope),
  };
}
