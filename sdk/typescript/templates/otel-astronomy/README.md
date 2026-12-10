# Astronomy Shop on-call — investigate demo failures and approve rollback actions

Astronomy Shop on-call monitors failures in the OpenTelemetry Astronomy Shop demo.
It creates an incident cell for each failing service.
Each cell has an investigating agent.
It asks for approval before turning off a fault flag.
The cell checks later samples for recovery after the action runs.

Deployment puts the actors inside the `otel-astronomy` container by default.
To deploy another copy in the same pipeline, choose a new container name with `--scope <name>`.
Reusing a scope updates that deployment, including any matching names edited by hand.
If the daemon is absent or does not answer, deployment exits with code 4.
An unknown commit outcome also exits with code 4.
Check the reported reason before retrying.
Deployment exits with code 2 if an argument is invalid.
Double-click the container or press **Enter** in its window to inspect or edit its actors.
Launch the app with `--state` pointing to this state directory and a separate `--user-data-dir` (QUICKSTART §3).

The [OpenTelemetry Astronomy Shop](https://github.com/open-telemetry/opentelemetry-demo)
is the demo application used here.
The pipeline keeps polling while an agent responds or an approval is pending.
Cells retire after their services stop sending samples for 15 minutes.

```text
timer ─▶ request (Prometheus) ─▶ tap "samples" ─▶ replicator "services" ─▶ notify "oncall"
                                  one event per         one cell per
                                  service and signal    failing service

one cell (the template function `incident` in program.ts):

sample ─▶ alert ─▶ fires ─▶ agent "investigator" ◀── evidence: highest failed calls and p95
   │                  │        (one conversation       latency of the last two minutes,
   │                  │         for the cell's life)   newest value only
   │                  ▼
   │       tool_executor: flag_off (waits for your approval), page
   │                  │
   │                  ├──▶ denied, not run, or exited non-zero: "action not taken" to "oncall"
   │                  ▼ ran and exited 0
   └──────▶ debounce 90 s ─▶ re-check (the sample after the action) ─▶ verdict
                  ▲                                                   │
                  └──────────── failing: page again ◀────────────────┤
                                                                      ├──▶ no_sample: "not verified" to "oncall"
                                                                      ▼
                                                    recovered: a note to "oncall"
```

- Every 15 seconds the pipeline asks the demo's Prometheus about every service that had a
  failed request in the last five minutes: its failed requests per minute and the p95 latency
  of its requests. A request is a span the service recorded as a server
  (`span_kind="SPAN_KIND_SERVER"`). The calls a service makes itself are not its requests:
  every demo service keeps a stream open to the flag service, and that stream's span lasts ten
  minutes and ends in an error each time the stream is re-opened. Counting it would open a cell
  every ten minutes for a service that is not failing.
- `samples` turns the answer into one event per service and signal, for the services in the
  fault table below. `services` routes each event to that service's cell, and creates the cell
  if the service has none.
- A sample above 0.5 failed server requests per minute starts a 30-second timer. The alert fires when the timer expires unless a sample at or below 0.5 cancels it first. The investigator receives the alert as the first turn in its conversation. The cell also requests your approval to turn off the service's fault flag.
- The evidence wires into the investigator keep only the newest value. While the agent is
  answering, an older value is dropped, and the drop is recorded with the reason `capacity`.
  The agent's answers reach the on-call channel unless they start with `no change`.
- An action counts only when it ran and its program exited 0. A request you deny, an action
  the pipeline could not run, and a program that exits non-zero each reach the on-call channel
  as *Astronomy Shop: `<service>` action not taken*, and nothing is re-checked after them.
- After an action that ran, the cell waits 90 seconds and reads the sample its service reported
  after the action. `recovered`: that sample is at or below
  the alert's threshold, and the on-call channel hears *`<service>` recovered*. `failing`: it is
  above the threshold, so the cell pages, and that page starts the same wait and re-check. That
  is a loop in the graph, not a retry setting. `no_sample`: no sample arrived after the action.
  When Prometheus omits a service, the cell cannot tell whether it recovered. It sends *`<service>` not verified* to the on-call channel and stops so you can check the service. A missing sample does not establish zero failed requests.
- Every note a cell sends about its action has `{title, body, code}`: `recovered`,
  `no_sample`, `exit_nonzero`, or the effect failure kind, such as `approval_denied`.
  For other rejections, `code` is the failure envelope's reason code.
  A denied request's body is `The action did not run: approval_denied. No recovery check scheduled.`
- Each accepted sample restarts its service's 15-minute inactivity timer. While the service
  is failing, samples arrive on the 15-second poll and keep its cell alive. Once its failures
  leave the query's five-minute window, samples stop and the cell retires 15 minutes after
  its last sample. This quiet period keeps the incident context through gaps in polling and
  leaves time for the 90-second settle and re-check after samples stop. A later sample
  creates a new cell if the previous one has retired.

`program.ts` is the pipeline as SDK code. `prepare.mjs` fills in the deployment settings,
gives the stored incident function a name derived from the deployment scope, and returns the prepared SDK source. The common template CLI applies it inside that scope. In `prepare.mjs`, `SIGNALS_QUERY` is the Prometheus query and `REQUESTS` selects the spans counted as requests. Adjust them if your store records requests differently.

The fault table, in `prepare.mjs` (`FAULT_FLAGS`):

| Service | Fault flag |
| --- | --- |
| `payment` | `paymentFailure` |
| `product-catalog` | `productCatalogFailure` |
| `cart` | `cartFailure` |
| `ad` | `adFailure` |

## What you need

- Complete step 4 of `QUICKSTART.md` with Circular running, the `circular` shell function and `$BIN` set up for your lane, and the `claude` CLI signed in.
- Docker, with several GB of memory to spare.
- `make` and `/usr/bin/python3`. Both come with the Xcode command line tools
  (`xcode-select --install`); the flag scripts use only Python's standard library.

Set the template directory for your lane:

Installation — run only this block:

```sh
TPL="$(cd "$PREFIX/src/sdk/typescript/templates/otel-astronomy" && pwd -P)"
```

Source checkout — run this block from the repository root instead:

```sh
TPL="$(cd sdk/typescript/templates/otel-astronomy && pwd -P)"
```

## 1. Start the OpenTelemetry demo

```sh
git clone https://github.com/open-telemetry/opentelemetry-demo.git
cd opentelemetry-demo
make start
```

Start it with `make start`, the demo's own start command. It brings up the full demo with
its observability services, Prometheus among them. A plain `docker compose up` starts only
the core services, without Prometheus, and no cell is ever created.

The first start pulls several GB of images. When it is up, Prometheus answers at
<http://localhost:9090>, and the store's front door (the store, and its feature flag editor
at `/feature`) is at port 8080. The demo's load generator places orders on its own, so
there is traffic to watch without doing anything.

