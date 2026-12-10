# tap

Passes every payload through unchanged. Use it to observe values on a wire or to give an observation mount a stable, named attachment point.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `event` **(primary)** | Any value | Yes |
| Outlet | `event` **(primary)** | The same payload, unchanged | — |

The registration uses the same item type and flow kind for the inlet and outlet.

Each emission gets its own identity and stamp. The payload and its type stay the same.

## Configuration

`tap` takes no configuration. Its constructor sends `null`. Any other value, including the empty object `{}`, is
refused at admission (see Rejections).

## State

Stateless. It does not retain the last input, the last output, or any observation snapshot.

## Rejections

`ConfigRejected` (code 1) at admission when the configuration is anything other than `null`:
the empty object `{}`, an object with keys, or any other value. The value is not normalised to
`null`, and the refusal points at no key because the schema has none.

At runtime there is nothing to refuse: `tap` does not inspect or transform the payload.

## Example

```ts
import { input } from "@circular/core";

export const upstream = input({ label: "values" });
upstream.mount("values", "request");

export const observed = upstream.tap();
observed.mount("what-is-flowing-here");
```
