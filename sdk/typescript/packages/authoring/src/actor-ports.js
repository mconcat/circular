import { authoredPortName } from '../../protocol/src/internal/authored-port-name.js';
export function resolvedPorts(inputs, outputs) {
  const primary = rows => {
    const selected = rows.filter(p => p.primary);
    return selected.length === 1 ? selected[0].id : null;
  };
  return {
    inputs, outputs,
    input: name => inputs.find(p => authoredPortName(p) === name)?.id,
    output: name => outputs.find(p => authoredPortName(p) === name)?.id,
    defaultInput: primary(inputs), defaultOutput: primary(outputs),
  };
}
