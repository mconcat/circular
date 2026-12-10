import { compareSourceNames } from './source-order.js';

const reserved = new Set(('await break case catch class const continue debugger default delete do else '
  + 'enum export extends false finally for function if import in instanceof new null return super switch '
  + 'this throw true try typeof var void while with yield let static implements interface package private '
  + 'protected public eval arguments').split(' '));
export const identifierName = name => /^[$_\p{ID_Start}][$\u200C\u200D\p{ID_Continue}]*$/u.test(name);
export const propertyKey = name => name === '__proto__' ? '["__proto__"]'
  : identifierName(name) ? name : JSON.stringify(name);
export function bindingIdentifier(name) {
  return typeof name === 'string' && identifierName(name) && !reserved.has(name);
}
function readableLocal(name) {
  const [first = 'actor', ...rest] = name.split(/[^$\u200C\u200D\p{ID_Continue}]+/u).filter(Boolean);
  const local = first + rest.map(word => { const [head, ...tail] = [...word]; return head.toUpperCase() + tail.join(''); }).join('');
  return identifierName(local) ? local : identifierName(`_${local}`) ? `_${local}` : 'actor';
}
export function exportBindings(names, taken = []) {
  const used = new Set([...names.filter(bindingIdentifier), ...taken, '__circular']);
  return new Map(names.map(name => {
    if (bindingIdentifier(name) && !taken.includes(name) && name !== '__circular') return [name, name];
    const base = readableLocal(name);
    let local = base;
    for (let suffix = 2; used.has(local) || reserved.has(local); suffix++) local = `${base}_${suffix}`;
    used.add(local);
    return [name, local];
  }));
}
export const exportAlias = (local, name) => `export { ${local}${local === name ? '' : ` as ${JSON.stringify(name)}`} };`;
const pathReserved = /^(?:con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])$/iu;
export const moduleComponent = name => /^[$_\p{ID_Continue}-]+$/u.test(name) && !pathReserved.test(name) ? name
  : '~' + [...new TextEncoder().encode(name)].map(byte => byte.toString(16).padStart(2, '0')).join('');
function moduleComponents(names) {
  const used = new Set();
  return new Map([...new Set(names)].sort(compareSourceNames).map(name => {
    const base = moduleComponent(name);
    let component = base, suffix = 0;
    const fold = value => value.normalize('NFD').toLowerCase();
    while (used.has(fold(component))) component = `${base}~${++suffix}`;
    used.add(fold(component));
    return [name, component];
  }));
}
export const scopeNames = scope => scope.map(segment => {
  if (Object.keys(segment).length !== 1 || typeof segment.name !== 'string') throw new TypeError('scope segment is not named');
  return segment.name;
});
export const nameKey = names => JSON.stringify(names);
export const nameParts = key => JSON.parse(key);
export const scopedNameKey = ({ scope, local }) => nameKey([...scopeNames(scope), local]);
export const lookupNameKey = spelling => {
  const parts = spelling.startsWith('[') ? JSON.parse(spelling) : spelling.split('/');
  if (!Array.isArray(parts) || !parts.length || parts.some(name => typeof name !== 'string')) throw new TypeError('invalid named address');
  return nameKey(parts);
};
export const lookupName = parts => parts.every(name => !name.includes('/')) && !parts[0].startsWith('[')
  ? parts.join('/') : nameKey(parts);
export function scopeModulePaths(scopes) {
  const siblings = new Map(), paths = scopes.map(scopeNames);
  for (const names of paths) for (let depth = 0; depth < names.length; depth++) {
    const parent = nameKey(names.slice(0, depth));
    if (!siblings.has(parent)) siblings.set(parent, new Set());
    siblings.get(parent).add(names[depth]);
  }
  const components = new Map([...siblings].map(([parent, names]) => [parent, moduleComponents(names)]));
  return new Map(paths.map(names => [nameKey(names), `scopes/${names.map((name, depth) =>
    components.get(nameKey(names.slice(0, depth))).get(name)).join('/')}.ts`]));
}
export const templateModulePaths = names => new Map([...moduleComponents(names)]
  .map(([name, component]) => [name, `templates/${component}.ts`]));
export const authoredModulePath = path => typeof path === 'string' && /^(?:scopes|templates)\/(?:[^/]+\/)*[^/]+\.ts$/.test(path)
  && !path.split('/').some(part => part === '.' || part === '..' || /[\\\u0000-\u001f]/u.test(part));
export const programFiles = (program, entryName) => [...program.modules].map(([module, bytes]) =>
  [module === program.entry ? entryName : module, bytes]);
