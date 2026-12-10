# output

> **Alpha:** Use `projectOutput({ topic })` inside a child module opened by
> `pipelineActor({ source, in, out })`. The [two-file example](pipeline_actor.md#example)
> shows the parent and child together. A top-level `output` is refused at activation
> (`boundary activation rejected`); use a result mount to observe a top-level actor.

Declares an outlet on the pipeline that contains it. Within its scope, you can wire another actor to the inlet. The parent container exposes the same declaration as an outlet. Events that settle on the inside inlet are relayed to the matching outlet on
the parent.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet (inside the scope) | derived boundary port | Any value | — |

The actor registers no authored fixed ports. One boundary port is derived from the
declaration: its wiring face inside the child scope is an inlet, and the matching face on
the parent container is an outlet.

Port identity does not come from the label. Renaming preserves the port. Deleting the actor
and creating a new one with the same label produces a new identity.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `label` | String | **Yes — no default** | The display name of this boundary. |
| `primary` | Boolean | No | Set to `true` to select this outlet as the parent container's primary output. |

`primaryOutput({ topic })` declares an `output` with `{ label: topic, primary: true }`.
With several outlets, the daemon uses the marked outlet for wires that do not name an outlet and refuses multiple marks with code 1 (`duplicate_primary_output`). A sole outlet is primary without a mark.

## State

`output` runs as a boundary actor with no retained state. Its hook relays arrivals
across the scope boundary.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | The configuration does not satisfy the schema. |

The boundary hook relays arrivals without inspecting their payloads.

## Example

In `scopes/worker.ts`, with the parent in the [module example](pipeline_actor.md#example):

```ts
import { projectInput } from "@circular/core";

export const request = projectInput({ topic: "request", shape: "float" });
export const doubled = request.map("event * 2.0").tap();
export const result = doubled.projectOutput({ topic: "result" });
```

The `topic` becomes the child boundary's `label` and matches the parent's `out: ["result"]`.
Each actor has its own exported binding. The function `template` form's generated children
do not appear on the canvas in this release.
