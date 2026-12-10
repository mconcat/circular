# Incident Autopilot — receive incidents by webhook, run remediation and verification, and notify

Incident Autopilot receives Grafana alerts through a webhook.
It runs a remediation tool and then verifies the result.
It sends a resolution or escalation notification through the configured channel.

Deployment puts the actors and mounts inside the `incident-autopilot` container by default.
To deploy another copy, supply a new `--scope` and `--listen` with an unused loopback port, for example `--listen 127.0.0.1:32183`. Point the second producer at the new address.
Reusing a scope updates that deployment, including any matching names edited by hand.
If the daemon is absent or does not answer, deployment exits with code 4.
An unknown commit outcome also exits with code 4.
Check the reported reason before retrying.
Deployment exits with code 2 if an argument is invalid.
Double-click the container or press **Enter** in its window to inspect or edit its actors.
Launch the app with `--state` pointing to this state directory and a separate `--user-data-dir` (QUICKSTART §3).
SDK mount addresses include `scope: [{ name: "incident-autopilot" }]` as well as the local mount name.

```text
webhook actor ─▶ parse/map ─▶ match.ok ─▶ route ─▶ remediate ──┬─(exit != 0)─▶ escalation notice
                                      └─(exit == 0)─▶ verify ──┬─(exit == 0)─▶ resolved observation ─▶ resolution notice
                                                               └─(exit != 0)─▶ escalation notice
```

The `resolved` tap records successful verification.
A map reads its output to build the *"Incident resolved"* notification.
Each tool result passes through `match`: only `ok` reaches the exit checks.
An `err` from remediation reaches the invalid-incident alert, while an `err` from verification
sends an *"Incident verification failed"* notification.
Both use the effect failure kind, such as `approval_denied`, if the processing reason identifies an effect failure. Otherwise they use the envelope's reason code.
The notification body reads `verifier failed: <failure>`.

