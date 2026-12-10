export type PublicActorSpelling = "route" | "pipeline_actor" | "debounce" | "alert" | "tap" | "input" | "output" | "replicator" | "agent" | "timer" | "tool_executor" | "notify" | "request" | "file" | "otlp" | "match" | "form" | "webhook" | "text" | "project_input" | "project_output" | "primary_output";
export type SourceOnlyActorSpelling = "input" | "otlp" | "webhook" | "project_input";
export type FlowActorSpelling = "debounce" | "tap" | "agent" | "timer" | "tool_executor" | "request" | "file" | "match" | "text";
export type TerminalActorSpelling = "alert" | "output" | "replicator" | "notify" | "project_output" | "primary_output";
export type MultiOutletActorSpelling = never;
export type DynamicPortActorSpelling = "route" | "form";
