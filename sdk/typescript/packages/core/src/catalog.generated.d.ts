import type { CircularValue } from "@circular/protocol";
import type { GeneratedConfigFor, PublicActorSpelling, PipelineActorConfig, ProjectInputConfig, ProjectOutputConfig, TransformExpression, PredicateExpression } from "./config.js";
import type { InputNameFor, ActorHandle, NewFlowActorHandle, NewSourceActorHandle, NewTerminalActorHandle, NewMultiOutletActorHandle, WritableBoundaryActorHandle, PipelineActorHandle, ReplicatorActorHandle } from "./handles.js";
import type { NewHandleMode, SourceEndpoint, WritableBoundaryEndpoint, PendingEndpoint } from "./wiring.js";
type ChainOptions<Name extends PublicActorSpelling, Inputs = never, Config = never> = { readonly at?: InputNameFor<Name, Inputs, Config> };
type InletMap<Name extends PublicActorSpelling, Inputs = never, Config = never> = [InputNameFor<Name, Inputs, Config>] extends [never] ? never : { readonly [P in InputNameFor<Name, Inputs, Config>]?: SourceEndpoint<unknown> | PendingEndpoint<unknown> | readonly (SourceEndpoint<unknown> | PendingEndpoint<unknown>)[] };
export interface DownstreamActorMethods<Input = CircularValue> {
  route<Inputs, Outputs>(config: GeneratedConfigFor<"route">, options?: ChainOptions<"route", Inputs>): ActorHandle<"route", NewHandleMode, Inputs, Outputs> & ActorHandle<"route", NewHandleMode, Inputs, Outputs>["out"]["unmatched"];
  debounce(config: GeneratedConfigFor<"debounce">, options?: ChainOptions<"debounce">): NewFlowActorHandle<"debounce", Input>;
  alert(predicate: PredicateExpression<Input>, config: Omit<GeneratedConfigFor<"alert">, "predicate">, options?: ChainOptions<"alert">): NewTerminalActorHandle<"alert">;
  tap(): NewFlowActorHandle<"tap", Input, Input>;
  output(config: GeneratedConfigFor<"output">, options?: ChainOptions<"output">): NewTerminalActorHandle<"output">;
  replicator<const Config extends GeneratedConfigFor<"replicator">>(config: Config, options?: ChainOptions<"replicator">): ReplicatorActorHandle<"replicator", NewHandleMode, Config>;
  agent<const Config extends GeneratedConfigFor<"agent">>(config: Config, options?: ChainOptions<"agent", never, Config>): Config extends { readonly "tools": readonly [unknown, ...unknown[]] } ? (NewFlowActorHandle<"agent", string | Uint8Array | readonly CircularValue[] | { readonly [key: string]: CircularValue }, CircularValue, Config>) : NewFlowActorHandle<"agent", string | Uint8Array | readonly CircularValue[] | { readonly [key: string]: CircularValue }, CircularValue, Config>;
  timer(config: GeneratedConfigFor<"timer">, options?: ChainOptions<"timer">): NewFlowActorHandle<"timer", Input>;
  toolExecutor(config: GeneratedConfigFor<"tool_executor">, options?: ChainOptions<"tool_executor">): NewFlowActorHandle<"tool_executor", Input>;
  notify(config: GeneratedConfigFor<"notify">, options?: ChainOptions<"notify">): NewTerminalActorHandle<"notify">;
  request(config: GeneratedConfigFor<"request">, options?: ChainOptions<"request">): NewFlowActorHandle<"request", Input>;
  file<const Config extends GeneratedConfigFor<"file">>(config: Config, options?: ChainOptions<"file", never, Config>): Config extends { readonly "mode": "tail" } ? (NewFlowActorHandle<"file", CircularValue, CircularValue, Config>) : NewFlowActorHandle<"file", CircularValue, CircularValue, Config>;
  text(config: GeneratedConfigFor<"text">, options?: ChainOptions<"text">): NewFlowActorHandle<"text", Input>;
  projectOutput(config: ProjectOutputConfig, options?: ChainOptions<"project_output">): NewTerminalActorHandle<"project_output">;
  primaryOutput(config: ProjectOutputConfig, options?: ChainOptions<"primary_output">): NewTerminalActorHandle<"primary_output">;
  map(transform: TransformExpression): PendingEndpoint<CircularValue>;
  filter(predicate: PredicateExpression<Input>): PendingEndpoint<Input>;
  bang(): PendingEndpoint<null>;
  parse(config: { readonly decoder: "json" | "kv" | "regex"; readonly field?: string; readonly arguments?: Record<string, CircularValue> }): PendingEndpoint<CircularValue>;
  flatten(config: { readonly at: readonly (string | bigint)[] }): PendingEndpoint<CircularValue>;
  encode(config: { readonly encoder: "json"; readonly field?: string }): PendingEndpoint<CircularValue>;
}
export declare function route<Inputs, Outputs>(config: GeneratedConfigFor<"route">, inputs?: InletMap<"route", Inputs>): ActorHandle<"route", NewHandleMode, Inputs, Outputs> & ActorHandle<"route", NewHandleMode, Inputs, Outputs>["out"]["unmatched"];
export declare function pipelineActor<const I extends string, const O extends string>(config: PipelineActorConfig<I, O>): PipelineActorHandle<NewHandleMode, I, O>;
export declare function debounce(config: GeneratedConfigFor<"debounce">, inputs?: InletMap<"debounce">): NewFlowActorHandle<"debounce", CircularValue>;
export declare function alert(predicate: PredicateExpression<CircularValue>, config: Omit<GeneratedConfigFor<"alert">, "predicate">, inputs?: InletMap<"alert">): NewTerminalActorHandle<"alert">;
export declare function tap(inputs?: InletMap<"tap">): NewFlowActorHandle<"tap", CircularValue, CircularValue>;
export declare function input(config: GeneratedConfigFor<"input">, inputs?: InletMap<"input">): WritableBoundaryActorHandle<"input", NewHandleMode>;
export declare function output(config: GeneratedConfigFor<"output">, inputs?: InletMap<"output">): NewTerminalActorHandle<"output">;
export declare function replicator<const Config extends GeneratedConfigFor<"replicator">>(config: Config, inputs?: InletMap<"replicator">): ReplicatorActorHandle<"replicator", NewHandleMode, Config>;
export declare function agent<const Config extends GeneratedConfigFor<"agent">>(config: Config, inputs?: InletMap<"agent", never, Config>): Config extends { readonly "tools": readonly [unknown, ...unknown[]] } ? (NewFlowActorHandle<"agent", string | Uint8Array | readonly CircularValue[] | { readonly [key: string]: CircularValue }, CircularValue, Config>) : NewFlowActorHandle<"agent", string | Uint8Array | readonly CircularValue[] | { readonly [key: string]: CircularValue }, CircularValue, Config>;
export declare function timer(config: GeneratedConfigFor<"timer">, inputs?: InletMap<"timer">): NewFlowActorHandle<"timer", CircularValue>;
export declare function toolExecutor(config: GeneratedConfigFor<"tool_executor">, inputs?: InletMap<"tool_executor">): NewFlowActorHandle<"tool_executor", CircularValue>;
export declare function notify(config: GeneratedConfigFor<"notify">, inputs?: InletMap<"notify">): NewTerminalActorHandle<"notify">;
export declare function request(config: GeneratedConfigFor<"request">, inputs?: InletMap<"request">): NewFlowActorHandle<"request", CircularValue>;
export declare function file<const Config extends GeneratedConfigFor<"file">>(config: Config, inputs?: InletMap<"file", never, Config>): Config extends { readonly "mode": "tail" } ? (NewFlowActorHandle<"file", CircularValue, CircularValue, Config>) : NewFlowActorHandle<"file", CircularValue, CircularValue, Config>;
export declare function otlp(config: GeneratedConfigFor<"otlp">, inputs?: InletMap<"otlp">): NewSourceActorHandle<"otlp">;
export declare function match<T = CircularValue>(source?: SourceEndpoint<T> | import("./wiring.js").PendingEndpoint<T>): MatchHandle<T> & MatchHandle<T>["out"]["ok"];
type MatchHandle<T> =
  import("./presentation.js").LayoutActorReference & import("./presentation.js").ActorAuthoringSurface
  & import("./wiring.js").TargetEndpoint<T, import("./wiring.js").NewHandleMode> & {
    readonly actorType: "match";
    readonly mode: import("./wiring.js").NewHandleMode;
    readonly ok: SourceEndpoint<T, import("./wiring.js").NewHandleMode>;
    readonly err: SourceEndpoint<Reason, import("./wiring.js").NewHandleMode>;
    readonly in: { readonly event: import("./wiring.js").TargetEndpoint<T> & import("./wiring.js").InletObservation };
    readonly out: {
      readonly ok: SourceEndpoint<T, import("./wiring.js").NewHandleMode>;
      readonly err: SourceEndpoint<Reason, import("./wiring.js").NewHandleMode>;
    };
  };
type Reason = import("@circular/protocol").DeadLetterReason & { readonly body: CircularValue };
export declare function form<Inputs, Outputs>(config: GeneratedConfigFor<"form">, inputs?: InletMap<"form", Inputs>): ActorHandle<"form", NewHandleMode, Inputs, Outputs> & WritableBoundaryEndpoint<CircularValue, NewHandleMode>;
export declare function webhook(config: GeneratedConfigFor<"webhook">, inputs?: InletMap<"webhook">): NewSourceActorHandle<"webhook">;
export declare function text(config: GeneratedConfigFor<"text">, inputs?: InletMap<"text">): NewFlowActorHandle<"text", CircularValue>;
export declare function projectInput(config: ProjectInputConfig, inputs?: InletMap<"project_input">): WritableBoundaryActorHandle<"project_input", NewHandleMode>;
export declare function projectOutput(config: ProjectOutputConfig, inputs?: InletMap<"project_output">): NewTerminalActorHandle<"project_output">;
export declare function primaryOutput(config: ProjectOutputConfig, inputs?: InletMap<"primary_output">): NewTerminalActorHandle<"primary_output">;
