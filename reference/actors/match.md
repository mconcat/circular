# match

Splits a stream on the **envelope** tag rather than on anything inside the payload. A
successful arrival's payload leaves on `ok`; a failed one's `{ code, detail, body }` leaves on `err`.

`route` branches on a value in the payload. To branch on success or failure, use `match` and leave the tag in the envelope.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `event` **(primary)** | Any value; accepted regardless of the envelope tag | Yes |
| Outlet | `ok` **(primary)** | The payload of a successful arrival, with its type unchanged | — |
| Outlet | `err` | The reason and original body of a failed arrival | Wire by name |

One fixed inlet and two fixed outlets; configuration does not add ports.

A failure carries a code, a detail and the original arrival body:

| `code` | `detail` | `body` |
| --- | --- | --- |
| `processing` | The underlying failure | Original arrival body |
| `outcome_unclaimed` | `null` | Original arrival body |
| `destination_gone` | `null` | Original arrival body |
| `capacity` | `null` | Original arrival body |
| `sender_retired` | `null` | Original arrival body |
| `poisoned` | `null` | Original arrival body |
| `actor_declared` | A string | Original arrival body |

For preprocessing failures, `body` is the recorded arrival before any step in this inlet.
A null arrival body remains `null`; the reason code does not replace it.

`sender_retired` records pending output discarded because its producer left the graph.
`destination_gone` records a delivery whose destination is gone.
A normal shutdown or a producer fault leaves its pending recorded output unsettled for replay.

## Configuration

`match` branches on the envelope tag and takes no configuration. Its constructor sends `null`. Any other value, including the empty object `{}`, is refused at
admission (see Rejections).

## State

Stateless. No previous input, tag, reason or time is kept, and there is nothing to
checkpoint.

## Rejections

`ConfigRejected` (code 1) at admission when the configuration is anything other than `null`:
the empty object `{}`, an object with keys, or any other value. The value is not normalised to
`null`, and the refusal points at no key because the schema has none.

At runtime, none. Receiving a failed arrival is **not** a processing failure for this actor —
it emits one failure value on `err` and continues. For each accepted arrival, the hook selects
`ok` or `err` from the envelope tag and emits on that outlet.

A preprocessing failure that happened upstream is not re-evaluated here. On replay the tag
is recomputed from the recorded arrival and the same branch is taken.

## Example

```ts
import { match, text } from "@circular/core";

export const raw = text({ format: "json", emit_on_start: true, text: "null" });

export const split = match(raw.out.text);
export const good = split.ok;
export const bad = split.err;
```
