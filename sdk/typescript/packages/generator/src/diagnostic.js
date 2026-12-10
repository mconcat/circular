import { compareSourceNames } from './source-order.js';

export function makeDiagnostic(phase, message, primary = null, {
  code = 0, args = [], related = [], protocol, class: classification = 'Rejection',
} = {}) {
  return Object.freeze({ phase, class: classification, code, primary,
    related: Object.freeze([...related]), message, args: Object.freeze([...args]),
    ...(protocol === undefined ? {} : { protocol }),
  });
}

export function orderDiagnostics(diagnostics, entry) {
  const moduleOf = place => place.kind === 'Source' ? place.span.source : place.module;
  const rank = place => place === null ? 3 : place.kind === 'Envelope' ? 1 : place.kind === 'Command' ? 2 : 0;
  return Object.freeze([...diagnostics].sort((left, right) => {
    const a = left.primary, b = right.primary;
    const order = rank(a) - rank(b);
    if (order) return order;
    if (a === null || a.kind === 'Envelope') return 0;
    if (a.kind === 'Command') return a.commandIndex - b.commandIndex;
    const am = moduleOf(a), bm = moduleOf(b);
    if (am !== bm) return am === entry ? -1 : bm === entry ? 1 : compareSourceNames(am, bm);
    if (a.kind !== b.kind) return a.kind === 'Bundle' ? -1 : 1;
    return a.kind === 'Bundle' ? 0 : a.span.startLine - b.span.startLine || a.span.startColumn - b.span.startColumn;
  }));
}
