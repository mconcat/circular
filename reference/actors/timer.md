# timer

Emits one sequenced tick every configured interval. A pulse on `bang` does not emit
immediately — it restarts the wait with a fresh generation, so a stream of bangs keeps
pushing the next tick further out.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `bang` **(primary)** | Any value; the content is not read | No — optional |
| Outlet | `tick` **(primary)** | Closed object `{ sequence: UInt }` | — |

The daemon supplies the first pulse, so the timer starts even if nothing is wired to its inlet. Configuration does not add ports; there is no phase slot and
no payload-mapping slot.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `every` | Integer milliseconds (`bigint`), greater than zero | **Yes — no default** | The interval between ticks. |

Extra keys are refused.

## State

Two counters: a generation, incremented by each `bang` and when closing, and a sequence,
incremented by each tick. Both start at zero. A configuration replacement starts fresh
counters. The previous incarnation invalidates its pending wake-ups by advancing its
generation and schedules nothing further, including for a held `bang` released while
closing. Its pending wake-ups are suppressed without emitting ticks.

A wake-up whose generation matches the current one emits one tick and rearms the same
generation for another full `every`. A wake-up from an older generation is a normal stale
fire: it is suppressed, and nothing is emitted or rearmed.

**A late wake-up fires once.** It does not produce one tick per missed interval, and the
next arming is the full interval from the moment it fired — so a delayed pipeline shifts
the period rather than catching up. The timer hook uses schedule effects and recorded
wake-ups to advance its sequence.

Restart reconstructs the counters and pending schedules by replaying this actor's recorded
arrival column. If the actor's cached checkpoint matches the recorded arrivals, replay resumes where the checkpoint left off. Otherwise it starts with the first arrival. A new `bang` is not needed to
resume a pending schedule.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | The configuration is not an object; `every` is missing, non-integer, zero or negative; an extra key is present. |
| `input_out_of_domain` | An arrival on a port this actor does not have, or an internal wake-up whose correlation payload is not UInt. The actor records the original arrival as a rejected input. State is unchanged. |

## Example

```ts
import { timer } from "@circular/core";

export const everySecond = timer({ every: 1000n });
export const ticks = everySecond.out.tick;
```
