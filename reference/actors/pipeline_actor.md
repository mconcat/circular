# pipeline_actor

> **Alpha:** Use `pipelineActor({ source, in, out })` with a child module for nested
> pipelines whose children you want to edit on the canvas. Double-click the container or press **Enter** in its window to open it. The function
> `template` form's generated children do not appear on the canvas in this release.

Opens a child scope and stands as one actor in the parent graph. Its ports are not declared
directly: they are folded from the child's own `input` and `output` declarations, so a
child that declares two inputs and one output becomes a container with two inlets and one
outlet. Nesting is namespacing, not a second runtime — the top level and a nested pipeline
follow the same interface rules.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | derived, one per child `input` | Same type and arity as the child `input` declares | Derived from the child |
| Outlet | derived, one per child `output` | Same type and arity as the child `output` declares | Derived from the child |

The container registers no fixed ports of its own, and configuration does not expand ports.
A single inlet or outlet is primary. If there are multiple inlets, name the destination inlet on each wire.
With multiple outlets, `primaryOutput({ topic })` marks one child output as primary.
In a deployment declaration, the runtime handle's `tap()` uses the primary outlet.
The TypeScript handle exposes `tap()` only on named outlets, as in `worker.out.result.tap()`.
With no marked output, select one by name. The daemon refuses two or more
marked outputs with code 1 (`duplicate_primary_output`).

The daemon derives port identity from the child input and output actors.
`authoring.actor-ports` reports committed ports as `{id, flow, label, primary}`.
An accepted `authoring.edit-admission` returns the candidate's port rows. Renaming a
child `input` or `output` keeps the parent wiring intact. Deleting one and creating a new one with the same label produces a new port, and existing wires still point to the deleted port.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `source` | String | One of `source` or `template` | Bundle path to a child module, such as `scopes/worker.ts`. |
| `template` | Named function reference | One of `source` or `template` | The stored program the container uses to create its child at activation. Its generated children are absent from the authoring snapshot and canvas. |
| `in` | Array of topic names | **Yes — no default** | Entry topics, matched exactly against the child's `input` labels. |
| `out` | Array of topic names | **Yes — no default** | Exit topics, matched exactly against the child's `output` labels. |

Supply either `source` or `template`, together with `in` and `out`. The authoring client
lowers the module form into a container with null configuration, an `UpsertScope`, and
the child's declarations. The function form stores a template and binds the container to
it. A template name string is not a function reference in SDK source.

`in` and `out` declare the topic correspondence only. They are not a second source for the
boundary types — the types come from the child `input` and `output` declarations.

## State

Stateless. The template value, the derived child prototype, and the running child instances
are not fields of this actor.

## Rejections

| Code / name | When |
| --- | --- |
| Authoring diagnostic / `ConfigRejected` | The configuration does not satisfy the schema, or `in` / `out` do not match the child boundary topics. |
| Unresolved reference (admission) | A wire or export still points to a child boundary actor that was deleted and recreated. The new actor is not bound automatically just because its label matches. |

No runtime rejection: boundary relay does not produce actor processing failures.

## Example

Save both files in the session directory that `circular edit` created, with
`scopes/worker.ts` beside `main.ts`, and approve the entry file:
`circular edit --state "$STATE" --pipeline <hex> --session <session directory> --program main.ts --approve`.
`source` is a path from the directory that holds `main.ts`. Each actor, including child boundary actors
and the intermediate `tap`, has its own `export const` or `export let` binding.

`main.ts`:

```ts
import { input, pipelineActor } from "@circular/core";

export const source = input({ label: "values" });
export const worker = pipelineActor({
  source: "scopes/worker.ts",
  in: ["request"],
  out: ["result"],
});
source.into(worker.in.request);
export const seen = worker.out.result.tap();
source.mount("values", "request");
seen.mount("results", "result");
```

`scopes/worker.ts`:

```ts
import { projectInput } from "@circular/core";

export const request = projectInput({ topic: "request", shape: "float" });
export const doubled = request.map("event * 2.0").tap();
export const result = doubled.projectOutput({ topic: "result" });
```

The `map` is preprocessing on `doubled`'s inlet. The factor is written `2.0` because
`request` is a `float` input. A floating-point number times an integer has no CEL overload,
so `event * 2` here is refused before the edit commits.
A floating-point `7.0` injected at `values` is relayed through the child and reaches the
parent observation mount `results` as `14.0`. In the SDK, the JavaScript number `7` is that
value. None of the four wires on that path states a `delay`, so each holds the value for half
a second (see "How long a wire waits" in [`combinators.md`](../combinators.md)).
An integer `7` (`7n`) is relayed to `doubled` as well. The multiplication fails there, and the inlet records the value as a rejected input with reason code `processing` (see "When a step fails" in [`combinators.md`](../combinators.md)).
The child input and output topics match the parent's `in` and `out` entries.
An `input()` or `output()` written in a child module is a port of the container too. The parent's
`in` and `out` do not name it, and the reconstructed program prints it as `projectInput` or
`projectOutput` with its label in `in` or `out`.

Keep actor allocations separate: `request.tap().projectOutput(...)` hides the `tap`
without its own binding and is refused with `authoring.prepass.unbound-actor`.
Opening a `circular edit` session reconstructs this example as `current/main.ts` and `current/scopes/worker.ts`.
