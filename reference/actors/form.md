# form

> The SDK accepts a field-name to base-type map, for example `form({ fields: { question: "string", count: "int" } })`.

A place where a person fills in a typed draft and commits it into the graph. `form` does not
produce values on its own: it is an injection boundary, like `input`, with one difference —
it carries the type of that boundary in its own configuration.

The draft stays in the client while the form is being filled in. The graph receives the value when the person commits it.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Outlet (inside the scope) | derived boundary port **(primary)** | Exactly the type carried by `fields` | — |

The registration declares one injectable inlet; like `input`, the wiring face of that
declaration inside the scope is an outlet. There are **no authored inlets**.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `fields` | In the SDK, a map of field name to base type (`{ question: "string" }`); a shape the map cannot spell, such as a nested one, as the array carrying the canonical type expression | **Yes — no default** | The type of the submitted value. Open records accept extra fields. |

`fields` reuses the published canonical type-expression carrier, so there is no second
schema language for form fields: the object-shaped field list **is** the form's fields. A
structure the client cannot draw falls back to raw entry on the client side; that is a
presentation choice, not part of this contract.

In SDK source, `fields` accepts a plain object of field names to `BaseShape` spellings from
`@circular/protocol`. Object key order becomes field order. The SDK lowers the map to the
same canonical array as the canvas. An empty map, `fields: {}`, declares a form with no
fields. Canonical arrays remain accepted for shapes the map cannot express.

On the default canvas, set the fields in the new window’s form before creating the actor. To change an existing form, use the SDK or **Configure** in the actor’s window.
Remaining fields need nonempty, distinct names before submission.

Generated source (`current.ts`) uses the map for a Stream of a closed Object containing
only Base fields when object key order preserves the fields. Other values retain their
canonical array spelling.

`fields` is required: a declaration without it is refused. The SDK throws
`authoring.prepass.config-not-literal`, and the daemon answers `ConfigRejected`.

## State

Form runs as a stateless boundary actor that forwards an accepted commit. It has no
checkpointed state.

The draft, the cursor and the validation markers all belong to the client and are not
pipeline values.

## Rejections

| Code / name | When |
| --- | --- |
| `authoring.prepass.config-not-literal` | The SDK receives a non-object `fields` value other than a canonical array, or a map value outside the published `BaseShape` vocabulary. |
| `ConfigRejected` | `fields` is missing, or is not a canonical type-expression carrier. The daemon also rejects a free-form string for `fields`. |
| Format fault (injection) | A committed value outside the type the boundary declares. **No arrival is produced.** This is a fault in the value, not a failed mount lookup, so it is reported with a format-fault code and the next step is to resend a value that fits. |

Reasons a form may be unusable at a given moment — no fields configured yet, no injectable
input, an unbound field input, an unconnected commit provider — are runtime and topology
facts, not failures of this actor.

## Example

```ts
import { form } from "@circular/core";

export let request = form({ fields: { question: "string", count: "int" } });
request.mount("request", "request");
```

The fields describe the draft. The request mount gives the canvas an address in this scope for submitting it, as with an [input boundary](input.md#example). The default canvas adds that mount when it creates the form.