Every later step reaches the front door through `DEMO`. Set it in the terminal where you run
the steps below:

```sh
DEMO=http://127.0.0.1:8080
```

If port 8080 is taken on your machine, pick a free port, for example 18080. Before
`make start`, add these three lines to the demo's `.env.override`. `ENVOY_PORT` moves the
front door. `FRONTEND_PROXY_ADDR` points the demo's collector at it, and `LOCUST_HOST` points
the demo's load generator at it; without `LOCUST_HOST` nothing places orders.

```sh
ENVOY_PORT=18080
FRONTEND_PROXY_ADDR=frontend-proxy:18080
LOCUST_HOST=http://frontend-proxy:18080
```

Then set `DEMO=http://127.0.0.1:18080`. Prometheus stays at port 9090.

## 2. State directory

This example uses its own state directory, and needs no `config.toml`: the `request`,
`tool_executor` and `notify` actors declare their own Prometheus URL, action scripts and
`$TPL/bin/page` pager directly. You can also use an existing state directory and deploy to the
`otel-astronomy` scope or one you select with `--scope`. Reusing the scope updates it.

```sh
STATE="$HOME/.circular/astronomy-demo"
mkdir -p -m 700 "$STATE"
```

## 3. Start the daemon and bind `claude`

In the same terminal:

```sh
"$BIN/circular-daemon" --state "$STATE" &   # wait for the "circular-daemon: serving" log line
circular harness list --state "$STATE"      # "found": where the daemon found each agent CLI
CLAUDE_PROGRAM="$(command -v claude)"
circular harness bind claude --program "$CLAUDE_PROGRAM" --state "$STATE"
```

Without a binding the pipeline still runs. Each cell's investigator then waits for a binding
(`harness_unbound`), and its evidence is dropped as described above.

## 4. Deploy

```sh
circular pipeline list --state "$STATE"   # one line per pipeline: ProjectId, execution, lifecycle
```

```sh
PIPELINE="<the ProjectId of the pipeline to deploy into, 64 hex characters>"
circular template deploy otel-astronomy --state "$STATE" --pipeline "$PIPELINE" --demo "$DEMO"
```

