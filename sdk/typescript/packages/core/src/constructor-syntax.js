import { circularError } from './internal.js';
import { CONTAINER_SPELLINGS, NO_CONFIG } from './surface.generated.js';
import { isConfigReference } from './form-config.js';

const configArgument = Object.freeze({ configCount: 1 });
const noConfigArguments = Object.freeze({ configCount: 0 });
const expressions = Object.freeze({
  map: Object.freeze({ configCount: 1, expressionKey: 'transform' }),
  filter: Object.freeze({ configCount: 1, expressionKey: 'predicate' }),
  alert: Object.freeze({ configCount: 2, expressionKey: 'predicate' }),
});

export function constructorSyntax(spelling) {
  if (Object.hasOwn(expressions, spelling)) return expressions[spelling];
  if (spelling === 'pipeline_actor') return configArgument;
  return NO_CONFIG.has(spelling) || spelling === 'bang' ? noConfigArguments : configArgument;
}

/** A CEL argument and, when present, its separate configuration object. */
export function expressionConfig(syntax, spelling, args) {
  const { configCount, expressionKey } = syntax;
  const expression = typeof args[0] === 'string' || isConfigReference(args[0]);
  if (configCount === 1) {
    if (args.length !== configCount || !expression) {
      throw circularError("authoring.constructor.arguments-invalid", `${spelling}() requires one ${expressionKey} expression`);
    }
    return { [expressionKey]: args[0] };
  }
  if (args.length !== configCount || !expression || args[1] === null
    || typeof args[1] !== 'object' || Array.isArray(args[1]) || expressionKey in args[1]) {
    throw circularError("authoring.constructor.arguments-invalid", `${spelling}() requires a ${expressionKey} expression and a configuration object without ${expressionKey}`);
  }
  return { [expressionKey]: args[0], ...args[1] };
}

export const isContainerSpelling = spelling => CONTAINER_SPELLINGS.has(spelling);

const templateKeys = Object.freeze(['template', 'in', 'out']);
const replicatorTemplateKeys = Object.freeze([...templateKeys, 'at', 'ttl', 'capacity']);
export const templateConfigKeys = spelling => spelling === 'replicator' ? replicatorTemplateKeys : templateKeys;
