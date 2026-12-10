# Agent Session Monitor — classify scrubbed OTLP JSON logs and metrics

Agent Session Monitor receives scrubbed OTLP JSON logs and metrics through webhooks.
It classifies log batches as `normal`, `warning`, `error` or `unclassified`.
Error evidence takes priority over an INFO severity label.
Metrics batches are recorded as `unclassified`.

Deployment puts the actors and mounts inside the `agent-session-monitor` container by default.
To deploy another copy, supply a new `--scope` and two unused loopback ports, for example `--logs-listen 127.0.0.1:32184 --metrics-listen 127.0.0.1:32185`. Point the second producer at the new addresses.
Reusing a scope updates that deployment, including any matching names edited by hand.
If the daemon is absent or does not answer, deployment exits with code 4.
An unknown commit outcome also exits with code 4.
Check the reported reason before retrying.
Deployment exits with code 2 if an argument is invalid.
Double-click the container or press **Enter** in its window to inspect or edit its actors.
Launch the app with `--state` pointing to this state directory and a separate `--user-data-dir` (QUICKSTART §3).
SDK mount addresses include `scope: [{ name: "agent-session-monitor" }]` as well as the local mount name.

```text
POST /logs (127.0.0.1:32181)
  -> input_logs(webhook) -> [parse -> normalize_logs(map) -> classify_logs(map)]
  -> classify_logs_match(match)
       ok  -> by_class_logs(route) -> observed_logs(tap) -> agent-observed-logs
       err -> [map: classification=warning] -> invalid_logs(tap) -> agent-invalid-logs

POST /metrics (127.0.0.1:32182)
  -> input_metrics(webhook) -> [parse -> normalize_metrics(map) -> classify_metrics(map)]
  -> by_class_metrics(route) -> observed_metrics(tap) -> agent-observed-metrics
```

`route` sends each structured `classification` value (`normal|warning|error|unclassified`) to its own outlet. Unexpected values reach the same observation tap through the fixed `unmatched` outlet. The actors are `webhook`, `match`, `route` and `tap`. The wire preprocessing steps are `parse` and `map`. Logs pass through a single preprocessing chain, so one
JSON failure is not duplicated into several errors. `match.err` preserves the original `code` and
`detail`, attaches the existing `classification: "warning"` marker, and delivers it to the
`invalid_logs` tap and the `agent-invalid-logs` result mount. The failure position inside `detail`
is preserved as well. The result mount shows the warning. It does not change the alert state or send a notification. An explicit `in` guard routes inputs with a missing field to `unclassified`. Domain failures such as a type mismatch on a field that is present, or broken
JSON, are left as an Err for `match` to receive.

By default `input_logs` listens on `127.0.0.1:32181` at `/logs` and `input_metrics` listens on
`127.0.0.1:32182` at `/metrics`. Pass `--logs-listen` and `--metrics-listen` to override them.

## Two paths — installation and source build

For the alpha release, use the one-line installer (`scripts/install.sh`, QUICKSTART §1). Contributors can build from source.
Run the block for your installation before continuing.

```sh
# Installed with the one-line installer (scripts/install.sh)
PREFIX="$HOME/.local/opt/circular/current"
BIN="$PREFIX/bin"
circular() { "$PREFIX/bin/circular" "$@"; }
TPL="$PREFIX/src/sdk/typescript/templates/agent-session-monitor"
```

```sh
# Source build — contributor path (from the repository root; first run cargo build -p engine --bin circular-daemon)
BIN="$PWD/target/debug"
SDK="$PWD/sdk/typescript"
circular() { node "$SDK/circular.mjs" "$@"; }
TPL="$PWD/sdk/typescript/templates/agent-session-monitor"
```

`circular` is a shell function, not a variable: an unquoted variable holding two words is split
by bash but not by zsh, the default macOS shell, and a function behaves the same in both. Run
it as `circular edit …`.
An installation keeps this directory as the published repository has it: `program.ts`,
`source-adapter.mjs`, `prepare.mjs`, `live-smoke.mjs`,
`samples/` and this README.

For each actor mentioned below, see `reference/actors/<actor>.md` in the published repository or `$PREFIX/src/reference/actors/<actor>.md` in an installation.

## Layout

| File | Role |
|---|---|
| `source-adapter.mjs` | Source normalization and classification expressions |
| `program.ts` | The SDK program: classification, routes, taps and mounts |
| `prepare.mjs` | Inserts the source expressions into the SDK configuration as literals |
| `live-smoke.mjs` | A live check that opens `actor.events` first, then injects a sample or waits for an accepted OTLP arrival |
| `samples/` | Normal, warning, unclassified and metrics samples, plus the Codex INFO-error sample |

