# Hermes Dashboard — tail fleet logs and show activity, quiet periods, and contention

Hermes Dashboard tails log files from a fleet of Hermes agents.
It shows each agent's log activity and quiet periods.
A separate feed shows lines containing contention markers.

Deployment puts the actors and mounts inside the `hermes-dashboard` container by default.
To deploy another copy in the same pipeline, choose a new container name with `--scope <name>`.
Reusing a scope updates that deployment, including any matching names edited by hand.
If the daemon is absent or does not answer, deployment exits with code 4.
An unknown commit outcome also exits with code 4.
Check the reported reason before retrying.
Deployment exits with code 2 if an argument is invalid.
Double-click the container or press **Enter** in its window to inspect or edit its actors.
Launch the app with `--state` pointing to this state directory and a separate `--user-data-dir` (QUICKSTART §3).
SDK mount addresses include `scope: [{ name: "hermes-dashboard" }]` as well as the local mount name.

```text
hermes_logs(file, mode='tail' over the whole fleet)
  -> [parse(path) -> parse(body) -> normalize(map)]      (source-adapter.mjs owns all three)
  -> line_match(match)
       err -> [map] -> unparsed_lines(tap)               banner art and diagnostic dumps, observed
       ok  -> by_agent(route at ["agent"])
                route_<agent> -> activity_<agent>(tap)
                route_<agent> -> quiet_<agent>(debounce)
                unmatched     -> unknown_agents(tap)     an agent nobody listed, observed
       ok  -> [filter(contention) -> map] -> conflicts(tap)

activity_<agent>.event -> [map] -> fleet_activity(tap)
quiet_<agent>.event    -> [map] -> stalls(tap)
```

The template uses the `file`, `match`, `route`, `debounce` and `tap` actors. `parse`, `map` and `filter` are **destination-inlet preprocessing on a
wire**, not actors.

For each actor mentioned below, see `reference/actors/<actor>.md` in the published repository or `$PREFIX/src/reference/actors/<actor>.md` in an installation.

## Two lanes — installation and source build

An installation made by the one-line installer (`scripts/install.sh`, QUICKSTART §1) keeps the
published repository's source tree, and this template with it; `circular template list` shows it
beside `agent-session-monitor` and `incident-autopilot`. Run the one block that matches your lane
first.

```sh
# Installed with the one-line installer (scripts/install.sh)
PREFIX="$HOME/.local/opt/circular/current"
BIN="$PREFIX/bin"
circular() { "$PREFIX/bin/circular" "$@"; }
TPL="$PREFIX/src/sdk/typescript/templates/hermes-dashboard"
```

```sh
# Source build — contributor lane (from the repository root, after
# cargo build -p engine --bin circular-daemon)
BIN="$PWD/target/debug"
SDK="$PWD/sdk/typescript"
circular() { node "$SDK/circular.mjs" "$@"; }
TPL="$PWD/sdk/typescript/templates/hermes-dashboard"
```

## Layout

| File | Role |
|---|---|
| `source-adapter.mjs` | Log parsing patterns, severity levels and contention markers |
| `program.ts` | The SDK source for the `file` tail reader, routing, classification and observation surfaces |
| `agent.ts` | SDK fragment for one agent’s activity tap, debounce and wires |
| `prepare.mjs` | Fills literal settings and repeats `agent.ts` once per named agent before SDK admission |
| `samples/fleet-lines.json` | Scrubbed sample log lines and their normalized envelopes |

The installation includes the repository's `samples/fleet-lines.json`.

## Pipeline stages

| Stage | What it uses | What it does here |
|---|---|---|
| 1. Source | `file` (`mode = "tail"`, `capabilities.FsRead`) | One reader tails `profiles/*/logs/<file>` across the whole fleet |
| 2. Normalization | wire preprocessing `parse`(regex, `path`) → `parse`(regex, `body`) → `map` | Takes the agent out of the path and the timestamp, level, session, logger and message out of the line, and builds one normalized envelope |
| 2b. The failure door | `match` (`err` outlet) | An arrival that either pattern failed to match goes to `unparsed_lines` |
| 3. Distribution | `route` (`at: ["agent"]`, `cases`) | One lane per configured agent. Anything outside the list lands on `unmatched` |
| 4. Stall onset | `debounce` (`quiet_window`) | Emits the last line **once**, at the moment that agent has been quiet for `quiet_window` |
| 5. Activity | per-agent `tap` plus wire `map` | Forwards each agent's latest normalized timestamp and logger (`stalled: false`) to `fleet_activity` |
| 6. Contention | wire preprocessing `filter` → `map` | Selects the lines carrying a contention marker and labels them normal, warning or error |
| 7. Surfaces | five `tap`s plus `UpsertExportMount` and `SetPresentation(view)` | Draws with the already-registered view kinds `table` and `feed` only |

## Activity and quiet periods

`debounce` emits the last line after an agent has been quiet for `--stall-quiet-ms`.
It emits again only after another line arrives and another quiet period passes.

Each agent's `activity_<agent>` tap forwards `{ agent, last_at, last_logger, stalled: false }`
to `fleet_activity` whenever a normalized log line arrives on that agent's lane.
A quiet period describes log activity, not whether the external agent process is alive.

## Supported log format

