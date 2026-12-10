import { exportBindings, exportAlias } from '../../generator/src/declaration-names.js';
import { actorHandleType } from './portflow-types.js';
import { posix } from 'node:path';

/** Render the names and flow hints returned for this program. */
export function generateProgramDeclarations(program, table, module = program.executable.entry) {
  const template = program.templates?.find(t => t.module === module);
  if (template) return Object.freeze({ path: module.replace(/\.ts$/, '.d.ts'), text: `export declare function ${template.name}(): void;\n` });
  const lines = [
    '// Generated from daemon admission results for this program. Do not edit.',
    'import type { CircularValue } from "@circular/protocol";',
    'import type { ActorHandle, NewHandleMode, SourceEndpoint, TargetEndpoint } from "@circular/core";',
  ];
  const locals = exportBindings(program.bindings.filter(binding => binding.module === module).map(binding => binding.name));
  for (const binding of program.bindings) {
    if (binding.module !== module || binding.call === undefined) continue;
    if (program.calls[binding.call].annotation) {
      const local = locals.get(binding.name);
      lines.push(`${local === binding.name ? 'export ' : ''}declare const ${local}: ReturnType<typeof import("@circular/core").note>;`);
      if (local !== binding.name) lines.push(exportAlias(local, binding.name));
      continue;
    }
    const resolution = table.get(binding.call);
    if (!resolution) throw new TypeError('Missing admission for program declaration');
    const { ports } = resolution;
    const call = program.calls[binding.call];
    const actorType = resolution.declaration?.actorType ?? call.actorType ?? call.spelling;
    let type = actorHandleType({ ports, spelling: call.spelling, actorType, writable: ['input', 'project_input'].includes(call.spelling) });
    if (call.childModule && !call.templateName) {
      const path = posix.relative(posix.dirname(module), call.childModule).replace(/\.ts$/, '');
      const relative = path.startsWith('.') ? path : './' + path;
      type += ` & { readonly actors: typeof import(${JSON.stringify(relative)}) }`;
    }
    const local = locals.get(binding.name);
    if (local === binding.name) lines.push(`export declare let ${local}: ${type};`);
    else {
      lines.push(`declare let ${local}: ${type};`, exportAlias(local, binding.name));
    }
  }
  const modules = module === program.executable.entry && program.executable.modules?.size > 1
    ? new Map([...program.executable.modules.keys()].map(path => {
      const declaration = path === module ? null : generateProgramDeclarations(program, table, path);
      return declaration ? [declaration.path, declaration.text] : [path.replace(/\.ts$/, '.d.ts'), lines.join('\n') + '\n'];
    })) : null;
  return Object.freeze({ ...(modules ? { modules } : {}), path: module.replace(/\.(?:[cm]?ts|[cm]?js|tsx|jsx)$/, '') + '.d.ts', text: lines.join('\n') + '\n' });
}
