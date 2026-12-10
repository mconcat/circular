# text

Holds a plain-text string (`format: "text"`) or a structured JSON value (`format: "json"`) and emits it on `text` whenever `bang` receives an arrival (and optionally once at startup when `emit_on_start: true`).

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `bang` **(primary, injectable)** | Any value; the content is not read — it is a trigger pulse | No — optional |
| Inlet | `set` | `String` or UTF-8 `Bytes` when `format: "text"`; JSON `String`/`Bytes` (parsed) or structured `Value` when `format: "json"` | No — optional |
| Outlet | `text` **(primary)** | `String` when `format: "text"`; `Any` (decoded JSON `Value`) when `format: "json"` | — |

- **`bang`** ignores its own payload and emits the held value on `text` once. Because `bang` is `injectable`, the canvas **Trigger** hand or an export `request` mount can fire it directly without an upstream `input` actor.
- **`set`** replaces the held value without emitting. When `format: "json"`, incoming `String` or `Bytes` payloads are parsed as JSON into a structured `Value`, while already-structured values (`Object`, `Array`, numbers, booleans, `null`) are stored directly.
- **`emit_on_start: true`** emits the initial value once when the actor's lifetime opens.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `text` | `String` | No — default `""` | Initial text (or JSON literal string when `format: "json"`) held by the actor. |
| `format` | `"text" \| "json"` | No — default `"text"` | Selects whether `text` holds plain UTF-8 text or parses `text` as a JSON value. |
| `emit_on_start` | `Bool` | No — default `false` | When `true`, emits the initial value once when the actor opens. |

## State

The current value — initialized from `text` (parsed as JSON when `format: "json"`), and replaced by each valid `set` arrival. Checkpointed and restored from the recorded arrival column on restart.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` (`text.invalid_json`) | `format` is `"json"` and `text` is not valid JSON, or an unknown/ill-typed configuration key is supplied. |
| `input_out_of_domain` | In `"text"` format, `set` receives a value that is neither `String` nor valid UTF-8 `Bytes`; in `"json"` format, `set` receives a `String` or `Bytes` payload that is not valid JSON. Recorded as a rejected input; the held value is unchanged. |

## Example

```ts
import { agent, text, timer } from "@circular/core";

export const tick = timer({ every: 60000n });
export const prompt = tick.text({ text: "Summarize recent anomalies in two sentences." });
export const reviewer = prompt.agent({ harness: "claude", transport: "pipe" });

export const seed = text({
  format: "json",
  emit_on_start: true,
  text: '{"service":"checkout","threshold_ms":300}',
});
```
