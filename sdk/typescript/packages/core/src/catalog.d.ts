export * from "./catalog.generated.js";
import type { SourceEndpoint } from "./wiring.js";
import type { NewFlowActorHandle } from "./handles.js";
type SourceValue<Source> = Source extends SourceEndpoint<infer Value> ? Value : never;
export declare function merge<
  const Sources extends readonly [SourceEndpoint<unknown>, SourceEndpoint<unknown>, ...SourceEndpoint<unknown>[]],
>(
  ...sources: Sources
): NewFlowActorHandle<"tap", SourceValue<Sources[number]>, SourceValue<Sources[number]>>;
