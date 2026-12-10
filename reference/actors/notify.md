# notify

Submits user notifications to a declared local program or HTTP webhook, spaced by
`minimum_interval`. When a notification arrives inside that interval, what happens to it is
your choice: suppress it, keep only the latest, or hold wire inputs at the destination inlet
under its capacity and delivery policy.

## Ports

| Direction | Name | Payload | Required |
| --- | --- | --- | --- |
| Inlet | `notification` **(primary)** | Object `{ title: String, body: String }` | Yes |

There is no ordinary outlet: `notify` is a terminal sink. A matching successful delivery
and a failed effect settlement produce no outlet emission. The journal records rejected inputs.

Both `title` and `body` are required strings. A non-object payload, or a missing or
non-string `title` or `body`, fails the projection. Empty strings are not separately
refused. Nothing is synthesised for you — if an upstream payload has a different shape,
build `title` and `body` explicitly in the wire preprocessing.

How the sink renders the two fields depends on the sink kind. For `webhook_url` and
`webhook_secret` it sends a JSON object with a single `text` field holding `*<title>*`, a
newline, then `<body>`. For `program`, `title` and `body` are passed as the first two
arguments with empty standard input inside the OS process boundary.

## Configuration

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `program` | String | **Exactly one of `program`, `webhook_url`, `webhook_secret`** | Normalized absolute path of a local notification executable. |
| `webhook_url` | String | **Exactly one of `program`, `webhook_url`, `webhook_secret`** | Direct incoming webhook URL (`https://...`, or `http://` on a loopback host). |
| `webhook_secret` | String | **Exactly one of `program`, `webhook_url`, `webhook_secret`** | Secret file name in `<state>/secrets/<name>` (mode `0600`) holding the webhook URL. |
| `minimum_interval` | Integer milliseconds (`bigint`) | **Yes — no default** | The shortest gap between two submissions. Zero allows consecutive submissions without a wait. |
| `during_interval` | `"suppress"` \| `"latest"` \| `"queue"` | **Yes — no default** | What to do with a notification that arrives during the interval. |
| `retry_delays` | Array of whole milliseconds (`bigint`), each at least 1 | No — if omitted, uses `[effects] retry_delays` from the daemon's `config.toml` | Delays in milliseconds between delivery retries. A delivery is retried when it never reached its receiver or when the webhook answered with `429` or `503` (see Rejections). The length of the array is the number of retries; `[]` never retries. |
| `capabilities` | `{ UserNotify: { approval } }` | **Yes — no default** | Permission to send notifications. `capabilities.UserNotify.approval` is `"none"` or `"required"` and must be written. Without the key the declaration is refused with `config.capabilities = <missing>`, and without the entry with `config.capabilities.UserNotify.approval = <missing>`. |

A delivery waits for approval when `capabilities.UserNotify.approval` is `"required"`. There is no
top-level `approval` key; a declaration that writes one is refused.

Supplying none of `program`, `webhook_url` and `webhook_secret`, or more than one of them, is
refused before the change commits. A negative `minimum_interval` is also refused before the
change commits; `0` means no cooling.

## State

Either ready, or cooling. Regardless of the interval state, the actor projects each notification when it processes it. If projection fails, the actor records the notification as a rejected input (see Rejections) and keeps its current state. While cooling the actor holds the current
arming. `suppress` suppresses the notifications that pass projection during the interval. `latest`
holds at most one whole payload that passed projection, replacing it with each new one that passes.
`queue` closes the `notification` inlet, so wire inputs wait at the destination inlet
under its capacity and delivery policy. The actor keeps no internal notification queue. The
`_timer` inlet remains open.

The interval is measured from the moment of **submission**, not from a delivery
acknowledgement, and the boundary is realised by a wake-up whose arming matches — the actor
does not compare clock values. With `minimum_interval` of zero the actor stays ready and
arms nothing.

When a wake-up with the matching arming arrives, `queue` returns to ready and opens the
notification inlet. The next held input is recorded as an arrival and processed through
the normal notification path; a submitted notification starts another interval.
Under `latest`, a stored payload is projected and submitted at the wake-up, starting
another interval. With no stored payload, the wake-up returns the actor to ready.

Restart reconstructs deferred notifications and pending schedules by replaying this actor's
recorded arrival column. If the actor's cached checkpoint matches the recorded arrivals, replay resumes where the checkpoint left off. Otherwise it starts with the first arrival. A configuration
replacement starts fresh while the previous incarnation sends its deferred notifications
using its own configuration and schedules.

## Rejections

| Code / name | When |
| --- | --- |
| `ConfigRejected` | Sink (`program`, `webhook_url` or `webhook_secret`), interval or interval policy does not satisfy the schema. |
| Failed effect settlement | After submission, delivery failures such as `parameter_denied` (for example, a missing or unreadable `webhook_secret` file, or a non-loopback plain `http://` URL in `webhook_secret`), `retry_exhausted` or `interpreter_fault` are recorded as effect outcomes. For that settlement, the actor emits nothing and creates no rejected input record. |
| Retried delivery | A delivery that never reached its receiver — the webhook host name did not resolve, the connection was refused or timed out before it was established, or the local program could not be started — or that the webhook answered with `429` or `503` is sent again by the effect executor after the waits in `retry_delays`. The actor sees only the last settlement; after the last wait it is `retry_exhausted` with the number of attempts. With `retry_delays: []` the first failure reaches the actor as it is (`transport_unreached` or `remote_deferred`). A delivery that may already have arrived is not sent again and fails at once with `transport_terminal`: a webhook `5xx` other than `503`, a connection that dropped or timed out after the request was sent, or a program that ran and did not exit 0, including one stopped by `process.deadline_secs`. A webhook `4xx` other than `429` is `parameter_denied` and is not retried. Pause and Force Pause cancel a waiting retry. |
| `cooling` (suppression) | A notification that passes projection arrived during the interval under the `suppress` policy. This is a normal suppression, not a failure. |
| `stale_timer_fire` (suppression) | A `_timer` wake-up that is not a UInt, arrives while the actor is ready, or does not match the current arming. It changes nothing. This is a normal suppression, not a failure. |
| `input_out_of_domain` (projection failure) | A notification cannot be turned into a title and body. In any interval state, the actor records the original notification as a rejected input when it processes it. It changes no state: under `suppress` it is not suppressed, under `latest` it is not stored, and a `queue` input released after the inlet opens leaves the actor ready for the next input. |
| Outcome kind mismatch | A successful settlement that is not a notification delivery for this actor's sink. The actor records the settlement as a rejected input with reason `input_out_of_domain`. |

## Secret custody for `webhook_secret`

To keep an incoming webhook URL out of authored source, write the URL to a mode-0600 file at
`<state>/secrets/<name>` (inside a mode-0700 `<state>/secrets` directory) and reference `<name>`
in `webhook_secret`. No `[secrets]` section in `config.toml` is needed, and updating the secret
file takes effect on the next delivery without restarting the daemon.

## Example

```ts
import { notify, text } from "@circular/core";

export const transition = text({
  format: "json",
  emit_on_start: true,
  text: JSON.stringify({ from: "Ok", to: "Firing" }),
});
export const escalate = notify({
  program: "/usr/local/bin/notify-send",
  minimum_interval: 60000n,
  during_interval: "latest",
  capabilities: { UserNotify: { approval: "none" } },
});

// The arriving value is named `event` in the map, whatever the inlet is called.
transition
  .map("{'title': 'Alert ' + event.to, 'body': event.from + ' -> ' + event.to}")
  .into(escalate);
```