## Daemon configuration

Use an absolute path to a state directory that only its owner can access. No `config.toml` is
needed: the two `webhook` actors bind their own loopback ports (`127.0.0.1:32181` for `/logs`
and `127.0.0.1:32182` for `/metrics` by default), so this template can run alongside Incident
Autopilot on port 32180. To require a bearer token on both listeners, write a mode-0600 file at
`<state>/secrets/<name>` and deploy with `--bearer-secret <name>`. The operating values the
document leaves out, such as `process.deadline_secs`, take the daemon's defaults.

## Classification rules

Every `logRecords[]` entry inside one OTLP logs batch is examined. The source adapter checks the conditions below in priority order and sets only the evidence flag for the first match. So even when a single record carries both INFO and error evidence, the
error wins. The downstream generic classifier keeps the same error → warning → normal priority, so
the order does not change even if a different source adapter emits multiple pieces of evidence.

| Priority / result | Normalized evidence | Underlying grounds |
|---:|---|---|
| 1 / `error` | `evidence.error=true` | severity number ≥17, or ERROR/FATAL; `error` or `error.*`; `success=false`; HTTP ≥400; the first matching error/fail/exception/fatal marker in the event or body |
| 2 / `warning` | `evidence.warning=true` | severity 13–16, or WARN/WARNING; HTTP 300–399; the first matching warn/retry/throttle/degraded marker |
| 3 / `normal` | `evidence.normal=true` | severity 1–12, or TRACE/DEBUG/INFO/NOTICE; `success=true`; HTTP 200–299; the first matching request/completed/starts/success marker |
| 4 / `unclassified` | none of the conditions above | the batch keeps its own structured classification |

The HTTP aliases are `http.response.status_code`, `http.status_code` and `status_code`.
The `error.*` rule includes `error.message`.
These field mappings are defined in `source-adapter.mjs`.
The downstream classifier reads the normalized evidence booleans.

The metrics adapter does not infer success or failure from a metrics batch.
It records whether the batch shape is recognized and sets its classification to `unclassified`.

## Samples

`samples/codex-info-error.otlp.json` contains `severityText=INFO` and an `error.message`.
It is classified as `error`. Broken JSON and a `severityNumber` type mismatch each produce one warning at the result mount. Neither produces a rejected input record.

## Daemon deployment and an end-to-end sample check

First run the setup block above for your installation or source build. The state directory must be an
absolute path under your own home directory and must be mode 0700. Replace the token with a real
value.

```sh
STATE="$HOME/.circular/agent-session-monitor"
mkdir -p -m 700 "$STATE"

"$BIN/circular-daemon" --state "$STATE" &
# Wait for the "circular-daemon: serving" log line.

circular pipeline list --state "$STATE"   # one line per pipeline: ProjectId, execution, lifecycle
```

```sh
PIPELINE="<the ProjectId of the pipeline to deploy into, 64 hex characters>"
circular template deploy agent-session-monitor --state "$STATE" --pipeline "$PIPELINE"
```

For commands that read or change a pipeline (`template deploy`, `edit`, `live-smoke.mjs`), specify `--pipeline` even if the daemon lists only one pipeline.

