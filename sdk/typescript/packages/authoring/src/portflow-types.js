import { authoredPortName } from '../../protocol/src/internal/authored-port-name.js';

const BASE = { null: 'null', bool: 'boolean', int: 'bigint', float: 'number', string: 'string', bytes: 'Uint8Array', uint: 'import("@circular/protocol/actor-query").CircularUInt' };
function shapeType(shape) {
  switch (shape.kind) {
    case 'Base': return BASE[shape.base];
    case 'Array': return `readonly (${shapeType(shape.item)})[]`;
    case 'Object': {
      const fields = shape.fields.map(field => `readonly ${JSON.stringify(field.name)}: ${shapeType(field.shape)};`);
      return `{ ${fields.join(' ')} }${shape.open ? ' & { readonly [key: string]: CircularValue }' : ''}`;
    }
    default: return 'CircularValue';
  }
}

export const AGENT_TURN_VALUE_HINT = 'string | Uint8Array | readonly CircularValue[] | { readonly [key: string]: CircularValue }';

/** `flow` is the decoded authoring.actor-ports PortFlowAvailability; admission has none. */
export function portValueType(port, actorType, direction) {
  if (actorType === 'agent' && direction === 'input' && port?.id === 'turn') return AGENT_TURN_VALUE_HINT;
  if (actorType === 'agent' && direction === 'input' && port?.id === 'keys') return 'Uint8Array';
  return port?.flow?.kind === 'Known' ? shapeType(port.flow.flow.item) : 'CircularValue';
}

/** Print named ports and the default endpoints exposed by each handle mode. */
export function actorHandleType({ ports, spelling, actorType = spelling, writable, currentHandle }) {
  const mode = currentHandle ? 'CurrentHandleMode' : 'NewHandleMode';
  const endpoint = (name, type) => `${name}<${type}, ${mode}>`;
  const properties = (rows, side, direction, endpointName) => {
    const names = currentHandle ? Object.keys(currentHandle[side] ?? {}) : rows.map(authoredPortName);
    return '{ ' + names.map((name, i) => {
      const port = currentHandle ? rows.find(row => authoredPortName(row) === name) : rows[i];
      const type = portValueType(port, actorType, direction);
      return `readonly ${JSON.stringify(name)}: ${currentHandle ? endpoint(endpointName, type) : type};`;
    }).join(' ') + ' }';
  };
  if (!currentHandle && ports === null) return 'unknown';
  const inputs = properties(ports?.inputs ?? [], 'in', 'input', 'TargetEndpoint');
  const outputs = properties(ports?.outputs ?? [], 'out', 'output', 'SourceEndpoint');
  let type = currentHandle
    ? `Omit<ReturnType<CurrentLookupNamespace["actor"]>, "in" | "out" | "mount"> & { readonly in: ${inputs}; readonly out: ${outputs}; }`
    : `ActorHandle<${JSON.stringify(spelling)}, NewHandleMode, ${inputs}, ${outputs}>`;
  if (!currentHandle && ports.defaultInput != null) {
    const port = ports.inputs.find(row => row.id === ports.defaultInput);
    type += ' & ' + endpoint('TargetEndpoint', portValueType(port, actorType, 'input'));
  }
  if (ports?.defaultOutput != null) {
    const port = ports.outputs.find(row => row.id === ports.defaultOutput);
    type += ' & ' + endpoint(writable ? 'import("@circular/core").WritableBoundaryEndpoint' : 'SourceEndpoint', portValueType(port));
  }
  return type;
}