`--demo` defaults to `http://127.0.0.1:8080` and `--prometheus` to `http://127.0.0.1:9090`. Pass either flag to use a different service URL. Preparing the template checks the URL text. To see traffic after deployment, run the shop and its load generator, and point the pipeline at a Prometheus instance that has scraped the shop’s metrics.

For commands that read or change a pipeline (`template deploy`, `edit`), specify `--pipeline` even if the daemon lists only one pipeline.

The `session` field in the deployment JSON gives the session directory.
The `program` and `current` fields give the paths to the submitted and reconstructed code. The `delta` field summarizes the declaration changes.
The app opens `$HOME/.circular/state` by default, as described in QUICKSTART §2–3.
Its menus do not open this walkthrough's separate `$STATE`.
Launch it with `--state "$STATE"` and a separate `--user-data-dir` (QUICKSTART §3).
Remove that profile directory after the app exits.
Open the `otel-astronomy` container on the canvas.
It contains `poll`, `signals`, `samples`, `services` and `oncall`.
The `services` card counts the active cells.
The pipeline starts processing after deployment.

To edit the deployment, write a change in the session directory printed in the JSON.
Apply it with that session path:

```sh
SESSION="<session>"
PROGRAM="<relative.ts>"
circular edit --state "$STATE" --pipeline "$PIPELINE" --session "$SESSION" --program "$PROGRAM" --approve
```

## 5. Break two services and watch

Make every payment fail, then make the product catalog fail a minute later.

```sh
"$TPL/bin/flag-on" "$DEMO" paymentFailure 100%
sleep 60
"$TPL/bin/flag-on" "$DEMO" productCatalogFailure
```

Prometheus receives metrics from the demo once a minute. Allow one to two minutes for each failure to appear.
Then:

1. **Two cells.** The `services` card counts 1, then 2: one cell for `payment`, one for
   `product-catalog`. Each has its own alert, and each alert moves to *Firing* on its own.
2. **Two investigations.** Each cell's investigator answers its alert in its own
   conversation, and the note arrives at `oncall`. Later evidence goes into the same
   conversation; an answer that starts with `no change` stays in the cell.
3. **Two approvals.** On the Floating Canvas, open the `services` instances, enter the
   `payment` cell and press the `act` actor’s name. Inspect the pending `flag_off` call
   for `paymentFailure` and hold **Approve**. The `product-catalog` cell has its own `act`
   actor and its request can keep waiting. If you deny it, `oncall` receives *Astronomy Shop: payment action not taken* with code `approval_denied` and body `The action did not run: approval_denied. No recovery check scheduled.` The flag stays on.
4. **One recovery.** The `payment` cell runs `flag-off` for `paymentFailure` at once, and the flag
   editor at `$DEMO/feature` shows `paymentFailure` back at `off`. 90 seconds later its
   re-check reads the sample `payment` reported after the action; the numbers lag by up to two
   minutes, so the first re-check can still see failures and page again. When that sample shows
   none, `oncall` receives *Astronomy Shop: payment recovered*.
5. **One retirement.** After `payment`'s failures leave the query's five-minute window,
   its samples stop. Its cell retires 15 minutes after its last sample, and the `services`
   card counts 1. The failing `product-catalog` service keeps sending samples on each poll,
   so its cell stays alive with its request still waiting.

Open the actor’s request while its cell is live. Once the cell retires, it can no longer run the action.

## 6. Turn off the fault flags and stop the demo

Turn the faults off by hand at any time; it is safe to run twice:

```sh
"$TPL/bin/flag-off" "$DEMO"
```

Stop the daemon with `circular daemon stop --state "$STATE"`, and the demo with
`make stop` in its directory.

## What the scripts touch

- `bin/flag-on` and `bin/flag-off` change the `defaultVariant` of the named flags in the
  demo's flag file (`src/flagd/demo.flagd.json` in the demo checkout), and nothing else.
  They go through the demo's own flag editor API, `<demo>/feature/api/read-file` and
  `<demo>/feature/api/write-to-file`, the same one the page at `/feature` uses, and flagd
  picks the change up by itself. With no flag name, `flag-off` sets the default to `off`
  for each flag that offers that variant. The pipeline's `flag_off` passes the cell's flag on standard input, and
  `flag-off` refuses empty input there.
- `bin/page` prints the page and exits. It stands in for your paging service.
