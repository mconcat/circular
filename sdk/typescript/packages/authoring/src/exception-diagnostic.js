import { makeDiagnostic } from '@circular/generator/internal';

export function exceptionDiagnostic(base, error) {
  const code = error?.code;
  const message = String(error?.message ?? error);
  const keyed = typeof code === 'string' && (code.startsWith('authoring.') || code.startsWith('CIRCULAR_'));
  return makeDiagnostic(base.phase, keyed ? code : base.message, base.primary, {
    class: base.class, code: typeof code === 'number' ? code : base.code,
    related: base.related, protocol: base.protocol,
    args: keyed ? (message === code ? [] : [message]) : [typeof code === 'string' ? code : null, message],
  });
}
