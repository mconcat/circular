# input

Declares an inlet on the pipeline that contains it. `input` is not a source that produces
values — it is a boundary declaration. Within its scope, you can wire the outlet to another actor. The parent container exposes the same declaration as an inlet.

External injection can target an exported input boundary, including a `form` boundary.
An export mount’s request role resolves to that boundary port, preserving the payload.

An accepted Send is an injection receipt, not evidence of completion.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Outlet (inside the scope) | derived boundary port | A stream of the base type `shape` names; Any when there is no `shape` | — |

The actor registers no authored fixed ports. One boundary port is derived from the
declaration: its wiring face inside the child scope is an outlet, and the matching face on
the parent container is an inlet.

Port identity does not come from the label. Renaming preserves the port and the existing
wiring. Deleting the actor and creating a new one with the same label produces a new port,
and old edges and export references are not re-bound to it.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `label` | String | **Yes — no default** | The display name of this boundary. |
| `shape` | In the SDK, one base type name (`"float"`); on the wire, the canonical type expression of a stream of that base type | No — without it the boundary is Any | The type of value this input accepts. |

`shape` takes one `BaseShape` spelling from `@circular/protocol`: `null`, `bool`, `int`,
`float`, `string`, `bytes` or `uint`. The SDK lowers `shape: "float"` to the canonical type
expression `[1n, [2n, "float"]]`, the value the canvas writes too. Generated source
(`current.ts`) prints it as `shape: "float"`. In a child module, `projectInput({ topic, shape })`
takes the same key.

When an input declares `shape`, each wire is checked against that type. For example, the daemon rejects a wire from a `float` input to a plain-text `text` actor's `set` inlet (`String`). An input without `shape` is Any. Its own outgoing wire to a typed inlet is
accepted without that check. A wire further downstream is checked, so `input → text.in.set` is accepted
and `input → tap → text.in.set` is refused.

Edit the input shape in the new window before creating it. To change an existing input, open **Configure** from its name or edit it with the SDK.

## State

`input` runs as a pass-through boundary actor with no checkpointed state.

## Rejections

| Code / name | When |
| --- | --- |
| `authoring.prepass.config-not-literal` | The SDK receives a `shape` that is not a published `BaseShape` spelling. |
| `ConfigRejected` | The configuration does not satisfy the schema, including a `shape` that is not the canonical type expression of a stream of one base type. |
| Unresolved reference (admission or injection) | A wire or export reference still points to a deleted boundary actor. Nothing is re-bound to a new actor just because the label matches. |

The boundary hook relays the arrival. Backpressure is handled at the receiving inlet.

## Example

```ts
import { input } from "@circular/core";

export const incoming = input({ label: "Transcript envelope" });
incoming.mount("transcripts");
```

```ts
import { input } from "@circular/core";

export const samples = input({ label: "Samples", shape: "float" });
export const high = samples.alert("event > 1.0", {
  firing_delay: 5000n,
  recovery_delay: 5000n,
});
samples.mount("samples");
```
