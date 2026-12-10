import { CircularUInt } from '@circular/protocol';

export function sameReading(a, b, ignoreReaders = false) {
  if (Object.is(a, b)) return true;
  if (ignoreReaders && typeof a === 'function' && typeof b === 'function') return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object') return false;
  const proto = Object.getPrototypeOf(a);
  if (proto !== Object.getPrototypeOf(b)) return false;
  if (a instanceof CircularUInt) return a.value === b.value;
  if (Array.isArray(a) || a instanceof Uint8Array) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (!sameReading(a[i], b[i], ignoreReaders)) return false;
    return true;
  }
  if (a instanceof Map) {
    if (a.size !== b.size) return false;
    for (const k of a.keys()) if (!b.has(k) || !sameReading(a.get(k), b.get(k), ignoreReaders)) return false;
    return true;
  }
  if (a instanceof Set) {
    if (a.size !== b.size) return false;
    for (const k of a) if (!b.has(k)) return false;
    return true;
  }
  if (proto !== Object.prototype && proto !== null) return false;
  for (const k in a) {
    if (Object.hasOwn(a, k) && (!Object.hasOwn(b, k) || !sameReading(a[k], b[k], ignoreReaders))) return false;
  }
  for (const k in b) if (Object.hasOwn(b, k) && !Object.hasOwn(a, k)) return false;
  return true;
}

export function joinCell(initial) {
  let held = initial;
  return { join(next) {
    if (sameReading(held, next)) return false;
    held = next;
    return true;
  } };
}