The route's unmatched inputs and bad tool calls go to the alert at `invalid-incident-door`.
Input that fails the inlet preprocessing itself — malformed JSON, for instance — goes to the
same door, because this template wires `match.err` into it (see
[Disposition of invalid input](#disposition-of-invalid-input)). This door lets you observe
arrivals without binding an external notification channel.

## Two lanes — installation and source build

For the alpha release, use the one-line installer (`scripts/install.sh`, QUICKSTART §1). Contributors can build from source.
Both setups define `BIN`, `TPL` and the `circular` shell function. Run the block for your setup.
Later, fill in your pipeline ID and, in the edit example, the session and program paths.

```sh
# Installed with the one-line installer (scripts/install.sh)
PREFIX="$HOME/.local/opt/circular/current"
BIN="$PREFIX/bin"
circular() { "$PREFIX/bin/circular" "$@"; }
TPL="$PREFIX/src/sdk/typescript/templates/incident-autopilot"
```

```sh
# Source build — contributor lane (from the repository root; first run
# cargo build -p engine --bin circular-daemon)
BIN="$PWD/target/debug"
SDK="$PWD/sdk/typescript"
circular() { node "$SDK/circular.mjs" "$@"; }
TPL="$PWD/sdk/typescript/templates/incident-autopilot"
```

`circular` is a shell function, not a variable: an unquoted variable holding two words is split
by bash but not by zsh, the default macOS shell, and a function behaves the same in both. Run
it as `circular edit …`.
An installation keeps this directory as the published repository has it: `program.ts`,
`prepare.mjs`, `bin/remediate`, `bin/verify`, `bin/notify`, `sample-incident.json` and this
README.

For each actor mentioned below, see `reference/actors/<actor>.md` in the published repository or `$PREFIX/src/reference/actors/<actor>.md` in an installation.

## Contents

| File | Role |
|---|---|
| `program.ts` | The SDK program: actors, inlet preprocessing, wires and mounts |
| `prepare.mjs` | Validates tool paths and fills their string literals in the SDK source |
| `sample-incident.json` | A Grafana-shaped sample injection payload (the route picks the remediate call from it) |
| `bin/remediate`, `bin/verify` | Sample tools used in the local example |
| `bin/notify` | Sample macOS notification program taking title and body as its two arguments |

## Daemon configuration

No `<state>/config.toml` entries are needed to deploy and run this template. The `webhook`
actor binds its own loopback socket (`127.0.0.1:32180` on `/incidents` by default), the two
`tool_executor` actors authorize their own `program` paths inside the OS process boundary, and
the `notify` actor declares its own destination (`bin/notify` by default, or an incoming
webhook via `--notify-webhook-secret` / `--notify-webhook-url`). Optional secrets live in
mode-0600 files under `<state>/secrets/`.

## Tool paths and environment

In `tool_executor`'s `tools`, the `program` of a tool with `effect: "spawn"` must be an
executable absolute path.
The environment of a spawned child is scrubbed. It does not inherit HOME or PATH, so write the
interpreter of your tool script and any program it calls internally as absolute paths too, and
do not depend on `$HOME` or on shell startup files. Check a tool you wrote yourself before you
deploy it by giving it the intended input under `env -i /absolute/path/to/tool`.
A spawned child's local proxy admits
only the destinations in `capabilities.ProcessSpawn.egress`, none without it, and direct socket
connections are blocked.

## Run locally

Run the `BIN`, `circular` and `TPL` lines from "Two lanes" above first.
This example uses a separate state directory and listens on `127.0.0.1:32180` at `/incidents`.
If port `32180` is already in use, pass `--listen 127.0.0.1:<port>` to `template deploy` and
use that port in `curl`.

```sh
STATE="$HOME/.circular-incident-demo"
mkdir -p -m 700 "$STATE"

"$BIN/circular-daemon" --state "$STATE" &   # wait for the "circular-daemon: serving" log line
circular pipeline list --state "$STATE"   # one line per pipeline: ProjectId, execution, lifecycle
```

```sh
PIPELINE="<the ProjectId of the pipeline to deploy into, 64 hex characters>"
circular template deploy incident-autopilot --state "$STATE" --pipeline "$PIPELINE" \
  --remediator "$TPL/bin/remediate" --verifier "$TPL/bin/verify"
```

```sh
curl -sS -X POST "http://127.0.0.1:32180/incidents" \
  -H "Idempotency-Key: incident-1" \
  --data @"$TPL/sample-incident.json"
# → 202. incident.txt and fix.txt appear in the pipeline's workspace ($STATE/pipelines/$PIPELINE/workspace) and one
#   arrival is recorded at resolved-door. Read it on the canvas, as described below.
#   bin/notify submits "Incident resolved" to the macOS notification center.
```

To require bearer authentication on the webhook, write a mode-0600 secret file at
`"$STATE/secrets/webhook.bearer"`, redeploy with `--bearer-secret webhook.bearer`, and include
`-H "Authorization: Bearer <secret>"` on `curl`. The deployment JSON lists the declared
listener under `webhooks`.

Preparation checks that the tool and notification programs are executable, unless `--skip-preflight` is given.
The app opens `$HOME/.circular/state` by default, as described in QUICKSTART §2–3.
Its menus do not open this walkthrough's separate `$STATE`.
Launch it with `--state "$STATE"` and a separate `--user-data-dir` (QUICKSTART §3).
Remove that profile directory after the app exits.
Enter the incident container and open **Journal & Replay**. Find the arrival at `resolved` (mount `resolved-door`) and open its row. The operating log on stderr does not show them as arrival records.

## Local notification center

By default, deployment configures `notify` with `program: "$TPL/bin/notify"`. The program
receives the title as its first argument and the body as its second; standard input is empty.
It calls `/usr/bin/osascript` with those fields as arguments, so quotes and line breaks in a
notification stay data (see the `notify` reference page). macOS notification settings control
how the submitted notification is displayed.

To exercise escalation locally, use the failing tool copies described in step 2 under "Send
notifications to Slack" while keeping the default `--notify-program`. A verification failure
submits *"Incident verification failed"* to the same notification center.

## Send notifications to Slack

After running the local example:

1. Create an Incoming Webhook in Slack, write its URL to `$STATE/secrets/slack.webhook_url`
   (inside a mode-0700 `$STATE/secrets` directory) with mode 0600, and redeploy with
   `--notify-webhook-secret slack.webhook_url` — no daemon restart is required:

   ```sh
   mkdir -p -m 700 "$STATE/secrets"
   printf %s "https://hooks.slack.com/services/..." > "$STATE/secrets/slack.webhook_url"
   chmod 600 "$STATE/secrets/slack.webhook_url"
   circular template deploy incident-autopilot --state "$STATE" --pipeline "$PIPELINE" \
     --remediator "$TPL/bin/remediate" --verifier "$TPL/bin/verify" \
     --notify-webhook-secret slack.webhook_url
   ```

2. To exercise failure, make copies of the sample programs under your state directory and
   make the verifier copy exit 5, or make the remediator copy exit 7. Redeploy with
   `--remediator` and `--verifier` naming the copies. Leave the installed template files
   unchanged.
3. Send another POST with a new `Idempotency-Key`.
   A verifier that exits 5 sends *"Incident verification failed — verifier exited
   5"* to the Slack channel. A remediator that exits 7 sends *"Incident
   remediation failed — remediator exited 7"* instead. With the original sample programs, the channel receives *"Incident resolved — verifier confirmed the
   remediation: fix marker present"*. The title and the body are separate fields; they are
   joined here only for readability.

The URL stays in `<state>/secrets/` and is not carried in a config, an effect, a receipt or a
diagnostic.

## Limits

Failure notifications include the tool's exit code.
Resolution notifications include the verifier's standard output.
If the verifier's stdout is not UTF-8, the notification is recorded as a domain failure (`Err`).
That notification is not delivered.
Notification bodies omit standard error.

This template does not include agent triage.
Spawned tool processes run inside the OS process boundary.
A failed remediation or verification process is not retried.
The daemon ends a process at `process.deadline_secs`.
Transient notification failures are retried in the order specified by `effects.retry_delays` (Quickstart §2).

## Grafana contact point: the default webhook payload

In a Grafana contact point, choose Webhook and set the URL to
`http://127.0.0.1:32180/incidents` (or the `--listen` and `--path` you deployed with, listed in
the deployment JSON's `webhooks` array). Grafana must be able to reach that address. If you
deployed with `--bearer-secret`, set the Authorization scheme to `Bearer` with that secret's
value. Use this contact point as the receiver of your alert rule and send Grafana's default
JSON without a custom payload or payload template.

The template reads the webhook envelope's `body` with the existing JSON parse, and a map on the
same wire turns the first alert's `fingerprint` into `id` and sets `tool` to `remediate`.
`arguments` is the first alert's `labels.fault_flag`, the top-level `status`, and the first
alert's `labels.alertname`, joined by single spaces. The demo rule must carry a `fault_flag`
label (for example `paymentFailure`). The remaining alert fields, `annotations` included, are
not put into the call arguments. When several alerts arrive batched together, one call is made
from the first alert.

A 202 means the webhook was accepted. Execution success is confirmed by an arrival at
`resolved-door`. `escalation-door` observes the notify inlet, so every notification this graph
emits passes through it — the two remediation and verification failures and the one resolution.
The route's unmatched inputs and tool call errors are confirmed as arrivals on the
alert's input at `invalid-incident-door`. That alert can observe an input arrival immediately,
and the firing delay of its true predicate is 1 millisecond. All three branches emit an object with the same `id`, `tool` and `arguments` String fields. Use the existing CEL `string(...)` conversion for the Grafana fields. If even one branch emits a different field type, the merged type becomes Any and the wire to the tool input is rejected. A non-Grafana object with no `alerts`
becomes `{id: "invalid-incident", tool: "unmatched", arguments: ""}` and goes to
`invalid-incident-door`. A direct `{id, tool, arguments}` call also takes that branch. `sample-incident.json` contains a Grafana-shaped input. To inspect the original payload on the canvas, enter the container and open the `incident_input` row in **Journal & Replay**.

### Disposition of invalid input

Four kinds of input reach the door over three wires. The recorded body shows which branch each input took.

| Input | Where it splits | Body recorded at the door | Call the alert sees |
|---|---|---|---|
| Non-Grafana JSON that decodes | the else branch of the ingress map → `route.unmatched` | `{id, tool: "unmatched", arguments: ""}` | the same object |
| Malformed JSON | failure of the wire preprocessing `parse` (position 0) → `match.err` | `{code: "processing", detail: ["input_out_of_domain", {failure_point: {edge, step}}]}` | `{id, tool: "preprocess", arguments: "processing"}` |
| JSON whose `alerts` cannot be read | failure of the wire preprocessing `map` (position 1) → `match.err` | the same shape, with `step.kind` equal to `map` | the same |
| Remediation tool failure | `remediate.result` → `remediate_match.err` | `{code, detail, body: {call, effect?}}` | `{id, tool: "remediate", arguments: <failure>}`: the effect failure kind, such as `"approval_denied"`, or the reason code |

**Malformed JSON does not become an unmatched call.** If a preprocessing step fails at the destination inlet, the envelope keeps its `Err` tag and skips the remaining steps. At `input_match.event`, `match` reads that tag and emits the reason on `err` (see the `match` reference page).
This template wires `err` to the door. The engine does not turn preprocessing failures into tool calls. The two branches use different `tool` values so you can distinguish a rejection from an ordinary call.

**`processing` identifies a processing rejection.** Its `detail` retains the processing cause
and optional preprocessing failure location. This template wires the failure branch as `match.err → invalid_incident`.

**The door records the body before preprocessing.** Only an `Ok` value that passes the preprocessing steps reaches the actor's main logic. That is why the third and fourth columns of the table above differ — the scoped
actor's `actor.events` arrival rows show the third column, and the alert sees the fourth.

**An actor's arrival sequence holds more than deliveries.** Select `kind: "actor_arrival"`
for the `invalid_incident` actor in this deployment's scope.
Its `event` inlet receives the rejected inputs, and its `_timer` inlet receives the alert's
scheduled wake. `arrival.scan` takes only a root mount name; use `actor.events`
for this nested deployment.

This ingress is a `webhook` source actor, so the ceiling on a serialized request
body is **1 MiB (1,048,576 bytes)** and anything larger gets a 413. That is a different value
from the 16 MiB of the dedicated `otlp` receiver (see the `otlp` reference page).

Process exit values are integers.
Use the CEL integer literal `0` when comparing an exit code to success.
The unsigned literal `0u` also matches only exit code zero.
The `tool_executor` output has an open object shape.
An effect result's `value` has shape `Any`.
Generated types therefore do not narrow `value.exit` to an integer.

## Approval for effect execution

Approval sits on the declaration that produces the effect. `request`, `file` and
`notify` take it on each grant (`capabilities.<grant>.approval`), `agent` on the `approval` of
its actor config, and process execution on `tools.<name>.approval` inside `tool_executor`. The
only values are `"none"` and `"required"`. A grant's approval must be written; the agent's and a
tool's may be omitted, which means `"none"`, and the SDK does not append a field you omitted.
A tool's approval is declared per tool and inherits neither the executor root's value nor
another tool's.

To require approval for the remediate execution, put it in that tool's declaration in the
authoring code like this. Replace the program path with the real path in your deployment
environment.

```ts
import { toolExecutor } from "@circular/core";

export let remediate = toolExecutor({
  tools: {
    remediate: {
      effect: "spawn",
      program: "/path/to/remediate",
      arguments: [],
      approval: "required",
    },
  },
  capabilities: { ProcessSpawn: { approval: "none" } },
});
```

An actor that holds grants has no top-level `approval`; a declaration that writes one is
refused. The SDK's validation and reconstruction preserve omission, explicit `none` and
`required` exactly as written.

## Edit the deployment

The `session` field in the deployment JSON gives the session directory.
The `program` and `current` fields give the paths to the submitted and reconstructed code. The `delta` field summarizes the declaration changes.
Write a change in that session directory.
Apply it with the session path printed by deployment:

```sh
SESSION="<session>"
PROGRAM="<relative.ts>"
circular edit --state "$STATE" --pipeline "$PIPELINE" --session "$SESSION" --program "$PROGRAM" --approve
```
