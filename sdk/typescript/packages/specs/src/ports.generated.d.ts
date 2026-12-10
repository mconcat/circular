import type { PortContract, UnresolvedActorPorts } from "./ports.js";
import type { ActorTypeName } from "./model.js";

/** Port names from the pinned daemon catalog; value shapes remain CircularValue. */
export interface ActorInputTable {
  readonly "route": readonly PortContract<"event", "input">[];
  readonly "pipeline_actor": UnresolvedActorPorts<"pipeline_actor", "input">;
  readonly "debounce": readonly PortContract<"event", "input">[];
  readonly "alert": readonly PortContract<"event", "input">[];
  readonly "tap": readonly PortContract<"event", "input">[];
  readonly "input": UnresolvedActorPorts<"input", "input">;
  readonly "output": UnresolvedActorPorts<"output", "input">;
  readonly "replicator": readonly PortContract<"event", "input">[];
  readonly "agent": readonly PortContract<"turn" | "keys" | "control", "input">[];
  readonly "timer": readonly PortContract<"bang", "input">[];
  readonly "tool_executor": readonly PortContract<"call", "input">[];
  readonly "notify": readonly PortContract<"notification", "input">[];
  readonly "request": readonly PortContract<"event", "input">[];
  readonly "file": readonly PortContract<"write" | "read", "input">[];
  readonly "otlp": UnresolvedActorPorts<"otlp", "input">;
  readonly "match": readonly PortContract<"event", "input">[];
  readonly "form": UnresolvedActorPorts<"form", "input">;
  readonly "webhook": UnresolvedActorPorts<"webhook", "input">;
  readonly "text": readonly PortContract<"bang" | "set", "input">[];
}

/** Port names from the pinned daemon catalog; value shapes remain CircularValue. */
export interface ActorOutputTable {
  readonly "route": readonly PortContract<"unmatched", "output">[];
  readonly "pipeline_actor": UnresolvedActorPorts<"pipeline_actor", "output">;
  readonly "debounce": readonly PortContract<"event", "output">[];
  readonly "alert": readonly PortContract<"transition", "output">[];
  readonly "tap": readonly PortContract<"event", "output">[];
  readonly "input": UnresolvedActorPorts<"input", "output">;
  readonly "output": UnresolvedActorPorts<"output", "output">;
  readonly "replicator": UnresolvedActorPorts<"replicator", "output">;
  readonly "agent": readonly PortContract<"record" | "result", "output">[];
  readonly "timer": readonly PortContract<"tick", "output">[];
  readonly "tool_executor": readonly PortContract<"result", "output">[];
  readonly "notify": UnresolvedActorPorts<"notify", "output">;
  readonly "request": readonly PortContract<"response", "output">[];
  readonly "file": readonly PortContract<"content", "output">[];
  readonly "otlp": readonly PortContract<"logs" | "metrics", "output">[];
  readonly "match": readonly PortContract<"ok" | "err", "output">[];
  readonly "form": UnresolvedActorPorts<"form", "output">;
  readonly "webhook": readonly PortContract<"event", "output">[];
  readonly "text": readonly PortContract<"text", "output">[];
}

/** Inlets whose registration grants a direct request mount. */
export type ActorInjectableInputName<Name extends ActorTypeName, Config = never> = [Config] extends [never] ? StaticInjectableInputName<Name> : Name extends "agent" ? (Config extends { readonly "tools": readonly [unknown, ...unknown[]] } ? "keys" : "keys") : Name extends "file" ? (Config extends { readonly "mode": "tail" } ? "control" : "read") : StaticInjectableInputName<Name>;
type StaticInjectableInputName<Name extends ActorTypeName> = Name extends "agent" ? "keys" : Name extends "timer" ? "bang" : Name extends "file" ? "read" : Name extends "text" ? "bang" : never;
/** Unpublished registrations remain unresolved. */
export type ActorInputs<Name extends ActorTypeName> = Name extends keyof ActorInputTable ? ActorInputTable[Name] : UnresolvedActorPorts<Name, "input">;
export type ActorOutputs<Name extends ActorTypeName> = Name extends keyof ActorOutputTable ? ActorOutputTable[Name] : UnresolvedActorPorts<Name, "output">;
/** Conditional registered ports follow Config; other derived names belong to program admission. */
export type ActorInputName<Name extends ActorTypeName, Config = never> = [Config] extends [never] ? StaticInputName<Name> : Name extends "agent" ? (Config extends { readonly "tools": readonly [unknown, ...unknown[]] } ? "turn" | "keys" | "control" | "tool_result" : "turn" | "keys" | "control") : Name extends "file" ? (Config extends { readonly "mode": "tail" } ? "control" : "write" | "read") : StaticInputName<Name>;
type StaticInputName<Name extends ActorTypeName> = ActorInputs<Name> extends readonly PortContract<infer P, "input">[] ? P : never;
export type ActorOutputName<Name extends ActorTypeName, Config = never> = [Config] extends [never] ? StaticOutputName<Name> : Name extends "agent" ? (Config extends { readonly "tools": readonly [unknown, ...unknown[]] } ? "record" | "tool_request" | "result" : "record" | "result") : Name extends "file" ? (Config extends { readonly "mode": "tail" } ? "line" : "content") : StaticOutputName<Name>;
type StaticOutputName<Name extends ActorTypeName> = ActorOutputs<Name> extends readonly PortContract<infer P, "output">[] ? P : never;
