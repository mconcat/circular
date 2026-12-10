/** Deployment scope helpers shared by the shipped templates. */
import { UsageError } from '../cli/common.mjs';

export function deploymentScope(name) {
  if (typeof name !== 'string' || !name.length || name !== name.normalize('NFC')) {
    throw new UsageError('--scope must be a nonempty name in NFC form');
  }
  return [{ name }];
}

/** Put prepared SDK source under the named container; identity is its export, not its filename. */
export function scopedProgram(source, name) {
  deploymentScope(name);
  return { entry: 'main.ts', modules: new Map([
    ['main.ts', new TextEncoder().encode(`import { pipelineActor } from '@circular/core';
const container = pipelineActor({ source: 'scopes/program.ts', in: [], out: [] });
export { container as ${JSON.stringify(name)} };
`)],
    ['scopes/program.ts', new TextEncoder().encode(source)],
  ]) };
}
