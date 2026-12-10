import { exchangeLedgerTransition } from './internal/ledger-transition.js';
import { setAgentHarnessAcceptedFromValue } from '../../protocol/src/internal/observation-values.js';

/**
 * Sends LedgerTransition.SetAgentTerminal and returns its result arm.
 * The daemon checks the name, executable and declaration, saves the binding in its settings
 * document and sends it to each root. No journal record is written. `agent.terminals` shows
 * the saved bindings. Refusals (6402 invalid program path, 6403 program not executable,
 * 6412 declaration refused, 1 unknown setting) stay results; transport failures throw.
 */
export async function setAgentTerminal(session, request) {
  if (!request || typeof request !== 'object' || Object.keys(request).some(key => !['name', 'program', 'declaration', 'settings'].includes(key))
    || typeof request.name !== 'string' || request.name === ''
    || !Object.hasOwn(request, 'program') || (request.program !== null && typeof request.program !== 'string')) {
    throw new TypeError('invalid SetAgentTerminal request');
  }
  if (Object.hasOwn(request, 'declaration') && (request.program === null || typeof request.declaration !== 'string')) {
    throw new TypeError('invalid SetAgentTerminal declaration');
  }
  if (Object.hasOwn(request, 'settings') && (request.program === null || request.settings === null
    || typeof request.settings !== 'object' || Array.isArray(request.settings) || request.settings instanceof Uint8Array
    || Object.values(request.settings).some(value => typeof value !== 'string'))) {
    throw new TypeError('invalid SetAgentTerminal settings');
  }
  return exchangeLedgerTransition(session, 'SetAgentTerminal', {
    name: request.name,
    program: request.program,
    ...(Object.hasOwn(request, 'declaration') ? { declaration: request.declaration } : {}),
    ...(Object.hasOwn(request, 'settings') ? { settings: request.settings } : {}),
  }, setAgentHarnessAcceptedFromValue);
}
