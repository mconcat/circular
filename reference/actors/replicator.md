# replicator

Routes events into keyed child cells. The actor creates one cell from the referenced template for each distinct key. Later events with the same key go to that cell. A cell retires
after its idle window, and a capacity limit bounds how many cells can be alive at once.

Like `pipeline_actor`, it creates a child from a template. Here, each key gets its own child.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `event` **(primary)** | Any value | Yes |
| Outlet | derived, one per template `output` (primary when there is one) | Same type and arity as the template `output` declares | Derived from the template |

The inlet is fixed; the outlets are folded from the referenced template's `output`
declarations, exactly as they are for a `pipeline_actor`. Configuration does not expand
ports, and the set of live cells does not either — cells do not each get their own port.

The referenced template must declare **exactly one** boundary inlet, because `event` is the
only inlet and there is no port with which to choose a destination inside the cell. A
template with zero or more than one `input` is refused at admission.

When a cell emits on one of its `output` boundaries, the value leaves through the matching
container outlet. With one output, that outlet is primary.
In a deployment declaration, the runtime handle's `tap()` uses the primary outlet.
The TypeScript handle exposes `tap()` and `into()` only on named outlets.
For the `result` outlet below, `workers.out.result.tap()` observes the output.
`workers.out.result.into(sink)` connects it to the sink.
The emission envelope does not carry the cell key. If downstream actors
need the key, include it in the payload inside the template before emitting. There is no
global ordering between cells; within one cell, order is the arrival order on that cell's
`output` inlet.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `template` | Template function reference | **Yes — no default** | The program used to create a cell for each key. Pass the function, not a string name. |
| `in` | Array of topic names | **Yes — no default** | Entry topics, matched against the template's `input` labels. |
| `out` | Array of topic names | **Yes — no default** | Exit topics, matched against the template's `output` labels. |
| `at` | Array of path segments | **Yes — no default** | The exact payload path whose value becomes the cell key. An empty array selects the whole payload. |
| `ttl` | Integer milliseconds (`bigint`), greater than zero | **Yes — no default** | A cell that sees nothing for this long retires. There is no "never expires" value. |
| `capacity` | Integer (`bigint`), at least 1 | **Yes — no default** | The maximum number of live cells. |

The value selected by `at` must be a `String`, signed integer (`Int`), or `Bool`.
`Float` values, including whole-valued floats, and unsigned integers (`UInt`) are outside
the key domain. The signed integer domain is the full `Int` range, not the JavaScript
safe integer range.

`ttl = 0` and `capacity = 0` are outside the value space. You must set the idle lifetime explicitly.

You can change `ttl` or `capacity` while the actor is running. The new `ttl` applies the next time the actor arms an idle timer. The new `capacity` applies the next time it decides whether to create a cell. Changing `at` starts a new incarnation because the path determines each cell's key.

## State

Per-key activity bookkeeping. Each accepted keyed input renews that cell's idle timer;
earlier timer firings cannot retire it. The idle window starts at the input's recorded
arrival time. At capacity, the cell whose last keyed input arrived earliest retires first,
using the replicator's arrival order, with ties broken by canonical key order.

The instances window lists the cells. Select a cell to enter its scope. From the SDK, query `instance.transitions` for their recorded history.

The set of live cells is **not** actor state — it is reconstructed from the recorded mint
and retire history. The cell registry tracks one live cell per key and generation. When a
key retires and later returns, the new cell has the same address and a later generation;
the old accumulation does not come back.

An accepted template edit also applies to standing cells. You can change preprocessing
on a boundary wire, connect or remove downstream wires, or bind a config reference to a
cell output. Inside each live cell you can add or retire actors and wires, or update an
actor’s config. A timer you leave in place keeps its sequence. New cells start with the
edited template. After restart the journal restores the cells and their edits.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | `at`, `ttl` or `capacity` missing or outside its value space, including `ttl = 0` and `capacity = 0`. |
| Boundary disagreement (admission) | The referenced template does not declare exactly one boundary inlet. |
| `input_out_of_domain` | The `at` path cannot select a value, including a missing segment or a segment that cannot be traversed. |
| `input_out_of_domain` | The selected value is `Null`, `Bytes`, an array, an object, `UInt`, or any `Float` (including whole-valued, fractional, `NaN`, and infinite values). |

During its turn, the actor records the input as rejected with processing cause `input_out_of_domain`. It emits nothing and makes no cell mutation for that input. A subsequent
valid input is processed normally. Idle expiry and capacity retirement are normal lifecycle
transitions, not failures.

## Example

```ts
import { input, replicator, projectInput, projectOutput } from "@circular/core";

export function worker() {
  const incoming = projectInput({ topic: "request" });
  const outgoing = projectOutput({ topic: "result" });
  incoming.into(outgoing);
}

export const workers = replicator({
  template: worker,
  in: ["request"],
  out: ["result"],
  at: ["sessionId"],
  ttl: 60000n,
  capacity: 16n,
});

export const requests = input({ label: "requests" });
requests.into(workers.in.event);
```

Outside the cell, the wire enters `workers.in.event`. Inside `worker`, `incoming` is the local name for the `request` boundary that receives the event for that key.
