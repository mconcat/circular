# alert

Samples a predicate once per arriving event and holds that result until the next event.
When the held result has persisted long enough to move the alert between its three states,
one transition is emitted on the `transition` outlet. Inputs remain observable in the
recorded arrivals.

An `alert` actor samples its predicate only when an upstream event arrives. It has no polling interval of its own.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `event` **(primary)** | Any value; the predicate samples this payload | Yes |
| Outlet | `transition` | Closed object `{ from: String, to: String }` | Wire by name |

The transition payload carries only the two state tags. The time of the transition is not a
payload field; it is carried by the recorded arrival.

There is no default output. Wire `transition` by name.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `predicate` | String expression (or a source arrow) over the `event` payload | **Yes — no default** | Evaluated once per arrival. A boolean true is read as a violation. |
| `firing_delay` | Integer milliseconds (`bigint`), greater than zero | **Yes — no default** | How long a violation must last before the alert fires. |
| `recovery_delay` | Integer milliseconds (`bigint`), greater than zero | **Yes — no default** | How long the condition must stay clear for the alert to recover. |

The polarity is fixed: `true` means violation. There is no configuration key that inverts
it. If evaluation fails or returns a non-Bool value, the alert skips the sample and keeps its state. It records the event as a rejected input with the actor-declared reason `predicate_failed`.

## State

Three states, starting at `Ok`:

- **`Ok`** — no violation is firing. It may or may not have a firing delay armed.
- **`Firing`** — the violation persisted through the firing delay.
- **`Cooldown`** — a recovery was seen while firing, and the recovery delay is armed.

The actor tracks whether a delay is active and which wake-up it expects.
The predicate result is held between arrivals: several timer wake-ups between two events do
not re-evaluate it.

| Situation | What happens | `transition` |
| --- | --- | --- |
| First `true` sample while ok and unarmed | Arms a wake-up after `firing_delay` | none |
| Further `true` samples while armed | Keeps the original deadline | none |
| A `false` sample while armed | Clears the candidate and the arming; the late wake-up is then suppressed | none |
| The armed wake-up arrives | Moves to firing | `Ok` → `Firing` |
| A `false` sample while firing | Moves to cooldown and arms a wake-up after `recovery_delay` | `Firing` → `Cooldown` |
| A `true` sample while in cooldown | Clears the recovery arming and returns to firing immediately | `Cooldown` → `Firing` |
| The recovery wake-up arrives | Returns to ok | `Cooldown` → `Ok` |

Counting samples is not part of the rule: after the first `true`, the alert fires when the
armed wake-up arrives and no `false` sample came first. Stale wake-ups from a superseded
arming are suppressed and change nothing. A fresh incarnation starts at `Ok` with nothing
armed. A configuration replacement starts fresh while the previous incarnation completes
its pending arming with its own schedule. Restart reconstructs the state and
pending schedules by replaying this actor's recorded arrival column. If the actor's cached checkpoint matches the recorded arrivals, replay resumes where the checkpoint left off. Otherwise it starts with the first arrival.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | A required field (`predicate`, `firing_delay` or `recovery_delay`) is missing or malformed, or the predicate cannot be parsed or cannot produce a boolean. The shape wired into `event` can also reveal an incompatible comparison, such as `event > '1'` with an `int`-shaped input. The daemon reports the mismatch at `config.predicate` and rejects the edit, including an edit that changes only an upstream actor or wire. |
| `predicate_failed` (rejected input) | The predicate did not return a boolean for this event. The actor records the event as a rejected input and continues processing events. Its state, timers and health stay the same. |

## Example

```ts
import { alert } from "@circular/core";

export const latency = alert("event.latency_ms > 1000.0", {
  firing_delay: 30000n,
  recovery_delay: 60000n,
});

export const changes = latency.out.transition;
```

The predicate can compare any combination of `int`, `uint` and `double`. Here,
`event.latency_ms > 1000.0` works with either an integer or a floating-point latency.
If the field's kind was unknown at admission and a sample contains a string in that field,
the alert records the sample as a rejected input with reason `predicate_failed` and leaves its timers unchanged.

A threshold on a Prometheus HTTP API answer reads the sample text as a number:

```ts
export const errorRate = alert(
  "event.data.result.exists(r, r.value[1] != 'NaN' && double(r.value[1]) > 0.05)",
  { firing_delay: 30000n, recovery_delay: 60000n },
);
```

The `!= 'NaN'` test is there because a `0/0` ratio arrives as the text `"NaN"`, and an
ordering comparison with `NaN` is an evaluation error. Without the test, the actor records the sample as a rejected input with reason `predicate_failed`. See "Functions inside an expression" in
[`combinators.md`](../combinators.md).