Now push a sample through to confirm the path end to end. The file `--sample` points at is in
this template's `samples/`, in both lanes. You can instead give the absolute path of your own
OTLP/HTTP JSON file, or omit `--sample` and wait for arrivals from a real producer.
See [Observe real traffic](#observe-real-traffic) for producer setup.

```sh
SAMPLE="$TPL/samples/codex-info-error.otlp.json"
node "$TPL/live-smoke.mjs" \
  --state "$STATE" --pipeline "$PIPELINE" --signal logs --expect error \
  --bind 127.0.0.1:32181 \
  --sample "$SAMPLE"
```

`live-smoke.mjs` subscribes to `actor.events` before sending the sample.
It checks that the payload at `observed_logs` has `classification=error`.
Change `--expect` and the sample file to check the other classifications (use `--bind 127.0.0.1:32182` for `--signal metrics`, and add `--bearer-file "$STATE/secrets/webhook.bearer"` if deployed with `--bearer-secret webhook.bearer`).

Each input is a `webhook` source actor, so the ceiling on the serialized request
body is **1 MiB (1,048,576 bytes)** and anything larger gets a 413. The dedicated receiver of the
`otlp` actor uses different values: 16 MiB, and 900 KiB for the fragments it splits into after
acceptance. If you point a collector straight at a `webhook` actor, keep the batch size
within 1 MiB.
Limit the serialized bytes, since records vary in size (see the `otlp` reference page).

## Editing the running SDK code

If a PTY agent with `Edit` can edit the scope containing this template, ask for the change in its terminal. With `Edit.approval` set to `required`, review the request and hold **Approve** to authorize it. With `none`, the edit can proceed without that decision.

To edit the SDK program yourself, open a session with the pipeline ID from
`circular pipeline list --state "$STATE"`.

```sh
circular edit --state "$STATE" --pipeline "$PIPELINE"
```

The command prints the session path and the commands for checking and approving the change.
The session's `current.ts` (or `current/` for a program with scopes) is a read-only copy
rewritten from the daemon after each approval. Write the change in `proposal.ts`. Import existing declarations from `circular:current` and declare only what you want to add or change.
Omitting an actor from the SDK code does not delete it; an explicit SDK remove is required.

```sh
SESSION="$STATE/edit/<session>"
circular edit --state "$STATE" --pipeline "$PIPELINE" --session "$SESSION" --dry-run
circular edit --state "$STATE" --pipeline "$PIPELINE" --session "$SESSION" --approve
```

`--dry-run` checks the saved program against the daemon's current state without recording an edit.
`--approve` submits the program through the installed host as one edit.

At approval time the state before the commit is reconstructed as code and preserved in the session's
`approval-*/current.ts`. In the output, `previous` is that copy, `current` is the session's current code
rewritten from the daemon after the commit, and `program` points to the exact entry preserved with its modules under `approval-*/submitted/`. An approval refused before any commit leaves no copy behind; its `approval-*` directory is removed.
After explicit approval, rollback reads the current anchor and runs the saved code again through the host used for installation.

```sh
ROLLBACK="$STATE/edit/<session>/approval-<id>/current.ts"
circular edit --state "$STATE" --pipeline "$PIPELINE" \
  --rollback "$ROLLBACK" --approve
```

Rollback applies the pre-commit declarations as a new edit. Actors added later remain unless explicitly removed. To inspect earlier events, use `ReplayRewind` with a recorded coordinate. Moving the replay lens leaves the running pipeline at its current state.

## Observe real traffic

Configure the producer to send OTLP JSON to `http://127.0.0.1:32181/logs` for logs and
`http://127.0.0.1:32182/metrics` for metrics (or the `--logs-listen` and `--metrics-listen`
addresses listed in the deployment JSON's `webhooks` array). If you deployed with
`--bearer-secret`, send an `Authorization: Bearer` header with that secret's value. These
listeners are `webhook` actors rather than the `otlp` actor's `/v1/logs` and `/v1/metrics`
endpoints.

Start the observer before the producer sends a batch:

```sh
SESSION_ID="<session-id-from-your-producer>"
node "$TPL/live-smoke.mjs" \
  --state "$STATE" --pipeline "$PIPELINE" --signal logs --expect normal \
  --contains "$SESSION_ID" --timeout-ms 30000 &
MONITOR_PID=$!

# Here, let the producer POST JSON to http://127.0.0.1:32181/logs.
wait "$MONITOR_PID"
```

In the monitor scope, the observer searches each serialized `actor.events` body for the `--contains` text.
On the same subscription it checks `observed_logs` for the expected classification.
The two matches can come from different arrivals. Raw payloads, prompts and bearers are not printed.

## Replacing the source with a Loki/Grafana pull

`source-adapter.mjs` holds the source's normalization expressions. The ingress topology and
mounts are SDK code in `program.ts`. For a Loki/Grafana pull, author `timer → request → parse → map`
there and fill the query and normalization settings in `prepare.mjs`.
`request.response.body` is Bytes; `.parse({ decoder: "json", field: "body" })` reads those UTF-8
bytes directly. The final map keeps the same `{signal, recognized, evidence}` contract, so the
classification, route, taps and observation mounts can stay as they are.

## Supported input

- Severity text and message markers are case-sensitive.
- HTTP status attributes use a numeric `intValue`.
  Adapt the source expressions before using an encoder that writes a decimal string there.
- Logs classification expects one resource and one scope in each OTLP envelope.
  An unsupported shape or a batch without classification evidence becomes `unclassified`.
- Broken JSON and field type errors reach `agent-invalid-logs` as warning observations.
- The highest matching severity applies to the whole batch.
  A diagnostic message that describes an error can classify the batch as `error`.
- The observation payload contains normalized evidence rather than the whole OTLP envelope.
  Keep a separate scrubbed copy if you need to look up the original payload.
  Remove secrets from the producer's payload before sending it to Circular.
