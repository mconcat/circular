import type { ApprovalEffectKind, ApprovalSummaryUnavailable } from '../tables.generated.js';

type WireInt<Tag extends number> = `${Tag}` extends `${infer Value extends bigint}` ? Value : never;
type EffectKind<Name extends (typeof ApprovalEffectKind)[number]['name']> =
  WireInt<Extract<(typeof ApprovalEffectKind)[number], { name: Name }>['tag']>;

type ApprovalWire = {
  readonly from: { readonly actor: string; readonly port: string };
  readonly to: { readonly actor: string; readonly port: string };
  readonly ordinal: bigint;
};

/** The effect held when approval was requested, read from the recorded request. */
export type ApprovalEffect = (
  | { readonly kind: EffectKind<'Http'>; readonly method: 'get' | 'post'; readonly url: string; readonly host: string;
      readonly headers: readonly ({ readonly name: string; readonly value: string } | { readonly name: string; readonly secret: string })[];
      readonly body: Uint8Array }
  | { readonly kind: EffectKind<'FileRead'>; readonly path: Uint8Array; readonly range: readonly [import('../value.js').CircularUInt, import('../value.js').CircularUInt] | null }
  | { readonly kind: EffectKind<'FileWrite'>; readonly path: Uint8Array; readonly body: Uint8Array; readonly mode: 'create' | 'replace' }
  | { readonly kind: EffectKind<'Spawn'>; readonly program: string; readonly arguments: readonly string[]; readonly stdin: Uint8Array }
  | { readonly kind: EffectKind<'Notify'>; readonly channel: string; readonly title: string; readonly body: string }
  | { readonly kind: EffectKind<'AgentInvoke'>; readonly harness: string; readonly session: readonly [string, Uint8Array] | null;
      readonly request: { readonly user_turn: Uint8Array } | { readonly tool_result: {
        readonly call: Uint8Array; readonly effect: string; readonly result: ApprovalToolOutcome;
      }} }
  | { readonly kind: EffectKind<'HarnessSend'>; readonly request: string;
      readonly action: 'command' | 'file_change' | 'permissions' | 'tool';
      readonly summary: string; readonly detail: unknown }
  | { readonly kind: EffectKind<'Edit'>; readonly scope: string;
      readonly create: readonly { readonly name: string; readonly kind: string }[];
      readonly update: readonly string[]; readonly retire: readonly string[];
      readonly connect: readonly ApprovalWire[];
      readonly disconnect: readonly ApprovalWire[];
      /**
       * All actor declarations written by this edit, including those in template bodies. For a
       * declaration in a template body, `template` names the enclosing template.
       */
      readonly declarations: readonly {
        readonly name: string; readonly kind: string; readonly template: string | null; readonly config: unknown;
        readonly config_refs: readonly { readonly slot: readonly string[]; readonly from: { readonly actor: string; readonly port: string } }[];
      }[] }
);
/** Named results preserve bytes; failures use the runtime's published kind and detail. */
export type ApprovalToolOutcome =
  | { readonly ok: { readonly bytes: Uint8Array } | { readonly written_length: import('../value.js').CircularUInt }
      | { readonly exit_code: bigint; readonly stdout: Uint8Array; readonly stderr: Uint8Array; readonly egress_denied: readonly { readonly at: string; readonly count: import('../value.js').CircularUInt }[];
          /** True when stdout or stderr exceeded its capture limit. */
          readonly truncated: boolean } }
  | { readonly failure: readonly [string, unknown] };
export type ApprovalUnavailable = readonly [2n, WireInt<(typeof ApprovalSummaryUnavailable)[number]['tag']>];
export type ApprovalSummary = ApprovalUnavailable | readonly [3n, ApprovalEffect];
export declare function isApprovalUnavailable(value: unknown): value is ApprovalUnavailable;
export declare function approvalSummaryFromValue(value: unknown): ApprovalSummary;
