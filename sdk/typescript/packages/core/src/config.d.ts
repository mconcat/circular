import type { BaseShape, CircularRecord, CircularValue } from "@circular/protocol";
import type { Flow, ActorConfig, ActorTypeName } from "@circular/specs";

import type { PublicActorSpelling } from "./surface.generated.js";
export type { PublicActorSpelling } from "./surface.generated.js";

declare const configReferenceBrand: unique symbol;
interface ConfigReference {
  readonly [configReferenceBrand]: true;
}
type ConfigFields<Value> = Value extends ConfigReference | Uint8Array | readonly unknown[] | ((...args: never[]) => unknown) ? Value
  : Value extends object ? { [Key in keyof Value]: ConfigField<Value[Key]> }
  : Value;
type ConfigField<Value> = Value extends ConfigReference | ((...args: never[]) => unknown) ? Value
  : Value extends Uint8Array | readonly unknown[] ? Value | ConfigReference
  : Value extends object ? ConfigFields<Value>
  : Value | ConfigReference;

/** Holds an explicit outlet’s last emission in a config field. An optional literal keeps that field in the declaration’s constant config. */
export declare function ref(outlet: import("./wiring.js").SourceEndpoint<unknown> & { readonly actorType?: never }, literal?: CircularValue): ConfigReference;

/** Maps a public constructor spelling to its canonical engine actor type. */
export type CanonicalActorTypeFor<Name extends PublicActorSpelling> =
  Name extends "project_input"
    ? "input"
    : Name extends "project_output" | "primary_output"
      ? "output"
      : Name extends ActorTypeName
        ? Name
        : never;

/** Selects the generated engine configuration behind one public constructor spelling. */
export type GeneratedConfigFor<Name extends PublicActorSpelling> =
  Name extends "replicator" ? ReplicatorConfig
    : ConfigFields<Name extends "form" ? Omit<ActorConfig<"form">, "fields"> & {
      /** The form uses the fields in object key order, for example { question: "string", count: "int" }.
       * Use a canonical array for shapes this object shorthand cannot express with base types.
       */
      readonly fields: Readonly<Record<string, BaseShape>> | readonly CanonicalTypeValue[];
    } : Name extends "input" ? Omit<ActorConfig<"input">, "shape"> & {
      /**
       * The base type this input injects, such as "float". If you omit it, the SDK writes no
       * `shape` key. The boundary then uses the `absent` Flow the daemon publishes for this slot
       * (`actor.create-inputs`, requirement `[3, absent]`).
       */
      readonly shape?: BaseShape;
    } : ActorConfig<CanonicalActorTypeFor<Name>>>;

type CanonicalTypeValue = string | bigint | boolean | readonly CanonicalTypeValue[]
  | { readonly [key: string]: CanonicalTypeValue };

/** Describes a v2 boundary Flow directly or through one pinned source shorthand. */
export type BoundaryTypeExpression = Flow | "json" | "text";

/** Describes one child-module ingress boundary projection. */
export interface ProjectInputConfig {
  /** Names the child boundary topic that must match its parent interface entry. */
  readonly topic: string;
  /**
   * The base type this input injects, such as "float". If you omit it, the SDK writes no `shape`
   * key. The boundary then uses the `absent` Flow the daemon publishes for this slot
   * (`actor.create-inputs`, requirement `[3, absent]`).
   */
  readonly shape?: BaseShape;
}

/** Describes one child-module egress boundary projection. */
export interface ProjectOutputConfig {
  /** Names the child boundary topic that must match its parent interface entry. */
  readonly topic: string;
}

export type BoundaryInterface<Names extends string = string> = readonly Names[];

/** Describes a finite literal-keyed template module map. */
export type TemplateReferenceMap<Names extends string = never> = Readonly<{
  [Name in Names]: string;
}>;

/** A bundle source declares an editable child scope. A named function supplies a stored Template
 * value. Children generated from that template do not appear in the authoring snapshot.
 */
export type PipelineActorConfig<
  InputNames extends string = string,
  OutputNames extends string = string,
  TemplateNames extends string = never,
> = {
  readonly in: BoundaryInterface<InputNames>;
  readonly out: BoundaryInterface<OutputNames>;
} & (
  | { readonly source: string; readonly template?: never }
  | { readonly template: () => void; readonly source?: never }
);

/** A replicator creates its cells from one stored Template value. Supply the policy and boundary
 * fields together. A policy alone is insufficient.
 */
export type ReplicatorConfig = ConfigFields<ActorConfig<"replicator">> & {
  readonly template: () => void;
  readonly in: BoundaryInterface;
  readonly out: BoundaryInterface;
};

/** A CEL string or arrow function lowered by semanticPrepass. The expression is never executed as JavaScript. */
export type TransformExpression<
  Input = CircularValue,
  Output = CircularValue,
> = string | ((event: Input) => Output);

/** A CEL string, a config reference, or a predicate arrow over the payload that `semanticPrepass` lowers to CEL. */
export type PredicateExpression<Input = CircularValue> = string | ConfigReference | ((event: Input) => boolean);

/**
 * Selects the public authoring configuration for a constructor name. An unresolved generated entry
 * keeps its unresolved type and cannot accept arbitrary fields.
 */
export type AuthoringConfigFor<Name extends PublicActorSpelling> =
  Name extends "project_input"
    ? ConfigFields<ProjectInputConfig>
    : Name extends "project_output" | "primary_output"
      ? ConfigFields<ProjectOutputConfig>
      : Name extends "pipeline_actor"
        ? PipelineActorConfig
        : GeneratedConfigFor<Name>;

/** Restricts provider-neutral actor replacement input to first-class Circular records. */
export type ReplacementConfig = CircularRecord;

export type { InputConfig, TextConfig } from "@circular/specs";