The template reads the agent name from `profiles/<name>/logs/<file>`.
It parses each line in this form:

```text
YYYY-MM-DD HH:MM:SS,mmm LEVEL [optional-session-id] logger: message
```

The supported levels are `DEBUG`, `INFO`, `WARNING`, `ERROR` and `CRITICAL`.
A line without the expected prefix reaches `unparsed_lines`.
This includes banner art and continuation lines from a stack trace.

## Severity and contention

Severity comes from the `level` field.
Words such as `error` in the message do not change a WARNING record's classification.

| Result | Grounds |
|---|---|
| `error` | `level` in {ERROR, CRITICAL} |
| `warning` | `level` = WARNING |
| `normal` | `level` in {DEBUG, INFO} |
| `unclassified` | any other level |

Contention uses a separate set of case-sensitive message markers.

| Field | Marker |
|---|---|
| `lock` | `lock` |
| `blocked` | `BLOCKED` |
| `unhealthy` | `unhealthy` |
| `reconnect` | `reconnecting` |

Only the lines whose `contention.any` is true reach the `conflicts` surface.

## Deployment

Use an absolute path to a state directory that only its owner can access. This template uses no push ingress or capability binding in `config.toml`, so the state directory needs no `config.toml`. The daemon starts with its defaults and logs each one as a `config default used` line.

```sh
STATE="$HOME/.circular/hermes-dashboard"
mkdir -p -m 700 "$STATE"

"$BIN/circular-daemon" --state "$STATE" &
# Wait for the "circular-daemon: serving" log line.

circular pipeline list --state "$STATE"   # one line per pipeline: ProjectId, execution, lifecycle
```

```sh
PIPELINE="<the ProjectId of the pipeline to deploy into, 64 hex characters>"
circular template deploy hermes-dashboard --state "$STATE" --pipeline "$PIPELINE" \
  --root "$HOME/.hermes/profiles" \
  --agents beaver,coyote,gecko,meerkat,quokka
```

For commands that read or change a pipeline (`template deploy`, `edit`), specify `--pipeline` even if the daemon lists only one pipeline.

The `file` tail reader starts at the end of each file present on its first scan. Existing lines
are not emitted by this deployment; wait for the running fleet to append new lines.

A personal `~/.hermes/logs/…` path yields the name `.hermes`, which cannot be a port-safe
route case. This template's per-agent lanes require named profile directories such as
`profiles/gecko/logs/gateway.log`. The personal-home layout reaches `unknown_agents`
instead of a per-agent lane; it is not a working substitute for the fleet command above.

Options come only from arguments. Product behaviour is not set through environment variables.

| Argument | Default | Meaning |
|---|---|---|
| `--root` | (required) | The profiles directory holding one subdirectory per agent. It is also the FsRead capability root |
| `--agents` | (required) | The agents to build lanes for. These become `route` case names, so each must be a port-safe name |
| `--log-file` | `gateway.log` | The file name the derived glob tails |
| `--glob` | derived | Given explicitly, it replaces `--log-file` |
| `--poll-ms` | 2000 | The `file` (`mode: "tail"`) poll interval |
| `--stall-quiet-ms` | 300000 | Time without a log line before `stalls` receives the last line |

These defaults belong to this template.
Pass the corresponding argument to change one at deployment.

## Read the output

The app opens `$HOME/.circular/state` by default, as described in QUICKSTART §2–3.
Its menus do not open this walkthrough's separate `$STATE`.
Launch it with `--state "$STATE"` and a separate `--user-data-dir` (QUICKSTART §3).
Remove that profile directory after the app exits.
Open the `hermes-dashboard` container on the canvas.
`fleet_activity` shows the latest timestamp and logger emitted on each configured agent's lane.
`stalls` receives an agent's last line after its quiet period elapses.
`conflicts` receives the lines selected by the contention filter.
`unknown_agents` receives lines whose agent name is absent from `--agents`.
`unparsed_lines` receives parsing failures.

A log line is not an agent turn.
Quiet log activity does not establish whether an agent process is running.
The `actor.events` and `display.frames` feeds show recorded arrivals before inlet preprocessing.
Tap emissions contain the processed value.
The result mounts observe the taps' inlets before preprocessing.

## Limits

Agent lanes come from the configured `--agents` list.
The template does not create a lane when a new agent name appears in the logs.
A personal installation at `~/.hermes/logs/` yields the agent name `.hermes`.
That name is not port-safe and cannot be included in `--agents`.
Its lines reach `unknown_agents` if the `file` reader's root and glob include those files.
Contention detection matches only the four message markers listed above.
The template does not redact secrets from log lines.
Multi-line records are not joined back together.

## Configure the source

Add a name to `--agents` and redeploy to give another agent its own lane.
Change an actor's poll or quiet-period configuration from **Configure** in its window or through an SDK edit.

Remove secrets from the source logs before exposing them to Circular.
Continuation lines are processed separately from the preceding log record.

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

## Replacing the source

`source-adapter.mjs` holds the parsing patterns, level table and contention markers.
`program.ts` declares the `file` tail reader and source wiring.
To read another log format, update those files while preserving this normalized envelope:

```text
{agent, log, at, level, logger, message, session, recognized, evidence{}, contention{}}
```

The downstream classification, activity feeds and quiet-period observations use that envelope.
