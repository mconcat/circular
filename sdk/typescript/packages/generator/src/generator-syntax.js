export { identifierName, propertyKey, bindingIdentifier, exportBindings, exportAlias } from './declaration-names.js';
const BOUNDARY_SPELLINGS = Object.freeze({ input: 'project_input', output: 'project_output' });
export function boundarySpelling(actorType, config) {
  if (actorType === 'output' && typeof config?.primary === 'boolean') {
    return config.primary ? 'primary_output' : 'output';
  }
  return BOUNDARY_SPELLINGS[actorType];
}
export function actorSpelling(actorType, scope, config) {
  return scope.length && Object.hasOwn(BOUNDARY_SPELLINGS, actorType) ? boundarySpelling(actorType, config) : actorType;
}
export function replicatorPolicy(config) {
  const integer = (value, minimum) => typeof value === 'bigint' && value >= BigInt(minimum) && value <= 0x7fffffffffffffffn;
  return config !== null && typeof config === 'object' && !Array.isArray(config)
    && Object.keys(config).length === 3 && ['at', 'ttl', 'capacity'].every(key => Object.hasOwn(config, key))
    && Array.isArray(config.at) && config.at.every(segment => typeof segment === 'string' || integer(segment, 0))
    && integer(config.ttl, 1) && integer(config.capacity, 1);
}
export const replicatorInlet = config => Array.isArray(config?.in) && config.in.length === 1;
